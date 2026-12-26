//! Conformance for `export.page.run` (#840): through `invoke` it writes the
//! bytes `Session::export_page` writes, as one `export.page.run` job, reads
//! every argument it declares, is staged as a file overwrite, and reports a
//! missing page and bad arguments at their pointers.
use serde_json::{Value, json};

use carto_core::art::{PT_PER_MM, PageSize};

use crate::capabilities::conformance::{assert_reads_every_argument, invoke_approved};
use crate::invoke::{InvokeRequest, Outcome};
use crate::{
    Color, JobRequest, JobState, PageExportFormat, PageExportOptions, PageSpec, RectSpec, Session,
    Started, SvgUnit,
};

/// A session with an A4 page holding #837's rectangle: (session, page id).
fn session() -> (Session, String) {
    let mut s = Session::new("Export");
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: PageSize::A4.size_pt(false),
            margins_pt: None,
            bleed_pt: Some(3.0 * PT_PER_MM),
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    s.add_rect(
        &page,
        RectSpec {
            name: Some("Box".into()),
            at_pt: [20.0 * PT_PER_MM, 20.0 * PT_PER_MM],
            size_pt: [50.0 * PT_PER_MM, 30.0 * PT_PER_MM],
            corner_pt: None,
            fill: Some(Color::rgb(0xcc, 0x33, 0x33).into()),
            stroke: None,
            stroke_width_pt: None,
            index: None,
        },
    )
    .unwrap();
    (s, page)
}

fn successful(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}

#[test]
fn agent_page_export_approval_never_grants_network_access() {
    let (mut s, page) = session();
    s.add_tile_layer(crate::TileLayerSpec {
        name: "Remote".into(),
        url: "https://tiles.example/{z}/{x}/{y}.png".into(),
        min_zoom: 0,
        max_zoom: 19,
        tile_size: 256,
        subdomains: vec![],
        attribution: Some("Fixture".into()),
    })
    .unwrap();
    let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("page.pdf");
    let mut request = InvokeRequest::new(
        "export.page.run",
        json!({
            "page_id":page, "path":file, "format":"pdf"
        }),
    );
    let Outcome::NeedsApproval { approval_id, .. } =
        s.invoke_agent_controlled(&run, request.clone())
    else {
        panic!("a file approval must precede any source reads");
    };
    s.grant_agent_approval(&run, &approval_id).unwrap();
    request.approval_id = Some(approval_id);
    let outcome = s.invoke_agent_controlled(&run, request);
    assert!(outcome.to_json().contains("network_authority_required"));
    assert!(!file.exists());
}

#[test]
fn export_page_run_matches_session_and_reads_every_argument() {
    let (mut s, page) = session();
    let dir = tempfile::tempdir().unwrap();
    for (format, unit) in [("png", None), ("svg", Some("pt")), ("pdf", None)] {
        let invoked = dir.path().join(format!("invoked.{format}"));
        let mut args = json!({
            "page_id": page,
            "path": invoked.to_str().unwrap(),
            "format": format,
            "dpi": 72,
            "include_bleed": true,
        });
        if let Some(unit) = unit {
            args["size_attribute_unit"] = json!(unit);
        }
        // A file overwrite: the policy stages it for the user's approval.
        let staged = s.invoke(InvokeRequest::new("export.page.run", args.clone()));
        assert!(
            matches!(&staged, Outcome::NeedsApproval { .. }),
            "{}",
            staged.to_json()
        );
        assert!(!invoked.exists());
        let result = successful(invoke_approved(
            &mut s,
            InvokeRequest::new("export.page.run", args),
        ));
        assert_eq!(result["page_id"], json!(page));
        assert_eq!(result["format"], json!(format));
        assert_eq!(result["include_bleed"], json!(true));
        let job = s.job_record(result["job_id"].as_str().unwrap()).unwrap();
        assert_eq!(job.state, JobState::Completed);
        assert_eq!(job.operation_id.as_deref(), Some("export.page.run"));
        // The bytes the direct call writes.
        let direct = dir.path().join(format!("direct.{format}"));
        let options = PageExportOptions {
            format: PageExportFormat::from_path(&direct).unwrap(),
            dpi: 72.0,
            include_bleed: true,
            svg_unit: SvgUnit::Pt,
            fonts: crate::FontPolicy::Embed,
        };
        assert!(matches!(
            s.export_page(&page, &direct, &options, JobRequest::default(), &mut |_| {
                true
            })
            .unwrap(),
            Started::New(_)
        ));
        assert_eq!(
            std::fs::read(&invoked).unwrap(),
            std::fs::read(&direct).unwrap(),
            "{format}"
        );
    }
    // An export is no document edit: the last undo step is still the rect.
    assert_eq!(s.undo_label(), Some("Add rectangle “Box”"));
    let path = dir.path().join("every.svg");
    let args = json!({
        "page_id": page,
        "path": path.to_str().unwrap(),
        "format": "svg",
        "dpi": 300,
        "include_bleed": false,
        "size_attribute_unit": "mm",
        "pdfx": "none",
        "output_intent": "asset:press.icc",
        "fonts": "embed",
    });
    // The helper approves the staged call, as the host's sheet does. An
    // output intent without PDF/X (#899) is refused once every argument is
    // read; page_export::pdfx_tests writes PDF/X with them.
    assert_reads_every_argument(&mut s, "export.page.run", args);
    assert!(!path.exists());
}

