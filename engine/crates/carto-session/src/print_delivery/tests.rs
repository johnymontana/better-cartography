use super::*;
use crate::capabilities::conformance::{assert_reads_every_argument, invoke_approved};
use crate::{InvokeRequest, Outcome, PageSpec};
use std::fs;

fn pages() -> Session {
    let mut session = Session::new("Print delivery");
    for name in ["Front", "Back"] {
        session
            .add_page(PageSpec {
                name: Some(name.into()),
                size_pt: [144., 216.],
                margins_pt: None,
                bleed_pt: None,
                index: None,
            })
            .unwrap();
    }
    session
}

fn success(outcome: Outcome) -> serde_json::Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{other:?}"),
    }
}

#[test]
fn export_preset_adapters_store_review_and_publish_one_manifest() {
    let mut s = pages();
    let available = success(s.invoke(InvokeRequest::new("export.preset.list", json!({}))));
    assert!(
        available
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "A2 Poster" && p["stored"] == false)
    );
    let base_version = s.project.schema_version;
    let mut preset = ExportPreset::templates()["Multipage PDF"].clone();
    let ids: Vec<_> = s.project.pages.iter().rev().map(|p| p.id).collect();
    preset.pages = PresetPages::Selected {
        page_ids: ids.clone(),
    };
    let args = json!({"expected_revision":s.revision(),"name":"Back first","preset":preset});
    assert_eq!(
        success(invoke_approved(
            &mut s,
            InvokeRequest::new("export.preset.set", args)
        )),
        true
    );
    assert_eq!(s.project.schema_version, 16);
    s.undo().unwrap();
    assert_eq!(s.project.schema_version, base_version);
    s.redo().unwrap();
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("review.bcarto");
    s.save_package(&file).unwrap();
    let mut s = Session::open_package(&file).unwrap();
    let report = success(s.invoke(InvokeRequest::new(
        "export.preset.check",
        json!({"name":"Back first"}),
    )));
    assert_eq!(report["page_ids"], json!(ids));
    let path = folder.path().join("back-first.pdf");
    let manifest = manifest_path(&path).unwrap();
    let args = json!({"path":path,"manifest_path":manifest,"name":"Back first","review":report});
    assert!(matches!(
        s.invoke(InvokeRequest::new("export.preset.run", args.clone())),
        Outcome::NeedsApproval { .. }
    ));
    assert!(!path.exists() && !manifest.exists());
    let done = success(invoke_approved(
        &mut s,
        InvokeRequest::new("export.preset.run", args.clone()),
    ));
    assert_eq!(done["manifest"], json!(manifest));
    assert_eq!(done["export"]["pages"][0]["page_id"], json!(ids[0]));
    let artifact = fs::read(&path).unwrap();
    let output: serde_json::Value = serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
    assert_eq!(output["artifact"]["filename"], "back-first.pdf");
    assert_eq!(
        output["artifact"]["sha256"],
        format!("{:x}", Sha256::digest(&artifact))
    );
    assert_eq!(output["artifact"]["bytes"], artifact.len());
    assert_eq!(output["revision"], s.revision());
    assert_eq!(output["page_ids"], json!(ids));
    assert_eq!(output["preset"]["name"], "Back first");
    assert!(output["findings"].as_array().unwrap().is_empty());
    assert_eq!(output["attribution"].as_array().unwrap().len(), 2);
    let job = s
        .job_record(done["export"]["job_id"].as_str().unwrap())
        .unwrap();
    assert_eq!(job.operation_id.as_deref(), Some("export.preset.run"));
    assert_eq!(job.outputs.len(), 2);
    assert_reads_every_argument(&mut s, "export.preset.run", args);
}

#[test]
fn print_preset_stale_reviews_resources_and_cancel_preserve_both_files() {
    let mut s = pages();
    let report = s.review_export_preset("Multipage PDF").unwrap();
    let mut altered = report.clone();
    altered.page_ids.reverse();
    assert!(
        s.prepare_reviewed_export("Multipage PDF", Some(&altered))
            .unwrap_err()
            .to_string()
            .contains("changed")
    );
    s.assets.insert("raw.bin", vec![1, 2, 3]).unwrap();
    assert!(
        s.prepare_reviewed_export("Multipage PDF", Some(&report))
            .is_err()
    );
    let review = s.review_export_preset("Multipage PDF").unwrap();
    assert!(review.resources.iter().any(|r| r.role == "package_asset"
        && r.name == "raw.bin"
        && r.sha256 == format!("{:x}", Sha256::digest([1, 2, 3]))));
    let job = s
        .prepare_reviewed_export("Multipage PDF", Some(&review))
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let out = temp.path().join("print.pdf");
    let manifest = manifest_path(&out).unwrap();
    fs::write(&out, b"existing PDF").unwrap();
    fs::write(&manifest, b"existing manifest").unwrap();
    assert!(matches!(
        job.run(
            &s.jobs(),
            JobRequest::default(),
            &out,
            &mut |_| false,
            &|| false
        ),
        Err(SessionError::Cancelled)
    ));
    assert_eq!(fs::read(&out).unwrap(), b"existing PDF");
    assert_eq!(fs::read(&manifest).unwrap(), b"existing manifest");
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);
    s.set_terrain_edit_permission(false);
    assert!(
        s.set_export_preset(
            s.revision(),
            "Stored".into(),
            Some(ExportPreset::templates()["Multipage PDF"].clone())
        )
        .is_err()
    );
}

