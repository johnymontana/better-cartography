//! #318 on the shared EPSG:2056 gradient: replace, relink, conflicts and
//! offline preparation. No public network: the offline cases serve the
//! gradient and the committed Terrarium tiles from the #335 loopback fault
//! server.

use std::path::Path;
use std::sync::{Arc, OnceLock};

use carto_catalog::Stage;
use carto_core::terrain::{TerrainEncoding, TerrainLocation, TerrainSourceId};
use carto_core::{LayerKind, VectorSource};
use carto_testkit::catalog::server::{FaultServer, Resource};
use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};

use super::*;
use crate::derived_terrain::{ContourSettings, ContourSpec};
use crate::offline::OfflineState;
use crate::terrain::test_support::{gradient_geotiff, import_spec, read_control, terrain_session};
use crate::terrain::{TerrainInput, compose_terrain_tone};
use crate::{AcquisitionFailure, AcquisitionOptions, JobState};

/// The gradient's grid with heights `factor` times as high, written in
/// EPSG:2056 at `path`.
fn steeper_geotiff(path: &Path, factor: f32) {
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(path, 16, 16, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
        .unwrap();
    ds.set_geo_transform(&[2_600_000., 10., 0., 1_200_000., 0., -10.])
        .unwrap();
    ds.rasterband(1)
        .unwrap()
        .write(
            (0, 0),
            (16, 16),
            &mut Buffer::new(
                (16, 16),
                (0..256).map(|i| (i as f32 - 50.) * factor).collect(),
            ),
        )
        .unwrap();
    ds.close().unwrap();
}

fn metres(path: &Path) -> TerrainSourceRequest {
    let mut source = TerrainSourceRequest::linked(path.to_str().unwrap());
    source.vertical_unit = Some(carto_core::terrain::VerticalUnit::Metres);
    source
}

fn big_control() -> TerrainReadControl {
    TerrainReadControl::new(256 * 1024 * 1024).unwrap()
}

fn replacement(path: &Path) -> TerrainReplacementSpec {
    TerrainReplacementSpec {
        sources: vec![metres(path)],
        ownership: TerrainSourceOwnership::ManagedCopy,
        ..TerrainReplacementSpec::default()
    }
}

fn replace(
    s: &mut Session,
    id: &str,
    spec: TerrainReplacementSpec,
) -> Result<TerrainSourceOutcome, SessionError> {
    s.run_terrain_source_replacement(id, spec, read_control(), JobRequest::default())?
        .into_new()
}

fn source_ids(document: &TerrainDocument) -> Vec<TerrainSourceId> {
    document.sources.iter().map(|s| s.id).collect()
}

fn verify_ready(s: &mut Session, id: &str) -> bool {
    s.verify_terrain_sources_job(id, read_control(), JobRequest::default())
        .unwrap()
        .into_new()
        .unwrap()
        .ready
}

/// A tone node and contours on the layer: what a replacement must keep.
fn styled(s: &mut Session, id: &str) -> String {
    let pipeline = s.terrain_document(id).unwrap().pipeline;
    let shade = TerrainInput::Node {
        id: pipeline.nodes[0].id,
    };
    let toned = compose_terrain_tone(pipeline, shade, "curve_v1").unwrap();
    assert!(s.set_terrain_editor_pipeline(id, toned).unwrap());
    s.set_terrain_settings(
        id,
        crate::terrain::TerrainSettings {
            map_scale_denominator: 50_000.,
        },
    )
    .unwrap();
    let contours = s
        .snapshot_contours(
            ContourSpec {
                source: id.parse().unwrap(),
                aoi: None,
                settings: ContourSettings {
                    interval: 50.,
                    ..ContourSettings::default()
                },
                parent: None,
                replace: None,
            },
            big_control(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    s.commit_contours(contours, "Contours").unwrap().id
}

fn lineage_ids(s: &Session, id: &str) -> Vec<TerrainSourceId> {
    let layer = s.project.layer(id.parse().unwrap()).unwrap();
    let LayerKind::Vector {
        source: VectorSource::Table {
            derived: Some(derived),
            ..
        },
        ..
    } = &layer.kind
    else {
        panic!("generated contours")
    };
    derived.input.sources.iter().map(|s| s.id).collect()
}

/// The acceptance: a styled terrain layer with contours gets a new DEM;
/// the pipeline, grid, preprocessing and scale, the tone node and the
/// contours carry over; Undo restores the old source and Redo the new.
#[test]
fn replace_keeps_pipeline_settings_and_contours_and_undo_restores_the_source() {
    let (dir, mut s, id) = terrain_session();
    let contours = styled(&mut s, &id);
    let before = s.terrain_document(&id).unwrap();
    let before_source = s.project.layer(id.parse().unwrap()).unwrap().source.clone();
    let steeper = dir.path().join("steeper.tif");
    steeper_geotiff(&steeper, 2.0);
    let revision = s.revision();

    // Listing conflicts changes nothing; a same-grid DEM conflicts with
    // nothing that blocks, and the contours are named.
    let report = s
        .terrain_source_conflicts(&id, Some(&[metres(&steeper)]), &read_control())
        .unwrap();
    assert!(!report.blocking, "{report:#?}");
    assert_eq!(report.retouch, "none in this build (#317)");
    let derived = report
        .conflicts
        .iter()
        .find(|c| c.code == TerrainConflictCode::DerivedLayers)
        .expect("the contours are reported");
    assert_eq!(derived.detail["layer_ids"], serde_json::json!([contours]));
    assert!(!derived.blocking);
    assert_eq!(report.recorded.crs.as_deref(), Some("EPSG:2056"));
    assert_eq!(report.candidate.as_ref().unwrap().pixel_size_m, Some(10.0));
    assert_eq!(s.revision(), revision);

    let outcome = replace(&mut s, &id, replacement(&steeper)).unwrap();
    assert_eq!(s.revision(), revision + 1);
    assert_eq!(s.undo_label(), Some("Replace DEM of “Relief”"));
    let record = s.job_record(outcome.job_id.as_str()).unwrap();
    assert_eq!(record.state, JobState::Completed);
    assert_eq!(record.operation_id.as_deref(), Some("terrain.source.set"));
    assert_eq!(record.label, "Replace DEM of “Relief”");
    let after = s.terrain_document(&id).unwrap();
    assert_eq!(after.pipeline, before.pipeline, "the tone node survives");
    assert_eq!(after.processing, before.processing);
    assert_eq!(after.preprocessing, before.preprocessing);
    assert_eq!(after.map_scale_denominator, Some(50_000.));
    assert_ne!(after.sources, before.sources);
    assert_ne!(after.managed_files, before.managed_files);
    assert!(matches!(
        after.sources[0].location,
        TerrainLocation::Managed { .. }
    ));
    // The contours stay, with the lineage of the DEM they were made from.
    assert!(s.layer(&contours).is_ok());
    assert_eq!(lineage_ids(&s, &contours), source_ids(&before));
    // The replaced layer's recorded inputs verify on the new document.
    assert!(verify_ready(&mut s, &id));
    // Undo: the old sources, managed files and source record.
    s.undo().unwrap();
    let undone = s.terrain_document(&id).unwrap();
    assert_eq!(undone, before);
    assert_eq!(
        s.project.layer(id.parse().unwrap()).unwrap().source,
        before_source
    );
    assert!(verify_ready(&mut s, &id));
    s.redo().unwrap();
    assert_eq!(s.terrain_document(&id).unwrap(), after);
    assert!(verify_ready(&mut s, &id));
}

/// A candidate in another CRS is a blocking `crs_differs` conflict: the
/// replacement is refused without `accept` and nothing changes; with it,
/// the DEM is replaced.
#[test]
fn crs_conflict_blocks_until_accepted() {
    let (dir, mut s, id) = terrain_session();
    let lonlat = dir.path().join("lonlat.tif");
    carto_data::raster::test_rasters::write_gradient(&lonlat);
    let mut candidate = metres(&lonlat);
    candidate.vertical_unit = Some(carto_core::terrain::VerticalUnit::Metres);
    let report = s
        .terrain_source_conflicts(&id, Some(std::slice::from_ref(&candidate)), &read_control())
        .unwrap();
    assert!(report.blocking);
    let codes: Vec<_> = report.conflicts.iter().map(|c| c.code).collect();
    assert!(
        codes.contains(&TerrainConflictCode::CrsDiffers),
        "{codes:?}"
    );
    assert_eq!(
        report.candidate.as_ref().unwrap().crs.as_deref(),
        Some("EPSG:4326")
    );
    let before = s.project_json().unwrap();
    let revision = s.revision();
    let spec = TerrainReplacementSpec {
        sources: vec![candidate.clone()],
        ..TerrainReplacementSpec::default()
    };
    let error = replace(&mut s, &id, spec.clone()).unwrap_err();
    let SessionError::Validation(problems) = &error else {
        panic!("{error}")
    };
    assert_eq!(
        (problems[0].path.as_str(), problems[0].code.as_str()),
        ("/sources", "conflict")
    );
    assert!(problems[0].message.contains("crs_differs"), "{error}");
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.revision(), revision);
    // The lon/lat gradient (0°–32°E, 0°–32°N) does not reach the LV95
    // grid and its pixels are far coarser, so coverage and resolution
    // conflict too. Accepting only the CRS still refuses, naming the rest.
    for code in [
        TerrainConflictCode::CoverageIncomplete,
        TerrainConflictCode::ResolutionCoarser,
    ] {
        assert!(codes.contains(&code), "{codes:?}");
    }
    let error = replace(
        &mut s,
        &id,
        TerrainReplacementSpec {
            accept: vec![TerrainConflictCode::CrsDiffers],
            ..spec.clone()
        },
    )
    .unwrap_err();
    assert!(error.to_string().contains("coverage_incomplete"), "{error}");
    assert!(!error.to_string().contains("crs_differs"), "{error}");
    assert_eq!(s.project_json().unwrap(), before);
    // Every code accepted: the caller's decision. The M2 preparation runs
    // on the layer's grid (uncovered cells are nodata) and the DEM is
    // replaced in one Undo step.
    let accept = report
        .conflicts
        .iter()
        .filter(|c| c.blocking)
        .map(|c| c.code)
        .collect();
    let document = s.terrain_document(&id).unwrap();
    let outcome = replace(&mut s, &id, TerrainReplacementSpec { accept, ..spec }).unwrap();
    assert!(outcome.conflicts.blocking);
    assert_eq!(s.revision(), revision + 1);
    s.undo().unwrap();
    assert_eq!(s.terrain_document(&id).unwrap(), document);
}

/// An accepted CRS conflict that the import can prepare: the gradient
/// reprojected to EPSG:2056's neighbour, written in EPSG:4326 over the
/// grid's lon/lat envelope.
#[test]
fn accepted_crs_conflict_replaces_through_the_m2_preparation() {
    let (dir, mut s, id) = terrain_session();
    let grid = s.terrain_document(&id).unwrap().processing.unwrap().grid;
    let b = carto_data::terrain::processing_grid_extent(&grid, "EPSG:4326").unwrap();
    // A 64 × 64 lon/lat DEM slightly larger than the grid's envelope.
    let path = dir.path().join("wgs84.tif");
    let (w, h) = (b.max_x - b.min_x, b.max_y - b.min_y);
    let (x0, y1) = (b.min_x - w * 0.25, b.max_y + h * 0.25);
    let (px, py) = (w * 1.5 / 64.0, h * 1.5 / 64.0);
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(&path, 64, 64, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(4326).unwrap())
        .unwrap();
    ds.set_geo_transform(&[x0, px, 0., y1, 0., -py]).unwrap();
    ds.rasterband(1)
        .unwrap()
        .write(
            (0, 0),
            (64, 64),
            &mut Buffer::new((64, 64), (0..4096).map(|i| (i / 64) as f32).collect()),
        )
        .unwrap();
    ds.close().unwrap();
    let report = s
        .terrain_source_conflicts(&id, Some(&[metres(&path)]), &read_control())
        .unwrap();
    let blocking: Vec<_> = report
        .conflicts
        .iter()
        .filter(|c| c.blocking)
        .map(|c| c.code)
        .collect();
    assert!(
        blocking.contains(&TerrainConflictCode::CrsDiffers),
        "{blocking:?}"
    );
    assert!(
        !blocking.contains(&TerrainConflictCode::CoverageIncomplete),
        "{report:#?}"
    );
    let before = s.terrain_document(&id).unwrap();
    replace(
        &mut s,
        &id,
        TerrainReplacementSpec {
            accept: blocking,
            ..replacement(&path)
        },
    )
    .unwrap();
    let after = s.terrain_document(&id).unwrap();
    assert_eq!(after.processing, before.processing);
    assert_eq!(after.pipeline, before.pipeline);
    assert_eq!(
        after.sources[0]
            .horizontal_crs
            .as_ref()
            .map(carto_data::terrain::horizontal_crs_label)
            .as_deref(),
        Some("EPSG:4326")
    );
}

/// Exactly one of sources and from_layer_id; a remote source is refused.
#[test]
fn replacement_needs_one_local_candidate() {
    let (dir, mut s, id) = terrain_session();
    let before = s.project_json().unwrap();
    let error = replace(&mut s, &id, TerrainReplacementSpec::default()).unwrap_err();
    assert!(matches!(&error, SessionError::Validation(p) if p[0].code == "missing_required"));
    let mut remote = metres(&dir.path().join("dem.tif"));
    remote.location = TerrainLocation::Https {
        url: "https://example.invalid/dem.tif".into(),
    };
    let error = replace(
        &mut s,
        &id,
        TerrainReplacementSpec {
            sources: vec![remote],
            ..TerrainReplacementSpec::default()
        },
    )
    .unwrap_err();
    assert!(
        matches!(&error, SessionError::Validation(p) if p[0].path == "/sources" && p[0].code == "enum")
    );
    assert_eq!(s.project_json().unwrap(), before);
}

/// Replace with another terrain layer's delivered sources: the record and
/// sources are taken from it, and a read-only document is refused.
#[test]
fn replace_from_another_layer_takes_its_sources_and_record() {
    let (dir, mut s, id) = terrain_session();
    let steeper = dir.path().join("steeper.tif");
    steeper_geotiff(&steeper, 3.0);
    let prepared = s
        .snapshot_terrain_import(import_spec(&steeper), read_control())
        .unwrap()
        .prepare()
        .unwrap();
    let other = s.commit_terrain_import(prepared, "Delivered").unwrap().id;
    let record = carto_core::LayerSource::Catalog {
        snapshot: serde_json::json!({"plan_id": "delivered"}),
    };
    s.project.layer_mut(other.parse().unwrap()).unwrap().source = Some(record.clone());
    let delivered = s.terrain_document(&other).unwrap();
    replace(
        &mut s,
        &id,
        TerrainReplacementSpec {
            from_layer_id: Some(other.clone()),
            ..TerrainReplacementSpec::default()
        },
    )
    .unwrap();
    let after = s.terrain_document(&id).unwrap();
    assert_eq!(after.sources[0].revision, delivered.sources[0].revision);
    assert_eq!(
        s.project.layer(id.parse().unwrap()).unwrap().source,
        Some(record)
    );
    assert!(verify_ready(&mut s, &id));
    s.set_terrain_edit_permission(false);
    let error = replace(&mut s, &id, replacement(&steeper)).unwrap_err();
    assert!(matches!(error, SessionError::TerrainReadOnly), "{error}");
}

/// Relink: a linked import whose file moves is relinked to the same bytes;
/// different bytes are `source_changed` with nothing changed; linked →
/// managed → linked round trips.
#[test]
fn relink_repairs_a_moved_file_and_refuses_changed_data() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dem.tif");
    gradient_geotiff(&path);
    let mut spec = import_spec(&path);
    spec.ownership = TerrainSourceOwnership::Linked;
    let mut s = Session::new("relink");
    let prepared = s
        .snapshot_terrain_import(spec, read_control())
        .unwrap()
        .prepare()
        .unwrap();
    let id = s.commit_terrain_import(prepared, "Relief").unwrap().id;
    let moved = dir.path().join("moved.tif");
    std::fs::rename(&path, &moved).unwrap();
    let report = s
        .terrain_source_conflicts(&id, None, &read_control())
        .unwrap();
    assert!(
        report
            .conflicts
            .iter()
            .any(|c| c.code == TerrainConflictCode::LinkedFileMissing),
        "{report:#?}"
    );
    let relink = |s: &mut Session, mode| {
        s.run_terrain_relink(&id, mode, 0, read_control(), JobRequest::default())
            .and_then(Started::into_new)
    };
    let before = s.terrain_document(&id).unwrap();
    relink(
        &mut s,
        TerrainLinkMode::Linked {
            path: moved.to_str().unwrap().into(),
        },
    )
    .unwrap();
    assert_eq!(s.undo_label(), Some("Relink DEM of “Relief”"));
    let relinked = s.terrain_document(&id).unwrap();
    assert_eq!(relinked.pipeline, before.pipeline);
    assert_eq!(relinked.sources[0].revision, before.sources[0].revision);
    // A kept source's provenance is unchanged: the import's one explicit
    // unit assumption stays one, and the detected CRS is not an override.
    assert_eq!(relinked.sources[0].provenance, before.sources[0].provenance);
    assert_eq!(
        before.sources[0]
            .provenance
            .assumptions
            .iter()
            .map(|a| a.field.as_str())
            .collect::<Vec<_>>(),
        ["vertical_unit"]
    );
    assert_eq!(
        relinked.sources[0].horizontal_crs,
        before.sources[0].horizontal_crs
    );
    let TerrainLocation::LinkedFile { path: linked } = &relinked.sources[0].location else {
        panic!("linked")
    };
    assert!(linked.ends_with("moved.tif"), "{linked}");
    assert!(verify_ready(&mut s, &id));

    // Different bytes at a path: refused, nothing changed.
    let altered = dir.path().join("altered.tif");
    steeper_geotiff(&altered, 2.0);
    let json = s.project_json().unwrap();
    let revision = s.revision();
    let error = relink(
        &mut s,
        TerrainLinkMode::Linked {
            path: altered.to_str().unwrap().into(),
        },
    )
    .unwrap_err();
    let SessionError::Validation(problems) = &error else {
        panic!("{error}")
    };
    assert_eq!(
        (problems[0].path.as_str(), problems[0].code.as_str()),
        ("/path", "source_changed")
    );
    assert_eq!(s.project_json().unwrap(), json);
    assert_eq!(s.revision(), revision);
    assert_eq!(
        s.job_list()
            .last()
            .map(|j| (j.operation_id.clone(), j.state)),
        Some((Some("terrain.source_link.set".into()), JobState::Failed))
    );

    // Linked → managed → linked.
    relink(&mut s, TerrainLinkMode::Managed).unwrap();
    assert_eq!(s.undo_label(), Some("Copy DEM of “Relief” into map"));
    let managed = s.terrain_document(&id).unwrap();
    assert!(matches!(
        managed.sources[0].location,
        TerrainLocation::Managed { .. }
    ));
    assert_eq!(managed.sources[0].revision, before.sources[0].revision);
    assert_eq!(managed.sources[0].provenance, before.sources[0].provenance);
    assert!(verify_ready(&mut s, &id));
    std::fs::remove_file(&moved).unwrap();
    assert!(verify_ready(&mut s, &id), "the copy needs no linked file");
    // The gradient written again has the original's exact bytes.
    gradient_geotiff(&moved);
    relink(
        &mut s,
        TerrainLinkMode::Linked {
            path: moved.to_str().unwrap().into(),
        },
    )
    .unwrap();
    let back = s.terrain_document(&id).unwrap();
    assert!(matches!(
        back.sources[0].location,
        TerrainLocation::LinkedFile { .. }
    ));
    assert_eq!(back.sources[0].provenance, before.sources[0].provenance);
    s.undo().unwrap();
    assert_eq!(s.terrain_document(&id).unwrap(), managed);
}

// ------------------------------------------------------------------ offline

fn staging_options(dir: &Path) -> AcquisitionOptions {
    AcquisitionOptions {
        staging_dir: Some(dir.to_path_buf()),
        ..AcquisitionOptions::default()
    }
}

/// A resolver mapping the durable `https://terrain.example.invalid/...`
/// onto the server.
fn loopback(server: &FaultServer) -> Arc<TerrainUrlResolver> {
    let base = server.base_url();
    Arc::new(move |url: &str| {
        let path = url
            .strip_prefix("https://terrain.example.invalid")
            .ok_or_else(|| {
                carto_terrain::TerrainReadError::InvalidSource(format!("unexpected URL {url}"))
            })?;
        Ok(format!("{base}{path}"))
    })
}

/// A session with the gradient served at `/dem.tif` and imported as a
/// linked HTTPS layer "Remote relief".
fn https_session(server: &FaultServer) -> (tempfile::TempDir, Session, String) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dem.tif");
    gradient_geotiff(&path);
    server.set_resource(
        "/dem.tif",
        Resource::new(std::fs::read(&path).unwrap(), "\"dem-v1\"", "image/tiff"),
    );
    let mut spec = import_spec(&path);
    spec.ownership = TerrainSourceOwnership::Linked;
    spec.sources[0].location = TerrainLocation::Https {
        url: "https://terrain.example.invalid/dem.tif".into(),
    };
    let mut s = Session::new("remote");
    s.set_crs("EPSG:2056").unwrap();
    let prepared = s
        .snapshot_terrain_import(spec, read_control())
        .unwrap()
        .with_url_resolver(loopback(server))
        .prepare()
        .unwrap();
    let id = s
        .commit_terrain_import(prepared, "Remote relief")
        .unwrap()
        .id;
    s.take_change_events();
    (dir, s, id)
}

