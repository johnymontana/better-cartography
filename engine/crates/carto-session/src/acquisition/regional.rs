//! Import a bounded, explicitly reviewed distribution. Stage the exact
//! bytes before opening GDAL, without granting the assistant a file reader.
use crate::{PreparedVectorImport, Session, SessionError, VectorImportSnapshot};
use carto_catalog::{
    Area, AreaKind, Completeness, CredentialRef, Release, SourceSnapshot,
    regional::{self, RegionalSource},
};
use serde_json::Value;
use std::{collections::BTreeSet, io::Read, path::Path};

const MAX: u64 = 8 * 1024 * 1024;
fn invalid(reason: &str) -> SessionError {
    SessionError::Other(reason.into())
}

pub struct RegionalVector {
    _work: tempfile::TempDir,
    basis: VectorImportSnapshot,
    source: &'static RegionalSource,
    digest: String,
    rows: u64,
    revision: u64,
}

fn validate_linz(bytes: &[u8]) -> Result<u64, SessionError> {
    let bad = || {
        invalid(
            "Choose a WGS84 GeoJSON export from LINZ 50327 with distinct t50_fid values and up to 2,000 river lines.",
        )
    };
    let json: Value = serde_json::from_slice(bytes).map_err(|_| bad())?;
    let rows = json["features"].as_array().ok_or_else(bad)?;
    if json["type"] != "FeatureCollection"
        || json.get("crs").is_some()
        || !(1..=2000).contains(&rows.len())
    {
        return Err(bad());
    }
    let mut ids = BTreeSet::new();
    for row in rows {
        let id = row["properties"]["t50_fid"].as_u64().ok_or_else(bad)?;
        let line = &row["geometry"];
        let points = line["coordinates"].as_array().ok_or_else(bad)?;
        if !ids.insert(id)
            || row["type"] != "Feature"
            || line["type"] != "LineString"
            || points.len() < 2
            || points.iter().any(|p| {
                !p.as_array()
                    .is_some_and(|a| a.len() == 2 && a.iter().all(Value::is_number))
            })
        {
            return Err(bad());
        }
    }
    Ok(rows.len() as u64)
}
impl RegionalVector {
    /// Only the native host supplies a security-scoped file. The two
    /// published extracts are immutable, credited and visibly labelled.
    pub fn stage(id: &str, path: Option<&Path>) -> Result<RegionalFile, SessionError> {
        let bad = || invalid("Choose the permitted regional file, not a metadata page or service.");
        let source = regional::source(id).ok_or_else(bad)?;
        let (bytes, rows) = match (id, path) {
            (_, None) => (regional::sample(id).ok_or_else(bad)?.to_vec(), 1),
            (regional::NZ, Some(p))
                if p.is_absolute()
                    && p.is_file()
                    && p.extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("geojson")) =>
            {
                let mut data = vec![];
                std::fs::File::open(p)
                    .map_err(|_| bad())?
                    .take(MAX + 1)
                    .read_to_end(&mut data)
                    .map_err(|_| bad())?;
                if data.len() as u64 > MAX {
                    return Err(invalid("Choose a GeoJSON export of at most 8 MiB."));
                }
                let n = validate_linz(&data)?;
                (data, n)
            }
            _ => return Err(bad()),
        };
        let work = tempfile::tempdir().map_err(|_| bad())?;
        std::fs::write(work.path().join("region.geojson"), &bytes).map_err(|_| bad())?;
        Ok(RegionalFile {
            work,
            source,
            digest: crate::catalog_service::sha256_hex(&bytes),
            rows,
        })
    }
    pub fn prepare(self) -> Result<PreparedRegion, SessionError> {
        let mut vector = self.basis.prepare()?;
        let r = self.source;
        let b = carto_catalog::GeographicBounds::from_bbox(
            vector
                .lonlat_extent()?
                .ok_or_else(|| invalid("No features in this export."))?,
        );
        r.verify(&r.delivery, &b).map_err(invalid)?;
        let area = Area::freeze(
            AreaKind::Place {
                name: r.title.clone(),
                provider: "manual".into(),
                bounds: b,
            },
            b,
            "EPSG:4326",
            b.to_bbox(),
            self.revision,
        )
        .ok_or_else(|| invalid("Invalid regional footprint."))?;
        let detail = r.vector_detail();
        let credit = Some(r.credit.clone());
        let snapshot = SourceSnapshot {
            firms: None,
            overture: None,
            survey: None,
            class_legend: None,
            dataset_id: r.dataset_id.clone(),
            provider_id: r.dataset_id.split('.').next().unwrap().into(),
            release: Release {
                id: r.edition.clone(),
                date: None,
                pinned: true,
                verified_on: None,
                note: Some(detail.into()),
            },
            plan_id: r.plan_id(&self.digest),
            requested_area: area,
            delivered_area: Some(b),
            requested_detail: Some(r.delivery.clone()),
            delivered_detail: Some(detail.into()),
            delivered_count: Some(self.rows),
            completeness: Completeness::Complete,
            resolved_assets: vec![],
            transformations: vec![
                r.limits.clone(),
                format!("{} · SHA-256 {}", r.host, self.digest),
            ],
            feature_key: None,
            licence: r.licence(),
            attribution: credit,
            retrieved_on: super::utc_today(),
            credential: CredentialRef::None,
            imagery: None,
            ogc_imagery: None,
            lookout: None,
        };
        vector.set_layer_source(carto_core::LayerSource::Catalog {
            snapshot: serde_json::to_value(snapshot)?,
        });
        Ok(PreparedRegion(vector))
    }
}
pub struct RegionalFile {
    work: tempfile::TempDir,
    source: &'static RegionalSource,
    digest: String,
    rows: u64,
}
pub struct PreparedRegion(PreparedVectorImport);

