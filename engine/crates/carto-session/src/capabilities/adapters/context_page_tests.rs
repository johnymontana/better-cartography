//! The Layout workspace in the agent's context (#911): every `page.*` and
//! `art.*` row is reachable through `invoke` with the ids the context
//! snapshot reports for the host's selection, and `agent.context.list`
//! pages the selected artwork and the page's frames as the card says.
//!
//! A row added to the `page` or `art` domain needs an entry in [`TABLE`]:
//! the conformance test fails, naming it, until it has one.

use serde_json::{Value, json};

use carto_data::placed_image::test_images::quadrants;

use crate::capabilities::conformance::{
    assert_inspect_matches, assert_reads_every_argument, invoke_approved, session_with_layer,
};
use crate::capabilities::registry::result_json;
use crate::capabilities::{Availability, Domain, manifest};
use crate::invoke::{InvokeRequest, Outcome};
use crate::{ContextPageQuery, ContextSection, HostContext, Session, TextRangeRef};

/// The ids of the fixture's page, layer and selected artwork, taken from
/// the context snapshot (`page`, `selection.art`), as the agent reads them.
struct Ids {
    clipboard: Value,
    revision: u64,
    legend_entries: Vec<carto_core::art::LegendEntryId>,
    page: String,
    layer: String,
    /// A rectangle with a fill and a stroke.
    card: String,
    /// A path, beside `card` at the top level.
    route: String,
    /// A rectangle inside `group`.
    panel: String,
    group: String,
    /// A compound path of two subpaths.
    compound: String,
    /// A clipping group, clipped by `mask`.
    clipped: String,
    title: String,
    frame: String,
    bar: String,
    photo: String,
    /// A locked rectangle.
    stamp: String,
    /// An attribution block crediting the page's sources (#884).
    credits: String,
    /// A legend listing `frame`'s rules (#856).
    legend: String,
    /// A north arrow pointing to `frame`'s north (#865).
    arrow: String,
    /// The image file `photo` was placed from.
    image: String,
    /// An SVG file to preview and import (#907).
    svg: String,
    /// The first appearance slot of `card`.
    slot: String,
    /// All of `card`'s slots, bottom first.
    slots: Vec<String>,
    /// The drop shadow on `photo` (#885).
    effect: String,
    /// A group masked by its top child, not selected (#882).
    masked: String,
    /// `route`'s node ids, as `art.path.get`'s `page_nodes` report them
    /// (#861).
    nodes: Vec<u64>,
}

fn ok(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}

