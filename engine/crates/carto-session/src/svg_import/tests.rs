//! #907's acceptance on the session, with synthetic SVGs only (no network,
//! no fetched fixture): an icon imported as editable paths and groups in
//! one undo step, refusals that change nothing, external references
//! reported and never read, filters, scripts, foreign content and text
//! reported, and a page exported as SVG and imported back with the same
//! geometry within #839's frozen tolerance.

use std::sync::mpsc;
use std::time::Duration;

use carto_core::Color;
use carto_core::art::transform::compose;
use carto_core::art::{ArtKind, FillRule, IDENTITY, PageSize, SlotKind};
use carto_testkit::tolerance::{self, Geometry};

use super::*;
use crate::{
    ArtRecord, JobRequest, PageExportFormat, PageExportOptions, PageSpec, PathNodes, PathSpec,
    RectSpec, Started, SvgUnit,
};

/// A 96 × 48 px icon: a group (a rounded rectangle and a circle) moved by
/// a transform, a triangle with the even-odd rule and an open arc.
const ICON: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48" viewBox="0 0 96 48">
  <g id="badge" transform="translate(8 8)">
    <rect id="plate" x="0" y="0" width="32" height="32" rx="4"
          fill="#cc3333" stroke="#000000" stroke-width="2"/>
    <circle cx="16" cy="16" r="8" fill="#ffffff"/>
  </g>
  <path id="arrow" d="M 48 8 L 88 24 L 48 40 Z" fill="#336699" fill-rule="evenodd"/>
  <path id="arc" d="M 50 44 A 10 10 0 0 1 70 44" fill="none" stroke="#000000"
        stroke-width="1.5"/>
</svg>
"##;

fn content(s: &Session) -> serde_json::Value {
    crate::revision::content_json(&s.project_json().unwrap())
}

/// The pages as `project.json` writes them.
fn pages_json(s: &Session) -> String {
    serde_json::to_string_pretty(&s.project.pages).unwrap()
}

/// A session with one A4 page: (session, page id).
fn session() -> (Session, String) {
    let mut s = Session::new("SVG import");
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: PageSize::A4.size_pt(false),
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    s.take_change_events();
    (s, page)
}

fn spec(at: [f64; 2]) -> SvgImportSpec {
    SvgImportSpec {
        path: String::new(),
        at_pt: Some(at),
        name: None,
        index: None,
    }
}

fn import(s: &mut Session, page: &str, svg: &str) -> SvgImportResult {
    s.import_svg_bytes(page, "icon.svg", svg.as_bytes(), spec([100.0, 200.0]))
        .unwrap()
}

/// The `(path, code)` of a validation refusal.
fn refusal<T: std::fmt::Debug>(result: Result<T, SessionError>) -> (String, String, String) {
    match result {
        Err(SessionError::Validation(problems)) => (
            problems[0].path.clone(),
            problems[0].code.clone(),
            problems[0].message.clone(),
        ),
        other => panic!("not a validation refusal: {other:?}"),
    }
}

fn record_named<'a>(records: &'a [ArtRecord], name: &str) -> &'a ArtRecord {
    records
        .iter()
        .find(|r| r.node.name == name)
        .unwrap_or_else(|| panic!("no node named {name}"))
}

fn near(a: [f64; 4], b: [f64; 4]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3)
}

#[test]
fn an_icon_imports_as_editable_paths_and_groups_in_one_undo_step() {
    let (mut s, page) = session();
    let before = pages_json(&s);
    let revision = s.revision();
    let result = import(&mut s, &page, ICON);
    assert_eq!(s.revision(), revision + 1, "one commit");
    assert_eq!(s.undo_label(), Some("Add group “icon”"));
    let report = &result.report;
    assert_eq!(report.file_name, "icon.svg");
    assert_eq!(report.sha256.len(), 64);
    assert_eq!(report.size_pt, [72.0, 36.0]);
    assert_eq!(report.view_box, Some([0.0, 0.0, 96.0, 48.0]));
    assert_eq!(report.unit, "px");
    assert!(report.unsupported.is_empty(), "{:?}", report.unsupported);
    assert!(report.external_refs.is_empty());
    // The import's group, the badge group, its two paths, the arrow, the arc.
    assert_eq!(report.art_nodes, 6);
    let entry = |id: &str| {
        report
            .supported
            .iter()
            .find(|e| e.svg_id.as_deref() == Some(id))
            .unwrap_or_else(|| panic!("no entry for #{id}: {:?}", report.supported))
    };
    assert_eq!(entry("badge").code, "group");
    assert_eq!(entry("plate").converted_from.as_deref(), Some("rect"));
    assert_eq!(entry("arrow").converted_from, None);
    assert_eq!(entry("arc").converted_from.as_deref(), Some("arc"));
    let circle = report.supported.iter().find(|e| e.tag == "circle").unwrap();
    assert_eq!(circle.converted_from.as_deref(), Some("circle"));
    assert_eq!(circle.line, Some(6));
    assert!(
        report
            .supported
            .iter()
            .all(|e| e.status == SvgStatus::Editable),
        "{:?}",
        report.supported
    );

    // The tree: the import's group on the page, scaled px → pt and moved.
    let records = s.art_list(Some(&page)).unwrap();
    assert_eq!(records.len(), 6);
    let top = record_named(&records, "icon");
    assert_eq!(top.node.id, result.art_id);
    assert_eq!(top.node.transform, [0.75, 0.0, 0.0, 0.75, 100.0, 200.0]);
    let ArtKind::Group { children, clip, .. } = &top.node.kind else {
        panic!("not a group")
    };
    assert_eq!(clip, &None);
    assert_eq!(children.len(), 3);
    // The arrow: (48, 8)–(88, 40) px is (136, 206)–(166, 230) pt.
    let arrow = record_named(&records, "arrow");
    assert!(
        near(arrow.bounds_pt, [136.0, 206.0, 166.0, 230.0]),
        "{:?}",
        arrow.bounds_pt
    );
    let ArtKind::Path { fill_rule, .. } = &arrow.node.kind else {
        panic!("not a path")
    };
    assert_eq!(*fill_rule, FillRule::Evenodd);
    let fill = &arrow.node.appearance.slots()[0];
    assert!(fill.kind.is_fill());
    // The plate: a fill and a 2-unit stroke (1.5 pt on the page) over
    // (8, 8)–(40, 40) px.
    let plate = record_named(&records, "plate");
    assert!(
        near(plate.bounds_pt, [106.0, 206.0, 130.0, 230.0]),
        "{:?}",
        plate.bounds_pt
    );
    let slots = plate.node.appearance.slots();
    assert_eq!(slots.len(), 2);
    assert!(matches!(slots[1].kind, SlotKind::Stroke { width_pt, .. } if width_pt == 2.0));
    // The arc is cubic Béziers now, and open.
    let arc = s
        .path_get(&record_named(&records, "arc").node.id.to_string())
        .unwrap();
    assert_eq!(arc.closed, vec![false]);
    assert!(arc.svg_d.contains('C'), "{}", arc.svg_d);

    // One undo step restores the pages byte for byte; redo brings them back.
    let after = pages_json(&s);
    s.undo().unwrap();
    assert_eq!(pages_json(&s), before);
    s.redo().unwrap();
    assert_eq!(pages_json(&s), after);
}

