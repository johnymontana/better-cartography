use std::sync::{Arc, OnceLock};

use super::*;
use crate::{AcquisitionOptions, AreaKind, JobRequest, PlanRequest, Session};

const DATASET: &str = "gebco.2026-surface-tid";

fn plan(s: &Session, id: &str) -> AcquisitionPlan {
    s.catalog_plan(PlanRequest {
        area_rule: Default::default(),
        dataset_id: id.into(),
        area: AreaKind::TypedBounds {
            bounds: gebco::SOLENT.bounds(),
        },
        clip: true,
        layer_name: None,
        credential: CredentialRef::None,
        zoom: None,
        service_options: None,
        ogc_imagery: None,
    })
    .unwrap()
}

fn acquire(s: &mut Session, id: &str) -> String {
    let plan = plan(s, id);
    assert!(plan.acquirable, "{:?}", plan.blockers);
    assert_eq!(plan.estimates.requests.value, Some(0));
    let outcome = s
        .run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(outcome.snapshot.release.id, "GEBCO_2026");
    assert!(
        outcome
            .snapshot
            .attribution_text()
            .unwrap()
            .contains(gebco::DOI)
    );
    assert!(
        outcome
            .snapshot
            .delivered_detail
            .unwrap()
            .contains(gebco::WARNING)
    );
    assert_eq!(outcome.layer.kind, "terrain");
    outcome.layer.id
}

#[test]
fn gebco_preserves_native_signed_cells_types_and_credits_after_reopen() {
    let mut s = Session::new("Solent");
    let id = acquire(&mut s, DATASET);
    let evidence = s.gebco_evidence(&id).unwrap();
    assert!(evidence.matched, "{evidence:?}");
    assert_eq!(evidence.cells, 1152);
    assert_eq!(
        evidence
            .source_types
            .iter()
            .map(|t| (t.code.unwrap(), t.cells))
            .collect::<Vec<_>>(),
        [(0, 512), (16, 127), (17, 500), (40, 13)]
    );
    let doc = s.terrain_document(&id).unwrap();
    assert_eq!(doc.sources.len(), 1);
    assert_eq!(doc.sources[0].band.band, 1);
    assert!(
        doc.sources[0]
            .horizontal_crs
            .as_ref()
            .is_some_and(carto_data::numeric_window::is_wgs84)
    );
    assert_eq!(doc.sources[0].size, Some([144, 8]));
    let temp = tempfile::tempdir().unwrap();
    s.undo().unwrap();
    assert!(s.list_layers().is_empty());
    s.redo().unwrap();
    let project = temp.path().join("coast.carto");
    s.save_package(&project).unwrap();
    drop(s);
    let s = Session::open_package(&project).unwrap();
    assert_eq!(s.gebco_evidence(&id).unwrap(), evidence);
    assert_eq!(s.terrain_document(&id).unwrap(), doc);
    let out = temp.path().join("numeric.tif");
    s.export_gebco(&id, &out).unwrap();
    assert!(s.export_gebco(&id, &out).is_err());
    let d = Catalog::bundled().describe(DATASET).unwrap();
    let grid = native_grid(d, gebco::SOLENT, Product::for_id(DATASET).unwrap());
    let samples = grid.read_checked(&out).unwrap();
    let codes = samples.codes.unwrap();
    let mut positive_optical = 0;
    for y in 0..8 {
        for x in 0..144 {
            let i = (7 - y) * 144 + x;
            let offset = i * 2;
            assert_eq!(
                samples.metres[y * 144 + x],
                i16::from_le_bytes(
                    gebco::SOLENT_ELEVATION[offset..offset + 2]
                        .try_into()
                        .unwrap()
                )
            );
            assert_eq!(codes[y * 144 + x], i16::from(gebco::SOLENT_TID[i]));
            if codes[y * 144 + x] == 16 && samples.metres[y * 144 + x] > 0 {
                positive_optical += 1;
            }
        }
    }
    assert_eq!(positive_optical, 50);
    assert_eq!(samples.metres.iter().filter(|v| **v == 0).count(), 20);
}

