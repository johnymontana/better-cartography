//! PDF/X-4 page exports (#899): the session resolves the output intent
//! (the working CMYK profile, or `output_intent`) before any job or file,
//! writes a file that meets the internal checklist
//! (`carto_testkit::pdfx`), reports what it was written to, and refuses an
//! incompatible preset with nothing written; `export.page.run` and
//! `export.pages.run` read `pdfx` and `output_intent`.
//!
//! The CMYK press is macOS's "Generic CMYK Profile", read at run time and
//! never committed (D-1); the RGB press is the engine's sRGB made an output
//! ('prtr') profile. Tests that need the CMYK profile, or `qpdf` for the
//! checklist, print `skipped …` and pass where it is absent.

use std::path::Path;

use serde_json::{Value, json};

use carto_core::art::{FontSpec, PT_PER_MM, PageSize};
use carto_core::color::{ColorValue, PaintRef};

use crate::capabilities::conformance::{assert_reads_every_argument, invoke_approved};
use crate::invoke::{InvokeRequest, Outcome};
use crate::{
    Color, JobRequest, PageExportFormat, PageExportOptions, PageSpec, PagesExportOptions,
    PdfxRequest, PdfxStandard, RectSpec, Session, SessionError, Started, SwatchSpec, TextSpec,
};

fn generic_cmyk(test: &str) -> Option<Vec<u8>> {
    let path = "/System/Library/ColorSync/Profiles/Generic CMYK Profile.icc";
    let bytes = std::fs::read(path).ok();
    if bytes.is_none() {
        eprintln!("skipped {test}: no {path}");
    }
    bytes
}

/// The engine's sRGB as an output ('prtr') profile: an RGB press.
fn rgb_press() -> Vec<u8> {
    let mut bytes = carto_render::pdf::srgb_icc().to_vec();
    bytes[12..16].copy_from_slice(b"prtr");
    bytes
}

fn reflex_blue() -> ColorValue {
    ColorValue::spot(
        "Reflex Blue",
        100.0,
        ColorValue::cmyk(100.0, 73.0, 0.0, 2.0),
    )
}

fn rect(name: &str, at_mm: [f64; 2], fill: PaintRef) -> RectSpec {
    RectSpec {
        name: Some(name.into()),
        at_pt: at_mm.map(|v| v * PT_PER_MM),
        size_pt: [60.0 * PT_PER_MM, 40.0 * PT_PER_MM],
        corner_pt: None,
        fill: Some(fill),
        stroke: None,
        stroke_width_pt: None,
        index: None,
    }
}

