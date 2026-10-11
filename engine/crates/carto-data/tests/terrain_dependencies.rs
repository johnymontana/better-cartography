//! Dependency graph attacks and explicit read-job ownership. These fixtures
//! never contact a public host; a rejected VRT must not reach the loopback source.
mod terrain_support;
use carto_core::terrain::{GridWindow, TerrainDependencyState, TerrainValues};
use carto_data::terrain::{NativeElevationProvider, TerrainResolver, prepare_elevation_sources};
use carto_terrain::{ElevationProvider, TerrainReadControl, TerrainReadError};
use carto_testkit::terrain::http::{HttpResource, TerrainHttpServer};
use std::sync::{Arc, atomic::AtomicBool};
use terrain_support::*;

#[test]
fn renamed_vrt_cannot_hide_a_relative_child_from_prepared_identity() {
    let dir = tempfile::tempdir().unwrap();
    let child = dir.path().join("child.tif");
    let disguised = dir.path().join("looks-like-tiff.tif");
    write_raster(&child, 16, 16, vec![12.0; 256], None);
    std::fs::write(&disguised, relative_vrt("child.tif", 16, 16)).unwrap();
    let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    match prepare_elevation_sources(
        &prepare(&[&disguised], 16, 16),
        &TerrainResolver::default(),
        &control,
    ) {
        Err(_) => {} // Explicit refusal of disguised control files is acceptable.
        Ok(prepared) => {
            assert!(
                prepared.manifests()[0].members.len() >= 2,
                "actual VRT driver must fingerprint the child despite .tif suffix"
            );
            write_raster(&child, 16, 16, vec![42.0; 256], None);
            let result = NativeElevationProvider::open(&prepared, &control).and_then(|mut p| {
                p.read(
                    GridWindow {
                        x: 6,
                        y: 6,
                        width: 1,
                        height: 1,
                    },
                    &control,
                )
            });
            match result {
                Err(TerrainReadError::SourceChanged(_)) => {}
                Ok(tile) => {
                    let TerrainValues::Elevation(v) = &tile.values else {
                        panic!()
                    };
                    assert_eq!(v[0], 12.0);
                }
                Err(e) => panic!("unexpected changed-source classification: {e}"),
            }
        }
    }
}

#[test]
fn unsupported_vrt_control_paths_do_not_access_unpinned_remote_resources() {
    let dir = tempfile::tempdir().unwrap();
    let server = TerrainHttpServer::start();
    server.set(
        "/child.tif?token=TEST_SECRET",
        HttpResource::new(vec![0; 128], "\"untrusted\"", "image/tiff"),
    );
    let url = server.url("/child.tif?token=TEST_SECRET");
    for (name, band) in [
        (
            "cdata",
            format!(
                "<VRTRasterBand dataType=\"Float32\" band=\"1\"><SimpleSource><SourceFilename relativeToVRT=\"0\"><![CDATA[/vsicurl/{url}]]></SourceFilename><SourceBand>1</SourceBand></SimpleSource></VRTRasterBand>"
            ),
        ),
        (
            "warped",
            format!(
                "<VRTRasterBand dataType=\"Float32\" band=\"1\" subClass=\"VRTWarpedRasterBand\"/><GDALWarpOptions><SourceDataset relativeToVRT=\"0\">/vsicurl/{url}</SourceDataset></GDALWarpOptions>"
            ),
        ),
        (
            "derived",
            format!(
                "<VRTRasterBand dataType=\"Float32\" band=\"1\" subClass=\"VRTDerivedRasterBand\"><PixelFunctionType>sum</PixelFunctionType><SimpleSource><SourceFilename>/vsicurl/{url}</SourceFilename><SourceBand>1</SourceBand></SimpleSource></VRTRasterBand>"
            ),
        ),
    ] {
        let path = dir.path().join(format!("{name}.vrt"));
        let subclass = if name == "warped" {
            " subClass=\"VRTWarpedDataset\""
        } else {
            ""
        };
        let xml = format!(
            "<VRTDataset rasterXSize=\"16\" rasterYSize=\"16\"{subclass}><SRS>EPSG:2056</SRS><GeoTransform>2600000,10,0,1200000,0,-10</GeoTransform>{band}</VRTDataset>"
        );
        std::fs::write(&path, xml).unwrap();
        let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
        let error = prepare_elevation_sources(
            &prepare(&[&path], 16, 16),
            &TerrainResolver::default(),
            &control,
        )
        .err()
        .unwrap_or_else(|| panic!("{name} accepted unpinned dependency"));
        assert!(!error.to_string().contains("TEST_SECRET"));
        assert!(
            server.requests().is_empty(),
            "{name} reached a native unpinned URL"
        );
    }
}