#[test]
fn imported_paths_are_editable() {
    let (mut s, page) = session();
    import(&mut s, &page, ICON);
    let records = s.art_list(Some(&page)).unwrap();
    let arrow = record_named(&records, "arrow").node.id.to_string();
    let read = s.path_get(&arrow).unwrap();
    assert_eq!(read.node_count, 3);
    assert_eq!(read.closed, vec![true]);
    // Move one anchor through art.path.set's method: one step.
    let revision = s.revision();
    assert!(
        s.set_path_nodes(
            &arrow,
            PathNodes {
                svg_d: Some("M 48 8 L 96 24 L 48 40 Z".into()),
                ..PathNodes::default()
            },
        )
        .unwrap()
    );
    assert_eq!(s.revision(), revision + 1);
    let moved = s.art_get(&arrow).unwrap();
    assert!(
        (moved.bounds_pt[2] - 172.0).abs() < 1e-9,
        "{:?}",
        moved.bounds_pt
    );
    // The imported nodes' names, appearances and transforms are art.node.*'s.
    s.set_art_locked(&arrow, true).unwrap();
    assert!(s.art_get(&arrow).unwrap().node.locked);
}

#[test]
fn importing_twice_collides_with_nothing_and_saving_keeps_the_nodes() {
    let (mut s, page) = session();
    let first = import(&mut s, &page, ICON);
    let second = import(&mut s, &page, ICON);
    assert_ne!(first.art_id, second.art_id);
    let records = s.art_list(Some(&page)).unwrap();
    assert_eq!(records.len(), 12);
    let mut ids: Vec<_> = records.iter().map(|r| r.node.id).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 12, "every id is unique");
    // A prepared import whose ids are already in the document is refused.
    let prepared = PreparedSvg::from_bytes("icon.svg", ICON.as_bytes(), &spec([0.0, 0.0])).unwrap();
    s.insert_svg(&page, prepared.clone()).unwrap();
    let before = s.project_json().unwrap();
    let (path, code, _) = refusal(s.insert_svg(&page, prepared));
    assert_eq!((path.as_str(), code.as_str()), ("/path", "conflict"));
    assert_eq!(s.project_json().unwrap(), before);

    // Save and reopen: every imported node, path data and slot is kept.
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("svg.bcarto");
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(content(&reopened)["pages"], content(&s)["pages"]);
    let arrow = record_named(&reopened.art_list(Some(&page)).unwrap(), "arrow")
        .node
        .id
        .to_string();
    assert_eq!(reopened.path_get(&arrow).unwrap().node_count, 3);
}

#[test]
fn expanded_import_cannot_strand_edits_above_the_package_limit() {
    let (mut s, page) = session();
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("original.bcarto");
    s.save_package(&original).unwrap();
    let file = original.join("project.json");
    let saved = std::fs::read(&file).unwrap();
    let accepted = import(&mut s, &page, ICON);
    s.undo().unwrap();
    s.take_change_events();
    let before = s.project_json().unwrap();
    let undo = s.undo_label().map(str::to_owned);
    let redo = s.redo_label().map(str::to_owned);

    // The source is small and the item count legal, but every imported path
    // expands into a tree of editable nodes and appearance slots.
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="640" height="480">{}</svg>"#,
        r#"<path d="M0 0 L1 0 L1 1 L0 1 Z"/>"#.repeat(40_000)
    );
    assert!(svg.len() < MAX_SVG_BYTES);
    let (path, code, message) =
        refusal(s.import_svg_bytes(&page, "large.svg", svg.as_bytes(), spec([0.0, 0.0])));
    assert_eq!((path.as_str(), code.as_str()), ("/path", "range"));
    assert!(message.contains("32 MiB"), "{message}");
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.undo_label(), undo.as_deref());
    assert_eq!(s.redo_label(), redo.as_deref());
    assert!(s.take_change_events().is_empty());

    // The previously accepted edit can still be redone and saved as a copy.
    s.redo().unwrap();
    let copy = s
        .complete_package_write(s.snapshot_package_write().unwrap().prepare().unwrap())
        .unwrap()
        .with_new_document_identity()
        .unwrap();
    let destination = dir.path().join("copy.bcarto");
    copy.write_atomic_new(&destination).unwrap();
    let reopened = Session::open_package(&destination).unwrap();
    assert_ne!(reopened.document_id(), s.document_id());
    assert!(reopened.project.art(accepted.art_id).is_some());
    assert_eq!(pages_json(&reopened), pages_json(&s));
    assert_eq!(std::fs::read(file).unwrap(), saved);
}

