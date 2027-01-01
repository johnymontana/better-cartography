use super::*;
use crate::{
    JobState, PageSpec, terrain::test_support::terrain_session, terrain_frame::TerrainFrameSpec,
};
use carto_core::{
    LayerKind,
    scene_mesh::SceneCamera,
    scene_view::{ScenePose, ViewEdit},
};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Cursor, Write},
};

fn fixture() -> (tempfile::TempDir, Session, String, String) {
    let (dir, mut s, terrain) = terrain_session();
    let terrain_id = s.existing_layer(&terrain).unwrap();
    let LayerKind::Terrain { document } = &mut s.project.layer_mut(terrain_id).unwrap().kind else {
        unreachable!()
    };
    document.sources[0].provenance.license = "CC0".into();
    document.sources[0].provenance.attribution = "Survey team".into();
    let scene_id = s
        .create_terrain_scene(&terrain, "Guide", None, None, s.revision())
        .unwrap()
        .scene_id;
    let pose = ScenePose {
        camera: SceneCamera {
            target_e_m: 2_600_080.,
            target_n_m: 1_199_920.,
            target_h_m: 77.5,
            heading_deg: 0.,
            depression_deg: 90.,
            width_m: 180.,
            pivot_m: 0.,
            exaggeration: 1.,
        },
        crop: None,
        show_colors: true,
    };
    let view_id = s
        .edit_scene_view(
            &scene_id,
            ViewEdit::Save {
                name: "Overhead".into(),
                pose,
            },
            s.revision(),
        )
        .unwrap()
        .unwrap();
    let page = s
        .add_page(PageSpec {
            name: None,
            size_pt: [180., 122.88],
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap()
        .id
        .to_string();
    s.add_terrain_frame(
        &page,
        TerrainFrameSpec {
            x: 28.,
            y: 21.,
            width: 124.,
            height: 80.,
            scene_id,
            view_id,
            copy_map_id: None,
        },
        s.revision(),
    )
    .unwrap();
    (dir, s, page, terrain)
}

fn control() -> TerrainReadControl {
    TerrainReadControl::new(PROOF_MEMORY_BYTES).unwrap()
}

fn draft() -> TerrainPngOptions {
    TerrainPngOptions {
        draft: true,
        transparent: true,
        replace: true,
        review: None,
    }
}

fn capture(
    s: &Session,
    page: &str,
    options: TerrainPngOptions,
    control: &TerrainReadControl,
) -> TerrainPngSnapshot {
    s.snapshot_terrain_png(page, s.revision(), options, control.clone())
        .unwrap()
}

fn decode(data: &[u8], color: png::ColorType) -> Vec<u8> {
    let mut reader = png::Decoder::new(Cursor::new(data)).read_info().unwrap();
    assert_eq!(reader.info().pixel_dims.unwrap().xppu, 11811);
    assert!(reader.info().srgb.is_some());
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let frame = reader.next_frame(&mut pixels).unwrap();
    assert_eq!([frame.width, frame.height], [750, 512]);
    assert_eq!(frame.color_type, color);
    pixels
}

fn no_stage(dir: &Path) {
    assert!(fs::read_dir(dir).unwrap().all(|entry| {
        !entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".carto-effect-")
    }));
}

#[test]
fn signed_off_native_plate_is_not_a_preview_or_a_reusable_draft() {
    let (dir, s, page, _) = fixture();
    let before = s.project().clone();
    let undo = s.undo_label().map(str::to_owned);
    let path = dir.path().join("publication.png");
    let budget = control();
    let snapshot = capture(&s, &page, draft(), &budget);
    assert_eq!(snapshot.dimensions(), [750, 512]);
    let prepared = snapshot.prepare(&path).unwrap();
    assert!(!path.exists());
    let issued = s.finish_terrain_png(prepared).unwrap();
    assert!(!path.exists());
    budget.cancel(); // Past the atomic admission point.
    let report = issued.publish().unwrap();
    let data = fs::read(&path).unwrap();
    assert_eq!(report.bytes, data.len() as u64);
    assert_eq!(report.sha256, format!("{:x}", Sha256::digest(&data)));
    assert_eq!(report.usage.peak_memory_bytes, budget.peak_bytes());
    assert!(report.usage.disk_bytes > 0 && report.draft);
    assert_eq!(budget.used_bytes(), 0);
    assert_eq!(
        s.job_record(&report.job_id).unwrap().state,
        JobState::Completed
    );
    let pixels = decode(&data, png::ColorType::Rgba);
    assert_eq!(&pixels[..4], &[164, 34, 35, 255]);
    assert_eq!(pixels[749 * 4 + 3], 0);
    assert!(
        pixels[..750 * 75 * 4]
            .chunks_exact(4)
            .any(|c| c == [255; 4])
    );

    let raw = terrain_png_preflight(&s, &page).unwrap();
    let mut opts = TerrainPngOptions {
        draft: false,
        transparent: false,
        ..draft()
    };
    assert!(
        capture(&s, &page, opts.clone(), &control())
            .prepare(&path)
            .is_err()
    );
    opts.review = Some(raw.clone());
    assert!(
        capture(&s, &page, opts.clone(), &control())
            .prepare(&path)
            .is_err()
    );
    let mut approved = raw;
    for finding in &approved.findings {
        if finding.severity == FindingSeverity::Warning {
            let receipt = approved.warning_receipt(finding).unwrap();
            approved.accepted_warnings.push(receipt);
        }
    }
    assert!(!approved.accepted_warnings.is_empty());
    let mut stale = approved.clone();
    stale.accepted_warnings[0].evidence_sha256.clear();
    opts.review = Some(stale);
    assert!(
        capture(&s, &page, opts.clone(), &control())
            .prepare(&path)
            .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), data);
    let parsed = parse_terrain_png_review(&serde_json::to_string(&approved).unwrap()).unwrap();
    opts.review = Some(parsed);
    let pending = capture(&s, &page, opts, &control()).prepare(&path).unwrap();
    let result = s.finish_terrain_png(pending).unwrap().publish().unwrap();
    assert!(!result.draft);
    let final_pixels = decode(&fs::read(&path).unwrap(), png::ColorType::Rgb);
    assert_eq!(&final_pixels[..3], &[255; 3]);
    assert!(final_pixels.chunks_exact(3).any(|p| p != [255; 3]));
    assert_eq!(s.project(), &before);
    assert_eq!(s.undo_label(), undo.as_deref());
    no_stage(dir.path());
}

