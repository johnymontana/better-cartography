//! Publication/history oracles exercise real managed stroke files and the
//! shared tiny DEM fixture. No tests require canvas or downloaded data.
use super::tests::{control, session};
use super::*;
use crate::derived_terrain::{ClassSpec, ContourSpec};
use carto_core::derived_terrain::{ClassSettings, ContourSettings, DerivedTerrainVector};

fn shade(s: &Session, layer: &str) -> TerrainInput {
    TerrainInput::Node {
        id: s
            .terrain_document(layer)
            .unwrap()
            .pipeline
            .nodes
            .iter()
            .find(|n| n.operation.output_type() == TerrainValueType::ScalarShade)
            .unwrap()
            .id,
    }
}
fn stroke(mode: TerrainBrushMode, points: &[[f64; 2]]) -> TerrainStrokeV1 {
    TerrainStrokeV1 {
        version: RETOUCH_VERSION,
        mode,
        brush: TerrainBrushV1 {
            radius_m: 20.,
            hardness: 0.5,
            strength: 0.5,
        },
        points: points
            .iter()
            .map(|&p| TerrainEditPoint::from_pixel_corner(p).unwrap())
            .collect(),
    }
}
fn manifest(s: &Session, layer: &str, edits: TerrainRetouchId) -> TerrainRetouchManifest {
    let doc = s.terrain_document(layer).unwrap();
    let file = doc
        .retouch
        .iter()
        .find(|l| l.id == edits)
        .unwrap()
        .manifest
        .as_ref()
        .unwrap();
    let leases = s
        .terrain_assets
        .require(std::slice::from_ref(file))
        .unwrap();
    serde_json::from_slice(&std::fs::read(leases[0].path()).unwrap()).unwrap()
}
fn physical_bytes(s: &Session, doc: &TerrainDocument) -> BTreeMap<String, Vec<u8>> {
    s.terrain_assets
        .require(&doc.source_managed_files)
        .unwrap()
        .into_iter()
        .map(|f| {
            (
                f.descriptor().path.clone(),
                std::fs::read(f.path()).unwrap(),
            )
        })
        .collect()
}
fn assert_physical_unchanged(before: &TerrainDocument, after: &TerrainDocument) {
    assert_eq!(after.sources, before.sources);
    assert_eq!(after.processing, before.processing);
    assert_eq!(after.preprocessing, before.preprocessing);
    assert_eq!(after.source_managed_files, before.source_managed_files);
}
fn accept(s: &mut Session, layer: &str, edits: TerrainRetouchId, stroke: &TerrainStrokeV1) {
    let token = s.begin_terrain_stroke(layer, edits).unwrap();
    let prepared = s
        .capture_terrain_stroke(token, stroke, &control())
        .unwrap()
        .prepare()
        .unwrap();
    s.preview_terrain_stroke(prepared).unwrap();
    s.validate_terrain_stroke(token).unwrap();
    assert!(s.commit_terrain_stroke(token).unwrap());
}