#[test]
fn print_preset_caller_cancel_during_manifest_keeps_the_previous_pair() {
    use std::cell::Cell;

    let s = pages();
    let job = s.prepare_reviewed_export("Multipage PDF", None).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let out = temp.path().join("print.pdf");
    let manifest = manifest_path(&out).unwrap();
    fs::write(&out, b"existing PDF").unwrap();
    fs::write(&manifest, b"existing manifest").unwrap();
    let last_write = Cell::new(false);
    let final_polls = Cell::new(0);
    let stopped = || {
        if !last_write.get() {
            return false;
        }
        // The first poll allows the final file-write progress step to
        // complete. Cancel at the first poll while hashing the artifact.
        final_polls.set(final_polls.get() + 1);
        final_polls.get() == 2
    };
    let result = job.run(
        &s.jobs(),
        JobRequest::default(),
        &out,
        &mut |progress| {
            last_write.set(progress.done_rows == progress.total_rows);
            true
        },
        &stopped,
    );
    assert!(matches!(result, Err(SessionError::Cancelled)));
    assert_eq!(final_polls.get(), 2);
    assert_eq!(fs::read(&out).unwrap(), b"existing PDF");
    assert_eq!(fs::read(&manifest).unwrap(), b"existing manifest");
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);
}

#[test]
fn print_preset_refuses_a_concurrent_manifest_create_or_replacement() {
    let s = pages();
    let job = s.prepare_reviewed_export("Multipage PDF", None).unwrap();
    for had_manifest in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let out = temp.path().join("print.pdf");
        let manifest = manifest_path(&out).unwrap();
        let concurrent = temp.path().join("new-manifest");
        fs::write(&out, b"existing PDF").unwrap();
        if had_manifest {
            fs::write(&manifest, b"existing manifest").unwrap();
        }
        fs::write(&concurrent, b"another writer's manifest").unwrap();
        let mut raced = false;
        let result = job.run(
            &s.jobs(),
            JobRequest::default(),
            &out,
            &mut |_| {
                if !raced {
                    fs::rename(&concurrent, &manifest).unwrap();
                    raced = true;
                }
                true
            },
            &|| false,
        );
        assert!(raced && result.is_err());
        assert_eq!(fs::read(&out).unwrap(), b"existing PDF");
        assert_eq!(fs::read(&manifest).unwrap(), b"another writer's manifest");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 2);
    }
}

#[test]
fn print_preset_requires_actual_press_condition_even_when_asset_named_fogra39() {
    let mut s = pages();
    // A display ICC renamed "FOGRA39" still describes a display, not a press.
    s.assets
        .insert("FOGRA39.icc", carto_render::pdf::srgb_icc().to_vec())
        .unwrap();
    s.project.color.working_cmyk = Some("asset:FOGRA39.icc".parse().unwrap());
    let report = s.review_export_preset("A2 Poster").unwrap();
    assert!(
        report
            .preflight
            .findings
            .iter()
            .any(|f| f.code == FindingCode::Color && f.severity == FindingSeverity::Error)
    );
    assert!(
        s.prepare_reviewed_export("A2 Poster", None)
            .unwrap_err()
            .to_string()
            .contains("CLR-01")
    );
}

#[test]
fn a_trim_contact_checks_delivered_press_bleed_and_allows_a_trimmed_screen_proof() {
    let mut s = pages();
    let id = s.project.pages[0].id.to_string();
    s.add_rect(
        &id,
        serde_json::from_value(json!({"at_pt":[0,0],"size_pt":[24,12],"fill":"#221144"})).unwrap(),
    )
    .unwrap();
    s.set_page(&id, serde_json::from_value(json!({"bleed_pt":12})).unwrap())
        .unwrap();
    let mut press = s.named_print_preset("A2 Poster").unwrap().preset;
    press.bleed = false;
    let omitted = s.review_draft_export(press.clone()).unwrap();
    let bleed = omitted
        .preflight
        .findings
        .iter()
        .find(|f| f.code == FindingCode::Bleed)
        .unwrap();
    assert_eq!(bleed.evidence["reason"], "preset_excludes_bleed");
    assert_eq!(bleed.evidence["bleed_pt"], 0.0);
    assert_eq!(bleed.evidence["page_bleed_pt"], 12.0);
    assert!(bleed.remedies.is_empty());
    press.bleed = true;
    let included = s.review_draft_export(press).unwrap();
    assert!(
        included
            .preflight
            .findings
            .iter()
            .all(|f| f.code != FindingCode::Bleed)
    );
    let screen = s.review_export_preset("PNG proof").unwrap();
    assert!(
        screen
            .preflight
            .findings
            .iter()
            .all(|f| f.code != FindingCode::Bleed)
    );
}