fn add(s: &mut Session, id: &str, args: Value) -> String {
    let result = ok(invoke_approved(s, InvokeRequest::new(id, args)));
    result["node"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{id}: no node id in {result}"))
        .to_string()
}

/// A session with one imported layer and a page holding every kind of
/// artwork, the host context selecting all of it with the title's first
/// eight characters on that page; the directory holding the layer's source
/// the image and the SVG, and the ids.
fn fixture() -> (Session, tempfile::TempDir, Ids) {
    let (mut s, dir, layer) = session_with_layer();
    let image = dir.path().join("q.png");
    std::fs::write(&image, quadrants("PNG", 8, 4, &[])).unwrap();
    let svg = dir.path().join("badge.svg");
    std::fs::write(
        &svg,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><path d="M0 0 L20 0 L20 20 Z" fill="#336699"/></svg>"##,
    )
    .unwrap();
    let page = ok(invoke_approved(
        &mut s,
        InvokeRequest::new("page.tree.add", json!({"name": "Poster", "size": "A4"})),
    ))["id"]
        .as_str()
        .unwrap()
        .to_string();
    let rect = |s: &mut Session, name: &str, at: [f64; 2]| {
        add(
            s,
            "art.rect.add",
            json!({"page_id": page, "name": name, "at_pt": at, "size_pt": [40.0, 30.0],
                   "fill": "#808080", "stroke": "#000000"}),
        )
    };
    let card = rect(&mut s, "Card", [100.0, 100.0]);
    let route = add(
        &mut s,
        "art.path.add",
        json!({"page_id": page, "name": "Route", "svg_d": "M0 0 L40 0 L40 40 Z",
               "at_pt": [160.0, 100.0], "fill": "#336699"}),
    );
    let panel = rect(&mut s, "Panel", [100.0, 200.0]);
    let group = add(
        &mut s,
        "art.tree.group",
        json!({"art_ids": [panel], "name": "Panel group"}),
    );
    let hole_a = rect(&mut s, "Hole A", [100.0, 300.0]);
    let hole_b = rect(&mut s, "Compound", [110.0, 310.0]);
    let compound = add(
        &mut s,
        "art.compound.group",
        json!({"art_ids": [hole_a, hole_b], "fill_rule": "evenodd"}),
    );
    let inside = rect(&mut s, "Inside", [300.0, 300.0]);
    let mask = rect(&mut s, "Mask", [310.0, 310.0]);
    let clipped = add(
        &mut s,
        "art.tree.group",
        json!({"art_ids": [inside, mask], "name": "Clipped"}),
    );
    add(
        &mut s,
        "art.clip.add",
        json!({"art_id": clipped, "by": mask}),
    );
    let title = add(
        &mut s,
        "art.text.add",
        json!({"page_id": page, "name": "Title", "at_pt": [40.0, 60.0],
               "content": "Larkspur Range", "font": {"family": "Helvetica", "size_pt": 24.0}}),
    );
    let frame = add(
        &mut s,
        "art.frame.add",
        json!({"page_id": page, "name": "Main map", "at_pt": [40.0, 400.0],
               "size_pt": [300.0, 200.0], "center": [0.5, 0.5], "scale_denominator": 25000.0}),
    );
    let bar = add(
        &mut s,
        "page.scale_bar.add",
        json!({"page_id": page, "name": "Scale", "frame": frame, "at_pt": [40.0, 620.0]}),
    );
    let photo = add(
        &mut s,
        "art.image.add",
        json!({"page_id": page, "name": "Photo", "path": image, "at_pt": [400.0, 100.0],
               "width_pt": 80.0}),
    );
    // A drop shadow on the photo, for the effect rows to edit (#885).
    ok(invoke_approved(
        &mut s,
        InvokeRequest::new(
            "art.effect.add",
            json!({"art_id": photo, "kind": "drop_shadow"}),
        ),
    ));
    // A masked group, for the mask rows to change and release (#882); not
    // selected, so the selection card stays as below.
    let veiled = rect(&mut s, "Veiled", [420.0, 300.0]);
    let veil = rect(&mut s, "Veil", [430.0, 310.0]);
    let masked = add(
        &mut s,
        "art.tree.group",
        json!({"art_ids": [veiled, veil], "name": "Masked"}),
    );
    ok(invoke_approved(
        &mut s,
        InvokeRequest::new("art.mask.add", json!({"art_id": masked, "by": veil})),
    ));
    let stamp = rect(&mut s, "Stamp", [500.0, 700.0]);
    let credits = add(
        &mut s,
        "page.attribution.add",
        json!({"page_id": page, "name": "Credits", "at_pt": [40.0, 800.0],
               "font": {"family": "Helvetica", "size_pt": 7.0}}),
    );
    let legend = add(
        &mut s,
        "page.legend.add",
        json!({"page_id": page, "name": "Key", "frame": frame, "at_pt": [360.0, 400.0]}),
    );
    let arrow = add(
        &mut s,
        "page.north_arrow.add",
        json!({"page_id": page, "name": "North", "frame": frame, "at_pt": [360.0, 560.0]}),
    );
    // A paragraph style and a character style the title can take (#867).
    for style in [
        json!({"name": "Heading", "size_pt": 36.0}),
        json!({"name": "Emphasis", "kind": "character", "italic": true}),
    ] {
        ok(invoke_approved(
            &mut s,
            InvokeRequest::new("art.text_style.add", style),
        ));
    }
    ok(invoke_approved(
        &mut s,
        InvokeRequest::new("art.lock.set", json!({"art_id": stamp, "locked": true})),
    ));
    s.take_change_events();
    let selected = [
        &card, &route, &panel, &group, &compound, &clipped, &title, &frame, &bar, &photo, &stamp,
        &credits, &legend, &arrow,
    ];
    s.set_host_context(HostContext {
        document_id: s.document_id().to_string(),
        revision: s.revision(),
        selected_layer_ids: vec![layer.clone()],
        selected_feature_ids: Vec::new(),
        selected_label_ids: Vec::new(),
        selected_art_ids: selected.iter().map(|id| (*id).clone()).collect(),
        active_page_id: Some(page.clone()),
        selected_text_range: Some(TextRangeRef {
            art_id: title.clone(),
            start: 0,
            end: 8,
        }),
        view_extent: crate::Bbox::new(-1.0, -1.0, 2.0, 2.0),
        canvas_size: (800, 600),
    })
    .unwrap();

    // The agent's view: every id below is read back from the snapshot.
    let snap = s.context_snapshot();
    let by_name = |name: &str| -> String {
        snap.selection
            .art
            .iter()
            .find(|a| a.name == name)
            .unwrap_or_else(|| panic!("{name} is not in the selection card"))
            .id
            .clone()
    };
    let card = by_name("Card");
    let appearance = ok(s.invoke(InvokeRequest::new(
        "art.appearance.get",
        json!({"art_id": card}),
    )));
    let slots: Vec<String> = appearance["slots"]
        .as_array()
        .unwrap_or_else(|| panic!("no slots in {appearance}"))
        .iter()
        .map(|slot| slot["id"].as_str().unwrap().to_string())
        .collect();
    let effects = ok(s.invoke(InvokeRequest::new(
        "art.effect.get",
        json!({"art_id": by_name("Photo")}),
    )));
    let effect = effects["effects"][0]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("no effect in {effects}"))
        .to_string();
    let route = by_name("Route");
    let path = ok(s.invoke(InvokeRequest::new("art.path.get", json!({"art_id": route}))));
    let nodes: Vec<u64> = path["page_nodes"]
        .as_array()
        .unwrap_or_else(|| panic!("no page_nodes in {path}"))
        .iter()
        .map(|node| node["id"].as_u64().unwrap())
        .collect();
    let ids = Ids {
        clipboard: result_json(&s.art_clipboard_copy(std::slice::from_ref(&card)).unwrap())
            .unwrap(),
        revision: s.revision(),
        legend_entries: s
            .legend_overrides(&by_name("Key"))
            .unwrap()
            .list
            .entries
            .into_iter()
            .map(|r| r.entry_id)
            .collect(),
        page: snap.page.as_ref().expect("the page card").id.clone(),
        layer: snap.selection.layers[0].id.clone(),
        card,
        route,
        panel: by_name("Panel"),
        group: by_name("Panel group"),
        compound: by_name("Compound"),
        clipped: by_name("Clipped"),
        title: by_name("Title"),
        frame: by_name("Main map"),
        bar: by_name("Scale"),
        photo: by_name("Photo"),
        stamp: by_name("Stamp"),
        credits: by_name("Credits"),
        legend: by_name("Key"),
        arrow: by_name("North"),
        image: image.to_string_lossy().into_owned(),
        svg: svg.to_string_lossy().into_owned(),
        slot: slots[0].clone(),
        slots,
        effect,
        masked,
        nodes,
    };
    assert_eq!(ids.page, page);
    assert_eq!(
        snap.selection
            .art
            .iter()
            .find(|a| a.id == ids.title)
            .unwrap()
            .text_range,
        Some(TextRangeRef {
            art_id: title,
            start: 0,
            end: 8
        })
    );
    (s, dir, ids)
}

