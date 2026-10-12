//! Actual PNG publication distinguishes private brush previews from committed
//! artwork, then proves the immutable export owns its resources after closure.
use super::*;
use crate::{Session, TerrainSourceOwnership, terrain::*};
use carto_core::Bbox;
use carto_terrain::executor::{Backend, TerrainExecutor};
use std::path::Path;

fn control() -> MapExportControl {
    MapExportControl::from_terrain(TerrainReadControl::new(256 << 20).unwrap())
}

fn options(layer: &str) -> MapExportOptions {
    MapExportOptions {
        size: crate::ExportSize::Pixels {
            width: 32,
            height: 32,
            dpi: 150.,
        },
        extent: Some(Bbox::new(0., 0., 32., 32.)),
        format: MapExportFormat::Raster {
            format: crate::RasterFormat::Png,
            bits: 8,
            background: None,
            world_file: false,
        },
        terrain_layer: Some(layer.parse().unwrap()),
    }
}

fn setup() -> (tempfile::TempDir, Session, String, TerrainRetouchId) {
    let (dir, mut session, layer) = super::tests::setup(TerrainSourceOwnership::ManagedCopy);
    let document = session.terrain_document(&layer).unwrap();
    let shade = document
        .pipeline
        .nodes
        .iter()
        .find(|node| node.operation.output_type() == TerrainValueType::ScalarShade)
        .unwrap();
    let artwork = session
        .add_terrain_retouch(
            &layer,
            TerrainRetouchKind::Shade,
            Some(TerrainInput::Node { id: shade.id }),
        )
        .unwrap();
    (dir, session, layer, artwork)
}

fn light_at(point: [f64; 2]) -> TerrainStrokeV1 {
    TerrainStrokeV1 {
        version: RETOUCH_VERSION,
        mode: TerrainBrushMode::Lighten,
        brush: TerrainBrushV1 {
            radius_m: 3.,
            hardness: 1.,
            strength: 1.,
        },
        points: vec![TerrainEditPoint::from_pixel_corner(point).unwrap()],
    }
}

fn preview(
    session: &mut Session,
    gesture: TerrainStrokeToken,
    point: [f64; 2],
    control: &TerrainReadControl,
) -> Vec<ManagedTerrainFile> {
    let prepared = session
        .capture_terrain_stroke(gesture, &light_at(point), control)
        .unwrap()
        .prepare()
        .unwrap();
    let resources = prepared.document().retouch[0].resources.clone();
    assert!(
        !resources.is_empty(),
        "the test must prepare actual artwork files"
    );
    session.preview_terrain_stroke(prepared).unwrap();
    resources
}

fn prepare(session: &Session, layer: &str, control: &MapExportControl) -> PreparedMapExport {
    session
        .capture_map_export(options(layer), control)
        .unwrap()
        .prepare()
        .unwrap()
}

fn job(session: &Session, layer: &str, control: &MapExportControl) -> MapExportJob {
    session
        .finish_map_export(prepare(session, layer, control))
        .unwrap()
}

fn png(job: MapExportJob, path: &Path) -> Vec<u8> {
    let result = job.run(path, &mut |_| true);
    assert_eq!(
        result.publication.state,
        ExportCommitState::Committed,
        "{:?}",
        result.publication.diagnostic
    );
    assert!(!result.cancelled);
    let mut reader = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).unwrap()))
        .read_info()
        .unwrap();
    let mut bytes = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut bytes).unwrap();
    assert_eq!((info.width, info.height), (32, 32));
    assert_eq!(info.color_type, png::ColorType::Rgba);
    assert_eq!(info.bit_depth, png::BitDepth::Eight);
    bytes.truncate(info.buffer_size());
    bytes
}

fn pixel(bytes: &[u8], col: usize, row: usize) -> &[u8] {
    &bytes[(row * 32 + col) * 4..(row * 32 + col + 1) * 4]
}