#[test]
fn reviewed_pdf_effects_match_the_preset_and_published_manifest() {
    let mut s = pages();
    let page = s.project.pages[0].id.to_string();
    s.set_page(
        &page,
        serde_json::from_value(json!({"bleed_pt":12})).unwrap(),
    )
    .unwrap();
    let rect = s
        .add_rect(
            &page,
            serde_json::from_value(json!({"at_pt":[16,18],"size_pt":[24,20],"fill":"#221144"}))
                .unwrap(),
        )
        .unwrap();
    s.art_effect_add(
        &rect.node.id.to_string(),
        crate::EffectSpec::new(crate::EffectKindName::DropShadow),
    )
    .unwrap();

    let folder = tempfile::tempdir().unwrap();
    for (dpi, bleed) in [(150., false), (300., true), (600., true)] {
        let mut preset = ExportPreset::templates()["Multipage PDF"].clone();
        preset.dpi = Some(dpi);
        preset.bleed = bleed;
        let name = format!("{dpi} DPI PDF");
        s.set_export_preset(s.revision(), name.clone(), Some(preset))
            .unwrap();

        let review = s.review_export_preset(&name).unwrap();
        let finding = review
            .preflight
            .findings
            .iter()
            .find(|f| f.code == FindingCode::RasterEffect)
            .unwrap();
        assert_eq!(finding.severity, FindingSeverity::Note);
        assert_eq!(finding.evidence["dpi"], json!(dpi));
        assert_eq!(finding.evidence["include_bleed"], json!(bleed));

        let job = s.prepare_reviewed_export(&name, Some(&review)).unwrap();
        let path = folder.path().join(format!("{dpi}.pdf"));
        let result = job
            .run(
                &s.jobs(),
                JobRequest::default(),
                &path,
                &mut |_| true,
                &|| false,
            )
            .unwrap();
        let Started::New(done) = result else {
            panic!("expected a new print job");
        };
        let PrintArtifact::Pdf(done_pdf) = done.export else {
            panic!("expected a PDF");
        };
        assert_eq!(done_pdf.include_bleed, bleed);
        assert_eq!(
            done_pdf.pages[0].size_pt,
            if bleed { [168., 240.] } else { [144., 216.] }
        );
        assert_eq!(
            finding.evidence["rasterized_regions"],
            json!(done_pdf.pages[0].rasterized_regions),
        );
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(&done.manifest).unwrap()).unwrap();
        assert_eq!(manifest["preset"]["preset"]["dpi"], json!(dpi));
        assert_eq!(manifest["findings"], json!(review.preflight.findings));
        assert!(fs::read(path).unwrap().starts_with(b"%PDF"));
    }
    let proof = s.review_export_preset("PNG proof").unwrap();
    assert!(
        proof
            .preflight
            .findings
            .iter()
            .all(|f| f.code != FindingCode::RasterEffect)
    );
}

#[test]
fn two_saved_branches_at_one_revision_require_the_actual_compiled_page_ink() {
    let mut initial = pages();
    let id = initial.project.pages[0].id.to_string();
    let art = initial
        .add_rect(
            &id,
            serde_json::from_value(json!({"at_pt":[10,10],"size_pt":[24,12],"fill":"#111111"}))
                .unwrap(),
        )
        .unwrap()
        .node
        .id;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("source.bcarto");
    initial.save_package(&file).unwrap();
    let mut red = Session::open_package(&file).unwrap();
    let mut blue = Session::open_package(&file).unwrap();
    red.set_art(
        &art.to_string(),
        serde_json::from_value(json!({"fill":"#ff0000"})).unwrap(),
    )
    .unwrap();
    blue.set_art(
        &art.to_string(),
        serde_json::from_value(json!({"fill":"#0000ff"})).unwrap(),
    )
    .unwrap();
    assert_eq!(red.revision(), blue.revision());
    assert_eq!(red.document_id(), blue.document_id());
    let red_review = red.review_export_preset("PNG proof").unwrap();
    let blue_review = blue.review_export_preset("PNG proof").unwrap();
    let scene = |r: &PrintReview| {
        r.resources
            .iter()
            .find(|s| s.role == "compiled_page_scene")
            .unwrap()
            .sha256
            .clone()
    };
    assert_ne!(scene(&red_review), scene(&blue_review));
    assert!(
        blue.prepare_reviewed_export("PNG proof", Some(&red_review))
            .is_err()
    );
}

#[test]
fn detached_print_inspection_matches_live_review_and_rejects_a_stale_page() {
    let mut s = pages();
    let name = "Multipage PDF";
    let live = s.review_export_preset(name).unwrap();
    let inspect = || {
        s.capture_print_inspection(name, None)
            .unwrap()
            .inspect()
            .unwrap()
    };
    assert_eq!(s.finish_print_inspection(inspect()).unwrap(), live);
    let stale = inspect();
    s.add_page(PageSpec {
        name: None,
        size_pt: [120., 160.],
        margins_pt: None,
        bleed_pt: None,
        index: None,
    })
    .unwrap();
    assert!(s.finish_print_inspection(stale).is_err());
}