#[test]
fn latest_complete_prefix_is_one_durable_stroke_and_exactly_one_undo() {
    let (_dir, mut s, layer) = session();
    let source = s.terrain_document(&layer).unwrap();
    let edits = s
        .add_terrain_retouch(&layer, TerrainRetouchKind::Shade, Some(shade(&s, &layer)))
        .unwrap();
    let before = s.project_json().unwrap();
    let token = s.begin_terrain_stroke(&layer, edits).unwrap();
    assert!(s.validate_terrain_stroke(token).is_err());
    let first = stroke(TerrainBrushMode::Lighten, &[[2., 2.]]);
    let c1 = control();
    let p1 = s
        .capture_terrain_stroke(token, &first, &c1)
        .unwrap()
        .prepare()
        .unwrap();
    let first_resources = p1.document().retouch[0].resources.clone();
    assert!(
        s.terrain_assets.require(&first_resources).is_err(),
        "private preview resources must not enter the live registry"
    );
    s.preview_terrain_stroke(p1).unwrap();
    s.validate_terrain_stroke(token).unwrap();
    assert_eq!(s.project_json().unwrap(), before);

    let complete = stroke(TerrainBrushMode::Lighten, &[[2., 2.], [8., 8.], [13., 6.]]);
    let p2 = s
        .capture_terrain_stroke(token, &complete, &control())
        .unwrap();
    assert!(c1.check_cancelled().is_err());
    assert!(
        s.validate_terrain_stroke(token).is_err(),
        "an old ready prefix cannot satisfy final-path preflight"
    );
    s.preview_terrain_stroke(p2.prepare().unwrap()).unwrap();
    assert!(s.commit_terrain_stroke(token).unwrap());
    let after = s.project_json().unwrap();
    let result = s.terrain_document(&layer).unwrap();
    assert_physical_unchanged(&source, &result);
    let stored = manifest(&s, &layer, edits);
    assert_eq!(stored.strokes.len(), 1);
    assert_eq!(stored.strokes[0].points, 3);
    s.undo().unwrap();
    assert_eq!(
        s.project_json().unwrap(),
        before,
        "one Undo removes the complete gesture, not just its last prefix"
    );
    s.redo().unwrap();
    assert_eq!(s.project_json().unwrap(), after);
    assert!(s.terrain_assets.require(&result.managed_files).is_ok());
}

#[test]
fn newer_capture_cancels_old_preparation_and_late_result_never_publishes() {
    let (_dir, mut s, layer) = session();
    let edits = s
        .add_terrain_retouch(&layer, TerrainRetouchKind::Mask, None)
        .unwrap();
    let before = s.project_json().unwrap();
    let token = s.begin_terrain_stroke(&layer, edits).unwrap();
    let path = stroke(TerrainBrushMode::PaintMask, &[[2., 2.], [5., 5.]]);
    let c1 = control();
    let p1 = s
        .capture_terrain_stroke(token, &path, &c1)
        .unwrap()
        .prepare()
        .unwrap();
    assert!(
        s.capture_terrain_stroke(token, &path, &c1).is_err(),
        "request cancellation identity cannot be reused"
    );
    let p2 = s
        .capture_terrain_stroke(token, &path, &control())
        .unwrap()
        .prepare()
        .unwrap();
    assert!(s.preview_terrain_stroke(p1).is_err());
    assert_eq!(s.project_json().unwrap(), before);
    s.preview_terrain_stroke(p2).unwrap();
    assert!(s.commit_terrain_stroke(token).unwrap());
    assert_eq!(manifest(&s, &layer, edits).strokes.len(), 1);
}

#[test]
fn cancelled_locked_closed_replaced_and_foreign_results_are_atomic_refusals() {
    for mode in 0..6 {
        let (_dir, mut s, layer) = session();
        let edits = s
            .add_terrain_retouch(&layer, TerrainRetouchKind::Mask, None)
            .unwrap();
        let token = s.begin_terrain_stroke(&layer, edits).unwrap();
        let c = control();
        let prepared = s
            .capture_terrain_stroke(token, &stroke(TerrainBrushMode::PaintMask, &[[3., 3.]]), &c)
            .unwrap()
            .prepare()
            .unwrap();
        let resources = prepared.document().retouch[0].resources.clone();
        match mode {
            0 => c.cancel(),
            1 => s.cancel_terrain_stroke(token),
            2 => {
                s.set_layer_locked(&layer, true).unwrap();
            }
            3 => s.close_terrain_authoring(),
            4 => {
                let json = s.project_json().unwrap();
                s.load_project_json(&json).unwrap();
            }
            _ => s = Session::new("foreign"),
        }
        let before = s.project_json().unwrap();
        let undo = s.can_undo();
        let redo = s.can_redo();
        assert!(s.preview_terrain_stroke(prepared).is_err(), "mode {mode}");
        assert!(s.commit_terrain_stroke(token).is_err(), "mode {mode}");
        assert_eq!(s.project_json().unwrap(), before);
        assert_eq!((s.can_undo(), s.can_redo()), (undo, redo));
        assert!(
            s.terrain_assets.require(&resources).is_err(),
            "failed publication must not adopt private files"
        );
    }
}