#[test]
fn malformed_oversized_and_expanding_files_are_refused_without_a_change() {
    let (mut s, page) = session();
    import(&mut s, &page, ICON);
    let before = s.project_json().unwrap();
    let revision = s.revision();
    let laughs = {
        let mut dtd = String::from("<!DOCTYPE svg [\n<!ENTITY l0 \"lol lol lol lol lol\">\n");
        for i in 1..10 {
            let prev = format!("&l{};", i - 1).repeat(10);
            dtd.push_str(&format!("<!ENTITY l{i} \"{prev}\">\n"));
        }
        dtd.push(']');
        dtd.push('>');
        format!(
            "<?xml version=\"1.0\"?>\n{dtd}\n<svg xmlns=\"http://www.w3.org/2000/svg\" \
             width=\"10\" height=\"10\"><desc>&l9;</desc></svg>"
        )
    };
    let use_bomb = {
        let mut defs = String::from(r#"<path id="u0" d="M0 0 L1 1"/>"#);
        for i in 1..12 {
            let p = i - 1;
            defs.push_str(&format!(
                "<g id=\"u{i}\">{}</g>",
                (0..10)
                    .map(|_| format!("<use href=\"#u{p}\"/>"))
                    .collect::<String>()
            ));
        }
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\">\
             <defs>{defs}</defs><use href=\"#u11\"/></svg>"
        )
    };
    let deep = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\">{}<path d=\"M0 0 \
         L1 1\" stroke=\"#000\"/>{}</svg>",
        "<g>".repeat(200),
        "</g>".repeat(200)
    );
    let oversized = {
        let mut text = String::from(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"><!--",
        );
        text.push_str(&" ".repeat(MAX_SVG_BYTES));
        text.push_str("--></svg>");
        text
    };
    let cases: Vec<(&str, Vec<u8>, &str, &str)> = vec![
        (
            "malformed",
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"><g></svg>".to_vec(),
            "format", "well-formed",
        ),
        ("not svg", b"<html><body/></html>".to_vec(), "format", "not an SVG"),
        ("svgz", vec![0x1f, 0x8b, 8, 0, 0, 0], "format", "SVGZ"),
        ("not utf-8", vec![0xff, 0xfe, 0x3c, 0x00], "format", "UTF-8"),
        ("billion laughs", laughs.into_bytes(), "range", "entities would expand"),
        ("use bomb", use_bomb.into_bytes(), "range", "references"),
        ("deep", deep.into_bytes(), "range", "nest more than"),
        ("oversized", oversized.into_bytes(), "range", "at most"),
        (
            "parameter entity",
            b"<!DOCTYPE svg [<!ENTITY % p \"x\">]><svg xmlns=\"http://www.w3.org/2000/svg\"/>"
                .to_vec(),
            "format", "parameter entity",
        ),
        (
            "nothing to import",
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><script>Hi</script></svg>"#
                .to_vec(),
            "unsupported", "no artwork",
        ),
    ];
    for (what, bytes, code, needle) in cases {
        let (path, got, message) =
            refusal(s.import_svg_bytes(&page, "bad.svg", &bytes, spec([0.0, 0.0])));
        assert_eq!(
            (path.as_str(), got.as_str()),
            ("/path", code),
            "{what}: {message}"
        );
        assert!(message.contains(needle), "{what}: {message}");
        assert_eq!(
            s.project_json().unwrap(),
            before,
            "{what} changed the document"
        );
        assert_eq!(s.revision(), revision, "{what}");
    }
    // A file over the bound is refused before it is read; a relative path,
    // a missing file and a missing page are refused too.
    let dir = tempfile::tempdir().unwrap();
    let big = dir.path().join("big.svg");
    std::fs::File::create(&big)
        .unwrap()
        .set_len(MAX_SVG_BYTES as u64 + 1)
        .unwrap();
    let file = |p: &std::path::Path| SvgImportSpec {
        path: p.to_string_lossy().into_owned(),
        ..spec([0.0, 0.0])
    };
    let (path, code, message) = refusal(s.import_svg(&page, file(&big)));
    assert_eq!(
        (path.as_str(), code.as_str()),
        ("/path", "range"),
        "{message}"
    );
    let (path, code, _) = refusal(s.import_svg(&page, file(std::path::Path::new("icon.svg"))));
    assert_eq!((path.as_str(), code.as_str()), ("/path", "range"));
    let (path, code, _) = refusal(s.import_svg(&page, file(&dir.path().join("missing.svg"))));
    assert_eq!((path.as_str(), code.as_str()), ("/path", "io"));
    let (path, code, _) =
        refusal(s.import_svg_bytes(&page, "icon.svg", ICON.as_bytes(), spec([f64::NAN, 0.0])));
    assert_eq!((path.as_str(), code.as_str()), ("/at_pt", "range"));
    let (path, _, _) = refusal(s.import_svg_bytes(
        &page,
        "icon.svg",
        ICON.as_bytes(),
        SvgImportSpec {
            name: Some(" ".into()),
            ..spec([0.0, 0.0])
        },
    ));
    assert_eq!(path, "/name");
    let good = dir.path().join("icon.svg");
    std::fs::write(&good, ICON).unwrap();
    assert!(matches!(
        s.import_svg("00000000-0000-0000-0000-000000000000", file(&good)),
        Err(SessionError::PageNotFound(_))
    ));
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.revision(), revision);
}

