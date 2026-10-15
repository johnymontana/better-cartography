use super::*;
use crate::terrain::*;
use crate::{LabelOverride, TerrainSourceOwnership};
use carto_core::Crs;
use carto_core::terrain::VerticalUnit;
use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};
fn control() -> TerrainReadControl {
    TerrainReadControl::new(128 * 1024 * 1024).unwrap()
}
fn session() -> (tempfile::TempDir, Session, LayerId) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("elevation.tif");
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(&path, 17, 13, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
        .unwrap();
    ds.set_geo_transform(&[2_600_000., 10., 0., 1_200_000., 0., -10.])
        .unwrap();
    ds.rasterband(1)
        .unwrap()
        .write(
            (0, 0),
            (17, 13),
            &mut Buffer::new(
                (17, 13),
                (0..17 * 13).map(|i| (i % 17) as f32 * 25.).collect(),
            ),
        )
        .unwrap();
    ds.close().unwrap();
    let mut request = TerrainSourceRequest::linked(path.to_str().unwrap());
    request.vertical_unit = Some(VerticalUnit::Metres);
    let spec = TerrainImportSpec {
        sources: vec![request],
        ownership: TerrainSourceOwnership::ManagedCopy,
        processing: TerrainGridRequest::SourceExtent {
            crs: Crs::Epsg { code: 2056 },
            resolution_m: 10.,
        },
        preprocessing: initial_preprocessing(),
        map_scale_denominator: 25_000.,
        pipeline: None,
        parent: None,
        index: None,
    };
    let mut s = Session::new("contours");
    let prepared = s
        .snapshot_terrain_import(spec, control())
        .unwrap()
        .prepare()
        .unwrap();
    let id = s
        .commit_terrain_import(prepared, "Elevation")
        .unwrap()
        .id
        .parse()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    (dir, s, id)
}
fn spec(id: LayerId) -> ContourSpec {
    ContourSpec {
        source: id,
        aoi: None,
        settings: ContourSettings::default(),
        parent: None,
        replace: None,
    }
}
fn source(s: &Session, id: &str) -> VectorSource {
    match &s.project.layer(id.parse().unwrap()).unwrap().kind {
        LayerKind::Vector { source, .. } => source.clone(),
        _ => panic!("vector"),
    }
}
fn class_spec(id: LayerId) -> ClassSpec {
    ClassSpec {
        source: id,
        aoi: None,
        settings: ClassSettings::slope(),
        parent: None,
        replace: None,
    }
}