#[test]
fn ready_preview_cancellation_permission_and_intervening_edit_preserve_state() {
    for mode in 0..4 {
        let (_dir, mut s, layer) = session();
        let edits = s
            .add_terrain_retouch(&layer, TerrainRetouchKind::Mask, None)
            .unwrap();
        let token = s.begin_terrain_stroke(&layer, edits).unwrap();
        let c = control();
        let prepared = s
            .capture_terrain_stroke(token, &stroke(TerrainBrushMode::PaintMask, &[[3., 3.]]), &c)
            .unwrap()
            .prepare()
            .unwrap();
        s.preview_terrain_stroke(prepared).unwrap();
        match mode {
            0 => c.cancel(),
            1 => s.set_terrain_edit_permission(false),
            2 => {
                s.set_terrain_settings(
                    &layer,
                    TerrainSettings {
                        map_scale_denominator: 50_000.,
                    },
                )
                .unwrap();
            }
            _ => {
                s.remove_layer(&layer).unwrap();
            }
        }
        let before = s.project_json().unwrap();
        assert!(s.validate_terrain_stroke(token).is_err());
        assert!(s.commit_terrain_stroke(token).is_err());
        assert_eq!(s.project_json().unwrap(), before);
    }
}

#[test]
fn zero_strength_and_cancel_keep_redo_and_do_not_install_assets() {
    let (_dir, mut s, layer) = session();
    let edits = s
        .add_terrain_retouch(&layer, TerrainRetouchKind::Mask, None)
        .unwrap();
    s.set_terrain_settings(
        &layer,
        TerrainSettings {
            map_scale_denominator: 50_000.,
        },
    )
    .unwrap();
    s.undo().unwrap();
    let before = s.project_json().unwrap();
    assert!(s.can_redo());
    let token = s.begin_terrain_stroke(&layer, edits).unwrap();
    let mut zero = stroke(TerrainBrushMode::PaintMask, &[[4., 4.]]);
    zero.brush.strength = 0.;
    let prepared = s
        .capture_terrain_stroke(token, &zero, &control())
        .unwrap()
        .prepare()
        .unwrap();
    assert!(prepared.document().retouch[0].resources.is_empty());
    s.preview_terrain_stroke(prepared).unwrap();
    assert!(!s.commit_terrain_stroke(token).unwrap());
    assert_eq!(s.project_json().unwrap(), before);
    assert!(s.can_redo());
    let token = s.begin_terrain_stroke(&layer, edits).unwrap();
    let pending = s
        .capture_terrain_stroke(
            token,
            &stroke(TerrainBrushMode::PaintMask, &[[4., 4.]]),
            &control(),
        )
        .unwrap();
    s.cancel_terrain_stroke(token);
    assert!(pending.prepare().is_err());
    assert_eq!(s.project_json().unwrap(), before);
    assert!(s.can_redo());
}