/// A FIFO at `path`: opening it to read blocks until a writer opens it, so
/// an import that tried to read it would never finish.
fn fifo(path: &std::path::Path) {
    let status = std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn external_references_are_reported_and_never_read() {
    let dir = tempfile::tempdir().unwrap();
    let sentinel = dir.path().join("sentinel");
    fifo(&sentinel);
    let url = format!("file://{}", sentinel.display());
    let svg = format!(
        r##"<?xml version="1.0"?>
<!DOCTYPE svg [
  <!ENTITY ext SYSTEM "{url}">
]>
<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"
     width="100" height="100">
  <style>@import url("{url}"); path {{ fill: #336699; }}</style>
  <image href="http://example.com/photo.png" x="0" y="0" width="10" height="10"/>
  <image xlink:href="{url}" x="10" y="0" width="10" height="10"/>
  <use href="{url}#shape"/>
  <path d="M 0 0 L 50 50" stroke="#000" fill="url({url}#grad)"/>
</svg>
"##
    );
    let (tx, rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let (mut s, page) = session();
        let result = s.import_svg_bytes(&page, "refs.svg", svg.as_bytes(), spec([0.0, 0.0]));
        tx.send(()).unwrap();
        result
    });
    rx.recv_timeout(Duration::from_secs(120))
        .expect("the import blocked: it opened the sentinel FIFO to read it");
    let report = worker.join().unwrap().unwrap().report;
    let hrefs: Vec<(&str, &str, &str)> = report
        .external_refs
        .iter()
        .map(|r| (r.tag.as_str(), r.attribute.as_str(), r.href.as_str()))
        .collect();
    let shape = format!("{url}#shape");
    let grad = format!("{url}#grad");
    for expected in [
        ("!ENTITY", "ext", url.as_str()),
        ("style", "style", url.as_str()),
        ("image", "href", "http://example.com/photo.png"),
        ("image", "href", url.as_str()),
        ("use", "href", shape.as_str()),
        ("path", "fill", grad.as_str()),
    ] {
        assert!(hrefs.contains(&expected), "{expected:?} not in {hrefs:?}");
    }
    // Linked images are never read. Only the path is imported.
    let images: Vec<_> = report
        .unsupported
        .iter()
        .filter(|e| e.code == "image")
        .collect();
    assert_eq!(images.len(), 2);
    assert!(images.iter().all(|e| e.message.contains("unresolved")));
    assert_eq!(report.art_nodes, 2);
}

#[test]
fn filters_and_active_content_are_reported_but_text_stays_editable() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
  <defs>
    <filter id="soft"><feGaussianBlur stdDeviation="2"/><feOffset dx="1" dy="1"/></filter>
  </defs>
  <script>alert(1)</script>
  <g id="shadowed" filter="url(#soft)">
    <rect x="10" y="10" width="20" height="20" fill="#cc3333"/>
  </g>
  <foreignObject x="0" y="0" width="10" height="10"><div xmlns="http://www.w3.org/1999/xhtml">x</div></foreignObject>
  <text id="title" x="10" y="90" font-size="20">Title</text>
  <path id="clicky" d="M 0 0 L 10 10" stroke="#000" onclick="alert(2)"/>
</svg>"##;
    let (mut s, page) = session();
    let report = import(&mut s, &page, svg).report;
    let codes: Vec<(&str, &str, SvgStatus)> = report
        .unsupported
        .iter()
        .map(|e| (e.tag.as_str(), e.code.as_str(), e.status))
        .collect();
    for expected in [
        ("script", "script", SvgStatus::Skipped),
        ("foreignObject", "foreign_object", SvgStatus::Skipped),
        ("path", "event_handler", SvgStatus::Skipped),
        ("filter", "filter", SvgStatus::Skipped),
    ] {
        assert!(codes.contains(&expected), "{expected:?} not in {codes:?}");
    }
    let filter = report
        .unsupported
        .iter()
        .find(|e| e.code == "filter")
        .unwrap();
    assert_eq!(filter.svg_id.as_deref(), Some("soft"));
    assert!(
        filter.message.contains("feGaussianBlur, feOffset"),
        "{}",
        filter.message
    );
    let text = report.supported.iter().find(|e| e.code == "text").unwrap();
    assert_eq!(text.svg_id.as_deref(), Some("title"));
    // The filtered group is imported unfiltered and says so.
    let group = report
        .supported
        .iter()
        .find(|e| e.svg_id.as_deref() == Some("shadowed"))
        .unwrap();
    assert_eq!(group.status, SvgStatus::Partial);
    // So is a path whose own filter is left out.
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
  <filter id="soft"><feGaussianBlur stdDeviation="2"/></filter>
  <path id="blurred" d="M 10 10 L 90 10 L 50 90 Z" fill="#333" filter="url(#soft)"/>
</svg>"##;
    let blurred = import(&mut s, &page, svg).report;
    let path = &blurred.supported[0];
    assert_eq!(path.svg_id.as_deref(), Some("blurred"));
    assert_eq!(path.status, SvgStatus::Partial);
    assert!(path.message.contains("feGaussianBlur"), "{}", path.message);
    assert_eq!(report.art_nodes, 5);
    let records = s.art_list(Some(&page)).unwrap();
    assert!(
        matches!(&record_named(&records, "title").node.kind, ArtKind::Text { content, .. } if content == "Title")
    );
}

#[test]
fn gradients_draw_in_their_average_colour_and_are_partial() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
  <linearGradient id="fade"><stop offset="0" stop-color="#000000"/><stop offset="1" stop-color="#ffffff"/></linearGradient>
  <rect id="a" width="50" height="50" fill="url(#fade)"/>
  <rect id="b" x="50" width="50" height="50" fill="url(#fade)"/>
</svg>"##;
    let (mut s, page) = session();
    let report = import(&mut s, &page, svg).report;
    let gradients: Vec<_> = report
        .unsupported
        .iter()
        .filter(|e| e.code == "gradient")
        .collect();
    assert_eq!(gradients.len(), 1, "listed once: {gradients:?}");
    assert_eq!(gradients[0].status, SvgStatus::Partial);
    assert_eq!(gradients[0].owner.as_deref(), Some("#877"));
    let a = report
        .supported
        .iter()
        .find(|e| e.svg_id.as_deref() == Some("a"))
        .unwrap();
    assert_eq!(a.status, SvgStatus::Partial);
    let records = s.art_list(Some(&page)).unwrap();
    let fill = &record_named(&records, "a").node.appearance.slots()[0];
    assert_eq!(
        fill.paint,
        carto_core::art::Paint::solid(Color::rgb(128, 128, 128))
    );
}