struct Short<'a>(&'a File);
impl Write for Short<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes == b"IDAT" {
            return self.0.write(&bytes[..2]);
        }
        self.0.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[test]
fn short_write_or_halfway_stop_releases_everything_and_retry_can_publish() {
    let (dir, s, page, _) = fixture();
    let path = dir.path().join("publication.png");
    fs::write(&path, b"old").unwrap();
    for short in [true, false] {
        let budget = control();
        let snapshot = capture(&s, &page, draft(), &budget);
        let id = snapshot.job_id().as_str().to_owned();
        let result = snapshot.prepare_with(&path, |proof, _, file, options| {
            if short {
                output::encode(proof, |_, _| {}, Short(file), options)
            } else {
                output::encode(
                    proof,
                    |rows, total| {
                        assert_eq!(rows * 2, total);
                        budget.cancel();
                    },
                    file,
                    options,
                )
            }
        });
        assert!(result.is_err());
        assert_eq!(
            s.job_record(&id).unwrap().state,
            if short {
                JobState::Failed
            } else {
                JobState::Cancelled
            }
        );
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert_eq!(budget.used_bytes(), 0);
        no_stage(dir.path());
    }
    let pending = capture(&s, &page, draft(), &control())
        .prepare(&path)
        .unwrap();
    s.finish_terrain_png(pending).unwrap().publish().unwrap();
    decode(&fs::read(path).unwrap(), png::ColorType::Rgba);
    no_stage(dir.path());
}

#[test]
fn revision_destination_and_private_candidate_are_rechecked() {
    let (dir, mut s, page, terrain) = fixture();
    let path = dir.path().join("publication.png");
    fs::write(&path, b"old").unwrap();
    let options = TerrainPngOptions {
        replace: false,
        ..draft()
    };
    assert!(
        capture(&s, &page, options, &control())
            .prepare(&path)
            .is_err()
    );
    let prepare = |s: &Session| {
        capture(s, &page, draft(), &control())
            .prepare(&path)
            .unwrap()
    };
    let stopped = prepare(&s).with_stop_check(|| true);
    assert!(matches!(
        s.finish_terrain_png(stopped),
        Err(SessionError::Cancelled)
    ));
    assert_eq!(fs::read(&path).unwrap(), b"old");
    no_stage(dir.path());
    let altered = prepare(&s);
    fs::write(altered.stage.candidate(), b"unreviewed").unwrap();
    assert!(s.finish_terrain_png(altered).is_err());
    let stale = prepare(&s);
    s.rename_layer(&terrain, "Changed").unwrap();
    assert!(s.finish_terrain_png(stale).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"old");
    let issued = s.finish_terrain_png(prepare(&s)).unwrap();
    fs::write(&path, b"concurrent").unwrap();
    assert!(issued.publish().is_err());
    let issued = s.finish_terrain_png(prepare(&s)).unwrap();
    fs::write(path.with_extension("pgw"), b"do not retain old placement").unwrap();
    assert!(issued.publish().is_err());
    assert_eq!(fs::read(&path).unwrap(), b"concurrent");
    no_stage(dir.path());
}