fn offline_options(server: &FaultServer, staging: &Path) -> TerrainOfflineOptions {
    TerrainOfflineOptions {
        acquisition: staging_options(staging),
        url_resolver: Some(loopback(server)),
    }
}

fn readiness(s: &Session, id: &str) -> crate::offline::LayerOfflineReadiness {
    s.offline_readiness(Some(id)).unwrap().layers.remove(0)
}

/// Render the map export of `s` (render_png refuses visible terrain).
fn renders(s: &Session) {
    use crate::map_export::{
        ExportCommitState, MapExportControl, MapExportFormat, MapExportOptions,
    };
    let control = MapExportControl::from_terrain(TerrainReadControl::new(256 << 20).unwrap());
    let options = MapExportOptions {
        size: crate::ExportSize::Pixels {
            width: 64,
            height: 64,
            dpi: 72.0,
        },
        extent: None,
        terrain_layer: None,
        format: MapExportFormat::Raster {
            format: crate::RasterFormat::Png,
            bits: 8,
            background: None,
            world_file: false,
        },
    };
    let job = s
        .finish_map_export(
            s.capture_map_export(options, &control)
                .unwrap()
                .prepare()
                .unwrap(),
        )
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("offline.png");
    let result = job.run(&path, &mut |_| true);
    assert_eq!(
        result.publication.state,
        ExportCommitState::Committed,
        "{:?}",
        result.publication.diagnostic
    );
    assert!(std::fs::metadata(&path).unwrap().len() > 0);
}