fn assert_correction(bytes: &[u8], baseline: &[u8]) {
    // The hard radius-three disk contains every subcell of the centre cell,
    // hence strength-one Lighten followed by ShadeToColor is opaque white.
    // The control cell is more than eleven metres away and receives no stroke.
    assert_eq!(pixel(bytes, 16, 16), &[255, 255, 255, 255]);
    assert_eq!(pixel(bytes, 8, 8), pixel(baseline, 8, 8));
    assert_eq!(pixel(bytes, 8, 8)[3], 255);
    assert_ne!(pixel(baseline, 16, 16), &[255, 255, 255, 255]);
}

#[test]
fn private_preview_is_effective_but_durable_png_ignores_replacement_and_cancel() {
    let (dir, mut session, layer, artwork) = setup();
    let baseline = png(
        job(&session, &layer, &control()),
        &dir.path().join("baseline.png"),
    );
    let before = session.project_json().unwrap();
    let undo = session.undo_label().map(str::to_owned);
    let source_inventory = session.terrain_document(&layer).unwrap().managed_files;
    let gesture = session.begin_terrain_stroke(&layer, artwork).unwrap();
    let first_control = TerrainReadControl::new(128 << 20).unwrap();
    let private_files = preview(&mut session, gesture, [16.5, 16.5], &first_control);
    assert!(session.terrain_assets.require(&private_files).is_err());

    let effective_control = TerrainReadControl::new(128 << 20).unwrap();
    let effective = session
        .capture_terrain_render(&layer, TerrainQuality::Final, &effective_control)
        .unwrap()
        .prepare(None, &effective_control)
        .unwrap();
    let mut effective = session.finish_terrain_render(effective).unwrap();
    let read_control = TerrainReadControl::new(128 << 20).unwrap();
    let white = effective
        .read_window(
            &mut TerrainExecutor::new(Backend::Cpu, 0),
            GridWindow {
                x: 16,
                y: 16,
                width: 1,
                height: 1,
            },
            &read_control,
        )
        .unwrap();
    assert_eq!(
        white.tile.values,
        TerrainValues::Color(vec![[1., 1., 1., 1.]])
    );
    assert_eq!(white.tile.valid, vec![true]);
    assert_eq!(white.tile.filled, vec![false]);
    drop(white);
    drop(effective);
    assert_eq!(read_control.used_bytes(), 0);

    // Prepare while the private image exists. Replacing that image and then
    // cancelling it must neither leak it into the export nor stale its proof.
    let export_control = control();
    let durable = prepare(&session, &layer, &export_control);
    let second_control = TerrainReadControl::new(128 << 20).unwrap();
    let replacement_files = preview(&mut session, gesture, [23.5, 16.5], &second_control);
    assert!(first_control.check_cancelled().is_err());
    session.cancel_terrain_stroke(gesture);
    assert_eq!(session.project_json().unwrap(), before);
    assert_eq!(session.undo_label(), undo.as_deref());
    assert_eq!(
        session.terrain_document(&layer).unwrap().managed_files,
        source_inventory
    );
    assert!(session.terrain_assets.require(&private_files).is_err());
    assert!(session.terrain_assets.require(&replacement_files).is_err());
    let durable = session.finish_map_export(durable).unwrap();
    let exported = png(durable, &dir.path().join("durable.png"));
    assert_eq!(
        exported, baseline,
        "private stroke pixels must not be exported"
    );
    assert_ne!(pixel(&exported, 16, 16), &[255, 255, 255, 255]);
    assert_eq!(export_control.terrain().used_bytes(), 0);
}