#[test]
fn a_single_shape_clips_and_multiple_shapes_form_an_editable_union() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
  <clipPath id="round"><circle cx="50" cy="50" r="40"/></clipPath>
  <clipPath id="two"><rect width="10" height="10"/><rect x="20" width="10" height="10"/></clipPath>
  <g id="clipped" clip-path="url(#round)">
    <rect width="100" height="100" fill="#cc3333"/>
    <rect y="50" width="100" height="50" fill="#336699"/>
  </g>
  <g id="twice" clip-path="url(#two)"><rect width="100" height="100" fill="#000"/></g>
</svg>"##;
    let (mut s, page) = session();
    let result = import(&mut s, &page, svg);
    let records = s.art_list(Some(&page)).unwrap();
    let clipped = record_named(&records, "clipped");
    let ArtKind::Group { children, clip, .. } = &clipped.node.kind else {
        panic!("not a group")
    };
    let by = clip.expect("a clipping group");
    assert_eq!(children.last().unwrap().id, by);
    // The group's bounds are the circle's: (10, 10)–(90, 90) px.
    assert!(
        near(clipped.bounds_pt, [107.5, 207.5, 167.5, 267.5]),
        "{:?}",
        clipped.bounds_pt
    );
    let entry = result
        .report
        .supported
        .iter()
        .find(|e| e.svg_id.as_deref() == Some("clipped"))
        .unwrap();
    assert_eq!(entry.code, "clipping_group");
    let two = result
        .report
        .supported
        .iter()
        .find(|e| e.code == "clip_path")
        .unwrap();
    assert_eq!(two.svg_id.as_deref(), Some("two"));
    let twice = record_named(&records, "twice");
    let ArtKind::Group {
        children,
        mask: Some(mask),
        ..
    } = &twice.node.kind
    else {
        panic!("missing mask")
    };
    assert_eq!(mask.kind, carto_core::art::MaskKind::Alpha);
    assert!(children.iter().any(|n| n.id == mask.by
        && matches!(&n.kind, ArtKind::Group {children,..} if children.len() == 2)));
}

#[test]
fn the_preview_reports_without_inserting() {
    let (s, _page) = session();
    let before = s.project_json().unwrap();
    let report = s
        .svg_import_preview_bytes("icon.svg", ICON.as_bytes())
        .unwrap();
    assert_eq!(report.art_nodes, 6);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("icon.svg");
    std::fs::write(&file, ICON).unwrap();
    let read = s.svg_import_preview(file.to_str().unwrap()).unwrap();
    assert_eq!(read, report);
    assert_eq!(s.project_json().unwrap(), before);
}

const POSTER: &[u8] = include_bytes!("fixtures/poster.svg");

#[test]
fn spans_keep_utf8_positions_and_report_substitution_and_mixed_path_styles() {
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="160">
      <defs><path id="road" d="M0 110H280"/></defs>
      <text id="title" x="10" y="30" font-family="CartoMissingFamily" font-size="20">Café <tspan font-family="Helvetica" fill="#0093aa" font-weight="700" font-style="italic">Lake</tspan></text>
      <text id="stream" font-family="Helvetica" font-size="14"><textPath href="#road" startOffset="8">Birch <tspan font-weight="700">Creek</tspan></textPath></text>
    </svg>"##;
    let (mut s, page) = session();
    let result = import(&mut s, &page, svg);
    let records = s.art_list(Some(&page)).unwrap();
    let ArtKind::Text {
        content,
        font,
        anchor,
        runs,
        ..
    } = &record_named(&records, "title").node.kind
    else {
        panic!("missing editable title")
    };
    assert_eq!(content, "Café Lake");
    assert_eq!(font.family, "CartoMissingFamily");
    assert_eq!(*anchor, [10., 30.]);
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].range, [6, 10]);
    assert_eq!(runs[0].props.font.as_deref(), Some("Helvetica"));
    assert_eq!(runs[0].props.weight, Some(700));
    assert_eq!(runs[0].props.italic, Some(true));
    assert_eq!(runs[0].props.fill, Some(Color::rgb(0, 147, 170).into()));
    assert!(
        result
            .report
            .unsupported
            .iter()
            .any(|e| e.code == "missing_font" && e.message.contains("CartoMissingFamily"))
    );
    assert!(
        result
            .report
            .unsupported
            .iter()
            .any(|e| e.svg_id.as_deref() == Some("stream") && e.message.contains("Mixed runs"))
    );
}

fn poster_semantics(s: &Session, page: &str) {
    use carto_core::art::{MaskKind, TextFrame};
    let records = s.art_list(Some(page)).unwrap();
    let mut title = false;
    let mut path_text = false;
    let mut masks = Vec::new();
    let mut patterns = 0;
    let mut images = 0;
    for record in &records {
        let node = &record.node;
        match &node.kind {
            ArtKind::Text {
                content,
                font,
                frame: TextFrame::Point,
                ..
            } if content == "Lake Atlas" => {
                assert_eq!(font.family, "Helvetica");
                assert!((font.size_pt - 18.).abs() < 0.01);
                title = true;
            }
            ArtKind::Text {
                content,
                frame: TextFrame::OnPath { path, offset },
                ..
            } if content == "Birch Creek" => {
                assert!((*offset - 8.).abs() < 0.01);
                assert!(
                    records
                        .iter()
                        .any(|r| r.node.id == *path && matches!(r.node.kind, ArtKind::Path { .. }))
                );
                path_text = true;
            }
            ArtKind::Group {
                mask: Some(mask),
                children,
                ..
            } => {
                assert!(children.iter().any(|n| n.id == mask.by));
                masks.push(mask.kind);
            }
            ArtKind::Image {
                asset,
                sha256,
                link,
                ..
            } => {
                assert!(link.is_none());
                assert_eq!(&sha256_hex(&s.asset_data(asset).unwrap()), sha256);
                images += 1;
            }
            _ => {}
        }
        for pattern in node.appearance.paints().filter_map(|p| p.pattern()) {
            assert!(s.asset_data(&pattern.asset).is_ok());
            assert!((pattern.scale - 1.).abs() < 0.01);
            patterns += 1;
        }
    }
    assert!(title && path_text, "editable point and path text");
    assert_eq!(masks, [MaskKind::Luminance, MaskKind::Alpha]);
    assert_eq!((patterns, images), (1, 1));
}