/// The acceptance: an HTTPS DEM is prepared offline as one Undo step,
/// readiness says offline over the new grid, and after save the package
/// reopens and renders with the server gone and the cache removed. Undo
/// brings the remote source back.
#[test]
fn prepare_offline_copies_a_remote_dem_and_the_reopened_package_renders() {
    let server = FaultServer::start();
    let (_dir, mut s, id) = https_session(&server);
    let before = s.terrain_document(&id).unwrap();
    assert!(matches!(
        readiness(&s, &id).state,
        OfflineState::NeedsNetwork { .. }
    ));
    assert!(
        s.snapshot_portable_package(&s.document_id().to_string(), s.revision())
            .is_err()
    );
    let staging = tempfile::tempdir().unwrap();
    let outcome = s
        .run_terrain_offline(
            &id,
            JobRequest::default(),
            offline_options(&server, staging.path()),
        )
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(std::fs::read_dir(staging.path()).unwrap().count(), 0);
    assert_eq!(s.undo_label(), Some("Prepare “Remote relief” Offline"));
    assert_eq!(outcome.encoding, "geotiff");
    assert_eq!(outcome.materialised.len(), 1);
    let file = &outcome.materialised[0];
    assert_eq!(file.location, "https://terrain.example.invalid/dem.tif");
    assert!(file.path.starts_with("assets/terrain/"), "{}", file.path);
    assert!(outcome.bytes > 0);
    let record = s.job_record(outcome.job_id.as_str()).unwrap();
    assert_eq!(record.state, JobState::Completed);
    assert_eq!(record.label, "Preparing “Remote relief” offline");
    assert_eq!(
        s.jobs()
            .job_layer(outcome.job_id.as_str())
            .map(|l| l.to_string()),
        Some(id.clone())
    );
    let after = s.terrain_document(&id).unwrap();
    assert_eq!(after.pipeline, before.pipeline);
    assert_eq!(after.processing, before.processing);
    let TerrainLocation::Managed { .. } = &after.sources[0].location else {
        panic!("{:?}", after.sources[0].location)
    };
    assert!(
        after.sources[0]
            .provenance
            .assumptions
            .iter()
            .any(|a| a.field == "materialised_from"
                && a.value == "https://terrain.example.invalid/dem.tif"),
        "{:?}",
        after.sources[0].provenance
    );
    let ready = readiness(&s, &id);
    assert_eq!(ready.state, OfflineState::Offline);
    assert_eq!(
        ready.covered_area,
        crate::offline::terrain_extent(&after),
        "the new grid's envelope"
    );
    // The requested area (the grid) is inside what was delivered.
    let (r, c) = (outcome.requested_area, outcome.covered_area);
    assert!(c.west <= r.west && c.south <= r.south && c.east >= r.east && c.north >= r.north);
    assert!(verify_ready(&mut s, &id));

    // Save, the server and the cache gone, reopen and render.
    let saved = tempfile::tempdir().unwrap();
    let package = saved.path().join("offline.bcarto");
    s.save_package(&package).unwrap();
    let requests = server.requests().len();
    let cache = package.join(carto_core::package::CACHE_DIR);
    if cache.exists() {
        std::fs::remove_dir_all(&cache).unwrap();
    }
    {
        let read = crate::PreparedPackageRead::open(&package).unwrap();
        assert!(read.diagnostics().is_empty(), "{:?}", read.diagnostics());
        let reopened = read.into_session().unwrap();
        renders(&reopened);
        assert_eq!(readiness(&reopened, &id).state, OfflineState::Offline);
    }
    assert_eq!(
        server.requests().len(),
        requests,
        "no request after the copy"
    );
    let portable = s
        .snapshot_portable_package(&s.document_id().to_string(), s.revision())
        .unwrap();
    let target = _dir.path().join("offline-portable.bcarto");
    s.complete_package_write(portable.prepare().unwrap())
        .unwrap()
        .write_portable_new(&target)
        .unwrap();
    renders(&Session::open_package(&target).unwrap());
    assert_eq!(
        server.requests().len(),
        requests,
        "portable copy makes no request"
    );
    drop(server);

    // Undo: the remote source again, needing the network.
    s.undo().unwrap();
    assert_eq!(s.terrain_document(&id).unwrap(), before);
    assert!(matches!(
        readiness(&s, &id).state,
        OfflineState::NeedsNetwork { .. }
    ));
}