#[test]
fn export_page_run_refuses_a_missing_page_and_bad_arguments() {
    let (mut s, page) = session();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.png");
    let call = |s: &mut Session, args: Value| {
        invoke_approved(s, InvokeRequest::new("export.page.run", args))
    };
    let problem = |outcome: Outcome| match outcome {
        Outcome::ValidationError { errors } => (errors[0].path.clone(), errors[0].code.clone()),
        other => panic!("{}", other.to_json()),
    };
    let missing = carto_core::art::PageId::new().to_string();
    assert_eq!(
        problem(call(
            &mut s,
            json!({"page_id": missing, "path": path.to_str().unwrap(), "format": "png"})
        )),
        ("/page_id".into(), "missing_target".into())
    );
    assert_eq!(
        problem(call(
            &mut s,
            json!({"page_id": page, "path": path.to_str().unwrap(), "format": "png", "dpi": 0})
        )),
        ("/dpi".into(), "range".into())
    );
    assert_eq!(
        problem(call(
            &mut s,
            json!({"page_id": page, "path": "relative.png", "format": "png"})
        )),
        ("/path".into(), "destination".into())
    );
    assert_eq!(
        problem(call(
            &mut s,
            json!({"page_id": page, "path": path.to_str().unwrap(), "format": "png",
                   "size_attribute_unit": "mm"})
        )),
        ("/size_attribute_unit".into(), "format".into())
    );
    assert_eq!(
        problem(call(
            &mut s,
            json!({"page_id": page, "path": path.to_str().unwrap(), "format": "gif"})
        ))
        .0,
        "/format"
    );
    let pdf = dir.path().join("p.pdf");
    assert_eq!(
        problem(call(
            &mut s,
            json!({"page_id": page, "path": pdf.to_str().unwrap(), "format": "pdf",
                   "size_attribute_unit": "pt"})
        )),
        ("/size_attribute_unit".into(), "format".into())
    );
    // The font policy is PDF's: a PNG takes only the default.
    assert_eq!(
        problem(call(
            &mut s,
            json!({"page_id": page, "path": path.to_str().unwrap(), "format": "png",
                   "fonts": "outline_all"})
        )),
        ("/fonts".into(), "format".into())
    );
    assert_eq!(
        problem(call(
            &mut s,
            json!({"page_id": page, "path": pdf.to_str().unwrap(), "format": "pdf",
                   "fonts": "outline"})
        ))
        .0,
        "/fonts"
    );
    // Text is written (#857); a font whose licence forbids embedding is
    // refused before any job, naming it and the remedy (#862).
    let restricted = s
        .add_text(
            &page,
            crate::TextSpec {
                name: Some("Title".into()),
                at_pt: [30.0 * PT_PER_MM, 25.0 * PT_PER_MM],
                content: "Larkspur Range".into(),
                font: carto_core::art::FontSpec::new("Ayuthaya", 48.0),
                align: None,
                tracking_pt: None,
                fill: None,
                index: None,
                frame: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string();
    if s.text_get(&restricted).unwrap().layout.substituted {
        eprintln!(
            "skipped the font refusal in export_page_run_refuses_a_missing_page_and_bad_arguments: Ayuthaya is not installed"
        );
        return;
    }
    let jobs = s.jobs().list().len();
    match call(
        &mut s,
        json!({"page_id": page, "path": pdf.to_str().unwrap(), "format": "pdf"}),
    ) {
        Outcome::ValidationError { errors } => {
            assert_eq!(
                (errors[0].path.as_str(), errors[0].code.as_str()),
                ("/format", "font_not_embeddable")
            );
            assert!(
                errors[0].message.contains("“Ayuthaya” cannot be embedded")
                    && errors[0].message.ends_with(
                        "export with --fonts outline or outline the text (art.text_outline.add)"
                    ),
                "{}",
                errors[0].message
            );
        }
        other => panic!("{}", other.to_json()),
    }
    assert_eq!(
        s.jobs().list().len(),
        jobs,
        "a refused export registers no job"
    );
    assert!(!pdf.exists());
    assert!(!path.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    // Outlined, the same page exports, with no font in the file (#862).
    let result = successful(call(
        &mut s,
        json!({"page_id": page, "path": pdf.to_str().unwrap(), "format": "pdf",
               "fonts": "outline_all"}),
    ));
    assert_eq!(result["format"], "pdf");
    let bytes = std::fs::read(&pdf).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("/FontFile"));
}

/// The A4 page of [`session`] and an A5 landscape page after it: (session,
/// [A4 id, A5 id]).
fn two_pages() -> (Session, [String; 2]) {
    let (mut s, a4) = session();
    let a5 = s
        .add_page(PageSpec {
            name: Some("Back".into()),
            size_pt: PageSize::A5.size_pt(true),
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    (s, [a4, a5])
}

/// `export.pages.run` (#863): through `invoke` it writes the bytes
/// `Session::export_pages` writes, as one `export.pages.run` job staged
/// for approval as a file overwrite; every page when `page_ids` is absent,
/// those listed in their order otherwise; and it reads every argument.
#[test]
fn export_pages_run_matches_session_and_reads_every_argument() {
    let (mut s, [a4, a5]) = two_pages();
    let dir = tempfile::tempdir().unwrap();
    let invoked = dir.path().join("invoked.pdf");
    let args = json!({"path": invoked.to_str().unwrap(), "include_bleed": true});
    let staged = s.invoke(InvokeRequest::new("export.pages.run", args.clone()));
    assert!(
        matches!(&staged, Outcome::NeedsApproval { .. }),
        "{}",
        staged.to_json()
    );
    assert!(!invoked.exists());
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("export.pages.run", args),
    ));
    assert_eq!(result["format"], json!("pdf"));
    assert_eq!(result["include_bleed"], json!(true));
    let ids: Vec<&str> = (result["pages"].as_array().unwrap().iter())
        .map(|p| p["page_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, [a4.as_str(), a5.as_str()]);
    assert_eq!(result["pages"][1]["name"], json!("Back"));
    let job = s.job_record(result["job_id"].as_str().unwrap()).unwrap();
    assert_eq!(job.state, JobState::Completed);
    assert_eq!(job.operation_id.as_deref(), Some("export.pages.run"));
    // The bytes the direct call writes.
    let direct = dir.path().join("direct.pdf");
    assert!(matches!(
        s.export_pages(
            None,
            &direct,
            &crate::PagesExportOptions {
                include_bleed: true,
                ..Default::default()
            },
            JobRequest::default(),
            &mut |_| true
        )
        .unwrap(),
        Started::New(_)
    ));
    assert_eq!(
        std::fs::read(&invoked).unwrap(),
        std::fs::read(&direct).unwrap()
    );
    // An export is no document edit.
    assert_eq!(s.undo_label(), Some("Add page “Back”"));
    let path = dir.path().join("every.pdf");
    // PDF/X-4 (#899) to an RGB press: the pages hold sRGB alone.
    let mut press = carto_render::pdf::srgb_icc().to_vec();
    press[12..16].copy_from_slice(b"prtr");
    s.add_asset("rgb-press.icc", press).unwrap();
    let args = json!({
        "path": path.to_str().unwrap(),
        "page_ids": [a5, a4],
        "include_bleed": false,
        "dpi": 600,
        "pdfx": "x4",
        "output_intent": "asset:rgb-press.icc",
        "fonts": "outline_all",
    });
    assert_reads_every_argument(&mut s, "export.pages.run", args);
    assert!(path.exists());
}

/// A page that does not exist is `missing_target` at its place in
/// `page_ids`; an empty list or a page listed twice is `range` at
/// `/page_ids`; a relative path or one that is not a PDF is refused at
/// `/path`; nothing is written and no job registered.
#[test]
fn export_pages_run_refuses_missing_pages_and_bad_arguments() {
    let (mut s, [a4, _]) = two_pages();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.pdf");
    let call = |s: &mut Session, args: Value| {
        invoke_approved(s, InvokeRequest::new("export.pages.run", args))
    };
    let problem = |outcome: Outcome| match outcome {
        Outcome::ValidationError { errors } => (errors[0].path.clone(), errors[0].code.clone()),
        other => panic!("{}", other.to_json()),
    };
    let jobs = s.jobs().list().len();
    let missing = carto_core::art::PageId::new().to_string();
    let p = path.to_str().unwrap();
    assert_eq!(
        problem(call(&mut s, json!({"path": p, "page_ids": [a4, missing]}))),
        ("/page_ids/1".into(), "missing_target".into())
    );
    assert_eq!(
        problem(call(&mut s, json!({"path": p, "page_ids": []}))),
        ("/page_ids".into(), "range".into())
    );
    assert_eq!(
        problem(call(&mut s, json!({"path": p, "page_ids": [a4, a4]}))),
        ("/page_ids".into(), "range".into())
    );
    assert_eq!(
        problem(call(&mut s, json!({"path": "relative.pdf"}))),
        ("/path".into(), "destination".into())
    );
    let png = dir.path().join("p.png");
    assert_eq!(
        problem(call(&mut s, json!({"path": png.to_str().unwrap()}))),
        ("/path".into(), "format".into())
    );
    assert_eq!(
        s.jobs().list().len(),
        jobs,
        "a refused export registers no job"
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