#[test]
fn poster_survives_svg_export_and_reimport_as_editable_artwork() {
    let (mut s, page) = session();
    let result = s
        .import_svg_bytes(&page, "poster.svg", POSTER, spec([0., 0.]))
        .unwrap();
    assert!(
        result.report.unsupported.is_empty(),
        "{:?}",
        result.report.unsupported
    );
    poster_semantics(&s, &page);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("poster.svg");
    let options = PageExportOptions {
        format: PageExportFormat::Svg,
        svg_unit: SvgUnit::Pt,
        ..PageExportOptions::default()
    };
    s.export_page(&page, &file, &options, JobRequest::default(), &mut |_| true)
        .unwrap();
    let (mut destination, target) = session();
    let bytes = std::fs::read(file).unwrap();
    let result = destination
        .import_svg_bytes(&target, "self.svg", &bytes, spec([0., 0.]))
        .unwrap();
    assert!(result.report.external_refs.is_empty());
    poster_semantics(&destination, &target);
}

#[test]
fn preview_refusal_save_undo_and_redo_keep_asset_ownership_atomic() {
    let (mut s, page) = session();
    let prepared = PreparedSvg::from_bytes("poster.svg", POSTER, &spec([0., 0.])).unwrap();
    assert_eq!(prepared.assets.len(), 2);
    assert!(s.list_assets().is_empty());
    let tile = prepared
        .assets
        .keys()
        .find(|name| name.ends_with(".svg"))
        .unwrap()
        .clone();
    let before = s.project_json().unwrap();
    let mut invalid = prepared.clone();
    invalid.node.transform[3] = 0.; // Singular transform fails after asset staging.
    assert!(s.insert_svg(&page, invalid).is_err());
    assert!(s.list_assets().is_empty());
    assert_eq!(s.project_json().unwrap(), before);
    // A package collision appeared after preview. Never replace its bytes.
    s.set_assets(vec![(tile.clone(), b"original".to_vec())])
        .unwrap();
    s.insert_svg(&page, prepared).unwrap();
    assert_eq!(s.asset_data(&tile).unwrap(), b"original");
    assert_eq!(s.assets.for_package(&s.project).len(), 3);
    poster_semantics(&s, &page);
    let dir = tempfile::tempdir().unwrap();
    let package = dir.path().join("poster.bcarto");
    s.save_package(&package).unwrap();
    let reopened = Session::open_package(&package).unwrap();
    poster_semantics(&reopened, &page);
    s.undo().unwrap();
    assert!(s.art_list(None).unwrap().is_empty());
    assert_eq!(s.assets.for_package(&s.project).len(), 1);
    s.save_package(&package).unwrap();
    let undone = Session::open_package(&package).unwrap();
    assert_eq!(undone.list_assets().len(), 1);
    assert_eq!(undone.asset_data(&tile).unwrap(), b"original");
    s.redo().unwrap();
    poster_semantics(&s, &page);
    // A nearly full package must reject both staged assets together.
    let (mut full, page) = session();
    full.set_assets(vec![(
        "full.bin".into(),
        vec![0; crate::package_io::MAX_SMALL_ASSETS as usize],
    )])
    .unwrap();
    let before = full.project_json().unwrap();
    assert!(
        full.import_svg_bytes(&page, "poster.svg", POSTER, spec([0., 0.]))
            .is_err()
    );
    assert_eq!(full.list_assets().len(), 1);
    assert_eq!(full.project_json().unwrap(), before);
}

#[test]
fn foreign_image_payloads_are_inert_and_repeated_text_is_bounded() {
    let (s, _) = session();
    let input = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
        <image href="data:image/svg+xml,%3Csvg%3E%3Cscript%3Ebad%3C/script%3E%3C/svg%3E" width="1" height="1"/>
        <image href="data:image/png;base64,AAAA" width="10" height="10"/>
        <image href="file:///tmp/never-read.jpg" width="1" height="1"/>
    </svg>"#;
    let report = s.svg_import_preview_bytes("foreign.svg", input).unwrap();
    assert_eq!(report.art_nodes, 1);
    assert_eq!(
        report
            .unsupported
            .iter()
            .filter(|e| e.code == "image")
            .count(),
        3
    );
    assert_eq!(report.external_refs.len(), 1);
    let repeated = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg"><defs><text id="txt">{}</text></defs>{}</svg>"##,
        "hello ".repeat(1000),
        r##"<use href="#txt"/>"##.repeat(100)
    );
    assert_eq!(
        refusal(s.svg_import_preview_bytes("repeat.svg", repeated.as_bytes())).1,
        "range"
    );
}

/// The page transform of every node on a page, by id.
fn page_transforms(s: &Session, page: &str) -> std::collections::HashMap<ArtId, [f64; 6]> {
    fn walk(
        nodes: &[ArtNode],
        parent: &[f64; 6],
        out: &mut std::collections::HashMap<ArtId, [f64; 6]>,
    ) {
        for n in nodes {
            let t = compose(parent, &n.transform);
            out.insert(n.id, t);
            if let ArtKind::Group { children, .. } = &n.kind {
                walk(children, &t, out);
            }
        }
    }
    let id = s.existing_page(page).unwrap();
    let mut out = std::collections::HashMap::new();
    walk(&s.project.page(id).unwrap().items, &IDENTITY, &mut out);
    out
}