/// A cancel at each stage ends the job `cancelled` with nothing adopted.
#[test]
fn cancel_at_each_terrain_offline_stage_commits_nothing() {
    let server = FaultServer::start();
    let (_dir, mut s, id) = https_session(&server);
    let staging = tempfile::tempdir().unwrap();
    for stage in [
        Stage::ResolveRelease,
        Stage::Download,
        Stage::Verify,
        Stage::ClipWrite,
        Stage::AddLayer,
    ] {
        let before = s.project_json().unwrap();
        let revision = s.revision();
        let job: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
        let registry = s.jobs();
        let hook_job = job.clone();
        let mut options = offline_options(&server, staging.path());
        options.acquisition.stage_hook = Some(Arc::new(move |entered| {
            if entered == stage
                && let Some(id) = hook_job.get()
            {
                assert!(registry.cancel(id).unwrap());
            }
        }));
        let snapshot = s
            .begin_terrain_offline(&id, JobRequest::default(), options)
            .unwrap()
            .into_new()
            .unwrap();
        job.set(snapshot.job_id().to_string()).unwrap();
        let error = snapshot
            .prepare()
            .and_then(|prepared| s.commit_terrain_offline(prepared))
            .unwrap_err();
        assert!(
            matches!(error, SessionError::Cancelled),
            "{stage:?}: {error}"
        );
        let record = s.job_record(job.get().unwrap()).unwrap();
        assert_eq!(record.state, JobState::Cancelled, "{stage:?}");
        assert_eq!(s.project_json().unwrap(), before, "{stage:?}");
        assert_eq!(s.revision(), revision);
        assert_eq!(std::fs::read_dir(staging.path()).unwrap().count(), 0);
        assert!(
            s.terrain_assets.retained_file_paths().iter().all(|p| !p
                .to_string_lossy()
                .contains("assets/terrain/")
                || s.terrain_document(&id)
                    .unwrap()
                    .managed_files
                    .iter()
                    .any(|f| p.ends_with(&f.path))),
            "{stage:?}: no managed file adopted"
        );
    }
}