/// The arguments of each `page.*` and `art.*` row, from the snapshot's ids.
type Template = fn(&Ids) -> Value;

const TABLE: &[(&str, Template)] = &[
    (
        "art.snap.query",
        |i| json!({"page_id":i.page,"request":{"point_pt":[100.0,115.0],"exclude":[i.title]}}),
    ),
    (
        "page.guide.set",
        |i| json!({"page_id":i.page,"edit":{"type":"add","guide":{"axis":"horizontal","position_pt":85.0}}}),
    ),
    ("page.tree.list", |_| json!({})),
    ("page.tree.add_copy", |i| json!({"page_id": i.page})),
    ("page.tree.move", |i| json!({"page_id": i.page, "index":0})),
    (
        "page.tree.list_dependencies",
        |i| json!({"page_id": i.page}),
    ),
    (
        "page.preflight.run",
        |i| json!({"profile":"proof","scope":{"type":"page","page_id":i.page}}),
    ),
    (
        "page.required_names.get",
        |i| json!({"page_id":i.page, "art_id":i.frame, "expected_revision":i.revision, "names":["Town"]}),
    ),
    ("page.tree.add", |_| json!({"name": "Inset", "size": "A5"})),
    // The page holds the locked stamp: removing it is refused (REFUSED).
    ("page.tree.remove", |i| json!({"page_id": i.page})),
    (
        "page.setup.set",
        |i| json!({"page_id": i.page, "patch": {"name": "Renamed"}}),
    ),
    (
        "page.scale_bar.add",
        |i| json!({"page_id": i.page, "frame": i.frame, "at_pt": [40.0, 700.0]}),
    ),
    ("page.scale_bar.get", |i| json!({"art_id": i.bar})),
    (
        "page.scale_bar.set",
        |i| json!({"art_id": i.bar, "segments": 2}),
    ),
    (
        "page.legend.add",
        |i| json!({"page_id": i.page, "frame": i.frame, "at_pt": [360.0, 700.0]}),
    ),
    ("page.legend.get", |i| json!({"art_id": i.legend})),
    ("page.legend_override.list", |i| json!({"art_id": i.legend})),
    (
        "page.legend_override.apply",
        |i| json!({"art_id": i.legend, "expected_revision":i.revision,"action":{"op":"reorder","entry_ids":i.legend_entries}}),
    ),
    (
        "page.legend.set",
        |i| json!({"art_id": i.legend, "columns": 2}),
    ),
    (
        "page.north_arrow.add",
        |i| json!({"page_id": i.page, "frame": i.frame, "at_pt": [460.0, 700.0]}),
    ),
    ("page.north_arrow.get", |i| json!({"art_id": i.arrow})),
    (
        "page.north_arrow.set",
        |i| json!({"art_id": i.arrow, "size_pt": 50.0}),
    ),
    // A map frame's graticules and projected grids (#872).
    ("page.frame_grid.list", |i| json!({"art_id": i.frame})),
    ("page.frame_grid.set", |i| {
        let graticule = carto_core::art::FrameGrid::graticule(carto_core::art::GridInterval::Auto);
        json!({"art_id": i.frame, "grids": [graticule]})
    }),
    (
        "art.freeze.preview",
        |i| json!({"request": {"frame":i.frame, "layers":[i.layer], "clip":true}}),
    ),
    (
        "art.freeze.apply",
        |i| json!({"request": {"frame":i.frame, "layers":[i.layer], "clip":true}}),
    ),
    ("art.svg.preview", |i| json!({"path": i.svg})),
    (
        "art.svg.import",
        |i| json!({"page_id": i.page, "path": i.svg, "at_pt": [400.0, 600.0]}),
    ),
    ("art.text_style.list", |_| json!({})),
    (
        "art.text_style.add",
        |_| json!({"name": "Caption", "size_pt": 9.0}),
    ),
    (
        "art.text_style.set",
        |_| json!({"style_id": "Heading", "size_pt": 40.0}),
    ),
    ("art.text_style.remove", |_| json!({"style_id": "Emphasis"})),
    (
        "art.text.apply_style",
        |i| json!({"art_id": i.title, "style_id": "Heading"}),
    ),
    (
        "art.text.set_range",
        |i| json!({"art_id": i.title, "range": [0, 8], "italic": true}),
    ),
    (
        "art.text.remove_override",
        |i| json!({"art_id": i.title, "property": "size_pt", "range": [0, 8]}),
    ),
    ("page.attribution.add", |i| {
        json!({"page_id": i.page, "at_pt": [40.0, 780.0],
               "font": {"family": "Helvetica", "size_pt": 7.0}})
    }),
    ("page.attribution.get", |i| json!({"art_id": i.credits})),
    (
        "page.attribution.set",
        |i| json!({"art_id": i.credits, "prefix": "Data: "}),
    ),
    ("page.attribution.apply", |i| json!({"art_id": i.credits})),
    ("art.library.list", |_| json!({})),
    (
        "art.library.preview",
        |i| json!({"edit":{"type":"new_symbol","name":"Card","art_ids":[i.card]}}),
    ),
    (
        "art.library.apply",
        |i| json!({"edit":{"type":"new_style","name":"Card","art_id":i.card}}),
    ),
    ("art.clipboard.get", |i| json!({"art_ids": [i.card]})),
    (
        "art.clipboard.apply",
        |i| json!({"page_id": i.page, "payload": i.clipboard, "in_place": true}),
    ),
    ("art.tree.list", |i| json!({"page_id": i.page})),
    ("art.tree.group", |i| json!({"art_ids": [i.card, i.route]})),
    ("art.tree.ungroup", |i| json!({"art_id": i.group})),
    (
        "art.tree.move",
        |i| json!({"art_id": i.card, "parent_id": i.group, "index": 0}),
    ),
    ("art.tree.remove", |i| json!({"art_ids": [i.card]})),
    (
        "art.hit.query",
        |i| json!({"page_id": i.page, "point_pt": [120.0, 115.0], "tolerance_pt": 1.0}),
    ),
    ("art.node.get", |i| json!({"art_id": i.card})),
    (
        "art.node.set",
        |i| json!({"art_id": i.card, "name": "Card 2"}),
    ),
    (
        "art.lock.set",
        |i| json!({"art_id": i.card, "locked": true}),
    ),
    (
        "art.order.set",
        |i| json!({"art_ids": [i.card], "order": "front"}),
    ),
    (
        "art.align.apply",
        |i| json!({"art_ids": [i.card, i.route], "edge": "top"}),
    ),
    (
        "art.transform.apply",
        |i| json!({"art_ids": [i.card], "op": {"type": "move", "dx_pt": 5.0, "dy_pt": 5.0}}),
    ),
    ("art.fire_finder.add", |i| json!({"page_id": i.page})),
    (
        "art.rect.add",
        |i| json!({"page_id": i.page, "at_pt": [10.0, 10.0], "size_pt": [20.0, 20.0]}),
    ),
    (
        "art.path.add",
        |i| json!({"page_id": i.page, "svg_d": "M0 0 L10 10", "at_pt": [10.0, 10.0]}),
    ),
    (
        "art.shape.add",
        |i| json!({"page_id":i.page,"kind":"ellipse","at_pt":[10.,10.],"size_pt":[30.,40.]}),
    ),
    ("art.shape.expand", |i| json!({"art_id":i.card})),
    ("art.path.get", |i| json!({"art_id": i.route})),
    (
        "art.path.set_nodes",
        |i| json!({"art_id": i.route, "svg_d": "M0 0 L30 0 L30 30 Z"}),
    ),
    (
        "art.compound.group",
        |i| json!({"art_ids": [i.card, i.route], "fill_rule": "nonzero"}),
    ),
    ("art.compound.ungroup", |i| json!({"art_id": i.compound})),
    (
        "art.boolean.apply",
        |i| json!({"op": "union", "art_ids": [i.card, i.route]}),
    ),
    (
        "art.clip.add",
        |i| json!({"art_id": i.group, "by": i.panel}),
    ),
    ("art.clip.remove", |i| json!({"art_id": i.clipped})),
    ("art.text.add", |i| {
        json!({"page_id": i.page, "at_pt": [10.0, 10.0], "content": "Note",
               "font": {"family": "Helvetica", "size_pt": 10.0}})
    }),
    ("art.text.get", |i| json!({"art_id": i.title})),
    (
        "art.text.set",
        |i| json!({"art_id": i.title, "content": "Larkspur Range Trails"}),
    ),
    (
        "art.text.set_frame",
        |i| json!({"art_id": i.title, "frame": {"type": "area", "w": 300.0, "h": 60.0}}),
    ),
    ("art.text_layout.get", |i| json!({"art_id": i.title})),
    ("art.font_report.get", |_| json!({})),
    (
        "art.text.set_family",
        |i| json!({"from_family": "Helvetica", "to_family": "Times New Roman", "page_id": i.page}),
    ),
    ("art.text_outline.add", |i| json!({"art_ids": [i.title]})),
    (
        "art.frame.add",
        |i| json!({"page_id": i.page, "at_pt": [40.0, 40.0], "size_pt": [100.0, 80.0]}),
    ),
    ("art.frame.get", |i| json!({"art_id": i.frame})),
    // The saved scene and view are prepared only for these rows.
    ("page.terrain_proof.preview", |i| json!({"page_id":i.page})),
    (
        "page.terrain_proof.export_png",
        |i| json!({"page_id":i.page}),
    ),
    ("art.terrain_frame.add", |i| json!({"page_id":i.page})),
    (
        "art.terrain_frame.check_labels",
        |i| json!({"page_id":i.page}),
    ),
    ("art.terrain_frame.set_label", |i| json!({"page_id":i.page})),
    (
        "art.terrain_frame.set_requirements",
        |i| json!({"page_id":i.page}),
    ),
    (
        "art.terrain_frame.check_routes",
        |i| json!({"page_id":i.page}),
    ),
    (
        "art.terrain_frame.preview_cameras",
        |i| json!({"page_id":i.page}),
    ),
    ("art.terrain_frame.get", |i| json!({"page_id":i.page})),
    ("art.terrain_frame.set", |i| json!({"page_id":i.page})),
    (
        "art.frame.set",
        |i| json!({"art_id": i.frame, "scale_denominator": 50000.0}),
    ),
    (
        "art.frame_locator.add",
        |i| json!({"page_id": i.page, "main_art_id": i.frame}),
    ),
    ("art.frame_override.list", |i| json!({"art_id": i.frame})),
    (
        "art.frame_override.set",
        |i| json!({"art_id": i.frame, "layer_id": i.layer, "visible": false}),
    ),
    (
        "art.image.add",
        |i| json!({"page_id": i.page, "path": i.image, "at_pt": [10.0, 10.0]}),
    ),
    ("art.image.get", |i| json!({"art_id": i.photo})),
    (
        "art.image.set",
        |i| json!({"art_id": i.photo, "crop_px": [0.0, 0.0, 4.0, 4.0]}),
    ),
    ("art.appearance.get", |i| json!({"art_id": i.card})),
    ("art.appearance.apply", |i| {
        json!({"art_id": i.card, "expected_revision": i.revision,
                   "edit": {"action": "duplicate", "slot_id": i.slot}})
    }),
    (
        "art.appearance.add",
        |i| json!({"art_id": i.card, "kind": "stroke", "paint": "#ff0000", "width_pt": 2.0}),
    ),
    (
        "art.appearance.set",
        |i| json!({"art_id": i.card, "slot_id": i.slot, "opacity": 0.5}),
    ),
    (
        "art.appearance.remove",
        |i| json!({"art_id": i.card, "slot_id": i.slot}),
    ),
    ("art.effect.get", |i| json!({"art_id": i.photo})),
    (
        "art.effect.add",
        |i| json!({"art_id": i.card, "kind": "blur", "radius_pt": 2.0}),
    ),
    (
        "art.effect.set",
        |i| json!({"art_id": i.photo, "effect_id": i.effect, "enabled": false}),
    ),
    (
        "art.effect.remove",
        |i| json!({"art_id": i.photo, "effect_id": i.effect}),
    ),
    ("art.mask.add", |i| json!({"art_id": i.group})),
    (
        "art.mask.set",
        |i| json!({"art_id": i.masked, "invert": true}),
    ),
    ("art.mask.remove", |i| json!({"art_id": i.masked})),
    ("art.appearance.set_order", |i| {
        let mut order = i.slots.clone();
        order.reverse();
        json!({"art_id": i.card, "slot_ids": order})
    }),
    // Node and subpath edits (#861).
    (
        "art.path_node.add",
        |i| json!({"art_id": i.route, "node_id": i.nodes[0], "t": 0.5}),
    ),
    (
        "art.path_node.move",
        |i| json!({"art_id": i.route, "node_id": i.nodes[1], "x_pt": 210.0, "y_pt": 100.0}),
    ),
    (
        "art.path_node.remove",
        |i| json!({"art_id": i.route, "node_id": i.nodes[2]}),
    ),
    (
        "art.path_node.set_mode",
        |i| json!({"art_id": i.route, "node_id": i.nodes[1], "mode": "smooth"}),
    ),
    (
        "art.subpath.apply",
        |i| json!({"op": "reverse", "art_id": i.route}),
    ),
    (
        "art.subpath.open",
        |i| json!({"art_id": i.route, "node_id": i.nodes[0]}),
    ),
    (
        "art.subpath.close",
        |i| json!({"art_id": i.route, "node_id": i.nodes[0]}),
    ),
    // Offset path and outline stroke (#889); `card` is a rectangle with a
    // fill and a stroke slot, bottom first.
    (
        "art.offset.preview",
        |i| json!({"art_id": i.card, "distance_pt": 2.0, "join": "round"}),
    ),
    (
        "art.offset.apply",
        |i| json!({"art_id": i.card, "distance_pt": 2.0}),
    ),
    (
        "art.outline_stroke.preview",
        |i| json!({"art_id": i.card, "slot_id": i.slots[1]}),
    ),
    (
        "art.outline_stroke.apply",
        |i| json!({"art_id": i.card, "slot_id": i.slots[1]}),
    ),
    // Profile operations need a matching route, DEM and review. The
    // fixture supplies those only for these rows, below.
    ("art.route_profile.preview", |i| json!({"page":i.page})),
    ("art.route_profile.apply", |i| json!({"page":i.page})),
    ("art.route_profile.describe", |i| json!({"page":i.page})),
    (
        "art.route_profile.remove_binding",
        |i| json!({"page":i.page}),
    ),
    // No such preview: dropped nothing, so unchanged.
    (
        "art.path_preview.cancel",
        |_| json!({"preview_id": "00000000-0000-0000-0000-000000000000"}),
    ),
];