/// Both worker snapshots used by native sheets and inline capability snapshots
/// reach admission as terrain computation, before preparation starts.
#[test]
fn generated_vectors_use_terrain_jobs_for_worker_and_inline_admission() {
    #[derive(Default)]
    struct Recorder(std::sync::Mutex<Vec<(crate::JobKind, bool, Option<&'static str>)>>);
    impl crate::JobAdmission for Recorder {
        fn admit(
            &self,
            spec: &JobSpec,
            _live: &[crate::JobRecord],
            _identity: &crate::JobAdmissionIdentity,
        ) -> crate::Admission {
            self.0
                .lock()
                .unwrap()
                .push((spec.kind, spec.inline, spec.operation_id));
            crate::Admission::Admit
        }
    }
    let (_directory, mut session, source) = session();
    let revision = session.revision();
    let recorder = std::sync::Arc::new(Recorder::default());
    session.set_job_admission(Some(recorder.clone()));
    for inline in [false, true] {
        let contour_control = control();
        let contours = if inline {
            session.snapshot_contours_registered(
                spec(source),
                contour_control.clone(),
                JobRequest::default(),
                true,
            )
        } else {
            session.snapshot_contours_job(
                spec(source),
                contour_control.clone(),
                JobRequest::default(),
            )
        }
        .unwrap()
        .into_new()
        .unwrap();
        let id = contours.job_id().unwrap().as_str();
        assert_eq!(
            session.job_record(id).unwrap().kind,
            crate::JobKind::Terrain
        );
        assert!(session.cancel_job(id).unwrap());
        assert!(contour_control.check_cancelled().is_err());
        drop(contours);

        let class_control = control();
        let classes = if inline {
            session.snapshot_classes_registered(
                class_spec(source),
                class_control.clone(),
                JobRequest::default(),
                true,
            )
        } else {
            session.snapshot_classes_job(
                class_spec(source),
                class_control.clone(),
                JobRequest::default(),
            )
        }
        .unwrap()
        .into_new()
        .unwrap();
        let id = classes.job_id().unwrap().as_str();
        assert_eq!(
            session.job_record(id).unwrap().kind,
            crate::JobKind::Terrain
        );
        assert!(session.cancel_job(id).unwrap());
        assert!(class_control.check_cancelled().is_err());
        drop(classes);
    }
    assert_eq!(
        *recorder.0.lock().unwrap(),
        [false, true]
            .into_iter()
            .flat_map(|inline| {
                ["terrain.contours.run", "terrain.classes.run"]
                    .map(|id| (crate::JobKind::Terrain, inline, Some(id)))
            })
            .collect::<Vec<_>>()
    );
    assert_eq!(session.revision(), revision);
}

#[test]
fn classes_share_one_step_publication_and_keep_style_labels_and_retained_assets() {
    let (directory, mut session, id) = session();
    let before = session.project_json().unwrap();
    let pending = session
        .snapshot_classes(class_spec(id), control())
        .unwrap()
        .prepare()
        .unwrap();
    assert!(tables(&session).is_empty());
    assert_eq!(session.project_json().unwrap(), before);
    assert_eq!(pending.descriptor().feature_count, 1);
    let layer = session.commit_classes(pending, "Slope classes").unwrap();
    let first = source(&session, &layer.id);
    assert_eq!(
        session.undo().unwrap().as_deref(),
        Some("Generate class polygons")
    );
    assert_eq!(
        crate::revision::content_json(&session.project_json().unwrap()),
        crate::revision::content_json(&before)
    );
    session.redo().unwrap();
    assert_eq!(source(&session, &layer.id), first);
    session
        .set_label_override(
            &layer.id,
            0,
            LabelOverride {
                rotation_deg: Some(12.),
                ..Default::default()
            },
        )
        .unwrap();
    let labels = session.label_overrides(&layer.id).unwrap();
    let mut refresh = class_spec(id);
    refresh.replace = Some(layer.id.parse().unwrap());
    let pending = session
        .snapshot_classes(refresh.clone(), control())
        .unwrap()
        .prepare()
        .unwrap();
    session.set_layer_opacity(&layer.id, 0.35).unwrap();
    session
        .commit_classes(pending, "ignored replacement name")
        .unwrap();
    assert_eq!(session.label_overrides(&layer.id).unwrap(), labels);
    assert_eq!(
        session
            .project
            .layer(layer.id.parse().unwrap())
            .unwrap()
            .opacity,
        0.35
    );
    let second = source(&session, &layer.id);
    session.undo().unwrap();
    assert_eq!(source(&session, &layer.id), first);
    session.redo().unwrap();
    assert_eq!(source(&session, &layer.id), second);
    refresh.settings.boundaries_deg = vec![0., 10., 45., 90.];
    let pending = session
        .snapshot_classes(refresh, control())
        .unwrap()
        .prepare()
        .unwrap();
    let before = session.project_json().unwrap();
    let retained = tables(&session);
    assert!(
        session
            .commit_classes(pending, "refused")
            .unwrap_err()
            .to_string()
            .contains("manual")
    );
    assert_eq!(session.project_json().unwrap(), before);
    assert_eq!(tables(&session), retained);
    assert!(session.set_column(&layer.id, "class_id", "0").is_err());
    session.remove_layer(&id.to_string()).unwrap();
    let first_package = directory.path().join("classes.bcarto");
    session.save_package(&first_package).unwrap();
    assert_eq!(
        tables(&session).len(),
        2,
        "only exported package copies prune history"
    );
    let mut reopened = Session::open_package(&first_package).unwrap();
    assert_eq!(source(&reopened, &layer.id), second);
    assert_eq!(tables(&reopened).len(), 1);
    let second_package = directory.path().join("classes-copy.bcarto");
    reopened.save_package(&second_package).unwrap();
    std::fs::remove_dir_all(first_package).unwrap();
    let mut reopened = Session::open_package(&second_package).unwrap();
    let generated_id = layer.id.parse().unwrap();
    let mut retained_request = class_spec(generated_id);
    retained_request.replace = Some(generated_id);
    let pending = reopened
        .snapshot_classes(retained_request, control())
        .unwrap()
        .prepare()
        .unwrap();
    reopened.commit_classes(pending, "ignored").unwrap();
    let info = reopened.class_source_info(&layer.id).unwrap();
    assert!(info.generated);
    assert_eq!(info.settings, ClassSettings::slope());
    let encoded = reopened.project_json().unwrap();
    assert_eq!(Project::from_json(&encoded).unwrap(), reopened.project);
}

#[test]
fn classes_reject_closed_canceled_locked_stale_and_cross_product_publication() {
    for mode in 0..6 {
        let (_directory, mut session, id) = session();
        let c = control();
        let pending = session
            .snapshot_classes(class_spec(id), c.clone())
            .unwrap()
            .prepare()
            .unwrap();
        match mode {
            0 => c.cancel(),
            1 => session.close_terrain_authoring(),
            2 => {
                session.set_layer_locked(&id.to_string(), true).unwrap();
            }
            3 => {
                session.db = Some(Database::open_in_memory().unwrap());
                session.invalidate_data();
            }
            4 => session = Session::new("another map"),
            _ => {
                session.remove_layer(&id.to_string()).unwrap();
            }
        }
        let before = session.project_json().unwrap();
        let label = session.undo_label().map(str::to_owned);
        assert!(session.commit_classes(pending, "No late vector").is_err());
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.undo_label().map(str::to_owned), label);
        assert!(tables(&session).is_empty());
    }
    let (_directory, mut session, id) = session();
    let pending = session
        .snapshot_contours(spec(id), control())
        .unwrap()
        .prepare()
        .unwrap();
    let contours = session.commit_contours(pending, "Contours").unwrap();
    let mut request = class_spec(id);
    request.replace = Some(contours.id.parse().unwrap());
    assert!(session.snapshot_classes(request, control()).is_err());
    let pending = session
        .snapshot_classes(class_spec(id), control())
        .unwrap()
        .prepare()
        .unwrap();
    let classes = session.commit_classes(pending, "Classes").unwrap();
    let mut request = spec(id);
    request.replace = Some(classes.id.parse().unwrap());
    assert!(session.snapshot_contours(request, control()).is_err());
}
fn tables(s: &Session) -> Vec<String> {
    s.db.as_ref()
        .map(|db| {
            db.list_tables()
                .unwrap()
                .into_iter()
                .filter(|t| t.name.starts_with(derived_vector::GENERATION_TABLE_PREFIX))
                .map(|t| t.name)
                .collect()
        })
        .unwrap_or_default()
}
#[test]
fn contour_command_is_one_step_and_regeneration_preserves_current_style_and_label_ids() {
    let (_dir, mut s, id) = session();
    let before = s.project_json().unwrap();
    let pending = s
        .snapshot_contours(spec(id), control())
        .unwrap()
        .prepare()
        .unwrap();
    assert_eq!(s.project_json().unwrap(), before);
    assert!(tables(&s).is_empty());
    let layer = s.commit_contours(pending, "100 m contours").unwrap();
    let first = source(&s, &layer.id);
    let encoded = s.project_json().unwrap();
    assert_eq!(Project::from_json(&encoded).unwrap(), s.project);
    for mutation in ["table", "geometry_column", "schema_version"] {
        let mut value: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        if mutation == "schema_version" {
            value[mutation] = 3.into();
        } else {
            let vector = value["layers"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|entry| entry["id"] == layer.id)
                .unwrap();
            vector["source"][mutation] = "ordinary_user_data".into();
        }
        assert!(
            Project::from_json(&value.to_string()).is_err(),
            "derived lineage must reject invalid {mutation}"
        );
    }
    assert_eq!(s.undo().unwrap().as_deref(), Some("Generate contours"));
    assert_eq!(
        crate::revision::content_json(&s.project_json().unwrap()),
        crate::revision::content_json(&before)
    );
    s.redo().unwrap();
    assert_eq!(source(&s, &layer.id), first);
    s.set_label_override(
        &layer.id,
        0,
        LabelOverride {
            rotation_deg: Some(15.),
            ..Default::default()
        },
    )
    .unwrap();
    let labels = s.label_overrides(&layer.id).unwrap();
    let mut refresh = spec(id);
    refresh.replace = Some(layer.id.parse().unwrap());
    let pending = s
        .snapshot_contours(refresh.clone(), control())
        .unwrap()
        .prepare()
        .unwrap();
    s.set_layer_opacity(&layer.id, 0.45).unwrap();
    s.commit_contours(pending, "ignored replacement name")
        .unwrap();
    assert_eq!(
        s.project.layer(layer.id.parse().unwrap()).unwrap().opacity,
        0.45
    );
    assert_eq!(s.label_overrides(&layer.id).unwrap(), labels);
    let second = source(&s, &layer.id);
    assert_ne!(first, second);
    s.undo().unwrap();
    assert_eq!(source(&s, &layer.id), first);
    s.redo().unwrap();
    assert_eq!(source(&s, &layer.id), second);
    refresh.settings.interval = 50.;
    let pending = s
        .snapshot_contours(refresh, control())
        .unwrap()
        .prepare()
        .unwrap();
    let before = s.project_json().unwrap();
    let generation_count = tables(&s).len();
    assert!(
        s.commit_contours(pending, "must not publish")
            .unwrap_err()
            .to_string()
            .contains("manual")
    );
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(tables(&s).len(), generation_count);
    assert!(s.set_column(&layer.id, "elevation_m", "0").is_err());
    assert!(s.add_column(&layer.id, "extra", None, "1").is_err());
    assert!(s.drop_column(&layer.id, "feature_key").is_err());
}
#[test]
fn derived_only_assets_survive_source_delete_save_as_reopen_and_history_pruning() {
    let (dir, mut s, id) = session();
    let layer = s
        .commit_contours(
            s.snapshot_contours(spec(id), control())
                .unwrap()
                .prepare()
                .unwrap(),
            "Contours",
        )
        .unwrap();
    let mut refresh = spec(id);
    refresh.replace = Some(layer.id.parse().unwrap());
    refresh.settings.interval = 50.;
    let pending = s
        .snapshot_contours(refresh, control())
        .unwrap()
        .prepare()
        .unwrap();
    s.commit_contours(pending, "ignored").unwrap();
    assert_eq!(tables(&s).len(), 2);
    let before = source(&s, &layer.id);
    s.remove_layer(&id.to_string()).unwrap();
    let first = dir.path().join("first.bcarto");
    s.save_package(&first).unwrap();
    assert_eq!(
        tables(&s).len(),
        2,
        "saving must not prune live history generations"
    );
    let saved = Database::open(&first.join("data.duckdb")).unwrap();
    assert_eq!(
        saved
            .list_tables()
            .unwrap()
            .iter()
            .filter(|t| t.name.starts_with(derived_vector::GENERATION_TABLE_PREFIX))
            .count(),
        1
    );
    drop(saved);
    let mut reopened = Session::open_package(&first).unwrap();
    assert_eq!(source(&reopened, &layer.id), before);
    let second = dir.path().join("copy.bcarto");
    reopened.save_package(&second).unwrap();
    std::fs::remove_dir_all(&first).unwrap();
    let mut only_vectors = Session::open_package(&second).unwrap();
    let mut request = spec(layer.id.parse().unwrap());
    request.replace = Some(layer.id.parse().unwrap());
    request.settings.interval = 25.;
    let prepared = only_vectors
        .snapshot_contours(request, control())
        .unwrap()
        .prepare()
        .unwrap();
    assert!(prepared.descriptor().feature_count > 0);
    only_vectors.commit_contours(prepared, "ignored").unwrap();
    // Undo source deletion, then regeneration, still resolves old table/files.
    s.undo().unwrap();
    s.undo().unwrap();
    assert_eq!(tables(&s).len(), 2);
    assert!(s.project.layer(id).is_some());
    s.redo().unwrap();
    s.redo().unwrap();
}
#[test]
fn canceled_closed_locked_stale_and_foreign_preparations_never_change_model_or_database() {
    for mode in 0..6 {
        let (_dir, mut s, id) = session();
        let c = control();
        let pending = s
            .snapshot_contours(spec(id), c.clone())
            .unwrap()
            .prepare()
            .unwrap();
        match mode {
            0 => c.cancel(),
            1 => s.close_terrain_authoring(),
            2 => {
                s.set_layer_locked(&id.to_string(), true).unwrap();
            }
            3 => {
                s.db = Some(Database::open_in_memory().unwrap());
                s.db.as_ref()
                    .unwrap()
                    .execute_batch("CREATE TABLE unrelated(value INTEGER)")
                    .unwrap();
                s.invalidate_data();
            }
            4 => s = Session::new("other"),
            _ => {
                s.remove_layer(&id.to_string()).unwrap();
            }
        }
        let before = s.project_json().unwrap();
        let label = s.undo_label().map(str::to_owned);
        assert!(
            s.commit_contours(pending, "No late layer").is_err(),
            "mode {mode}"
        );
        assert_eq!(s.project_json().unwrap(), before);
        assert_eq!(s.undo_label().map(str::to_owned), label);
        assert!(tables(&s).is_empty());
    }
}

#[test]
fn metadata_only_table_aliases_cannot_mutate_generation_data_and_survive_save_pruning() {
    let (dir, mut s, id) = session();
    let prepared = s
        .snapshot_contours(spec(id), control())
        .unwrap()
        .prepare()
        .unwrap();
    let original = s.commit_contours(prepared, "Contours").unwrap();
    let VectorSource::Table {
        table,
        geometry_column,
        crs,
        ..
    } = source(&s, &original.id)
    else {
        panic!("generated table");
    };
    let rows =
        |s: &Session| -> Vec<(i64, String, f64, Vec<u8>)> {
            s.db.as_ref().unwrap().conn().prepare(&format!(
            "SELECT rowid,feature_key,elevation_m,ST_AsWKB(geom) FROM {table} ORDER BY rowid"
        )).unwrap().query_map([], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))
            .unwrap().collect::<Result<_,_>>().unwrap()
        };
    let before_rows = rows(&s);
    let before_columns = s.db.as_ref().unwrap().describe(&table).unwrap();
    let csv = dir.path().join("attributes.csv");
    std::fs::write(&csv, "rowid,new_value\n0,123\n").unwrap();
    let mut aliases = Vec::new();
    for alias_table in [table.clone(), table.to_ascii_uppercase()] {
        let alias = Layer::vector(
            "Ordinary alias",
            VectorSource::Table {
                table: alias_table,
                geometry_column: geometry_column.clone(),
                crs: crs.clone(),
                derived: None,
            },
            VectorStyle::default(),
        );
        let alias_id = alias.id.to_string();
        s.project.layers.push(alias);
        let before = s.project_json().unwrap();
        // This is a valid ordinary Table source that raw project JSON can express.
        assert!(Project::from_json(&before).is_ok());
        let undo = s.undo_label().map(str::to_owned);
        let revision = s.data_revision;
        let before_tables = tables(&s);
        for result in [
            s.add_column(&alias_id, "new_value", None, "123"),
            s.set_column(&alias_id, "elevation_m", "0"),
            s.drop_column(&alias_id, "feature_key"),
            s.join_table(&alias_id, &csv, "rowid", "rowid", None, None)
                .map(|_| ()),
        ] {
            assert!(result.unwrap_err().to_string().contains("immutable"));
        }
        assert_eq!(s.project_json().unwrap(), before);
        assert_eq!(s.undo_label().map(str::to_owned), undo);
        assert_eq!(s.data_revision, revision);
        assert_eq!(tables(&s), before_tables);
        assert_eq!(rows(&s), before_rows);
        assert_eq!(
            s.db.as_ref().unwrap().describe(&table).unwrap(),
            before_columns
        );
        aliases.push(alias_id);
    }
    s.remove_layer(&original.id).unwrap();
    s.remove_layer(&aliases[0]).unwrap();
    let package = dir.path().join("uppercase-alias.bcarto");
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(rows(&reopened), before_rows);
    assert!(
        reopened
            .project
            .layer(aliases[1].parse().unwrap())
            .is_some()
    );
}