/// A local layer is refused (`unsupported`) and the policy-free session
/// call runs nothing; an edit of the terrain during the download refuses
/// the commit, an unrelated edit survives.
#[test]
fn terrain_offline_refuses_local_layers_and_stale_documents() {
    let (_d, s, id) = terrain_session();
    let error = s
        .begin_terrain_offline(&id, JobRequest::default(), TerrainOfflineOptions::default())
        .err()
        .unwrap();
    assert!(matches!(&error, SessionError::Validation(p) if p[0].code == "unsupported"));

    let server = FaultServer::start();
    let (_dir, mut s, id) = https_session(&server);
    let staging = tempfile::tempdir().unwrap();
    let snapshot = s
        .begin_terrain_offline(
            &id,
            JobRequest::default(),
            offline_options(&server, staging.path()),
        )
        .unwrap()
        .into_new()
        .unwrap();
    let prepared = snapshot.prepare().unwrap();
    // An unrelated edit: the map's name.
    s.set_terrain_settings(
        &id,
        crate::terrain::TerrainSettings {
            map_scale_denominator: 30_000.,
        },
    )
    .unwrap();
    let error = s.commit_terrain_offline(prepared).unwrap_err();
    assert!(
        matches!(&error, SessionError::Validation(p) if p[0].code == "stale"),
        "{error}"
    );
    assert!(matches!(
        s.terrain_document(&id).unwrap().sources[0].location,
        TerrainLocation::Https { .. }
    ));
}