#[test]
fn vrt_resampling_extensions_and_non_unit_source_windows_are_rejected_explicitly() {
    let dir = tempfile::tempdir().unwrap();
    write_raster(&dir.path().join("child.tif"), 16, 16, vec![12.0; 256], None);
    let base = relative_vrt("child.tif", 16, 16);
    let cases = [
        ("averaged", base.replace("SimpleSource", "AveragedSource")),
        ("filtered", base.replace("SimpleSource", "KernelFilteredSource")),
        ("open-options", base.replace("</SourceFilename>", "</SourceFilename><OpenOptions><OOI key=\"NUM_THREADS\">ALL_CPUS</OOI></OpenOptions>")),
        ("resized", base.replace("xSize=\"16\" ySize=\"16\"/><DstRect", "xSize=\"8\" ySize=\"16\"/><DstRect")),
        ("fractional", base.replace("xOff=\"0\"", "xOff=\"0.5\"")),
        ("one-sided-rect", base.replace("<DstRect xOff=\"0\" yOff=\"0\" xSize=\"16\" ySize=\"16\"/>", "")),
    ];
    for (name, xml) in cases {
        assert_ne!(xml, base, "adversarial fixture {name} did not change");
        let path = dir.path().join(format!("{name}.vrt"));
        std::fs::write(&path, xml).unwrap();
        let control = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
        let error = prepare_elevation_sources(
            &prepare(&[&path], 16, 16),
            &TerrainResolver::default(),
            &control,
        )
        .err()
        .unwrap_or_else(|| {
            panic!("unsupported VRT {name} silently admitted hidden sampling behavior")
        });
        assert!(
            error.to_string().contains("VRT"),
            "{name} failed for an unrelated reason: {error}"
        );
    }
}

#[test]
fn relative_children_in_two_top_level_vrts_do_not_share_staged_root_filename() {
    let dir = tempfile::tempdir().unwrap();
    let mut vrts = Vec::new();
    for (name, value) in [("west", 12.0), ("east", 42.0)] {
        let folder = dir.path().join(name);
        std::fs::create_dir(&folder).unwrap();
        write_raster(&folder.join("child.tif"), 16, 16, vec![value; 256], None);
        let vrt = folder.join("parent.vrt");
        std::fs::write(&vrt, relative_vrt("child.tif", 16, 16)).unwrap();
        vrts.push(vrt);
    }
    for order in [[0, 1], [1, 0]] {
        let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
        let prepared = prepare_elevation_sources(
            &prepare(&[&vrts[order[0]], &vrts[order[1]]], 16, 16),
            &TerrainResolver::default(),
            &control,
        )
        .unwrap();
        assert_eq!(prepared.manifests().len(), 2);
        for manifest in prepared.manifests() {
            assert!(
                manifest.members.iter().any(|m| m.parent.is_some()
                    && matches!(m.state, TerrainDependencyState::Present { .. }))
            );
        }
        let mut provider = NativeElevationProvider::open(&prepared, &control).unwrap();
        let tile = provider
            .read(
                GridWindow {
                    x: 6,
                    y: 6,
                    width: 1,
                    height: 1,
                },
                &control,
            )
            .unwrap();
        let TerrainValues::Elevation(v) = &tile.values else {
            panic!()
        };
        assert_eq!(v[0], if order[1] == 1 { 42.0 } else { 12.0 });
    }
}

#[test]
fn shared_cancellation_token_does_not_make_distinct_memory_ledgers_the_same_read_job() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dem.tif");
    write_raster(&path, 16, 16, vec![12.0; 256], None);
    let token = Arc::new(AtomicBool::new(false));
    let open_control =
        TerrainReadControl::with_cancellation(32 * 1024 * 1024, token.clone()).unwrap();
    let other_ledger = TerrainReadControl::with_cancellation(32 * 1024 * 1024, token).unwrap();
    let prepared = prepare_elevation_sources(
        &prepare(&[&path], 16, 16),
        &TerrainResolver::default(),
        &open_control,
    )
    .unwrap();
    let mut provider = NativeElevationProvider::open(&prepared, &open_control).unwrap();
    let before = open_control.used_bytes();
    assert!(
        matches!(
            provider.read(
                GridWindow {
                    x: 6,
                    y: 6,
                    width: 1,
                    height: 1
                },
                &other_ledger
            ),
            Err(TerrainReadError::InvalidConfiguration(_))
        ),
        "the output and native cache must share one accounting ledger"
    );
    assert_eq!(open_control.used_bytes(), before);
    assert_eq!(other_ledger.used_bytes(), 0);
}