#[test]
fn draft_is_private_only_when_vector_rights_are_unverified() {
    let (dir, mut s, page, _) = fixture();
    let scene = s.project.scenes[0].id.to_string();
    crate::scene_compare::tests::add_target(&mut s, &scene);
    let path = dir.path().join("publication.png");
    let proof = s
        .snapshot_terrain_proof(&page, s.revision(), 300, 1024, control())
        .unwrap()
        .prepare()
        .unwrap();
    let private = s.finish_terrain_proof(proof).unwrap();
    assert!(
        !private
            .read_png([0, 0, 750, 512], [120, 82])
            .unwrap()
            .is_empty()
    );
    let error = capture(&s, &page, draft(), &control())
        .prepare(&path)
        .err()
        .unwrap();
    assert!(error.to_string().contains("Comparison features"), "{error}");
    assert!(!path.exists());
    no_stage(dir.path());
}

#[test]
fn oversized_frame_review_is_shared_but_does_not_enable_the_ordinary_writer() {
    use carto_core::{ArtKind, print_preset::ExportPreset};
    let (_dir, mut s, page, _) = fixture();
    let sheet = &mut s.project.pages[0];
    sheet.size_pt = [1728., 2592.];
    let ArtKind::TerrainFrame { w, h, .. } = &mut sheet.items[0].kind else {
        unreachable!()
    };
    *w = 1600.;
    *h = 2300.;
    let mut preset = ExportPreset::templates()["PNG proof"].clone();
    preset.dpi = Some(300.);
    let checked = s
        .capture_print_inspection("", Some(preset.clone()))
        .unwrap()
        .inspect()
        .unwrap();
    let mut native = s.finish_print_inspection(checked).unwrap();
    let raw = serde_json::to_string(&native).unwrap();
    let report = parse_terrain_png_review(&raw).unwrap();
    assert_eq!(report, terrain_png_preflight(&s, &page).unwrap());
    assert!(report.findings.iter().any(|row| {
        row.code == FindingCode::TerrainPpi
            && row.severity == FindingSeverity::Warning
            && row.evidence["message"]
                .as_str()
                .unwrap()
                .contains("tiled PNG")
    }));
    assert!(
        report
            .findings
            .iter()
            .any(|row| row.code == FindingCode::Image && row.severity == FindingSeverity::Error)
    );
    assert!(s.prepare_reviewed_draft(preset, Some(&native)).is_err());
    native.settings.preset.dpi = Some(150.);
    assert!(parse_terrain_png_review(&serde_json::to_string(&native).unwrap()).is_err());
}

/// `page.terrain_proof.export_png` through dispatch stages the overwrite
/// for the author's approval, then publishes the file its result describes.
#[test]
fn export_png_row_needs_approval_and_reports_the_published_file() {
    use crate::{
        capabilities::conformance::invoke_approved,
        invoke::{InvokeRequest, Outcome},
    };
    use serde_json::json;
    let (dir, mut s, page, _) = fixture();
    let before = s.project().clone();
    let revision = s.revision();
    let path = dir.path().join("row.png");
    let call = |path: &Path, draft: bool| {
        InvokeRequest::new(
            "page.terrain_proof.export_png",
            json!({"page_id":page,"expected_revision":revision,"path":path,
                "draft":draft,"transparent":true}),
        )
    };
    // Nothing is written until the author approves this file.
    let staged = s.invoke(call(&path, true));
    assert!(
        matches!(
            &staged,
            Outcome::NeedsApproval { effect, scope, .. }
                if *effect == crate::capabilities::Effect::FileOverwrite && scope == OPERATION
        ),
        "{staged:?}"
    );
    assert!(!path.exists());
    let answer = invoke_approved(&mut s, call(&path, true));
    let Outcome::Success {
        result,
        revision: after,
        ..
    } = answer
    else {
        panic!("{answer:?}")
    };
    assert_eq!(after, revision);
    let data = fs::read(&path).unwrap();
    assert_eq!(result["bytes"], data.len() as u64);
    assert_eq!(result["sha256"], format!("{:x}", Sha256::digest(&data)));
    assert_eq!(result["draft"], true);
    decode(&data, png::ColorType::Rgba);
    let job = result["job_id"].as_str().unwrap();
    assert_eq!(s.job_record(job).unwrap().state, JobState::Completed);
    // Final needs a matching approved review. A relative destination is
    // refused. An existing file is kept unless replacement was requested.
    let unreviewed = dir.path().join("final.png");
    let refused = invoke_approved(&mut s, call(&unreviewed, false));
    assert!(
        matches!(&refused, Outcome::Failed { message } if message.contains("Proof preflight")),
        "{refused:?}"
    );
    assert!(!unreviewed.exists());
    let relative = invoke_approved(&mut s, call(Path::new("relative.png"), true));
    let Outcome::ValidationError { errors } = relative else {
        panic!("{relative:?}")
    };
    assert_eq!(
        (errors[0].path.as_str(), errors[0].code.as_str()),
        ("/path", "destination")
    );
    let kept = invoke_approved(&mut s, call(&path, true));
    assert!(
        matches!(&kept, Outcome::Failed { message } if message.contains("already exists")),
        "{kept:?}"
    );
    assert_eq!(fs::read(&path).unwrap(), data);
    assert_eq!(s.revision(), revision);
    assert_eq!(s.project(), &before);
    no_stage(dir.path());
}