/// The remote file changed since import: whether the server answers HEAD
/// or refuses it (405, as some object stores do), and whether the change
/// shows in the ETag, only in the length, or as an ETag that is gone, the
/// job fails `changed` and nothing is committed or adopted.
#[test]
fn terrain_offline_refuses_a_changed_remote_dem_even_when_head_is_refused() {
    let server = FaultServer::start();
    let (dir, mut s, id) = https_session(&server);
    let original = std::fs::read(dir.path().join("dem.tif")).unwrap();
    let steeper = dir.path().join("steeper.tif");
    steeper_geotiff(&steeper, 2.0);
    let steeper = std::fs::read(&steeper).unwrap();
    let mut longer = original.clone();
    longer.extend_from_slice(&[0; 64]);
    let cases: Vec<(&str, Resource)> = vec![
        (
            "new bytes and ETag",
            Resource::new(steeper.clone(), "\"dem-v2\"", "image/tiff"),
        ),
        (
            "same ETag, different length",
            Resource::new(longer, "\"dem-v1\"", "image/tiff"),
        ),
        (
            "no ETag any more",
            Resource::new(steeper, "\"dem-v1\"", "image/tiff").without_validators(),
        ),
    ];
    let staging = tempfile::tempdir().unwrap();
    for (what, resource) in cases {
        for head in [None, Some(405u16)] {
            let fault = match head {
                None => carto_testkit::catalog::server::Fault::Ok(resource.clone()),
                Some(status) => carto_testkit::catalog::server::Fault::RefuseHead {
                    status,
                    then: Box::new(carto_testkit::catalog::server::Fault::Ok(resource.clone())),
                },
            };
            server.script("/dem.tif", vec![fault]);
            let before = s.project_json().unwrap();
            let revision = s.revision();
            let error = s
                .run_terrain_offline(
                    &id,
                    JobRequest::default(),
                    offline_options(&server, staging.path()),
                )
                .err()
                .unwrap_or_else(|| panic!("{what}, HEAD {head:?}: prepared a changed file"));
            assert!(
                matches!(
                    error,
                    SessionError::Acquisition(AcquisitionFailure::Changed { .. })
                ),
                "{what}, HEAD {head:?}: {error}"
            );
            assert_eq!(s.project_json().unwrap(), before, "{what}, HEAD {head:?}");
            assert_eq!(s.revision(), revision);
            assert!(matches!(
                s.terrain_document(&id).unwrap().sources[0].location,
                TerrainLocation::Https { .. }
            ));
            assert_eq!(std::fs::read_dir(staging.path()).unwrap().count(), 0);
        }
    }
    // The unchanged file with HEAD refused is still prepared: the GETs
    // themselves prove it is the recorded one.
    server.script(
        "/dem.tif",
        vec![carto_testkit::catalog::server::Fault::RefuseHead {
            status: 405,
            then: Box::new(carto_testkit::catalog::server::Fault::Ok(Resource::new(
                original,
                "\"dem-v1\"",
                "image/tiff",
            ))),
        }],
    );
    let earlier = server.requests_for("/dem.tif").len();
    s.run_terrain_offline(
        &id,
        JobRequest::default(),
        offline_options(&server, staging.path()),
    )
    .unwrap();
    assert_eq!(s.undo_label(), Some("Prepare “Remote relief” Offline"));
    assert!(
        server
            .requests_for("/dem.tif")
            .iter()
            .skip(earlier)
            .filter(|r| r.method == "GET")
            .all(|r| r.headers.get("if-match").map(String::as_str) == Some("\"dem-v1\"")),
        "every GET is conditional on the recorded ETag"
    );
}

