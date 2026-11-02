//! Read-only coordinates and staged point-attribute publication use one
//! authoritative raster sampler and the shared physical result transaction.
use super::*;
use crate::raster_analysis::{RasterInput, RasterSourceSnapshot};
use carto_core::{Crs, raster_samples::*};
use carto_data::raster_samples::SampleSourceStamp;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PointReadRequest {
    pub input: RasterInput,
    pub points_crs: Crs,
    pub sampling: PointSampling,
    pub coordinates: Vec<Option<[f64; 2]>>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct PointReadReport {
    pub revision: u64,
    pub evidence: Option<PointSampleEvidence>,
    pub values: Vec<PointValue>,
    pub counts: SampleCounts,
    pub warnings: Vec<String>,
}
pub struct PointRead {
    raster: RasterSourceSnapshot,
    request: PointReadRequest,
}
impl Session {
    pub fn snapshot_point_samples(
        &self,
        request: PointReadRequest,
    ) -> Result<PointRead, SessionError> {
        if request.coordinates.is_empty()
            || request.coordinates.len() > 4096
            || request.sampling.band == 0
        {
            return Err(error(
                "Inspect between 1 and 4,096 positions and choose a one-based band",
            ));
        }
        Ok(PointRead {
            raster: self.snapshot_raster_input(request.input)?,
            request,
        })
    }
}
impl PointRead {
    pub fn read(self, control: &TerrainReadControl) -> Result<PointReadReport, SessionError> {
        let folder = crate::TerrainAssetStore::new().root()?;
        self.raster.read_points(
            &self.request.points_crs,
            self.request.sampling,
            folder.path(),
            control,
            |r| {
                let mut counts = SampleCounts::default();
                let mut values = Vec::with_capacity(self.request.coordinates.len());
                let evidence = if let Some(r) = r {
                    for xy in self.request.coordinates {
                        let value = r.sample(xy)?;
                        counts.observe(value);
                        values.push(value);
                    }
                    Some(r.evidence.clone())
                } else {
                    for xy in self.request.coordinates {
                        control.check_cancelled()?;
                        let value = if xy.is_none() {
                            SampleMissing::MissingPoint
                        } else {
                            SampleMissing::MissingTile
                        }
                        .into();
                        counts.observe(value);
                        values.push(value);
                    }
                    None
                };
                let warnings = sample_warnings(evidence.as_ref(), &counts);
                Ok(PointReadReport {
                    revision: self.raster.revision,
                    evidence,
                    values,
                    counts,
                    warnings,
                })
            },
        )
    }
}
pub(super) fn sample_warnings(
    e: Option<&PointSampleEvidence>,
    counts: &SampleCounts,
) -> Vec<String> {
    let mut warnings = Vec::new();
    if let Some(e) = e {
        if e.vertical_reference == carto_core::terrain::VerticalReference::Unknown {
            warnings.push("The raster band has no verified vertical datum. Original point Z and sampled raster values are independent measurements.".into());
        }
        if e.band.units.trim().is_empty() {
            warnings.push("The source band has no declared unit.".into());
        }
        if e.sampling.values == carto_core::raster_preparation::RasterValueMode::PreserveRaw
            && (e.band.scale != 1. || e.band.offset != 0.)
        {
            warnings.push(format!("Raw stored values are retained. Apply scale {} and offset {} to obtain values in the declared band units.",e.band.scale,e.band.offset));
        }
    }
    for (reason, n) in &counts.missing {
        warnings.push(format!(
            "{n} point(s) have no sample: {}.",
            reason.field_value()
        ));
    }
    warnings
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SamplePointsRequest {
    pub expected_revision: u64,
    pub operation_id: ResultId,
    pub name: String,
    pub source: LayerId,
    pub key_column: String,
    pub raster: RasterInput,
    pub sampling: PointSampling,
    pub fields: SampleFields,
    pub replace: Option<ResultId>,
}
pub(super) struct SamplingWork {
    pub raster: RasterSourceSnapshot,
    pub request: SamplePointsRequest,
    pub raster_parent: Option<ResultId>,
}
pub(super) struct SampleGeneration {
    pub source: DerivedSource,
    pub record: PointSamplingRecord,
    pub stamp: SampleSourceStamp,
    pub assets: Option<StagedResultAssets>,
}
impl SamplingWork {
    pub fn prepare(
        &self,
        db: Database,
        s: ExtractSpec<'_>,
        crs: &Crs,
        ctl: &TerrainReadControl,
    ) -> Result<(PreparedExtract, SampleGeneration), SessionError> {
        let store = crate::TerrainAssetStore::new();
        let root = store.root()?;
        self.raster.read_points(crs,self.request.sampling.clone(),root.path(),ctl,|r|{
            let raster=r.ok_or_else(||error("The source tile is missing. Restore it before materializing sampled attributes."))?;
            let stage=carto_data::derived_result::prepare_sampled_points(db,s,ctl,carto_data::derived_result::SampleStage{raster,fields:&self.request.fields})?;
            let (file,added)=self.raster.sampled_source(raster,&store,ctl)?;
            let source=DerivedSource{layer_id:self.request.raster.layer,content_sha256:file.sha256.clone(),crs:raster.evidence.raster_crs.to_auth_string(),snapshot:DerivedStorage::File{file:file.clone()},parent_result:self.raster_parent};
            let record=PointSamplingRecord{key_column:self.request.key_column.clone(),fields:self.request.fields.clone(),evidence:raster.evidence.clone(),terrain:self.raster.terrain_identity(),counts:stage.sample_counts.clone()};
            Ok((stage,SampleGeneration{source,record,stamp:raster.source_stamp(),assets:added.then(||StagedResultAssets{store,files:vec![file]})}))
        })
    }
}
impl Session {
    pub fn begin_sample_points(
        &self,
        r: SamplePointsRequest,
    ) -> Result<BeginExtract, SessionError> {
        self.begin_sample_for(r, false, false)
    }
    pub(crate) fn begin_sample_for(
        &self,
        r: SamplePointsRequest,
        preview: bool,
        inline: bool,
    ) -> Result<BeginExtract, SessionError> {
        r.fields.validate().map_err(error)?;
        if r.sampling.band == 0 || r.raster.layer == r.source {
            return Err(error(
                "Choose a distinct numeric raster band and point layer",
            ));
        }
        let req = ExtractResultRequest {
            operation_id: r.operation_id,
            source: r.source,
            name: r.name.clone(),
            key_column: r.key_column.clone(),
            selection: DerivedSelection::All,
            replace: r.replace,
        };
        self.begin_vector_result(req, Some(r), preview, inline)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::raster_preparation::{RasterAlphaPolicy, RasterInterpolation, RasterValueMode};
    use serde_json::json;
    use std::fs;

    fn fixture() -> (tempfile::TempDir, Session, SamplePointsRequest) {
        let dir = tempfile::tempdir().unwrap();
        let dem = dir.path().join("elevations.tif");
        fs::copy(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../testdata/catalog-fixtures/raster/dem-nodata.tif"),
            &dem,
        )
        .unwrap();
        let points = dir.path().join("trail.geojson");
        fs::write(&points,serde_json::to_vec(&json!({"type":"FeatureCollection","features":[
          {"type":"Feature","properties":{"station":"Summit"},"geometry":{"type":"Point","coordinates":[10.015,50.035,1200.]}},
          {"type":"Feature","properties":{"station":"Gap"},"geometry":{"type":"Point","coordinates":[10.025,50.025,900.]}}
        ]})).unwrap()).unwrap();
        let mut s = Session::new("Trail with independent heights");
        let layer = s
            .import_raster(&dem, Some("Elevation"))
            .unwrap()
            .id
            .parse()
            .unwrap();
        let source = s
            .import_vector(&points, Some("Waypoints"))
            .unwrap()
            .id
            .parse()
            .unwrap();
        let r = SamplePointsRequest {
            expected_revision: s.revision(),
            operation_id: ResultId::new_v4(),
            name: "Sampled trail".into(),
            source,
            key_column: "station".into(),
            raster: RasterInput {
                layer,
                terrain_source: None,
            },
            sampling: PointSampling {
                band: 1,
                method: RasterInterpolation::Nearest,
                values: RasterValueMode::ApplyScaleOffset,
                alpha: RasterAlphaPolicy::Separate,
            },
            fields: SampleFields {
                prefix: "height".into(),
                collision: SampleFieldCollision::Refuse,
            },
            replace: None,
        };
        (dir, s, r)
    }
    fn controlled(s: &mut Session, id: &str, args: serde_json::Value) -> serde_json::Value {
        let owner = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let request = crate::InvokeRequest::new(id, args);
        let mut response = s.invoke_agent_controlled(&owner, request.clone());
        if let crate::Outcome::NeedsApproval { approval_id, .. } = response {
            s.grant_agent_approval(&owner, &approval_id).unwrap();
            response = s.invoke_agent_controlled(
                &owner,
                crate::InvokeRequest {
                    approval_id: Some(approval_id),
                    ..request
                },
            );
        }
        match response {
            crate::Outcome::Success { result, .. } => result,
            r => panic!("{id}: {r:?}"),
        }
    }
    #[test]
    fn point_sampling_agent_stages_off_lock_and_discards_stale_selection() {
        use crate::{InvokeRequest, Outcome, PreparedInvocation};
        let (_dir, mut s, request) = fixture();
        let preview = controlled(&mut s, "data.samples.preview", json!({"request":request}));
        let run = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let apply = InvokeRequest::new(
            "data.samples.apply",
            json!({"request":request,"preview_digest":preview["preview"]["preview_digest"]}),
        );
        let first = s.prepare_agent_invocation(&run, apply.clone());
        let call = match first {
            PreparedInvocation::Complete(report) => {
                let outcome = report.into_outcome();
                let Outcome::NeedsApproval { approval_id, .. } = outcome else {
                    panic!("{outcome:?}")
                };
                s.grant_agent_approval(&run, &approval_id).unwrap();
                s.prepare_agent_invocation(
                    &run,
                    InvokeRequest {
                        approval_id: Some(approval_id),
                        ..apply
                    },
                )
            }
            candidate => candidate,
        };
        let PreparedInvocation::Analysis(work) = call else {
            panic!("Expected detached point sampler");
        };
        let prepared = work.run().unwrap_or_else(|e| panic!("{}", e.to_json()));
        s.rename_layer(&request.source.to_string(), "Reviewed trail")
            .unwrap();
        assert!(matches!(
            prepared.finish(&mut s).outcome(),
            Outcome::StaleRevision { .. }
        ));
        assert!(s.project.derived_results.is_empty());
    }

    #[test]
    fn point_sampling_stop_discard_revocation_and_external_replacement_preserve_inputs() {
        for refusal in ["Stop", "Discard", "read only", "replaced"] {
            let (dir, mut session, request) = fixture();
            let before = serde_json::to_value(&session.project).unwrap();
            let revision = session.revision();
            let BeginExtract::New(work) = session.begin_sample_points(request).unwrap() else {
                panic!("expected new operation")
            };
            let job = work.job_id().unwrap().to_string();
            if refusal == "Stop" {
                session.cancel_job(&job).unwrap();
                assert!(work.prepare().is_err());
            } else {
                let preview = work.prepare().unwrap();
                if refusal == "Discard" {
                    preview.discard().unwrap();
                } else {
                    if refusal == "read only" {
                        session.set_terrain_edit_permission(false);
                    } else {
                        let original = dir.path().join("elevations.tif");
                        let replacement = dir.path().join("replacement.tif");
                        fs::copy(&original, &replacement).unwrap();
                        fs::rename(replacement, original).unwrap();
                    }
                    let digest = preview.preview().preview_digest.clone();
                    assert!(session.commit_extract_result(preview, &digest).is_err());
                }
            }
            assert_eq!(
                serde_json::to_value(&session.project).unwrap(),
                before,
                "{refusal}"
            );
            assert_eq!(session.revision(), revision, "{refusal}");
            assert!(session.inspect_results().is_empty(), "{refusal}");
            assert!(!matches!(
                session.job_record(&job).unwrap().state,
                crate::JobState::Completed
            ));
        }
    }

    #[test]
    fn point_sampling_read_only_and_controlled_result_round_trip() {
        let (dir, mut s, r) = fixture();
        let read = PointReadRequest {
            input: r.raster,
            points_crs: Crs::WGS84,
            sampling: r.sampling.clone(),
            coordinates: vec![
                Some([10.015, 50.035]),
                Some([10.025, 50.025]),
                Some([-110., 48.]),
            ],
        };
        let rev = s.revision();
        let report = controlled(&mut s, "data.samples.query", json!({"request":read}));
        assert_eq!(
            report["values"],
            json!([{"status":"valid","value":141.},{"status":"missing","reason":"nodata"},{"status":"missing","reason":"outside_coverage"}])
        );
        assert_eq!(report["evidence"]["band"]["units"], "metre");
        assert_eq!(s.revision(), rev);
        let preview = controlled(&mut s, "data.samples.preview", json!({"request":r}));
        assert_eq!(s.revision(), rev);
        assert_eq!(
            preview["preview"]["result"]["recipe"]["sources"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let accepted = json!({"request":r,"preview_digest":preview["preview"]["preview_digest"]});
        let receipt = controlled(&mut s, "data.samples.apply", accepted.clone());
        assert_eq!(controlled(&mut s, "data.samples.apply", accepted), receipt);
        assert_eq!(s.revision(), rev + 1);
        let id = r.operation_id;
        let layer = s.project.layer(LayerId(id)).unwrap();
        assert_eq!(layer.name, "Sampled trail");
        let result = s.project.derived_results[&id].clone();
        let schema = &result.outputs[0].schema;
        assert!(
            ["station", "height_value", "height_valid", "height_reason"]
                .iter()
                .all(|n| schema.iter().any(|f| &f.name == n))
        );
        let hash = result.recipe.sources[0].content_sha256.clone();
        assert_ne!(hash, result.outputs[0].content_sha256);
        let package = dir.path().join("Trail.bcarto");
        s.save_package(&package).unwrap();
        let content: serde_json::Value =
            serde_json::from_slice(&fs::read(package.join("project.json")).unwrap()).unwrap();
        assert_eq!(content["schema_version"], 23);
        let schema_validator =
            jsonschema::validator_for(&carto_core::schema::project().to_value()).unwrap();
        assert!(schema_validator.is_valid(&content));
        let mut forged = content.clone();
        forged["schema_version"] = json!(20);
        assert!(!schema_validator.is_valid(&forged));
        assert!(serde_json::from_value::<carto_core::Project>(forged).is_err());
        s.undo().unwrap();
        assert!(s.project.layer(LayerId(id)).is_none());
        s.redo().unwrap();
        assert_eq!(s.project.derived_results[&id], result);
        let mut reopened = Session::open_package(&package).unwrap();
        assert_eq!(reopened.project.derived_results[&id], result);
        let ctl = TerrainReadControl::new(32 << 20).unwrap();
        assert!(matches!(
            reopened
                .snapshot_result_status(id)
                .unwrap()
                .read(&ctl)
                .unwrap()
                .source,
            ResultSourceState::Current
        ));
        let refreshed = SamplePointsRequest {
            replace: Some(id),
            operation_id: ResultId::new_v4(),
            expected_revision: reopened.revision(),
            ..r.clone()
        };
        let BeginExtract::New(w) = reopened.begin_sample_points(refreshed).unwrap() else {
            panic!("new refresh")
        };
        let p = w.prepare().unwrap();
        assert_eq!(p.preview().delta.unchanged, 2);
        let d = p.preview().preview_digest.clone();
        reopened.commit_extract_result(p, &d).unwrap();
        assert_eq!(
            reopened.project.derived_results[&id].outputs[0].layer_id,
            Some(LayerId(id))
        );
        fs::remove_file(dir.path().join("elevations.tif")).unwrap();
        let missing = controlled(&mut reopened, "data.samples.query", json!({"request":read}));
        assert_eq!(missing["counts"]["missing"]["missing_tile"], 3);
        assert!(matches!(
            reopened
                .snapshot_result_status(id)
                .unwrap()
                .read(&ctl)
                .unwrap()
                .source,
            ResultSourceState::Unavailable { .. }
        ));
    }
}