impl Session {
    pub fn review_region(&self, file: RegionalFile) -> Result<RegionalVector, SessionError> {
        let label = if file.source.dataset_id == regional::NZ {
            "Local export"
        } else {
            "Sample"
        };
        let basis = self.snapshot_vector_import(
            &file.work.path().join("region.geojson"),
            Some(&format!("{} · {label}", file.source.title)),
        )?;
        Ok(RegionalVector {
            _work: file.work,
            basis,
            source: file.source,
            digest: file.digest,
            rows: file.rows,
            revision: self.revision(),
        })
    }
    pub fn add_region(
        &mut self,
        prepared: PreparedRegion,
    ) -> Result<crate::LayerSummary, SessionError> {
        self.commit_vector_import(prepared.0)
    }
}
#[test]
fn regional_vectors_reopen_offline_with_credit_and_refuse_metadata() {
    let _offline = carto_data::http::NetworkDenied::enter();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("export.geojson");
    let example=br#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"t50_fid":1},"geometry":{"type":"LineString","coordinates":[[174.71,-41.1],[174.72,-41.11]]}}]}"#;
    std::fs::write(&file, example).unwrap();
    for id in [regional::QC, regional::AU, regional::NZ] {
        let (mut s, _project_dir, page, _frame) = crate::art::attribution_tests::session();
        let selected =
            RegionalVector::stage(id, (id == regional::NZ).then_some(file.as_path())).unwrap();
        let prepared = s.review_region(selected).unwrap().prepare().unwrap();
        let layer = s.add_region(prepared).unwrap();
        let package = dir.path().join(format!("{id}.bcarto"));
        s.add_attribution(&page, crate::art::attribution_tests::spec())
            .unwrap();
        s.save_package(&package).unwrap();
        s.undo().unwrap();
        s.undo().unwrap();
        assert!(s.list_layers().is_empty());
        drop(s);
        let mut reopened = Session::open_package(&package).unwrap();
        let saved = reopened.layer_source(&layer.id).unwrap().unwrap().snapshot;
        assert_eq!(saved.dataset_id, id);
        assert_eq!(
            saved.attribution.as_deref(),
            Some(regional::source(id).unwrap().credit.as_str())
        );
        assert_eq!(saved.delivered_count, Some(1));
        let (table, _, _) = reopened.layer_table(&layer.id).unwrap();
        let (columns, expected) = match id {
            regional::QC => (
                "NOM AS basin, NIVEAU AS depth",
                serde_json::json!({"basin":"Étang du Moulin","depth":2}),
            ),
            regional::AU => (
                r#""year" AS observed, certainty, tide_datum"#,
                serde_json::json!({"observed":1999,"certainty":"unstable data","tide_datum":"0.0 m AMSL"}),
            ),
            regional::NZ => ("t50_fid AS river", serde_json::json!({"river":1})),
            _ => unreachable!(),
        };
        let rows = reopened
            .database()
            .unwrap()
            .query_json(&format!(
                "SELECT {columns} FROM {}",
                carto_data::quote_ident(table)
            ))
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(serde_json::from_str::<Value>(&rows[0]).unwrap(), expected);
        check_print(&mut reopened, &page, dir.path(), &saved);
    }
    std::fs::write(&file, b"<html>not data</html>").unwrap();
    for id in [regional::QC, regional::AU, regional::NZ] {
        assert!(RegionalVector::stage(id, Some(&file)).is_err());
    }
}