/// An A4 page with 3 mm bleed: a process CMYK band, a translucent sRGB
/// rectangle, a title and, when `spot`, a Reflex Blue legend. `assets`
/// are added as they are named. (session, page id)
fn session(spot: bool, assets: &[(&str, Vec<u8>)]) -> (Session, String) {
    let mut s = Session::new("Tetons press");
    for (name, bytes) in assets {
        s.add_asset(name, bytes.clone()).unwrap();
    }
    let page = s
        .add_page(PageSpec {
            name: Some("Front".into()),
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
        rect(
            "Band",
            [0.0, 0.0],
            ColorValue::cmyk(0.0, 60.0, 100.0, 0.0).into(),
        ),
    )
    .unwrap();
    s.add_rect(
        &page,
        rect(
            "Veil",
            [40.0, 20.0],
            Color::rgba(0x2a, 0x7f, 0x62, 0x80).into(),
        ),
    )
    .unwrap();
    s.add_text(
        &page,
        TextSpec {
            name: Some("Title".into()),
            at_pt: [20.0 * PT_PER_MM, 120.0 * PT_PER_MM],
            content: "Grand Teton".into(),
            font: FontSpec::new("Helvetica", 24.0),
            align: None,
            tracking_pt: None,
            fill: Some(ColorValue::cmyk(0.0, 0.0, 0.0, 100.0).into()),
            index: None,
            frame: None,
        },
    )
    .unwrap();
    if spot {
        let blue = s
            .swatch_add(SwatchSpec {
                name: "Reflex Blue".into(),
                value: reflex_blue(),
                global: true,
            })
            .unwrap();
        s.add_rect(
            &page,
            rect(
                "Legend",
                [20.0, 160.0],
                PaintRef::Swatch { swatch: blue.id },
            ),
        )
        .unwrap();
    }
    (s, page)
}

fn assign(s: &mut Session, to: &str) {
    s.color_profile_assign(
        crate::ProfileRequest {
            to: to.into(),
            intent: None,
        },
        false,
    )
    .unwrap();
}

fn pdf_options() -> PageExportOptions {
    PageExportOptions {
        format: PageExportFormat::Pdf,
        include_bleed: true,
        ..PageExportOptions::default()
    }
}

fn intent(output_intent: Option<&str>) -> PdfxRequest {
    PdfxRequest {
        standard: PdfxStandard::X4,
        output_intent: output_intent.map(str::to_string),
    }
}

/// `(path, code, message)` of a validation refusal.
fn refused<T>(result: Result<T, SessionError>) -> (String, String, String) {
    match result {
        Err(SessionError::Validation(problems)) => (
            problems[0].path.clone(),
            problems[0].code.clone(),
            problems[0].message.clone(),
        ),
        Err(other) => panic!("{other:?}"),
        Ok(_) => panic!("not refused"),
    }
}

fn checklist(test: &str, file: &Path) -> Option<carto_testkit::pdfx::Report> {
    let Some(report) = carto_testkit::pdfx::check_file(file) else {
        eprintln!("skipped {test}: no qpdf");
        return None;
    };
    eprintln!("{test}:\n{}", report.text());
    Some(report)
}

/// Acceptance of #899: a page with process CMYK, a spot ink, transparency
/// and text, exported as PDF/X-4 to the working CMYK profile, meets the
/// internal checklist with the profile as its output intent; the result
/// says so. Naming the profile with `output_intent` instead, without a
/// working CMYK profile, writes the same structure.
#[test]
fn a_pdfx_page_export_meets_the_checklist_and_reports_its_output_intent() {
    let test = "a_pdfx_page_export_meets_the_checklist_and_reports_its_output_intent";
    let Some(cmyk) = generic_cmyk(test) else {
        return;
    };
    let (mut s, page) = session(true, &[("press.icc", cmyk)]);
    let dir = tempfile::tempdir().unwrap();
    // No working CMYK profile and none named: refused, nothing written.
    let path = dir.path().join("x.pdf");
    let (at, code, message) = refused(s.export_page_pdfx(
        &page,
        &path,
        &pdf_options(),
        &PdfxRequest::x4(),
        JobRequest::default(),
        &mut |_| true,
    ));
    assert_eq!(
        (at.as_str(), code.as_str()),
        ("/pdfx", "pdfx_output_intent")
    );
    assert!(message.contains("working CMYK profile"), "{message}");
    assert!(!path.exists());
    // Named.
    let named = match s
        .export_page_pdfx(
            &page,
            &path,
            &pdf_options(),
            &intent(Some("asset:press.icc")),
            JobRequest::default(),
            &mut |_| true,
        )
        .unwrap()
    {
        Started::New(done) => done,
        Started::Existing(_) => panic!("a new job"),
    };
    let report = named.pdfx.clone().expect("a PDF/X report");
    assert_eq!(report.version, "PDF/X-4");
    assert_eq!(report.output_intent, "asset:press.icc");
    assert_eq!(report.output_condition, "Generic CMYK Profile");
    assert_eq!(report.components, 4);
    let json = serde_json::to_value(&named).unwrap();
    assert_eq!(json["pdfx"]["standard"], "x4");
    let bytes = std::fs::read(&path).unwrap();
    assert!(bytes.starts_with(b"%PDF-1.6"));
    if let Some(report) = checklist(test, &path) {
        assert!(report.passed(), "{}", report.text());
    }
    // The working CMYK profile is the default output intent.
    assign(&mut s, "asset:press.icc");
    let working = dir.path().join("working.pdf");
    let done = match s
        .export_page_pdfx(
            &page,
            &working,
            &pdf_options(),
            &PdfxRequest::x4(),
            JobRequest::default(),
            &mut |_| true,
        )
        .unwrap()
    {
        Started::New(done) => done,
        Started::Existing(_) => panic!("a new job"),
    };
    assert_eq!(done.pdfx, named.pdfx);
    if let Some(report) = checklist(test, &working) {
        assert!(report.passed(), "{}", report.text());
    }
    // A plain PDF export of the same page is unchanged: no PDF/X.
    let plain = dir.path().join("plain.pdf");
    let done = match s
        .export_page(
            &page,
            &plain,
            &pdf_options(),
            JobRequest::default(),
            &mut |_| true,
        )
        .unwrap()
    {
        Started::New(done) => done,
        Started::Existing(_) => panic!("a new job"),
    };
    assert!(done.pdfx.is_none());
    assert!(serde_json::to_value(&done).unwrap().get("pdfx").is_none());
    let plain = std::fs::read(&plain).unwrap();
    assert!(plain.starts_with(b"%PDF-1.7"));
    assert!(!plain.windows(14).any(|w| w == b"/OutputIntents"));
}

/// Acceptance of #899: an incompatible preset is rejected before output.
/// An RGB output intent with a spot ink on the page is refused naming the
/// artwork, code `pdfx_incompatible` at `/pdfx`, with no file and no job;
/// so is DeviceCMYK under it, PDF/X asked of a PNG, and an output intent
/// that is sRGB (a display profile), missing, or no profile reference.
#[test]
fn an_rgb_output_intent_with_a_spot_is_refused_and_writes_nothing() {
    let (s, page) = session(true, &[("rgb-press.icc", rgb_press())]);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.pdf");
    let jobs = s.job_list().len();
    let export = |request: &PdfxRequest, options: &PageExportOptions| {
        s.export_page_pdfx(
            &page,
            &path,
            options,
            request,
            JobRequest::default(),
            &mut |_| true,
        )
    };
    let rgb = intent(Some("asset:rgb-press.icc"));
    let (at, code, message) = refused(export(&rgb, &pdf_options()));
    assert_eq!((at.as_str(), code.as_str()), ("/pdfx", "pdfx_incompatible"));
    assert!(message.contains("Reflex Blue"), "{message}");
    assert!(message.contains("RGB profile"), "{message}");
    assert!(!path.exists());
    assert_eq!(s.job_list().len(), jobs, "no job was registered");
    // DeviceCMYK (the band's CMYK has no profile) under the RGB press.
    let (s2, page2) = session(false, &[("rgb-press.icc", rgb_press())]);
    let (_, code, message) = refused(s2.export_page_pdfx(
        &page2,
        &path,
        &pdf_options(),
        &rgb,
        JobRequest::default(),
        &mut |_| true,
    ));
    assert_eq!(code, "pdfx_incompatible");
    assert!(message.contains("artwork “Band”"), "{message}");
    // PDF/X of a PNG.
    let png = PageExportOptions {
        format: PageExportFormat::Png,
        ..PageExportOptions::default()
    };
    let (at, code, _) = refused(export(&rgb, &png));
    assert_eq!((at.as_str(), code.as_str()), ("/pdfx", "pdfx_incompatible"));
    // Output intents that are no press profile.
    for (reference, needle) in [
        ("builtin:srgb", "“mntr”"),
        ("asset:missing.icc", "not in the package's assets"),
        ("Coated FOGRA39", "no profile"),
    ] {
        let (at, code, message) = refused(export(&intent(Some(reference)), &pdf_options()));
        assert_eq!(
            (at.as_str(), code.as_str()),
            ("/pdfx", "pdfx_output_intent"),
            "{reference}"
        );
        assert!(message.contains(needle), "{reference}: {message}");
    }
    assert!(!path.exists());
    assert_eq!(s.job_list().len(), jobs, "no job was registered");
    // A page of sRGB alone exports to the RGB press.
    let mut s3 = Session::new("RGB");
    s3.add_asset("rgb-press.icc", rgb_press()).unwrap();
    let page3 = s3
        .add_page(PageSpec {
            name: None,
            size_pt: PageSize::A5.size_pt(false),
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    s3.add_rect(
        &page3,
        rect("Veil", [10.0, 10.0], Color::rgb(0x2a, 0x7f, 0x62).into()),
    )
    .unwrap();
    let rgb_pdf = dir.path().join("rgb.pdf");
    let done = s3
        .export_page_pdfx(
            &page3,
            &rgb_pdf,
            &pdf_options(),
            &rgb,
            JobRequest::default(),
            &mut |_| true,
        )
        .unwrap();
    assert!(matches!(done, Started::New(d) if d.pdfx.as_ref().is_some_and(|p| p.components == 3)));
    let test = "an_rgb_output_intent_with_a_spot_is_refused_and_writes_nothing";
    if let Some(report) = checklist(test, &rgb_pdf) {
        assert!(report.passed(), "{}", report.text());
    }
}

fn successful(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}

fn validation(outcome: Outcome) -> (String, String) {
    match outcome {
        Outcome::ValidationError { errors } => (errors[0].path.clone(), errors[0].code.clone()),
        other => panic!("{}", other.to_json()),
    }
}

/// `export.page.run` reads `pdfx` and `output_intent`: with x4 it writes
/// PDF/X-4 to the named output intent and reports it; `output_intent`
/// without x4 is refused at `/output_intent`, an RGB press with a spot at
/// `/pdfx`, each with nothing written.
#[test]
fn export_page_run_writes_pdfx_and_refuses_incompatible_presets() {
    let test = "export_page_run_writes_pdfx_and_refuses_incompatible_presets";
    let Some(cmyk) = generic_cmyk(test) else {
        return;
    };
    let (mut s, page) = session(true, &[("press.icc", cmyk), ("rgb.icc", rgb_press())]);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("invoked.pdf");
    let args = json!({
        "page_id": page,
        "path": path.to_str().unwrap(),
        "format": "pdf",
        "dpi": 72,
        "include_bleed": true,
        "size_attribute_unit": "mm",
        "pdfx": "x4",
        "output_intent": "asset:press.icc",
        "fonts": "embed",
    });
    // size_attribute_unit is SVG's: refused, but every argument was read.
    assert_reads_every_argument(&mut s, "export.page.run", args.clone());
    assert!(!path.exists());
    let mut args = args;
    args.as_object_mut().unwrap().remove("size_attribute_unit");
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("export.page.run", args.clone()),
    ));
    assert_eq!(result["pdfx"]["version"], "PDF/X-4");
    assert_eq!(result["pdfx"]["output_intent"], "asset:press.icc");
    assert_eq!(result["pdfx"]["components"], 4);
    if let Some(report) = checklist(test, &path) {
        assert!(report.passed(), "{}", report.text());
    }
    // output_intent without pdfx x4 is never dropped.
    let other = dir.path().join("other.pdf");
    let mut plain = args.clone();
    plain["path"] = json!(other.to_str().unwrap());
    plain["pdfx"] = json!("none");
    let outcome = invoke_approved(&mut s, InvokeRequest::new("export.page.run", plain.clone()));
    assert_eq!(
        validation(outcome),
        ("/output_intent".into(), "pdfx_incompatible".into())
    );
    plain.as_object_mut().unwrap().remove("pdfx");
    let outcome = invoke_approved(&mut s, InvokeRequest::new("export.page.run", plain));
    assert_eq!(
        validation(outcome),
        ("/output_intent".into(), "pdfx_incompatible".into())
    );
    // An RGB press with Reflex Blue on the page.
    let mut rgb = args.clone();
    rgb["path"] = json!(other.to_str().unwrap());
    rgb["output_intent"] = json!("asset:rgb.icc");
    let outcome = invoke_approved(&mut s, InvokeRequest::new("export.page.run", rgb));
    assert_eq!(
        validation(outcome),
        ("/pdfx".into(), "pdfx_incompatible".into())
    );
    assert!(!other.exists());
}

/// `export.pages.run` reads `pdfx` and `output_intent` and writes a
/// PDF/X-4 file of every page; a page whose spot an RGB press cannot
/// carry is refused naming the page, with nothing written.
#[test]
fn export_pages_run_writes_pdfx_and_names_a_refused_page() {
    let test = "export_pages_run_writes_pdfx_and_names_a_refused_page";
    let Some(cmyk) = generic_cmyk(test) else {
        return;
    };
    let (mut s, first) = session(false, &[("press.icc", cmyk), ("rgb.icc", rgb_press())]);
    assign(&mut s, "asset:press.icc");
    let second = s
        .add_page(PageSpec {
            name: Some("Back".into()),
            size_pt: PageSize::A5.size_pt(false),
            margins_pt: None,
            bleed_pt: Some(3.0 * PT_PER_MM),
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    let blue = s
        .swatch_add(SwatchSpec {
            name: "Reflex Blue".into(),
            value: reflex_blue(),
            global: true,
        })
        .unwrap();
    s.add_rect(
        &second,
        rect("Legend", [10.0, 10.0], PaintRef::Swatch { swatch: blue.id }),
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("pages.pdf");
    let args = json!({
        "path": path.to_str().unwrap(),
        "page_ids": [first, second],
        "include_bleed": true,
        "dpi": 600,
        "pdfx": "x4",
        "output_intent": "asset:press.icc",
        "fonts": "embed",
    });
    assert_reads_every_argument(&mut s, "export.pages.run", args.clone());
    assert!(path.exists());
    std::fs::remove_file(&path).unwrap();
    let result = successful(invoke_approved(
        &mut s,
        InvokeRequest::new("export.pages.run", args.clone()),
    ));
    assert_eq!(result["pdfx"]["output_condition"], "Generic CMYK Profile");
    assert_eq!(result["pages"].as_array().unwrap().len(), 2);
    if let Some(report) = checklist(test, &path) {
        assert!(report.passed(), "{}", report.text());
    }
    // The direct call, to the working CMYK profile.
    let direct = dir.path().join("direct.pdf");
    let done = match s
        .export_pages_pdfx(
            None,
            &direct,
            &PagesExportOptions {
                include_bleed: true,
                ..PagesExportOptions::default()
            },
            &PdfxRequest::x4(),
            JobRequest::default(),
            &mut |_| true,
        )
        .unwrap()
    {
        Started::New(done) => done,
        Started::Existing(_) => panic!("a new job"),
    };
    assert_eq!(done.pdfx.unwrap().output_intent, "asset:press.icc");
    // An RGB press: the second page's spot is refused, naming the page.
    let refused_path = dir.path().join("refused.pdf");
    let mut rgb = args;
    rgb["path"] = json!(refused_path.to_str().unwrap());
    rgb["output_intent"] = json!("asset:rgb.icc");
    match invoke_approved(&mut s, InvokeRequest::new("export.pages.run", rgb)) {
        Outcome::ValidationError { errors } => {
            assert_eq!(errors[0].path, "/pdfx");
            assert_eq!(errors[0].code, "pdfx_incompatible");
            assert!(
                errors[0].message.starts_with("page 2 “Back”"),
                "{}",
                errors[0].message
            );
        }
        other => panic!("{}", other.to_json()),
    }
    assert!(!refused_path.exists());
}