/// A remote DEM whose elevation is a scaled Int16 band 2 (scale 0.1,
/// offset 500): the offline copy holds that band with the same scale and
/// offset, so the managed source reads the same heights.
#[test]
fn prepare_offline_keeps_the_recorded_band_and_its_scale_and_offset() {
    let server = FaultServer::start();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scaled.tif");
    {
        let mut ds = DriverManager::get_driver_by_name("GTiff")
            .unwrap()
            .create_with_band_type::<i16, _>(&path, 16, 16, 2)
            .unwrap();
        ds.set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
            .unwrap();
        ds.set_geo_transform(&[2_600_000., 10., 0., 1_200_000., 0., -10.])
            .unwrap();
        ds.rasterband(1)
            .unwrap()
            .write(
                (0, 0),
                (16, 16),
                &mut Buffer::new((16, 16), vec![0i16; 256]),
            )
            .unwrap();
        let mut band = ds.rasterband(2).unwrap();
        band.write(
            (0, 0),
            (16, 16),
            &mut Buffer::new((16, 16), (0..256).map(|i| i as i16 * 20).collect()),
        )
        .unwrap();
        band.set_scale(0.1).unwrap();
        band.set_offset(500.).unwrap();
        ds.close().unwrap();
    }
    server.set_resource(
        "/dem.tif",
        Resource::new(std::fs::read(&path).unwrap(), "\"scaled-v1\"", "image/tiff"),
    );
    let mut spec = import_spec(&path);
    spec.ownership = TerrainSourceOwnership::Linked;
    spec.sources[0].band = 2;
    spec.sources[0].location = TerrainLocation::Https {
        url: "https://terrain.example.invalid/dem.tif".into(),
    };
    let mut s = Session::new("scaled");
    s.set_crs("EPSG:2056").unwrap();
    let prepared = s
        .snapshot_terrain_import(spec, read_control())
        .unwrap()
        .with_url_resolver(loopback(&server))
        .prepare()
        .unwrap();
    let id = s.commit_terrain_import(prepared, "Scaled").unwrap().id;
    let before = s.terrain_document(&id).unwrap().sources[0].band.clone();
    assert_eq!((before.band, before.scale, before.offset), (2, 0.1, 500.));
    let staging = tempfile::tempdir().unwrap();
    s.run_terrain_offline(
        &id,
        JobRequest::default(),
        offline_options(&server, staging.path()),
    )
    .unwrap()
    .into_new()
    .unwrap();
    let after = s.terrain_document(&id).unwrap();
    let TerrainLocation::Managed { .. } = &after.sources[0].location else {
        panic!("{:?}", after.sources[0].location)
    };
    let band = &after.sources[0].band;
    assert_eq!(band.band, 1, "the copy holds the elevation band alone");
    assert_eq!((band.scale, band.offset), (before.scale, before.offset));
    assert_eq!(band.vertical_unit, before.vertical_unit);
    assert!(verify_ready(&mut s, &id));
}

