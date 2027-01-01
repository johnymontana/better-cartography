use super::*;
use crate::{
    JobState,
    terrain_proof::{
        png_export::tests::{control, fixture, no_stage},
        terrain_png_preflight,
    },
};
use base64::Engine;
use carto_core::print_preset::{ExportPreset, PresetPages};
use sha2::{Digest, Sha256};
use std::{fs, io::Cursor};

fn draft() -> TerrainSvgOptions {
    TerrainSvgOptions {
        draft: true,
        transparent: true,
        replace: true,
        review: None,
        outline_text: false,
    }
}

fn acknowledge(mut review: PreflightReport) -> TerrainSvgOptions {
    for row in &review.findings {
        if row.severity == FindingSeverity::Warning {
            let receipt = review.warning_receipt(row).unwrap();
            review.accepted_warnings.push(receipt);
        }
    }
    TerrainSvgOptions {
        draft: false,
        review: Some(review),
        ..draft()
    }
}

#[test]
fn standalone_svg_keeps_page_coordinates_and_a_single_embedded_frame() {
    let (dir, mut s, page, _) = fixture();
    let path = dir.path().join("page.svg");
    s.add_rect(
        &page,
        serde_json::from_value(serde_json::json!({
            "at_pt":[12.,16.],"size_pt":[10.,6.],"fill":"#04a087"
        }))
        .unwrap(),
    )
    .unwrap();
    let before = s.project().clone();
    let other = tempfile::tempdir().unwrap();
    let moved = other.path().join("moved.svg");
    let budget = control();
    let pending = s
        .snapshot_terrain_svg(&page, s.revision(), draft(), budget.clone())
        .unwrap();
    assert_eq!(pending.dimensions(), [750, 512]);
    let issued = s
        .finish_terrain_svg(pending.prepare(&path).unwrap())
        .unwrap();
    assert!(!path.exists());
    let receipt = issued.publish().unwrap();
    fs::rename(&path, &moved).unwrap();
    let xml = fs::read_to_string(moved).unwrap();
    assert!(!receipt.outline_text && receipt.draft && receipt.transparent);
    assert_eq!(
        receipt.sha256,
        format!("{:x}", Sha256::digest(xml.as_bytes()))
    );
    assert_eq!(receipt.bytes, xml.len() as u64);
    assert_eq!(receipt.usage.peak_memory_bytes, budget.peak_bytes());
    assert_eq!(budget.used_bytes(), 0);
    assert!(
        receipt
            .usage
            .warnings
            .iter()
            .any(|w| w.contains("not embedded"))
    );
    assert_eq!(s.project(), &before);
    assert!(!xml.contains(&page));
    let doc = roxmltree::Document::parse(&xml).unwrap();
    let root = doc.root_element();
    assert_eq!(root.attribute("height"), Some("122.88pt"));
    assert_eq!(root.attribute("viewBox"), Some("0 0 180 122.88"));
    assert!(
        root.descendants()
            .any(|n| n.attribute("data-layer") == Some("Terrain Frame 1"))
    );
    assert!(root.descendants().any(|n| n.has_tag_name("clipPath")));
    assert!(
        root.descendants()
            .any(|n| n.has_tag_name("text") && n.text() == Some("DRAFT"))
    );
    assert!(
        root.descendants()
            .filter(|n| n.has_tag_name("path"))
            .count()
            >= 3
    );
    let mut images = root.descendants().filter(|node| node.has_tag_name("image"));
    let image = images.next().unwrap();
    assert!(images.next().is_none());
    assert_eq!(image.attribute("width"), Some("124"));
    let uri = image
        .attributes()
        .find(|a| a.name() == "href")
        .unwrap()
        .value();
    let png = base64::engine::general_purpose::STANDARD
        .decode(uri.strip_prefix("data:image/png;base64,").unwrap())
        .unwrap();
    let mut raster = png::Decoder::new(Cursor::new(png)).read_info().unwrap();
    let mut pixels = vec![0; raster.output_buffer_size().unwrap()];
    let frame = raster.next_frame(&mut pixels).unwrap();
    assert_eq!([frame.width, frame.height], [517, 333]);
    assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] > 0));
    let options = TerrainSvgOptions {
        outline_text: true,
        transparent: false,
        ..draft()
    };
    let next = s
        .snapshot_terrain_svg(&page, s.revision(), options, control())
        .unwrap()
        .prepare(&path)
        .unwrap();
    let receipt = s.finish_terrain_svg(next).unwrap().publish().unwrap();
    assert!(receipt.outline_text && !receipt.transparent);
    let outlined = fs::read_to_string(path).unwrap();
    assert!(outlined.contains(r#"data-text="DRAFT""#));
    assert!(!outlined.contains("<text"));
    no_stage(dir.path());
}

#[test]
fn final_requires_matching_svg_review_and_keeps_all_existing_findings() {
    let (dir, s, page, _) = fixture();
    let path = dir.path().join("final.svg");
    let prepare = |options| {
        s.snapshot_terrain_svg(&page, s.revision(), options, control())
            .unwrap()
            .prepare(&path)
    };
    let png = terrain_png_preflight(&s, &page).unwrap();
    assert!(parse_terrain_svg_review(&serde_json::to_string(&png).unwrap()).is_err());
    assert!(prepare(acknowledge(png.clone())).is_err());
    let report = terrain_svg_preflight(&s, &page).unwrap();
    assert!(report.findings.starts_with(&png.findings));
    assert!(
        prepare(TerrainSvgOptions {
            draft: false,
            review: Some(report.clone()),
            ..draft()
        })
        .is_err()
    );
    let preset = ExportPreset {
        format: PageExportFormat::Svg,
        pdfx: None,
        profile: None,
        dpi: None,
        fonts: None,
        bleed: false,
        pages: PresetPages::Selected {
            page_ids: vec![s.existing_page(&page).unwrap()],
        },
        svg_unit: Some(PresetSvgUnit::Pt),
    };
    let inspected = s
        .capture_print_inspection("", Some(preset))
        .unwrap()
        .inspect()
        .unwrap();
    let native = s.finish_print_inspection(inspected).unwrap();
    let parsed = parse_terrain_svg_review(&serde_json::to_string(&native).unwrap()).unwrap();
    assert_eq!(report, parsed);
    assert_eq!(
        parse_terrain_svg_review(&serde_json::to_string(&report).unwrap()).unwrap(),
        report
    );
    let approved = acknowledge(parsed);
    let ready = prepare(approved.clone()).unwrap();
    let first = s.finish_terrain_svg(ready).unwrap().publish().unwrap();
    assert!(!first.draft);
    assert!(!fs::read_to_string(&path).unwrap().contains("DRAFT"));
    let again = s
        .finish_terrain_svg(prepare(approved).unwrap())
        .unwrap()
        .publish()
        .unwrap();
    assert_eq!(first.sha256, again.sha256);
    no_stage(dir.path());
}

#[test]
fn stop_between_svg_strips_or_at_issue_and_stale_input_preserve_old_file() {
    let (dir, mut s, page, terrain) = fixture();
    let path = dir.path().join("previous.svg");
    fs::write(&path, b"old SVG").unwrap();
    let budget = control();
    let pending = s
        .snapshot_terrain_svg(&page, s.revision(), draft(), budget.clone())
        .unwrap();
    let id = pending.job_id().as_str().to_owned();
    let stopped = pending.prepare_with(&path, |proof, _, file, options, format| {
        export::output::encode(
            proof,
            |done, total| {
                if done >= total / 2 {
                    assert!(done < total);
                    budget.cancel();
                }
            },
            file,
            options,
            format,
        )
    });
    assert!(matches!(
        stopped,
        Err(SessionError::Terrain(
            carto_terrain::TerrainReadError::Cancelled
        ))
    ));
    assert_eq!(s.job_record(&id).unwrap().state, JobState::Cancelled);
    assert_eq!(budget.used_bytes(), 0);
    no_stage(dir.path());
    let ready = |s: &Session| {
        s.snapshot_terrain_svg(&page, s.revision(), draft(), control())
            .unwrap()
            .prepare(&path)
            .unwrap()
    };
    assert!(matches!(
        s.finish_terrain_svg(ready(&s).with_stop_check(|| true)),
        Err(SessionError::Cancelled)
    ));
    let stale = ready(&s);
    s.rename_layer(&terrain, "Changed").unwrap();
    assert!(s.finish_terrain_svg(stale).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"old SVG");
    no_stage(dir.path());
}

#[test]
fn oversized_plate_names_the_offending_frame_before_staging() {
    let (dir, mut s, page, _) = fixture();
    let frame = &mut s.project.pages[0].items[0];
    frame.name = "Oversized relief".into();
    let carto_core::ArtKind::TerrainFrame { w, h, .. } = &mut frame.kind else {
        unreachable!()
    };
    *w = 6000.;
    *h = 6000.;
    let error = s
        .snapshot_terrain_svg(&page, s.revision(), draft(), control())
        .err()
        .unwrap()
        .to_string();
    assert!(
        error.contains("Oversized relief") && error.contains("Reduce"),
        "{error}"
    );
    no_stage(dir.path());
}