#[test]
fn settings_gestures_compare_enable_and_reset_are_distinct_operations() {
    let (_dir, mut s, layer) = session();
    let edits = s
        .add_terrain_retouch(&layer, TerrainRetouchKind::Shade, Some(shade(&s, &layer)))
        .unwrap();
    let settings = s.begin_terrain_edit(&layer).unwrap();
    assert!(s.begin_terrain_stroke(&layer, edits).is_err());
    s.cancel_terrain_edit(settings);
    accept(
        &mut s,
        &layer,
        edits,
        &stroke(TerrainBrushMode::Darken, &[[7., 7.]]),
    );
    let artwork = s.terrain_document(&layer).unwrap();
    let before = s.project_json().unwrap();
    assert!(s.set_terrain_compare_without_retouch(&layer, true).unwrap());
    assert_eq!(s.project_json().unwrap(), before);
    assert!(s.terrain_comparing_original(&layer).unwrap());
    let token = s.begin_terrain_stroke(&layer, edits).unwrap();
    assert!(!s.terrain_comparing_original(&layer).unwrap());
    assert!(s.set_terrain_compare_without_retouch(&layer, true).is_err());
    s.cancel_terrain_stroke(token);
    assert!(s.set_terrain_retouch_enabled(&layer, edits, false).unwrap());
    assert!(s.begin_terrain_stroke(&layer, edits).is_err());
    assert_eq!(
        s.terrain_document(&layer).unwrap().retouch[0].resources,
        artwork.retouch[0].resources
    );
    s.undo().unwrap();
    assert_eq!(s.terrain_document(&layer).unwrap(), artwork);
    assert!(s.reset_terrain_retouch(&layer, edits).unwrap());
    let empty = s.terrain_document(&layer).unwrap();
    assert!(empty.retouch[0].manifest.is_none());
    assert!(empty.retouch[0].resources.is_empty());
    assert_physical_unchanged(&artwork, &empty);
    s.undo().unwrap();
    assert_eq!(s.terrain_document(&layer).unwrap(), artwork);
    assert!(
        s.terrain_assets
            .require(&artwork.retouch[0].resources)
            .is_ok()
    );
}

#[test]
fn saved_artwork_reopens_without_source_file_and_save_as_preserves_original_bytes() {
    let (dir, mut s, layer) = session();
    let source = s.terrain_document(&layer).unwrap();
    let source_bytes = physical_bytes(&s, &source);
    let edits = s
        .add_terrain_retouch(&layer, TerrainRetouchKind::Shade, Some(shade(&s, &layer)))
        .unwrap();
    accept(
        &mut s,
        &layer,
        edits,
        &stroke(TerrainBrushMode::Lighten, &[[3., 3.], [10., 9.]]),
    );
    let artwork = s.terrain_document(&layer).unwrap();
    let package = dir.path().join("artwork.bcarto");
    s.save_package(&package).unwrap();
    let saved_json = std::fs::read(package.join("project.json")).unwrap();
    let saved_files: BTreeMap<_, _> = artwork
        .managed_files
        .iter()
        .map(|f| {
            (
                f.path.clone(),
                std::fs::read(package.join(&f.path)).unwrap(),
            )
        })
        .collect();
    std::fs::remove_file(dir.path().join("dem.tif")).unwrap();
    drop(s);
    let mut reopened = Session::open_package(&package).unwrap();
    assert_eq!(reopened.terrain_document(&layer).unwrap(), artwork);
    assert_eq!(physical_bytes(&reopened, &artwork), source_bytes);
    assert_eq!(manifest(&reopened, &layer, edits).strokes.len(), 1);
    reopened
        .set_terrain_retouch_enabled(&layer, edits, false)
        .unwrap();
    let copy = dir.path().join("artwork-copy.bcarto");
    reopened.save_package(&copy).unwrap();
    assert_eq!(
        std::fs::read(package.join("project.json")).unwrap(),
        saved_json
    );
    for (path, bytes) in saved_files {
        assert_eq!(std::fs::read(package.join(&path)).unwrap(), bytes);
        assert_eq!(std::fs::read(copy.join(path)).unwrap(), bytes);
    }
    assert!(
        !Session::open_package(&copy)
            .unwrap()
            .terrain_document(&layer)
            .unwrap()
            .retouch[0]
            .enabled
    );
}