#[test]
fn gebco_changed_terms_preserve_evidence_but_prevent_numeric_export() {
    use crate::catalog_rights::CatalogUse;
    use carto_catalog::UseDecision;

    let mut s = Session::new("Solent");
    let id = acquire(&mut s, DATASET);
    let report = s.layer_source(&id).unwrap().unwrap();
    assert_eq!(report.rights.redistribution, UseDecision::Conditional);
    assert!(
        report
            .rights
            .notice
            .unwrap()
            .contains("verified numeric GeoTIFF")
    );
    for usage in [
        CatalogUse::Redistribution,
        CatalogUse::Embedding,
        CatalogUse::Printing(&[]),
    ] {
        assert!(s.require_snapshot_use(&report.snapshot, usage).is_err());
    }
    let credit = report.snapshot.licence.attribution.as_deref().unwrap();
    s.require_snapshot_use(&report.snapshot, CatalogUse::Printing(&[credit]))
        .unwrap();
    let mut bundle: carto_catalog::DescriptorBundle =
        serde_json::from_str(carto_catalog::BUNDLED_DESCRIPTORS).unwrap();
    let d = bundle
        .descriptors
        .iter_mut()
        .find(|d| d.id == DATASET)
        .unwrap();
    d.licence.note = Some("Updated terms awaiting review".into());
    s.set_acquisition_catalog(Arc::new(Catalog::from_bundle(bundle).unwrap()));
    let revised = s.layer_source(&id).unwrap().unwrap();
    assert_eq!(revised.rights.redistribution, UseDecision::Unknown);
    assert!(
        s.require_snapshot_use(&revised.snapshot, CatalogUse::Printing(&[credit]))
            .is_err()
    );
    assert!(s.gebco_evidence(&id).unwrap().matched);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("refused.tif");
    assert!(matches!(
        s.export_gebco(&id, &out),
        Err(SessionError::Validation(problems))
            if problems.iter().any(|p| p.code == "catalog_use_restricted")
    ));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn gebco_refuses_mismatched_or_absent_source_types_and_redacts_evidence() {
    let mut s = Session::new("Solent");
    let id = acquire(&mut s, "gebco.2026-sub-ice");
    let e = s.gebco_evidence(&id).unwrap();
    assert!(!e.matched && e.source_types.is_empty());
    assert_eq!(e.variant, Some(Variant::SubIce));
    let id = acquire(&mut s, DATASET);
    let layer = s.existing_layer(&id).unwrap();
    let Some(carto_core::LayerSource::Catalog { snapshot }) =
        &mut s.project.layer_mut(layer).unwrap().source
    else {
        panic!()
    };
    snapshot["resolved_assets"][1]["location"] =
        serde_json::json!("https://example.invalid/?token=PRIVATE");
    let e = s.gebco_evidence(&id).unwrap();
    assert_eq!(e, gebco::GebcoEvidence::unknown());
    assert!(!serde_json::to_string(&e).unwrap().contains("PRIVATE"));
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("refused.tif");
    assert!(s.export_gebco(&id, &out).is_err());
    assert!(!out.exists());
}

#[test]
fn gebco_cancellation_and_staging_failure_leave_no_layer() {
    let mut s = Session::new("Solent");
    let dir = tempfile::tempdir().unwrap();
    for stage in plan(&s, DATASET).stages {
        let job: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
        let hook_job = job.clone();
        let registry = s.jobs();
        let options = AcquisitionOptions {
            staging_dir: Some(dir.path().to_owned()),
            stage_hook: Some(Arc::new(move |entered| {
                if entered == stage
                    && let Some(id) = hook_job.get()
                {
                    assert!(registry.cancel(id).unwrap());
                }
            })),
            ..Default::default()
        };
        let snapshot = s
            .begin_acquisition(plan(&s, DATASET), JobRequest::default(), options)
            .unwrap()
            .into_new()
            .unwrap();
        job.set(snapshot.job_id().as_str().to_owned()).unwrap();
        let err = snapshot
            .prepare()
            .and_then(|p| s.commit_acquisition(p))
            .unwrap_err();
        assert!(matches!(err, SessionError::Cancelled), "{stage:?}: {err}");
        assert!(s.list_layers().is_empty());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
    assert!(require_space(dir.path(), u64::MAX).is_err());
    let file = dir.path().join("not-a-volume");
    std::fs::write(&file, []).unwrap();
    let options = AcquisitionOptions {
        staging_dir: Some(file),
        ..Default::default()
    };
    assert!(
        s.run_acquisition(plan(&s, DATASET), JobRequest::default(), options)
            .is_err()
    );
    assert!(s.list_layers().is_empty());
}

#[test]
fn gebco_registration_rejects_half_cell_shifts_wrong_endian_and_missing_values() {
    let centre = 0.5 / CELLS_PER_DEGREE - 180.;
    ELEVATION
        .check_axis(&centre.to_le_bytes(), 0, 180.)
        .unwrap();
    TID.check_axis(&centre.to_be_bytes(), 0, 180.).unwrap();
    assert!(TID.check_axis(&centre.to_le_bytes(), 0, 180.).is_err());
    assert!(TID.check_axis(&(-180f64).to_be_bytes(), 0, 180.).is_err());
    assert!(TID.check_axis(&f64::NAN.to_be_bytes(), 0, 180.).is_err());
}

#[test]
fn gebco_verified_headers_and_exact_intervals_cover_both_contiguous_layouts() {
    let d = Catalog::bundled().describe(DATASET).unwrap();
    let w = Window {
        col: 33_120,
        row: 38_880,
        width: 4,
        height: 1,
    };
    let mut bytes = 0;
    let mut requests = 0;
    for (i, layout) in [ELEVATION, TID].into_iter().enumerate() {
        let asset = &d.pinned_assets[i];
        let source = Source::new(asset, layout).unwrap();
        let header: &[u8] = if i == 0 {
            include_bytes!("../../../carto-catalog/assets/gebco/elevation-header.h5.header")
        } else {
            include_bytes!("../../../carto-catalog/assets/gebco/tid-header.nc.header")
        };
        let mut probes = 0;
        layout
            .validate(w, |at, len| {
                requests += 1;
                bytes += len;
                probes += 1;
                if at == 0 {
                    assert_eq!(header.len() as u64, len);
                    return Ok(header.to_vec());
                }
                let longitude = (2..=4).contains(&probes);
                let (offset, origin) = if longitude {
                    (layout.longitude, 180.)
                } else {
                    (layout.latitude, 90.)
                };
                let start = (at - offset) / 8;
                Ok((start..start + len / 8)
                    .flat_map(|n| {
                        let value = (n as f64 + 0.5) / CELLS_PER_DEGREE - origin;
                        if i == 0 {
                            value.to_le_bytes()
                        } else {
                            value.to_be_bytes()
                        }
                    })
                    .collect())
            })
            .unwrap();
        assert_eq!(probes, 7);
        let (offset, len) = layout.interval(w, w.row);
        assert_eq!(offset, if i == 0 { 6_719_588_636 } else { 3_360_308_860 });
        bytes += len;
        requests += 1;
        let last = Window {
            col: COLUMNS - 1,
            row: ROWS - 1,
            width: 1,
            height: 1,
        };
        let (offset, len) = source.layout.interval(last, last.row);
        assert_eq!(offset + len, source.length);
        let mut corrupt = header.to_vec();
        corrupt[0] ^= 1;
        assert!(layout.validate(w, |_, _| Ok(corrupt.clone())).is_err());
        assert!(
            layout
                .validate(w, |at, _| Ok(if at == 0 {
                    header.to_vec()
                } else {
                    vec![]
                }))
                .is_err()
        );
        let mut weak = asset.clone();
        weak.etag = Some("W/\"uncertain\"".into());
        assert!(Source::new(&weak, layout).is_err());
        let mut resized = asset.clone();
        resized.bytes = Some(source.length - 1);
        assert!(Source::new(&resized, layout).is_err());
    }
    assert_eq!(
        w.transfer(Product::for_id(DATASET).unwrap()),
        (requests, bytes)
    );
}

#[test]
fn gebco_refuses_stale_full_truncated_encoded_or_misdirected_ranges() {
    use carto_data::http::HttpResponse;
    let d = Catalog::bundled().describe(DATASET).unwrap();
    let asset = &d.pinned_assets[0];
    let source = Source::new(asset, ELEVATION).unwrap();
    let reply = || HttpResponse {
        status: 206,
        request_bytes: 0,
        header_bytes: 0,
        bytes: vec![1, 2],
        headers: [
            ("etag".into(), vec![source.etag.into()]),
            (
                "content-range".into(),
                vec![format!("bytes 10-11/{}", source.length)],
            ),
        ]
        .into_iter()
        .collect(),
    };
    let validate =
        |r: &HttpResponse| check_interval(r, &asset.location, source.etag, source.length, 10, 2);
    validate(&reply()).unwrap();
    for status in [200, 302, 412, 416] {
        assert!(validate(&HttpResponse { status, ..reply() }).is_err());
    }
    let mut short = reply();
    short.bytes.pop();
    assert!(validate(&short).is_err());
    for (key, value) in [
        ("etag", "\"stale\""),
        ("content-length", "3"),
        ("content-encoding", "gzip"),
        ("content-range", "bytes 12-13/7466018396"),
    ] {
        let mut wrong = reply();
        wrong.headers.insert(key.into(), vec![value.into()]);
        assert!(validate(&wrong).is_err());
    }
}

/// Run the normal acquisition lifecycle with only the validated descriptor's
/// transport swapped for a test server. No test URL hook in the public API.
struct Loopback;

impl TerrainRunner for Loopback {
    fn stages(&self) -> &'static [Stage] {
        GebcoRunner.stages()
    }

    fn run(
        &self,
        plan: &AcquisitionPlan,
        d: &DatasetDescriptor,
        cx: &mut StageContext<'_>,
    ) -> Result<TerrainDelivered, SessionError> {
        cx.enter(Stage::ResolveRelease)?;
        let w = Window::covering(plan.area.bounds).unwrap();
        assert!(w.supported() && !w.cached());
        assert!(cx.checkpoint.is_none());
        GebcoRunner::acquire_window(cx, d, w, Product::for_id(&d.id).unwrap())
    }
}

#[test]
fn gebco_remote_ranges_enforce_total_without_a_journal() {
    use crate::acquisition::{AcquisitionLimits, Runner};
    use carto_testkit::catalog::server::{Fault, FaultServer};
    let w = Window {
        col: 33_120,
        row: 38_880,
        width: 16,
        height: 8,
    };
    let (calls, cap) = w.transfer(Product::for_id(DATASET).unwrap());
    for mode in ["success", "redirect", "retry", "ignored"] {
        let server = FaultServer::start();
        let s = Session::new("Bounded GEBCO");
        let plan = s
            .catalog_plan(PlanRequest {
                dataset_id: DATASET.into(),
                area: AreaKind::TypedBounds { bounds: w.bounds() },
                area_rule: Default::default(),
                clip: true,
                layer_name: None,
                credential: CredentialRef::None,
                zoom: None,
                service_options: None,
                ogc_imagery: None,
            })
            .unwrap();
        let options = AcquisitionOptions {
            limits: AcquisitionLimits {
                max_download_bytes: cap,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut snapshot = s
            .begin_acquisition(plan, JobRequest::default(), options)
            .unwrap()
            .into_new()
            .unwrap();
        assert!(server.requests().is_empty());
        snapshot.capture.runner = Runner::Terrain(&Loopback);
        for (i, layout) in [ELEVATION, TID].into_iter().enumerate() {
            let route = format!("/source{i}");
            let asset = &mut snapshot.capture.descriptor.pinned_assets[i];
            asset.location = server.url(&route);
            let length = asset.bytes.unwrap();
            let etag = asset.etag.clone().unwrap();
            let partial = |at: u64, body: Vec<u8>| Fault::Status {
                code: 206,
                headers: vec![
                    ("ETag".into(), etag.clone()),
                    (
                        "Content-Range".into(),
                        format!("bytes {at}-{}/{length}", at + body.len() as u64 - 1),
                    ),
                ],
                body,
            };
            let header: &[u8] = if i == 0 {
                include_bytes!("../../../carto-catalog/assets/gebco/elevation-header.h5.header")
            } else {
                include_bytes!("../../../carto-catalog/assets/gebco/tid-header.nc.header")
            };
            let mut replies = vec![partial(0, header.to_vec())];
            for (offset, origin, count, first, span) in [
                (layout.longitude, 180., COLUMNS, w.col, w.width),
                (layout.latitude, 90., ROWS, w.row, w.height),
            ] {
                for (start, n) in [(0, 1), (count - 1, 1), (first, span)] {
                    let data = (start..start + n)
                        .flat_map(|j| {
                            let value = (f64::from(j) + 0.5) / CELLS_PER_DEGREE - origin;
                            if i == 0 {
                                value.to_le_bytes()
                            } else {
                                value.to_be_bytes()
                            }
                        })
                        .collect();
                    replies.push(partial(offset + 8 * u64::from(start), data));
                }
            }
            for row in (w.row..w.row + w.height).rev() {
                let (at, len) = layout.interval(w, row);
                replies.push(partial(at, vec![if i == 0 { 1 } else { 11 }; len as usize]));
            }
            if i == 0 {
                match mode {
                    "ignored" => {
                        replies[0] = Fault::Status {
                            code: 200,
                            headers: vec![],
                            body: vec![0; 64 * 1024],
                        }
                    }
                    "redirect" => {
                        server.script("/alternate", vec![replies[0].clone()]);
                        replies[0] = Fault::Status {
                            code: 302,
                            headers: vec![("Location".into(), "/alternate".into())],
                            body: vec![0],
                        };
                    }
                    "retry" => replies.insert(
                        0,
                        Fault::Status {
                            code: 429,
                            headers: vec![("Retry-After".into(), "0".into())],
                            body: vec![0],
                        },
                    ),
                    _ => (),
                }
            }
            server.script(&route, replies);
        }
        let result = snapshot.prepare();
        let requests = server.requests();
        assert!(requests.iter().all(|r| r.headers.contains_key("if-match")
            && r.headers.contains_key("range")
            && !r.headers.contains_key("authorization")));
        match mode {
            "success" => {
                let prepared = result.unwrap();
                assert_eq!(prepared.snapshot.resolved_assets.len(), 2);
                assert_eq!(requests.len() as u64, calls);
            }
            "ignored" => {
                assert!(
                    result
                        .err()
                        .unwrap()
                        .to_string()
                        .contains("ignored the GEBCO range")
                );
                assert_eq!(requests.len(), 1);
            }
            _ => {
                let error = result.err().unwrap();
                assert!(
                    matches!(error, SessionError::Acquisition(AcquisitionFailure::SizeCap { bytes, cap: limit }) if bytes == cap + 1 && limit == cap),
                    "{error}"
                );
                // The extra hop consumes one byte and prevents the final range.
                assert_eq!(requests.len() as u64, calls);
            }
        }
        assert!(s.list_layers().is_empty());
    }
}
