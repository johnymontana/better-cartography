use super::*;
use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved, session_with_layer,
};
use crate::{ArtPatch, FramePatch, FrameSpec, InvokeRequest, Outcome, PageSpec};
use serde_json::{Value, json};

fn fixture() -> (Session, tempfile::TempDir, FreezeRequest) {
    let (mut s, dir, id) = session_with_layer();
    s.set_crs("EPSG:4326").unwrap();
    let mut style: Value = serde_json::from_str(&s.style_json(&id).unwrap()).unwrap();
    style["rules"][0]["symbol"]["layers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"label","text":{"sql":"name"},"size":9}));
    s.set_style_json(&id, &style.to_string()).unwrap();
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: [500., 500.],
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id;
    let spec: FrameSpec = serde_json::from_value(json!({
        "size_pt":[360.,360.],"at_pt":[10.,10.],"center":[0.5,0.5],
        "scale_denominator":1500000.,"rotation_deg":15.
    }))
    .unwrap();
    let frame = s.add_frame(&page.to_string(), spec).unwrap().node.id;
    s.take_change_events();
    (
        s,
        dir,
        FreezeRequest {
            layers: vec![id.parse().unwrap()],
            frame,
            clip: true,
            hide_original: true,
        },
    )
}

fn table(s: &Session, id: LayerId) -> String {
    let LayerKind::Vector {
        source: VectorSource::Table { table, .. },
        ..
    } = &s.project.layer(id).unwrap().kind
    else {
        panic!()
    };
    format!("\"{}\"", table.replace('"', "\"\""))
}

#[test]
fn freeze_is_editable_durable_and_one_undo_without_touching_source() {
    let (mut s, dir, request) = fixture();
    let pages = s.project.pages.clone();
    let layers = s.project.layers.clone();
    let source = table(&s, request.layers[0]);
    let before = s.revision();
    let report = s.freeze_prepare(request.clone()).unwrap();
    assert_eq!(report.feature_count, 1);
    assert_eq!(report.labels, 1, "{report:?}");
    assert!(
        report.paths > 0 && report.unavailable.is_empty(),
        "{report:?}"
    );
    assert_eq!(s.revision(), before);
    let receipt = serde_json::from_str(&serde_json::to_string(&report).unwrap()).unwrap();
    let result = s.freeze_apply(&receipt).unwrap();
    assert_eq!(s.revision(), before + 1);
    assert_eq!(s.project.layers, layers);
    let frozen = s.project.art(result.group).unwrap().clone();
    let ArtKind::Frame { view, .. } = &s.project.art(request.frame).unwrap().kind else {
        panic!()
    };
    assert_eq!(view.overrides[&request.layers[0]].visible, Some(false));
    let ArtKind::Group { children, clip, .. } = &frozen.kind else {
        panic!()
    };
    assert!(clip.is_some());
    let nodes = group::all_nodes(children);
    let path = nodes
        .iter()
        .find(|n| matches!(n.kind, ArtKind::Path { .. }))
        .unwrap();
    let label = nodes
        .iter()
        .find(|n| matches!(n.kind, ArtKind::Text { .. }))
        .unwrap();
    let origin = path.provenance.as_ref().unwrap();
    assert_eq!(origin.layer, request.layers[0]);
    assert_eq!(origin.snapshot, report.snapshot);
    assert_eq!(label.provenance.as_ref().unwrap().key, origin.key);
    s.undo().unwrap();
    assert_eq!(s.project.pages, pages);
    s.redo().unwrap();
    assert_eq!(s.project.art(result.group), Some(&frozen));

    // Change the underlying table as a refresh would. Showing the original
    // again yields a fresh label, but never rewrites the old objects.
    s.database()
        .unwrap()
        .execute_batch(&format!("UPDATE {source} SET name = 'refreshed'"))
        .unwrap();
    s.set_frame_override(
        &request.frame.to_string(),
        &request.layers[0].to_string(),
        None,
    )
    .unwrap();
    let fresh = s.stage_freeze(request.clone(), Arc::default()).unwrap();
    assert!(
        group::all_nodes(&[fresh.command.group])
            .iter()
            .any(|n| matches!(&n.kind,ArtKind::Text{content,..} if content=="refreshed"))
    );
    s.set_frame(
        &request.frame.to_string(),
        FramePatch {
            rotation_deg: Some(45.),
            scale_denominator: Some(800000.),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s.project.art(result.group), Some(&frozen));
    s.set_art(
        &label.id.to_string(),
        ArtPatch {
            content: Some("Edited".into()),
            ..Default::default()
        },
    )
    .unwrap();
    s.set_art(
        &path.id.to_string(),
        ArtPatch {
            transform: Some([1., 0., 0., 1., 2., 3.]),
            ..Default::default()
        },
    )
    .unwrap();
    let package = dir.path().join("frozen.bcarto");
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(
        reopened.project.art(result.group),
        s.project.art(result.group)
    );
}

#[test]
fn native_freeze_is_detached_cancellable_and_revision_bound() {
    let (mut s, _dir, request) = fixture();
    let before = s.project.clone();
    let prepare = |s: &Session, cancel| {
        let capture = s.capture_freeze(request.clone()).unwrap();
        std::thread::spawn(move || capture.prepare(cancel))
            .join()
            .unwrap()
    };
    assert!(prepare(&s, Arc::new(AtomicBool::new(true))).is_err());
    let cancel = Arc::new(AtomicBool::new(false));
    let prepared = prepare(&s, cancel.clone()).unwrap();
    cancel.store(true, std::sync::atomic::Ordering::Release);
    assert!(s.insert_freeze(prepared).is_err());
    assert_eq!(s.project, before);

    let prepared = prepare(&s, Arc::default()).unwrap();
    assert_eq!(prepared.report().feature_count, 1);
    let result = s.insert_freeze(prepared).unwrap();
    assert!(s.project.art(result.group).is_some());
    s.undo().unwrap();
    assert_eq!(s.project.pages, before.pages);

    let stale = prepare(&s, Arc::default()).unwrap();
    s.set_layer_visibility(&request.layers[0].to_string(), false)
        .unwrap();
    let changed = s.project.clone();
    assert!(s.insert_freeze(stale).is_err());
    assert_eq!(s.project, changed);
}

#[test]
fn freeze_rejects_cancelled_stale_and_unavailable_copies() {
    let (mut s, _dir, request) = fixture();
    let report = s.freeze_prepare(request.clone()).unwrap();
    let before = s.project.clone();
    let cancel = Arc::new(AtomicBool::new(true));
    assert!(
        s.freeze_prepare_with_cancel(request.clone(), cancel.clone())
            .is_err()
    );
    assert!(s.freeze_apply_with_cancel(&report, cancel).is_err());
    let mut altered = report.clone();
    altered.request.hide_original = false;
    assert!(s.freeze_apply(&altered).is_err());
    assert_eq!(s.project, before);
    // Table changes between separate CLI processes invalidate the preview
    // even when they do not advance the document revision.
    let source = table(&s, request.layers[0]);
    s.database()
        .unwrap()
        .execute_batch(&format!("UPDATE {source} SET name = 'new'"))
        .unwrap();
    assert!(s.freeze_apply(&report).is_err());
    assert_eq!(s.project, before);
    let next = s.freeze_prepare(request.clone()).unwrap();
    s.set_layer_visibility(&request.layers[0].to_string(), false)
        .unwrap();
    let hidden = s.project.clone();
    assert!(s.freeze_apply(&next).is_err());
    let unavailable = s.freeze_prepare(request).unwrap();
    assert!(!unavailable.unavailable.is_empty());
    assert!(s.freeze_apply(&unavailable).is_err());
    assert_eq!(s.project, hidden);
}

#[test]
fn freeze_preview_and_apply_through_the_registry() {
    let (mut s, _dir, request) = fixture();
    let report = s.freeze_prepare(request.clone()).unwrap();
    let args = json!({"request":request});
    assert_inspect_matches(&mut s, "art.freeze.preview", args.clone(), json!(report));
    assert_reads_every_argument(&mut s, "art.freeze.preview", args);
    let before = s.project.pages.clone();
    let args = json!({"report":report});
    let outcome = invoke_approved(&mut s, InvokeRequest::new("art.freeze.apply", args.clone()));
    let Outcome::Success { result, .. } = &outcome else {
        panic!("{}", outcome.to_json())
    };
    assert_eq!(result["report"], json!(report));
    s.undo().unwrap();
    assert_eq!(s.project.pages, before);
    // A fresh receipt names the post-Undo revision.
    let args = json!({"report":s.freeze_prepare(request).unwrap()});
    assert_reads_every_argument(&mut s, "art.freeze.apply", args);
}

#[test]
fn frozen_image_bytes_only_enter_the_package_with_their_artwork() {
    use carto_core::display_list::{Group, ImageItem, Item};
    let (s, _dir, request) = fixture();
    let mut report = s.freeze_prepare(request.clone()).unwrap();
    let mut map = Group::named("Map");
    let mut g = Group::named("Image");
    g.id = Some(request.layers[0].to_string());
    g.push(Item::Image(ImageItem {
        width: 1,
        height: 1,
        rgba: vec![255, 0, 0, 255].into(),
        dest: [10., 10., 40., 40.],
    }));
    map.push(Item::Group(g));
    let frame = s.project.art(request.frame).unwrap();
    let mut assets = s.assets.clone();
    let admission = ExportSceneAdmission::new(TerrainReadControl::new(BUDGET).unwrap(), BUDGET);
    let mut node = convert::convert(
        map,
        &s.project,
        frame,
        [360., 360.],
        &mut report,
        &mut assets,
        &admission,
        HashMap::new(),
        b"test",
    )
    .unwrap();
    convert::stamp(&mut node, &report.snapshot);
    node.validate().unwrap();
    assert_eq!(report.images, 1);
    assert_eq!(assets.for_package(&s.project).iter().count(), 0);
    let mut candidate = s.project.clone();
    candidate.pages[0].items.push(node);
    let published = assets.for_package(&candidate);
    let (_, image) = published.iter().next().unwrap();
    assert!(image.bytes.starts_with(b"\x89PNG"));
}