fn physical_products(s: &Session, layer: &str) -> [DerivedTerrainVector; 2] {
    let source = layer.parse().unwrap();
    // Class generation admits a 32 MB bounded spool in addition to provider
    // preparation and output; this oracle exercises both physical products.
    let product_control = || TerrainReadControl::new(128 << 20).unwrap();
    let contour = s
        .snapshot_contours(
            ContourSpec {
                source,
                aoi: None,
                settings: ContourSettings::default(),
                parent: None,
                replace: None,
            },
            product_control(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    let classes = s
        .snapshot_classes(
            ClassSpec {
                source,
                aoi: None,
                settings: ClassSettings::slope(),
                parent: None,
                replace: None,
            },
            product_control(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    [contour.descriptor().clone(), classes.descriptor().clone()]
}

#[test]
fn brush_and_mask_artwork_do_not_change_physical_contour_or_class_identity() {
    let (_dir, mut s, layer) = session();
    let source = s.terrain_document(&layer).unwrap();
    let bytes = physical_bytes(&s, &source);
    let expected = physical_products(&s, &layer);
    assert!(expected.iter().all(|d| d.feature_count > 0));
    let shade_edits = s
        .add_terrain_retouch(&layer, TerrainRetouchKind::Shade, Some(shade(&s, &layer)))
        .unwrap();
    accept(
        &mut s,
        &layer,
        shade_edits,
        &stroke(TerrainBrushMode::Lighten, &[[2., 2.], [13., 13.]]),
    );
    let mask_edits = s
        .add_terrain_retouch(&layer, TerrainRetouchKind::Mask, None)
        .unwrap();
    accept(
        &mut s,
        &layer,
        mask_edits,
        &stroke(TerrainBrushMode::PaintMask, &[[8., 8.]]),
    );
    let painted = s.terrain_document(&layer).unwrap();
    assert!(painted.managed_files.len() > painted.source_managed_files.len());
    assert_physical_unchanged(&source, &painted);
    assert_eq!(
        physical_products(&s, &layer),
        expected,
        "includes canonical feature-ID/geometry/content revision as well as physical input fingerprint"
    );
    s.reset_terrain_retouch(&layer, shade_edits).unwrap();
    s.reset_terrain_retouch(&layer, mask_edits).unwrap();
    assert_eq!(physical_products(&s, &layer), expected);
    assert_eq!(
        physical_bytes(&s, &s.terrain_document(&layer).unwrap()),
        bytes
    );
}

#[test]
fn rotated_map_refuses_pointer_edit_and_late_prepared_publication_atomically() {
    let (_dir, mut s, layer) = session();
    let edits = s
        .add_terrain_retouch(&layer, TerrainRetouchKind::Mask, None)
        .unwrap();
    for angle in [15., f64::NAN] {
        s.project.view.rotation_deg = angle;
        assert!(s.begin_terrain_stroke(&layer, edits).is_err());
    }
    s.project.view.rotation_deg = 0.;
    let token = s.begin_terrain_stroke(&layer, edits).unwrap();
    let prepared = s
        .capture_terrain_stroke(
            token,
            &stroke(TerrainBrushMode::PaintMask, &[[3., 4.]]),
            &control(),
        )
        .unwrap()
        .prepare()
        .unwrap();
    s.project.view.rotation_deg = 15.;
    let rotated = s.project_json().unwrap();
    let history = (s.can_undo(), s.can_redo());
    assert!(s.preview_terrain_stroke(prepared).is_err());
    assert!(s.validate_terrain_stroke(token).is_err());
    assert!(s.commit_terrain_stroke(token).is_err());
    assert_eq!(s.project_json().unwrap(), rotated);
    assert_eq!((s.can_undo(), s.can_redo()), history);
    assert!(
        s.terrain_document(&layer).unwrap().retouch[0]
            .manifest
            .is_none()
    );
}

#[test]
fn immutable_render_pins_private_stroke_preview_after_cancel_close_and_source_deletion() {
    use carto_terrain::executor::{Backend, TerrainExecutor};

    let (dir, mut s, layer) = session();
    s.project.crs = Crs::Epsg { code: 2056 };
    let edits = s
        .add_terrain_retouch(&layer, TerrainRetouchKind::Shade, Some(shade(&s, &layer)))
        .unwrap();
    let durable = s.project_json().unwrap();
    let snapshot_control = || TerrainReadControl::new(128 << 20).unwrap();
    let window = GridWindow {
        x: 8,
        y: 8,
        width: 1,
        height: 1,
    };
    let baseline_control = snapshot_control();
    let baseline = s
        .capture_terrain_render(&layer, TerrainQuality::Final, &baseline_control)
        .unwrap()
        .prepare(None, &baseline_control)
        .unwrap();
    let mut baseline = s.finish_terrain_render(baseline).unwrap();
    let baseline_pixel = baseline
        .read_window(
            &mut TerrainExecutor::new(Backend::Cpu, 0),
            window,
            &snapshot_control(),
        )
        .unwrap();
    assert_eq!(baseline_pixel.tile.valid, vec![true]);
    let TerrainValues::Color(unedited) = &baseline_pixel.tile.values else {
        panic!("initial terrain pipeline must produce Color");
    };
    assert_ne!(
        unedited.as_slice(),
        &[[1., 1., 1., 1.]],
        "the source shade must differ from the independent white oracle"
    );
    drop(baseline_pixel);
    drop(baseline);

    // The hard disk fully contains all sixteen centre-cell subcell samples.
    // Strength-one Lighten therefore yields shade=1, then exact opaque white.
    let mut paint = stroke(TerrainBrushMode::Lighten, &[[8.5, 8.5]]);
    paint.brush.hardness = 1.;
    paint.brush.strength = 1.;
    let gesture = s.begin_terrain_stroke(&layer, edits).unwrap();
    let stroke_control = control();
    let preview = s
        .capture_terrain_stroke(gesture, &paint, &stroke_control)
        .unwrap()
        .prepare()
        .unwrap();
    let private_resources = preview.document().retouch[0].resources.clone();
    assert!(s.terrain_assets.require(&private_resources).is_err());
    s.preview_terrain_stroke(preview).unwrap();
    assert_eq!(
        s.project_json().unwrap(),
        durable,
        "the stroke is only a private preview"
    );
    let prepare_control = snapshot_control();
    let captured = s
        .capture_terrain_render(&layer, TerrainQuality::Final, &prepare_control)
        .unwrap()
        .prepare(None, &prepare_control)
        .unwrap();
    let mut frozen = s.finish_terrain_render(captured).unwrap();
    let before = frozen
        .read_window(
            &mut TerrainExecutor::new(Backend::Cpu, 0),
            window,
            &snapshot_control(),
        )
        .unwrap();
    assert_eq!(
        before.tile.values,
        TerrainValues::Color(vec![[1., 1., 1., 1.]])
    );
    assert_eq!(before.tile.valid, vec![true]);
    assert_eq!(before.tile.filled, vec![false]);
    drop(before);

    s.cancel_terrain_stroke(gesture);
    assert_eq!(s.project_json().unwrap(), durable);
    assert!(
        s.terrain_assets.require(&private_resources).is_err(),
        "cancellation must not adopt private artwork"
    );
    s.close_terrain_authoring();
    drop(s);
    std::fs::remove_file(dir.path().join("dem.tif")).unwrap();
    drop(dir);
    stroke_control.cancel();
    prepare_control.cancel();
    // Fresh execution ledger and cold executor prove the snapshot owns source
    // and private artwork leases, rather than merely returning a cached tile.
    let read_control = snapshot_control();
    let after = frozen
        .read_window(
            &mut TerrainExecutor::new(Backend::Cpu, 0),
            window,
            &read_control,
        )
        .unwrap();
    assert_eq!(
        after.tile.values,
        TerrainValues::Color(vec![[1., 1., 1., 1.]])
    );
    assert_eq!(after.tile.valid, vec![true]);
    assert_eq!(after.tile.filled, vec![false]);
    drop(after);
    read_control.cancel();
    assert!(
        frozen
            .read_window(
                &mut TerrainExecutor::new(Backend::Cpu, 0),
                window,
                &read_control
            )
            .is_err()
    );
}