fn apply(t: &[f64; 6], p: [f64; 2]) -> [f64; 2] {
    [
        t[0] * p[0] + t[2] * p[1] + t[4],
        t[1] * p[0] + t[3] * p[1] + t[5],
    ]
}

/// What a path draws on the page, for comparing: its anchors and handles
/// through its page transform, its page bounds, its fill rule and its
/// stroke's width on the page.
#[derive(Debug)]
struct Drawn {
    points: Vec<[f64; 2]>,
    bounds: [f64; 4],
    fill_rule: FillRule,
    stroke_pt: Option<f64>,
    filled: bool,
}

fn drawn(s: &Session, page: &str) -> Vec<Drawn> {
    let transforms = page_transforms(s, page);
    s.art_list(Some(page))
        .unwrap()
        .into_iter()
        .filter_map(|r| {
            let t = transforms[&r.node.id];
            let (subpaths, fill_rule) = match &r.node.kind {
                ArtKind::Path {
                    subpaths,
                    fill_rule,
                } => (subpaths.clone(), *fill_rule),
                ArtKind::Rect { .. } => {
                    // A rectangle's outline, as its path would be.
                    let b = r.node.kind.local_bounds();
                    let d = format!(
                        "M {} {} L {} {} L {} {} L {} {} Z",
                        b[0], b[1], b[2], b[1], b[2], b[3], b[0], b[3]
                    );
                    (
                        carto_core::art::path::parse_svg_d(&d).unwrap(),
                        FillRule::Nonzero,
                    )
                }
                _ => return None,
            };
            let mut points = Vec::new();
            for sp in &subpaths {
                for n in &sp.nodes {
                    points.push(apply(&t, n.p));
                    points.push(apply(&t, n.in_point()));
                    points.push(apply(&t, n.out_point()));
                }
            }
            let scale = (t[0] * t[3] - t[1] * t[2]).abs().sqrt();
            let slots = r.node.appearance.slots();
            let stroke_pt = slots.iter().find_map(|slot| match slot.kind {
                SlotKind::Stroke { width_pt, .. } => Some(width_pt * scale),
                _ => None,
            });
            Some(Drawn {
                points,
                bounds: r.bounds_pt,
                fill_rule,
                stroke_pt,
                filled: slots.iter().any(|slot| slot.kind.is_fill()),
            })
        })
        .collect()
}