/// Terrarium tiles at z2 (16 px fixtures): the tiles the grid touches are
/// mosaicked and cropped into a managed copy.
#[test]
fn prepare_offline_mosaics_terrarium_tiles() {
    let server = FaultServer::start();
    for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        server.set_resource(
            &format!("/tiles/terrarium/2/{x}/{y}.png"),
            Resource::new(
                carto_testkit::catalog::fixtures::read(&format!("tiles/terrarium/2/{x}/{y}.png")),
                &format!("\"t-{x}-{y}\""),
                "image/png",
            ),
        );
    }
    let template = "https://terrain.example.invalid/tiles/terrarium/{z}/{x}/{y}.png";
    let mut spec = import_spec(Path::new("unused"));
    let mut source = TerrainSourceRequest::linked("unused");
    source.location = TerrainLocation::TerrainTiles {
        template: template.into(),
        encoding: TerrainEncoding::Terrarium,
        min_zoom: 2,
        max_zoom: 2,
        tile_size: 16,
    };
    source.tile_selection = Some(crate::terrain::TerrainTileSelection {
        zoom: 2,
        min_x: 0,
        min_y: 0,
        max_x: 1,
        max_y: 1,
    });
    spec.sources = vec![source];
    spec.ownership = TerrainSourceOwnership::Linked;
    // A 10 × 10 grid of 600 km cells inside the z2 north-west quarter.
    spec.processing = TerrainGridRequest::Explicit {
        grid: carto_core::terrain::ProcessingGrid {
            crs: carto_core::Crs::Epsg { code: 3857 },
            origin: [-15_000_000., 8_000_000.],
            resolution_m: 600_000.,
            width: 10,
            height: 10,
        },
    };
    let mut s = Session::new("tiles");
    let prepared = s
        .snapshot_terrain_import(spec, big_control())
        .unwrap()
        .with_url_resolver(loopback(&server))
        .prepare()
        .unwrap();
    let id = s.commit_terrain_import(prepared, "Tiled").unwrap().id;
    let before = s.terrain_document(&id).unwrap();
    let staging = tempfile::tempdir().unwrap();
    let outcome = s
        .run_terrain_offline(
            &id,
            JobRequest::default(),
            offline_options(&server, staging.path()),
        )
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(outcome.encoding, "terrarium");
    assert_eq!(outcome.materialised.len(), 1);
    let after = s.terrain_document(&id).unwrap();
    assert_eq!(after.processing, before.processing);
    assert!(matches!(
        after.sources[0].location,
        TerrainLocation::Managed { .. }
    ));
    assert_eq!(readiness(&s, &id).state, OfflineState::Offline);
    let bbox = outcome.covered_area;
    assert!(bbox.west < bbox.east && bbox.south < bbox.north);
}

/// An extra on real data, skipped (and passing) when `testdata/terrain/
/// fetch.py` has not fetched it: the Copernicus Mattertal window served as
/// an HTTPS COG, imported on a 2 km UTM 32N grid inside it, prepared
/// offline (cropped on whole source pixels), and rendered.
#[test]
fn prepare_offline_crops_the_mattertal_cog_when_fetched() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/downloads/terrain/alps-mattertal.tif");
    if !path.exists() {
        eprintln!("skipped: {} is absent", path.display());
        return;
    }
    let server = FaultServer::start();
    let bytes = std::fs::read(&path).unwrap();
    let full = bytes.len() as u64;
    server.set_resource("/alps.tif", Resource::new(bytes, "\"alps\"", "image/tiff"));
    let mut source = TerrainSourceRequest::linked("unused");
    source.location = TerrainLocation::Https {
        url: "https://terrain.example.invalid/alps.tif".into(),
    };
    source.vertical_unit = Some(carto_core::terrain::VerticalUnit::Metres);
    let spec = TerrainImportSpec {
        sources: vec![source],
        ownership: TerrainSourceOwnership::Linked,
        // 2 km × 2 km at 100 m around Zermatt, inside the 0.14° window.
        processing: TerrainGridRequest::Explicit {
            grid: carto_core::terrain::ProcessingGrid {
                crs: carto_core::Crs::Epsg { code: 32632 },
                origin: [388_000., 5_114_000.],
                resolution_m: 100.,
                width: 20,
                height: 20,
            },
        },
        preprocessing: crate::terrain::initial_preprocessing(),
        map_scale_denominator: 50_000.,
        pipeline: None,
        parent: None,
        index: None,
    };
    let mut s = Session::new("alps");
    s.set_crs("EPSG:32632").unwrap();
    let prepared = s
        .snapshot_terrain_import(spec, big_control())
        .unwrap()
        .with_url_resolver(loopback(&server))
        .prepare()
        .unwrap();
    let id = s.commit_terrain_import(prepared, "Mattertal").unwrap().id;
    let staging = tempfile::tempdir().unwrap();
    let outcome = s
        .run_terrain_offline(
            &id,
            JobRequest::default(),
            offline_options(&server, staging.path()),
        )
        .unwrap()
        .into_new()
        .unwrap();
    let copied = outcome.materialised[0].bytes;
    assert!(copied < full, "cropped: {copied} of {full} bytes");
    assert_eq!(readiness(&s, &id).state, OfflineState::Offline);
    drop(server);
    renders(&s);
}