#[cfg(test)]
pub(super) fn check_print(s: &mut Session, page: &str, dir: &Path, snapshot: &SourceSnapshot) {
    use crate::{JobRequest, PageExportFormat, PageExportOptions, catalog_rights::CatalogUse};
    use carto_catalog::UseDecision;
    let credit = snapshot.attribution.as_deref().unwrap();
    assert!(
        s.require_snapshot_use(snapshot, CatalogUse::Printing(&[]))
            .is_err()
    );
    assert!(
        s.require_snapshot_use(snapshot, CatalogUse::Printing(&[credit]))
            .is_ok()
    );
    let refused = |edit: fn(&mut SourceSnapshot)| {
        let mut altered = snapshot.clone();
        edit(&mut altered);
        assert_eq!(
            altered.edition_rights(s.catalog()).printing,
            UseDecision::Unknown
        );
    };
    refused(|a| a.licence.name = None);
    refused(|a| a.requested_detail = None);
    refused(|a| a.requested_detail = Some("HTML".into()));
    refused(|a| a.requested_area.source_crs = "EPSG:3857".into());
    refused(|a| a.requested_area.bounds.west -= 0.01);
    refused(|a| a.plan_id.clear());
    refused(|a| {
        a.overture = Some(carto_catalog::OvertureSubset {
            options: Default::default(),
            local_sha256: "a".repeat(64),
        });
    });
    refused(|a| a.transformations.clear());
    refused(|a| {
        let AreaKind::Place { bounds, .. } = &mut a.requested_area.kind else {
            panic!("expected regional place")
        };
        bounds.west += 0.00001;
    });
    if snapshot.delivered_count.is_some() {
        refused(|a| a.transformations[0].clear());
        refused(|a| a.transformations[1].push('0'));
        refused(|a| a.release.note = None);
        refused(|a| {
            a.delivered_detail = Some("Full regional coverage".into());
            a.release.note.clone_from(&a.delivered_detail);
        });
    }
    if regional::sample(&snapshot.dataset_id).is_some() {
        // An internally consistent but smaller envelope still cannot replace
        // the bounds of the installed one-feature extract.
        refused(|a| {
            let b = &mut a.requested_area.bounds;
            b.west += (b.east - b.west) / 2.;
            let AreaKind::Place { bounds, .. } = &mut a.requested_area.kind else {
                panic!("expected regional place")
            };
            *bounds = *b;
            a.requested_area.source_extent = b.to_bbox();
            a.delivered_area = Some(*b);
        });
    }
    match snapshot.dataset_id.as_str() {
        regional::QC | regional::AU => refused(|a| a.delivered_count = Some(2)),
        regional::NZ => refused(|a| a.delivered_count = Some(2001)),
        regional::AFRICA => refused(|a| a.delivered_detail = Some("count_wet".into())),
        regional::BRASIL => {
            refused(|a| a.class_legend = None);
            refused(|a| a.class_legend.as_mut().unwrap().classes.clear());
        }
        _ => unreachable!(),
    }

    // The shared attribution fixture starts over Europe. Fit the layer before
    // export so a blank frame with a valid credit cannot pass this check.
    let frame = s.project().pages[0]
        .items
        .iter()
        .find(|n| matches!(&n.kind, carto_core::art::ArtKind::Frame { .. }))
        .unwrap()
        .id
        .to_string();
    let b = snapshot.delivered_area.unwrap();
    let extent = [b.west, b.south, b.east, b.north];
    s.set_frame(
        &frame,
        crate::FramePatch {
            fit_extent: Some(Some(extent)),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(s.frame_get(&frame).unwrap().fit_extent, Some(extent));
    let file = dir.join(format!("{}.svg", snapshot.dataset_id));
    let options = PageExportOptions {
        format: PageExportFormat::Svg,
        ..Default::default()
    };
    s.export_page(page, &file, &options, JobRequest::default(), &mut |_| true)
        .unwrap();
    let svg = std::fs::read_to_string(file).unwrap();
    assert!(svg.contains(credit));
    let doc = roxmltree::Document::parse(&svg).unwrap();
    if snapshot.delivered_count.is_some() {
        assert!(
            doc.descendants()
                .any(|n| n.has_tag_name("path") && n.has_attribute("data-id"))
        );
    } else {
        assert!(doc.descendants().any(|n| n.has_tag_name("image")));
    }
}