/// Terrain presets are a document change, a derived layer is the new
/// layer's tree and data, and neither touches the terrain source's own
/// revision (#496).
#[test]
fn terrain_presets_and_derived_layers_report_what_they_change() {
    use crate::revision::ChangeFacet;
    let (_dir, mut s, id) = session();
    s.take_change_events();
    let terrain = id.to_string();
    let source_revision = s.layer_revision(&terrain).unwrap();
    assert!(s.save_terrain_preset(&terrain, "Mine").unwrap());
    let events = s.take_change_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].document, [ChangeFacet::Document]);
    assert!(events[0].layers.is_empty());
    assert_eq!(s.layer_revision(&terrain).unwrap(), source_revision);

    let pending = s
        .snapshot_contours(spec(id), control())
        .unwrap()
        .prepare()
        .unwrap();
    let layer = s.commit_contours(pending, "Contours").unwrap();
    let events = s.take_change_events();
    assert_eq!(events.len(), 1, "one commit");
    assert!(events[0].document.is_empty());
    let changed: Vec<_> = events[0]
        .layers
        .iter()
        .map(|l| (l.id.to_string(), l.facets.clone()))
        .collect();
    assert_eq!(
        changed,
        [(layer.id.clone(), vec![ChangeFacet::Tree, ChangeFacet::Data])]
    );
    assert_eq!(s.layer_revision(&layer.id).unwrap(), s.revision());
    assert_eq!(s.layer_revision(&terrain).unwrap(), source_revision);
}