#[test]
fn comparison_does_not_stale_committed_export_but_reset_does() {
    let (dir, mut session, layer, artwork) = setup();
    let baseline = png(
        job(&session, &layer, &control()),
        &dir.path().join("baseline.png"),
    );
    let gesture = session.begin_terrain_stroke(&layer, artwork).unwrap();
    let stroke_control = TerrainReadControl::new(128 << 20).unwrap();
    preview(&mut session, gesture, [16.5, 16.5], &stroke_control);
    assert!(session.commit_terrain_stroke(gesture).unwrap());
    let committed = session.project_json().unwrap();
    let undo = session.undo_label().map(str::to_owned);

    assert!(
        session
            .set_terrain_compare_without_retouch(&layer, true)
            .unwrap()
    );
    let export_control = control();
    let prepared = prepare(&session, &layer, &export_control);
    assert!(
        session
            .set_terrain_compare_without_retouch(&layer, false)
            .unwrap()
    );
    assert!(
        session
            .set_terrain_compare_without_retouch(&layer, true)
            .unwrap()
    );
    let captured = session.finish_map_export(prepared).unwrap();
    assert_eq!(session.project_json().unwrap(), committed);
    assert_eq!(session.undo_label(), undo.as_deref());
    let exported = png(captured, &dir.path().join("current-while-comparing.png"));
    assert_correction(&exported, &baseline);
    assert_eq!(export_control.terrain().used_bytes(), 0);

    assert!(
        session
            .set_terrain_compare_without_retouch(&layer, false)
            .unwrap()
    );
    let stale_control = control();
    let stale = prepare(&session, &layer, &stale_control);
    assert!(session.reset_terrain_retouch(&layer, artwork).unwrap());
    let after_reset = session.project_json().unwrap();
    let reset_undo = session.undo_label().map(str::to_owned);
    assert!(session.finish_map_export(stale).is_err());
    assert_eq!(session.project_json().unwrap(), after_reset);
    assert_eq!(session.undo_label(), reset_undo.as_deref());
    assert_eq!(stale_control.terrain().used_bytes(), 0);
    let reset = png(
        job(&session, &layer, &control()),
        &dir.path().join("after-reset.png"),
    );
    assert_eq!(reset, baseline, "new jobs must use the reset durable state");
}

#[test]
fn committed_png_owns_artwork_after_history_removal_close_and_other_export_cancel() {
    let (dir, mut session, layer, artwork) = setup();
    let baseline = png(
        job(&session, &layer, &control()),
        &dir.path().join("baseline.png"),
    );
    let gesture = session.begin_terrain_stroke(&layer, artwork).unwrap();
    let stroke_control = TerrainReadControl::new(128 << 20).unwrap();
    let artwork_files = preview(&mut session, gesture, [16.5, 16.5], &stroke_control);
    assert!(session.commit_terrain_stroke(gesture).unwrap());
    assert!(session.terrain_assets.require(&artwork_files).is_ok());

    let retained_control = control();
    let retained = job(&session, &layer, &retained_control);
    let cancelled_control = control();
    let cancelled = job(&session, &layer, &cancelled_control);
    assert!(session.undo().unwrap().is_some());
    assert!(
        session.terrain_document(&layer).unwrap().retouch[0]
            .manifest
            .is_none()
    );
    assert!(session.redo().unwrap().is_some());
    assert!(session.reset_terrain_retouch(&layer, artwork).unwrap());
    session.remove_layer(&layer).unwrap();
    session.close_terrain_authoring();
    drop(session);
    std::fs::remove_file(dir.path().join("dem.tif")).unwrap();
    stroke_control.cancel();

    // Cancellation belongs to this output only, and it cannot replace an
    // existing file. The other job retains the same immutable committed bytes.
    let existing = dir.path().join("cancelled.png");
    std::fs::write(&existing, b"existing output").unwrap();
    cancelled_control.cancel();
    let result = cancelled.run(&existing, &mut |_| true);
    assert_eq!(result.publication.state, ExportCommitState::Uncommitted);
    assert!(result.cancelled);
    assert!(result.publication.files.is_empty());
    assert_eq!(std::fs::read(&existing).unwrap(), b"existing output");
    drop(result);
    assert_eq!(cancelled_control.terrain().used_bytes(), 0);
    retained_control.terrain().check_cancelled().unwrap();

    let exported = png(retained, &dir.path().join("retained.png"));
    assert_correction(&exported, &baseline);
    assert_eq!(retained_control.terrain().used_bytes(), 0);
}