/// Rows the fixture's state refuses on purpose, and the refusal: the lock
/// the context reports is the lock the engine enforces.
const REFUSED: &[(&str, &str)] = &[("page.tree.remove", "prerequisite.unlocked")];

/// Every `page.*` and `art.*` row, invoked on a fresh fixture with ids from
/// the context snapshot, reaches its handler: none is unavailable, and none
/// misses its target. Each succeeds, or is refused as [`REFUSED`] says.
#[test]
fn every_page_and_art_row_is_reachable_from_the_selection() {
    let rows: Vec<&str> = manifest()
        .iter()
        .filter(|r| matches!(r.domain, Domain::Page | Domain::Art))
        .map(|r| r.id)
        .collect();
    assert!(rows.len() >= 51, "{} page and art rows", rows.len());
    let missing: Vec<&str> = rows
        .iter()
        .copied()
        .filter(|id| !TABLE.iter().any(|(t, _)| t == id))
        .collect();
    assert!(
        missing.is_empty(),
        "page/art rows without an entry in context_page_tests::TABLE: {missing:?}"
    );
    let stale: Vec<&str> = TABLE
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| !rows.contains(id))
        .collect();
    assert!(stale.is_empty(), "TABLE names no such row: {stale:?}");

    let mut problems = Vec::new();
    for (id, template) in TABLE {
        let row = manifest().iter().find(|r| r.id == *id).unwrap();
        assert_eq!(row.availability, Availability::Implemented, "{id}");
        let (mut s, _dir, ids) = fixture();
        let mut args = template(&ids);
        if id.starts_with("art.route_profile.") {
            args = crate::profile::tests::context_args(
                &mut s,
                ids.page.parse().unwrap(),
                _dir.path(),
                id,
            );
        }
        if id.starts_with("art.terrain_frame.") || id.starts_with("page.terrain_proof.") {
            args = crate::terrain_frame::tests::context_args(&mut s, &ids.page, _dir.path(), id);
        }
        if *id == "art.freeze.apply" {
            let preview = ok(invoke_approved(
                &mut s,
                InvokeRequest::new("art.freeze.preview", args),
            ));
            args = json!({"report":preview});
        }
        let outcome = invoke_approved(&mut s, InvokeRequest::new(*id, args));
        let text = outcome.to_json().to_string();
        let unreachable = match &outcome {
            Outcome::Unavailable { .. } => true,
            Outcome::ValidationError { errors } => {
                errors.iter().any(|e| e.code == "missing_target")
            }
            Outcome::Failed { message } => message.contains("not found"),
            _ => false,
        };
        let expected = REFUSED.iter().find(|(r, _)| r == id).map(|(_, why)| *why);
        let fine = match (expected, &outcome) {
            (None, Outcome::Success { .. } | Outcome::Unchanged { .. }) => true,
            (Some(why), Outcome::Denied { reason_code, .. }) => reason_code == why,
            _ => false,
        };
        if unreachable || !fine {
            problems.push(format!("{id}: {text}"));
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// `agent.context.list` pages the selected artwork, of one page when
/// asked, and the frames of the card's page, as the session does; an
/// unknown page is a missing target.
#[test]
fn context_list_pages_selected_art_and_frames() {
    let (mut s, _dir, ids) = fixture();
    let query = |section, page_id: Option<&str>, page, page_size| ContextPageQuery {
        section,
        layer_id: None,
        page_id: page_id.map(str::to_string),
        page,
        page_size,
    };
    let direct = |s: &Session, q| result_json(&s.context_page(q).unwrap()).unwrap();

    let first = direct(&s, query(ContextSection::Art, Some(&ids.page), 1, 4));
    assert_eq!(first["total"], 14);
    assert_eq!(first["items"][0]["id"], ids.card.as_str());
    let second = direct(&s, query(ContextSection::Art, Some(&ids.page), 2, 4));
    assert_inspect_matches(
        &mut s,
        "agent.context.list",
        json!({"section": "art", "page_id": ids.page, "page": 2, "page_size": 4}),
        second.clone(),
    );
    let title = &second["items"][2];
    assert_eq!(title["id"], ids.title.as_str());
    assert_eq!(title["kind"], "text");
    assert_eq!(title["selected_text"], "Larkspur");
    assert_eq!(title["text_range"]["end"], 8);
    let all = direct(&s, query(ContextSection::Art, None, 1, 50));
    assert_eq!(all["total"], 14);
    let stamp = &all["items"][10];
    assert_eq!(
        (stamp["id"].as_str(), stamp["locked"].as_bool()),
        (Some(ids.stamp.as_str()), Some(true))
    );
    let panel = &all["items"][2];
    assert_eq!(panel["parent_id"], ids.group.as_str());

    let frames = direct(&s, query(ContextSection::Frames, None, 1, 50));
    assert_inspect_matches(
        &mut s,
        "agent.context.list",
        json!({"section": "frames"}),
        frames.clone(),
    );
    assert_eq!(frames["total"], 1);
    assert_eq!(frames["items"][0]["id"], ids.frame.as_str());
    assert_eq!(frames["items"][0]["scale_denominator"], 25000.0);
    assert_eq!(frames["items"][0]["links"][0]["id"], ids.bar.as_str());
    assert_eq!(frames["items"][0]["links"][0]["kind"], "scale bar");

    assert_reads_every_argument(
        &mut s,
        "agent.context.list",
        json!({"section": "art", "layer_id": ids.layer, "page_id": ids.page,
               "page": 1, "page_size": 2}),
    );
    let missing = carto_core::art::PageId::new().to_string();
    let Outcome::ValidationError { errors } = s.invoke(InvokeRequest::new(
        "agent.context.list",
        json!({"section": "art", "page_id": missing}),
    )) else {
        panic!("an unknown page was paged");
    };
    assert_eq!(
        (errors[0].path.as_str(), errors[0].code.as_str()),
        ("/page_id", "missing_target")
    );
    // The card says the same, and names the title's id with its range.
    let card = s.project_card(crate::DEFAULT_CARD_CHARS);
    assert!(
        card.text.contains(&format!(
            "- text Title ({}), text range 0..8 \"Larkspur\"",
            ids.title
        )),
        "{}",
        card.text
    );
    assert!(card.text.contains("scale 1:25000"), "{}", card.text);
}

#[test]
fn required_names_checks_identity_limits_and_revision_without_edits() {
    let (mut s, _dir, i) = fixture();
    let page = i.page.parse().unwrap();
    let frame = i.frame.parse().unwrap();
    let inspect = |s: &Session, rev| s.required_names(page, frame, rev, vec!["Town".into()]);
    let report = inspect(&s, i.revision).unwrap();
    assert_inspect_matches(
        &mut s,
        "page.required_names.get",
        json!({"page_id":i.page, "art_id":i.frame, "expected_revision":i.revision, "names":["Town"]}),
        report.clone(),
    );
    assert_eq!(report["art_id"], i.frame);
    assert_eq!(report["names"][0]["query"], "Town");
    assert_eq!(report["names"][0]["count"], 0);
    for invalid in [
        vec![],
        vec!["x".into(); 13],
        vec!["界".repeat(129)],
        vec!["\n".into()],
    ] {
        assert!(s.required_names(page, frame, i.revision, invalid).is_err());
    }
    assert!(
        s.required_names(
            carto_core::art::PageId::new(),
            frame,
            i.revision,
            vec!["Town".into()]
        )
        .is_err()
    );
    assert_eq!(s.revision(), i.revision);
    s.set_frame(
        &i.frame,
        crate::FramePatch {
            rotation_deg: Some(42.),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(inspect(&s, i.revision).is_err());
    assert_eq!(
        inspect(&s, s.revision()).unwrap()["revision"],
        i.revision + 1
    );
    assert_eq!(s.revision(), i.revision + 1);
}