#[test]
fn external_auxiliary_metadata_is_pinned_or_refused_before_native_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dem.tif");
    write_raster(&path, 16, 16, vec![12.0; 256], None);
    let aux = dir.path().join("dem.tif.aux.xml");
    std::fs::write(&aux,"<PAMDataset><GeoTransform>2600000,10,0,1200000,0,-10</GeoTransform><PAMRasterBand band=\"1\"><UnitType>m</UnitType></PAMRasterBand></PAMDataset>").unwrap();
    let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    let result = prepare_elevation_sources(
        &prepare(&[&path], 16, 16),
        &TerrainResolver::default(),
        &control,
    );
    if let Ok(prepared) = result {
        assert!(
            prepared.manifests()[0].members.len() >= 2,
            "accepted auxiliary file must enter the dependency identity"
        );
        std::fs::write(
            &aux,
            "<PAMDataset><GeoTransform>2700000,10,0,1200000,0,-10</GeoTransform></PAMDataset>",
        )
        .unwrap();
        assert!(matches!(
            NativeElevationProvider::open(&prepared, &control),
            Err(TerrainReadError::SourceChanged(_))
        ));
    }
}

#[test]
fn external_mask_file_is_pinned_or_refused_and_cannot_change_a_prepared_mask() {
    use gdal::raster::Buffer;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dem.tif");
    write_raster(&path, 16, 16, vec![12.0; 256], None);
    let previous =
        gdal::config::get_thread_local_config_option("GDAL_TIFF_INTERNAL_MASK", "__unset__")
            .unwrap();
    gdal::config::set_thread_local_config_option("GDAL_TIFF_INTERNAL_MASK", "NO").unwrap();
    let ds = gdal::Dataset::open_ex(
        &path,
        gdal::DatasetOptions {
            open_flags: gdal::GdalOpenFlags::GDAL_OF_UPDATE,
            ..Default::default()
        },
    )
    .unwrap();
    {
        let mut band = ds.rasterband(1).unwrap();
        band.create_mask_band(true).unwrap();
        let mut mask = vec![255_u8; 256];
        mask[6 * 16 + 6] = 0;
        band.open_mask_band()
            .unwrap()
            .write((0, 0), (16, 16), &mut Buffer::new((16, 16), mask))
            .unwrap();
    }
    ds.close().unwrap();
    if previous == "__unset__" {
        gdal::config::clear_thread_local_config_option("GDAL_TIFF_INTERNAL_MASK").unwrap();
    } else {
        gdal::config::set_thread_local_config_option("GDAL_TIFF_INTERNAL_MASK", &previous).unwrap();
    }
    let mask_path = dir.path().join("dem.tif.msk");
    assert!(
        mask_path.exists(),
        "fixture must exercise an external dependency"
    );
    let control = TerrainReadControl::new(32 * 1024 * 1024).unwrap();
    if let Ok(prepared) = prepare_elevation_sources(
        &prepare(&[&path], 16, 16),
        &TerrainResolver::default(),
        &control,
    ) {
        assert!(
            prepared.manifests()[0].members.len() >= 2,
            "accepted mask must enter dependency identity"
        );
        let ds = gdal::Dataset::open_ex(
            &mask_path,
            gdal::DatasetOptions {
                open_flags: gdal::GdalOpenFlags::GDAL_OF_UPDATE,
                ..Default::default()
            },
        )
        .unwrap();
        ds.rasterband(1)
            .unwrap()
            .write(
                (0, 0),
                (16, 16),
                &mut Buffer::new((16, 16), vec![255_u8; 256]),
            )
            .unwrap();
        ds.close().unwrap();
        assert!(matches!(
            NativeElevationProvider::open(&prepared, &control),
            Err(TerrainReadError::SourceChanged(_))
        ));
    }
}
