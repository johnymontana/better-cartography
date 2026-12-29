//! Adapt a verified GNIS release to the existing vector acquisition transaction.
//! The raw archive remains eligible for Prepare Offline. Every Add also retains
//! the exact selected bytes (including rejected candidate lines) in the layer.
use super::runner::{Delivered, StageContext};
use crate::{AcquisitionFailure, SessionError};
use carto_catalog::{Completeness, ResolvedAsset, lookout};
use serde_json::json;
use std::{
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

fn invalid(message: impl Into<String>) -> SessionError {
    AcquisitionFailure::Verify {
        reason: message.into(),
    }
    .into()
}
pub(super) fn prepare(
    file: &Path,
    asset: ResolvedAsset,
    cx: &mut StageContext<'_>,
) -> Result<Delivered, SessionError> {
    if asset.sha256.as_deref() != Some(lookout::SOURCE_HASH)
        || fs::metadata(file)
            .map_err(|e| invalid(e.to_string()))?
            .len()
            != lookout::SOURCE_BYTES as u64
    {
        return Err(invalid(
            "The downloaded GNIS archive differs from the pinned 2021 release",
        ));
    }
    let bytes = fs::read(file).map_err(|e| invalid(e.to_string()))?;
    let extract = lookout::extract(&bytes).map_err(invalid)?;
    let inventory = extract.verified_inventory().map_err(invalid)?;
    let output = cx.staging().join("montana-lookout-sites.geojson");
    write_features(&extract, &inventory, &output)?;
    let count = inventory.accepted_rows as u64;
    let verified_bytes = bytes.len() as u64;
    cx.bytes(verified_bytes, Some(verified_bytes))?;
    Ok(Delivered {
        file: output,
        assets: vec![asset],
        delivered_detail: Some("GNIS name candidates with original NAD83 primary coordinates".into()),
        delivered_count: Some(count),
        duplicate_ids: Vec::new(),
        completeness: Completeness::Complete,
        transformations: vec![
            lookout::SELECTION.into(),
            "Key each candidate by GNIS feature ID. Structure status, operation dates, staffing and observer height are unknown.".into(),
        ],
        firms: None,
        lookout: Some(lookout::LookoutDelivery {
            parser_version: inventory.parser_version,
            source_sha256: inventory.source_sha256,
            extract_sha256: inventory.extract_sha256,
            retrieved_at_unix_s: SystemTime::now().duration_since(UNIX_EPOCH)
                .map_err(|_| invalid("System clock predates 1970"))?.as_secs(),
            extract,
        }),
    })
}

// Bounded by the verified release (82 candidates). Already contains no rejected rows.
fn write_features(
    extract: &lookout::LookoutExtract,
    inventory: &lookout::LookoutInventory,
    output: &Path,
) -> Result<(), SessionError> {
    let mut features = Vec::with_capacity(inventory.records.len());
    for record in &inventory.records {
        let mut properties = serde_json::to_value(record)?;
        let properties = properties.as_object_mut().expect("serializable record");
        properties.remove("raw");
        let raw = extract
            .rows
            .iter()
            .find(|r| r.source_row == record.source_row)
            .expect("record of verified source");
        properties.insert("raw_record".into(), raw.text.clone().into());
        features.push(json!({"type":"Feature","properties":properties,
            "geometry":{"type":"Point","coordinates":[record.longitude,record.latitude]}}));
    }
    let data = json!({"type":"FeatureCollection","name":"montana_lookout_sites",
        "crs":{"type":"name","properties":{"name":"urn:ogc:def:crs:EPSG::4269"}},"features":features});
    fs::write(output, serde_json::to_vec(&data)?).map_err(|e| invalid(e.to_string()))?;
    Ok(())
}

/// GDAL infers an entirely NULL GeoJSON attribute as text. Declare the
/// numeric height on the private table without supplying any invented values.
pub(super) fn type_observer_height(
    vector: &crate::PreparedVectorImport,
) -> Result<(), SessionError> {
    let (table, _) = vector
        .table()
        .ok_or_else(|| invalid("The GNIS candidate table is missing"))?;
    vector.candidate().alter_table(
        table,
        &format!(
            "ALTER TABLE {} ALTER COLUMN observer_height_m SET DATA TYPE DOUBLE;",
            carto_data::quote_ident(table)
        ),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AcquisitionOptions, AreaKind, CredentialRef, JobRequest, PlanRequest, Session};
    use carto_catalog::{Catalog, DescriptorBundle, Stage};
    use carto_testkit::catalog::server::{FaultServer, Resource};
    use std::sync::{Arc, OnceLock};
    fn setup(server: &FaultServer) -> Session {
        let mut session = Session::new("Montana lookouts");
        let mut descriptor = session.catalog_describe(lookout::DATASET).unwrap();
        descriptor.network.destination_host =
            server.base_url().strip_prefix("http://").unwrap().into();
        session.set_acquisition_catalog(Arc::new(
            Catalog::from_bundle(DescriptorBundle {
                include_hydrosheds: false,
                schema_version: 1,
                cached_on: "2026-11-01".into(),
                descriptors: vec![descriptor],
                include_census: false,
            })
            .unwrap(),
        ));
        session
    }
    fn request(dataset_id: &str) -> PlanRequest {
        PlanRequest {
            dataset_id: dataset_id.into(),
            area: AreaKind::TypedBounds {
                bounds: carto_catalog::GeographicBounds {
                    west: -116.25,
                    south: 44.25,
                    east: -103.9,
                    north: 49.1,
                },
            },
            area_rule: Default::default(),
            clip: true,
            layer_name: None,
            credential: CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        }
    }
    fn plan(s: &Session) -> crate::AcquisitionPlan {
        s.catalog_plan(request(lookout::DATASET)).unwrap()
    }
    #[test]
    fn ffla_discloses_unverified_reuse_and_cannot_start() {
        let s = Session::new("FFLA access");
        let descriptor = s.catalog_describe(lookout::FFLA_DATASET).unwrap();
        assert!(descriptor.unavailable.is_some() && descriptor.pinned_assets.is_empty());
        let plan = s.catalog_plan(request(lookout::FFLA_DATASET)).unwrap();
        assert!(!plan.acquirable);
        assert!(
            s.begin_acquisition(plan, JobRequest::default(), Default::default())
                .is_err()
        );
        assert!(s.list_layers().is_empty() && s.undo_label().is_none());
    }
    #[test]
    fn gnis_source_denial_change_and_stop_leave_no_candidate_layer() {
        let server = FaultServer::start();
        let session = setup(&server);
        let before = session.project_json().unwrap();
        let snapshot = session
            .begin_acquisition(
                plan(&session),
                JobRequest::default(),
                AcquisitionOptions::default(),
            )
            .unwrap()
            .into_new()
            .unwrap();
        let error = snapshot.prepare().err().unwrap().to_string();
        assert!(
            error.contains("404") || error.contains("not found"),
            "{error}"
        );
        server.set_resource(
            "/montana.txt",
            Resource::new(b"changed|schema\n".to_vec(), "\"r2\"", "text/plain"),
        );
        let snapshot = session
            .begin_acquisition(
                plan(&session),
                JobRequest::default(),
                AcquisitionOptions::default(),
            )
            .unwrap()
            .into_new()
            .unwrap();
        let error = snapshot.prepare().err().unwrap().to_string();
        assert!(
            error.contains("SHA-256") || error.contains("pinned"),
            "{error}"
        );
        let job = Arc::new(OnceLock::new());
        let registry = session.jobs();
        let cancel = job.clone();
        let options = AcquisitionOptions {
            stage_hook: Some(Arc::new(move |stage| {
                if stage == Stage::ResolveRelease {
                    registry
                        .cancel(cancel.get().map(String::as_str).unwrap())
                        .unwrap();
                }
            })),
            ..Default::default()
        };
        let snapshot = session
            .begin_acquisition(plan(&session), JobRequest::default(), options)
            .unwrap()
            .into_new()
            .unwrap();
        job.set(snapshot.job_id().to_string()).unwrap();
        assert!(matches!(snapshot.prepare(), Err(SessionError::Cancelled)));
        assert_eq!(before, session.project_json().unwrap());
        assert!(session.list_layers().is_empty() && session.undo_label().is_none());
    }
    #[test]
    fn bundled_gnis_rows_write_inspectable_points_in_nad83() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("montana.geojson");
        let extract = lookout::bundled_extract();
        write_features(extract, &extract.verified_inventory().unwrap(), &file).unwrap();
        let mut session = Session::new("GNIS candidate points");
        let prepared = session
            .snapshot_vector_import(&file, None)
            .unwrap()
            .prepare()
            .unwrap();
        type_observer_height(&prepared).unwrap();
        let layer = session.commit_vector_import(prepared).unwrap();
        let table = session.describe_layer(&layer.id).unwrap();
        assert_point_table(&session, &table);
        let visible = session.render_png(320, 180).unwrap();
        session.set_layer_visibility(&layer.id, false).unwrap();
        assert_ne!(session.render_png(320, 180).unwrap(), visible);
    }

    #[derive(Debug)]
    struct CancelDuringAdd {
        registry: Arc<crate::JobRegistry>,
        job_id: String,
    }
    impl carto_core::command::Command for CancelDuringAdd {
        fn label(&self) -> String {
            "Cancel GNIS publication".into()
        }
        fn apply(
            &mut self,
            _: &mut carto_core::Project,
        ) -> Result<(), carto_core::command::CommandError> {
            self.registry.cancel(&self.job_id).unwrap();
            Ok(())
        }
        fn revert(
            &mut self,
            _: &mut carto_core::Project,
        ) -> Result<(), carto_core::command::CommandError> {
            Ok(())
        }
    }

    #[test]
    fn acquired_gnis_archive_retains_82_raw_rows_and_reopens_offline() {
        let Some(path) = std::env::var_os("CARTO_GNIS_MONTANA_ARCHIVE") else {
            eprintln!(
                "skipped: provide the SHA-256-pinned 2021 original in CARTO_GNIS_MONTANA_ARCHIVE"
            );
            return;
        };
        let server = FaultServer::start();
        server.set_resource(
            "/montana.txt",
            Resource::new(fs::read(path).unwrap(), "\"gnis-20210825\"", "text/plain"),
        );
        // Native Catalog opens a new document with Map Extent and Clip to Area
        // enabled. Run that workflow before any manual view edit. Altering the
        // nullable height column must preserve the geometry R-tree used by clip.
        let mut world = setup(&server);
        let mut default_request = request(lookout::DATASET);
        default_request.area = AreaKind::MapExtent;
        let default_plan = world.catalog_plan(default_request).unwrap();
        assert!(default_plan.clip && default_plan.acquirable);
        let world_points = world
            .run_acquisition(default_plan, JobRequest::default(), Default::default())
            .unwrap()
            .into_new()
            .unwrap();
        assert_point_table(
            &world,
            &world.describe_layer(&world_points.layer.id).unwrap(),
        );
        drop(world);
        let mut session = setup(&server);
        let expected = session.catalog_lookout_inventory(None).unwrap();
        let original = session.project_json().unwrap();
        let prepared = session
            .begin_acquisition(plan(&session), JobRequest::default(), Default::default())
            .unwrap()
            .into_new()
            .unwrap()
            .prepare()
            .unwrap();
        assert_eq!(original, session.project_json().unwrap());
        // A manual edit between review and publication preserves its Undo step.
        session
            .set_view_extent(crate::Bbox::new(-115.0, 45.0, -105.0, 48.0))
            .unwrap();
        let manual_edit = session.project_json().unwrap();
        let manual_step = session.history.undo_step_id();
        assert!(matches!(
            session.commit_acquisition(prepared),
            Err(SessionError::Acquisition(
                AcquisitionFailure::StalePlan { .. }
            ))
        ));
        assert_eq!(session.history.undo_step_id(), manual_step);
        assert_eq!(session.project_json().unwrap(), manual_edit);
        assert!(session.list_layers().is_empty());
        let prepared = session
            .begin_acquisition(plan(&session), JobRequest::default(), Default::default())
            .unwrap()
            .into_new()
            .unwrap()
            .prepare()
            .unwrap();
        let stopped_id = prepared.job.id().to_string();
        session.import_failure = Some(Box::new(CancelDuringAdd {
            registry: session.jobs(),
            job_id: stopped_id.clone(),
        }));
        assert!(session.commit_acquisition(prepared).is_err());
        assert_eq!(
            session.jobs().record(&stopped_id).unwrap().state,
            crate::JobState::Cancelled
        );
        assert_eq!(session.history.undo_step_id(), manual_step);
        assert_eq!(session.project_json().unwrap(), manual_edit);
        assert!(session.database().is_none());
        let prepared = session
            .begin_acquisition(plan(&session), JobRequest::default(), Default::default())
            .unwrap()
            .into_new()
            .unwrap()
            .prepare()
            .unwrap();
        let outcome = session.commit_acquisition(prepared).unwrap();
        let id = outcome.layer.id;
        assert_eq!(outcome.snapshot.delivered_count, Some(82));
        assert_eq!(
            outcome.snapshot.resolved_assets[0].sha256.as_deref(),
            Some(lookout::SOURCE_HASH)
        );
        assert_eq!(outcome.snapshot.resolved_assets[0].location, lookout::URL);
        let stored = outcome.snapshot.lookout.unwrap();
        let mut expected = expected;
        expected.acquired_at_unix_s = Some(stored.retrieved_at_unix_s);
        assert_eq!(
            session.catalog_lookout_inventory(Some(&id)).unwrap(),
            expected
        );
        assert!(
            stored.retrieved_at_unix_s > 0
                && stored.extract.rows.iter().all(|r| r.text.ends_with("\r\n"))
        );
        session.undo().unwrap();
        assert!(session.list_layers().is_empty());
        session.redo().unwrap();
        assert_eq!(session.list_layers().len(), 1);
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("lookouts.bcarto");
        let rendered = session.render_png(320, 180).unwrap();
        session.save_package(&file).unwrap();
        drop(server);
        let reopened = Session::open_package(&file).unwrap();
        assert_eq!(
            reopened.catalog_lookout_inventory(Some(&id)).unwrap(),
            expected
        );
        let table = reopened.describe_layer(&id).unwrap();
        assert_eq!(reopened.render_png(320, 180).unwrap(), rendered);
        assert_point_table(&reopened, &table);
    }
    fn assert_point_table(session: &Session, table: &crate::LayerSchema) {
        assert_eq!(table.row_count, 82);
        assert_eq!(table.crs, "EPSG:4269");
        let descriptor = session.catalog_describe(lookout::DATASET).unwrap();
        for expected in descriptor.columns {
            let found = table
                .columns
                .iter()
                .find(|c| c.name == expected.name)
                .unwrap();
            assert_eq!(found.data_type, expected.data_type, "{}", found.name);
        }
        let rows = session.database().unwrap().query_json(&format!(
            "SELECT name, observer_height_m IS NULL AS unknown_height, ST_X({geom}) AS x, ST_Y({geom}) AS y FROM {table} WHERE site_id = 'gnis:768985'",
            geom = carto_data::quote_ident(&table.geometry_column), table = carto_data::quote_ident(&table.table)
        )).unwrap();
        let value: serde_json::Value = serde_json::from_str(&rows[0]).unwrap();
        assert_eq!(
            value,
            json!({"name":"Black Spring Lookout","unknown_height":true,"x":-106.7900373,"y":45.6449894})
        );
    }
}