#[test]
fn a_page_exported_as_svg_imports_back_with_the_same_geometry() {
    let (mut s, page) = session();
    // A path of cubic arcs with a fill, a 2 pt stroke and the even-odd rule.
    s.add_path(
        &page,
        PathSpec {
            name: Some("Lens".into()),
            subpaths: None,
            svg_d: Some(
                "M 0 30 C 0 13.43 22.39 0 50 0 C 77.61 0 100 13.43 100 30 \
                 C 100 46.57 77.61 60 50 60 C 22.39 60 0 46.57 0 30 Z \
                 M 30 20 L 70 20 L 70 40 L 30 40 Z"
                    .into(),
            ),
            at_pt: Some([60.0, 80.0]),
            fill_rule: Some(FillRule::Evenodd),
            fill: Some(Color::rgb(0xcc, 0x33, 0x33).into()),
            stroke: Some(Color::BLACK.into()),
            stroke_width_pt: Some(2.0),
            index: None,
        },
    )
    .unwrap();
    let rect = |s: &mut Session, x: f64, color: Color, stroke: Option<f64>| {
        s.add_rect(
            &page,
            RectSpec {
                name: None,
                at_pt: [x, 300.0],
                size_pt: [80.0, 40.0],
                corner_pt: None,
                fill: Some(color.into()),
                stroke: stroke.map(|_| Color::BLACK.into()),
                stroke_width_pt: stroke,
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string()
    };
    rect(&mut s, 60.0, Color::rgb(0x33, 0x66, 0x99), Some(1.5));
    // A group, moved and scaled, of a rectangle and an open path.
    let inner = rect(&mut s, 200.0, Color::rgb(0x66, 0x99, 0x33), Some(0.5));
    let line = s
        .add_path(
            &page,
            PathSpec {
                name: Some("Line".into()),
                subpaths: None,
                svg_d: Some("M 200 360 C 240 400 280 320 320 360".into()),
                at_pt: None,
                fill_rule: None,
                fill: None,
                stroke: Some(Color::BLACK.into()),
                stroke_width_pt: Some(3.0),
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    let group = s
        .art_group(&[inner, line], None)
        .unwrap()
        .node
        .id
        .to_string();
    s.art_transform(crate::TransformRequest {
        art_ids: vec![group],
        op: crate::TransformOp::Scale {
            sx: 1.5,
            sy: 1.5,
            keep_stroke_width: false,
        },
        origin_pt: Some([200.0, 300.0]),
    })
    .unwrap();
    let original = drawn(&s, &page);
    assert_eq!(original.len(), 4);

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("page.svg");
    let options = PageExportOptions {
        format: PageExportFormat::Svg,
        svg_unit: SvgUnit::Pt,
        ..PageExportOptions::default()
    };
    let Started::New(_) = s
        .export_page(&page, &file, &options, JobRequest::default(), &mut |_| true)
        .unwrap()
    else {
        panic!("existing job");
    };
    let (mut t, target) = session();
    t.import_svg(
        &target,
        SvgImportSpec {
            path: file.to_string_lossy().into_owned(),
            at_pt: None,
            name: None,
            index: None,
        },
    )
    .unwrap();
    let imported = drawn(&t, &target);
    // Each original path is drawn by the imported paths with its anchors
    // and handles: one path, or a fill path and a stroke path.
    for o in &original {
        let matching: Vec<&Drawn> = imported
            .iter()
            .filter(|i| {
                i.points.len() == o.points.len()
                    && tolerance::points(&o.points, &i.points, Geometry::Analytic).passed()
            })
            .collect();
        assert!(
            !matching.is_empty(),
            "nothing imported draws {o:?}: {imported:#?}"
        );
        for i in &matching {
            tolerance::points(&o.points, &i.points, Geometry::Analytic)
                .assert("anchors and handles");
            tolerance::bounds(o.bounds, i.bounds, Geometry::Analytic).assert("page bounds");
            if i.filled {
                assert_eq!(i.fill_rule, o.fill_rule);
            }
        }
        assert_eq!(matching.iter().any(|i| i.filled), o.filled);
        let stroke = matching.iter().find_map(|i| i.stroke_pt);
        match (o.stroke_pt, stroke) {
            (Some(a), Some(b)) => assert!((a - b).abs() <= 0.01, "stroke {a} pt vs {b} pt"),
            (a, b) => assert_eq!(a.is_some(), b.is_some(), "stroke {a:?} vs {b:?}"),
        }
    }
}

#[test]
fn an_external_entity_is_reported_by_its_system_literal() {
    let svg = r##"<?xml version="1.0"?>
<!DOCTYPE svg [
  <!ENTITY pub PUBLIC "-//W3C//ENTITIES Sample//EN" "https://example.invalid/it's.ent">
  <!ENTITY pic SYSTEM 'pic.gif' NDATA gif>
  <!ENTITY ok "plain">
]>
<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><desc>&ok;</desc>
<path d="M0 0 L10 10" stroke="#000"/></svg>"##;
    let scanned = super::scan::scan(svg.as_bytes())
        .map_err(|r| r.message)
        .unwrap();
    let refs: Vec<(&str, &str)> = scanned
        .external_refs
        .iter()
        .map(|r| (r.attribute.as_str(), r.href.as_str()))
        .collect();
    assert_eq!(
        refs,
        [
            ("pub", "https://example.invalid/it's.ent"),
            ("pic", "pic.gif")
        ]
    );
    // An external DTD, as Illustrator writes it, and a style sheet linked
    // by a processing instruction are listed too, never read.
    let svg = r##"<?xml version="1.0"?>
<?xml-stylesheet type="text/css" href="https://example.invalid/style.css"?>
<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd">
<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">
<path d="M0 0 L10 10" stroke="#000"/></svg>"##;
    let scanned = super::scan::scan(svg.as_bytes())
        .map_err(|r| r.message)
        .unwrap();
    let refs: Vec<(&str, &str, Option<u32>)> = scanned
        .external_refs
        .iter()
        .map(|r| (r.tag.as_str(), r.href.as_str(), r.line))
        .collect();
    assert_eq!(
        refs,
        [
            (
                "!DOCTYPE",
                "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd",
                Some(3)
            ),
            (
                "?xml-stylesheet",
                "https://example.invalid/style.css",
                Some(2)
            ),
        ]
    );
}

/// The scan is linear in the file's size: a minified export of 50,000
/// paths on one line, a text of `&`s with no `;` after an entity
/// declaration, and 100,000 entity declarations each read in a bounded
/// time. Line numbers came from roxmltree's `text_pos_at`, which counts
/// from the start of the text for every element, and the reference scan
/// searched for a `;` from every `&`: each was quadratic, minutes for a
/// few megabytes. The bound is far above the linear scan's time in a
/// debug build and far below the quadratic one's.
#[test]
fn large_files_are_scanned_in_linear_time() {
    let bound = Duration::from_secs(20);
    let mut svg = String::from(
        "<?xml version=\"1.0\"?>\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"100\" \
         height=\"100\">",
    );
    for i in 0..50_000 {
        svg.push_str(&format!(
            "<path id=\"p{i}\" d=\"M{x} 0L{x} 1\" stroke=\"#000\"/>",
            x = i % 100
        ));
    }
    svg.push_str("</svg>\n<!-- after -->\n");
    let started = std::time::Instant::now();
    let scanned = super::scan::scan(svg.as_bytes())
        .map_err(|r| r.message)
        .unwrap();
    let took = started.elapsed();
    assert!(took < bound, "50,000 paths on one line took {took:?}");
    assert_eq!(scanned.sources.len(), 50_001);
    assert_eq!(scanned.sources["p0"].line, 2);
    assert_eq!(scanned.sources["p49999"].line, 2);

    let mut hostile = String::from(
        "<?xml version=\"1.0\"?>\n<!DOCTYPE svg [<!ENTITY a \"x\">]>\n\
         <svg xmlns=\"http://www.w3.org/2000/svg\"><desc>",
    );
    hostile.push_str(&"&".repeat(4 << 20));
    hostile.push_str("</desc></svg>");
    let started = std::time::Instant::now();
    let refused = super::scan::scan(hostile.as_bytes());
    let took = started.elapsed();
    assert!(took < bound, "4 MiB of '&' took {took:?}");
    assert_eq!(refused.err().map(|r| r.code), Some("format"));

    let mut declared = String::from("<?xml version=\"1.0\"?>\n<!DOCTYPE svg [\n");
    for i in 0..100_000 {
        declared.push_str(&format!("<!ENTITY e{i} SYSTEM \"x\">\n"));
    }
    declared.push_str("]>\n<svg xmlns=\"http://www.w3.org/2000/svg\"><desc/></svg>");
    let started = std::time::Instant::now();
    let scanned = super::scan::scan(declared.as_bytes())
        .map_err(|r| r.message)
        .unwrap();
    let took = started.elapsed();
    assert!(took < bound, "100,000 entity declarations took {took:?}");
    // The first declaration is on line 3; the list is truncated after it.
    assert_eq!(scanned.external_refs[0].line, Some(3));
    assert_eq!(scanned.external_refs[1].line, Some(4));
}
