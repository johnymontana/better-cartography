//! Explicit native acceptance; a model cannot manufacture edit admission.
use crate::{Engine, EngineError, NativeEditAdmission};
use std::sync::Arc;
#[uniffi::export]
impl Engine {
    /// Native-host-only typed row compensation. No model/JSON admission exists.
    pub fn revert_proposal_row(
        &self,
        admission: Arc<NativeEditAdmission>,
        spec_json: String,
    ) -> Result<String, EngineError> {
        let spec: carto_session::ProposalRowRevertSpec = serde_json::from_str(&spec_json)
            .map_err(|error| EngineError::Failed(error.to_string()))?;
        self.with(|s| {
            let prior = s.change_origin();
            s.set_change_origin(carto_session::ChangeOrigin::Agent);
            let result = s.with_native_edit(&admission.document, &admission.commit, |s| {
                Ok(match s.revert_proposal_row(spec) {
                    Ok(result) => result.into_outcome(),
                    Err(error) => error.into_outcome(),
                })
            });
            self.queue_events(s);
            s.set_change_origin(prior);
            Ok(result?.to_json())
        })
    }
    pub fn apply_proposal(
        &self,
        admission: Arc<NativeEditAdmission>,
        operation_id: String,
    ) -> Result<String, EngineError> {
        self.apply_proposal_variant(admission, operation_id, None)
    }

    /// Native manual comparison submits the same inspected variant through
    /// the normal proposal commit, preserving the actual author in history.
    /// No tool accepts an origin, an admission or a replacement step list.
    pub fn apply_manual_title_variant(
        &self,
        admission: Arc<NativeEditAdmission>,
        operation_id: String,
        variant: String,
        title_id: String,
        revision: u64,
    ) -> Result<String, EngineError> {
        self.with(|s| {
            let prior = s.change_origin();
            s.set_change_origin(carto_session::ChangeOrigin::Manual);
            let result = s.with_native_edit(&admission.document, &admission.commit, |s| {
                s.apply_manual_title_variant(&operation_id, &variant, &title_id, revision)
            });
            self.queue_events(s);
            s.set_change_origin(prior);
            Ok(result?.to_json())
        })
    }
    pub fn apply_proposal_variant(
        &self,
        admission: Arc<NativeEditAdmission>,
        operation_id: String,
        variant: Option<String>,
    ) -> Result<String, EngineError> {
        self.with(|s| {
            let prior = s.change_origin();
            s.set_change_origin(carto_session::ChangeOrigin::Agent);
            let result = s.with_native_edit(&admission.document, &admission.commit, |s| {
                Ok(
                    match s.apply_proposal_variant(&operation_id, variant.as_deref()) {
                        Ok(result) => result.into_outcome(),
                        Err(error) => error.into_outcome(),
                    },
                )
            });
            self.queue_events(s);
            s.set_change_origin(prior);
            Ok(result?.to_json())
        })
    }
}

/// A read-only region of a staged page. The model's bounded preview API and
/// the preview required by Apply are deliberately separate.
#[derive(uniffi::Record, Clone)]
pub struct ProofSheet {
    pub width: f64,
    pub height: f64,
    pub raster: bool,
    pub generation: u64,
}

#[derive(uniffi::Record, Clone)]
pub struct ProofRegion {
    pub generation: u64,
    pub incarnation: String,
    pub revision: u64,
    pub operation: String,
    pub page: String,
    pub variant: String,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
}

#[uniffi::export]
impl Engine {
    pub fn proof_sheet(
        &self,
        incarnation: String,
        revision: u64,
        operation: String,
        page: String,
    ) -> Result<ProofSheet, EngineError> {
        self.with(|s| {
            let sheet =
                s.capture_page_detail(&incarnation, revision, &operation, &page, "Original")?;
            Ok(ProofSheet {
                width: sheet.bounds[0],
                height: sheet.bounds[1],
                raster: sheet.raster,
                generation: sheet.generation,
            })
        })
    }
    pub fn proof_region(
        &self,
        request: ProofRegion,
        control: Arc<crate::terrain::TerrainOperationControl>,
    ) -> Result<Vec<u8>, EngineError> {
        let r = request;
        let detail = self.with(|s| {
            control.control.check_cancelled()?;
            s.capture_page_detail(
                &r.incarnation,
                r.revision,
                &r.operation,
                &r.page,
                &r.variant,
            )
        })?;
        if detail.generation != r.generation {
            return Err(EngineError::Failed(
                "The comparison changed. Reopen Linked detail.".into(),
            ));
        }
        detail
            .render([r.x, r.y, r.width, r.height], r.scale, &control.control)
            .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn native_title_treatment_keeps_manual_authorship_and_exact_scope() {
        let engine = Engine::new();
        let parse = |text: String| serde_json::from_str::<serde_json::Value>(&text).unwrap();
        let page = parse(
            engine
                .page_add(json!({"size_pt":[595,842]}).to_string())
                .unwrap(),
        );
        let title = parse(engine.art_add_text(page["id"].as_str().unwrap().to_owned(),
            json!({"at_pt":[64,100],"name":"Title","content":"Watershed","font":{"family":"Helvetica","size_pt":24}}).to_string()).unwrap());
        let art = title["node"]["id"].as_str().unwrap();
        let control = engine.document_lifecycle_control();
        if let Some(last) = control.take_history_receipts().last() {
            control.acknowledge_history_receipts(last.sequence);
        }
        let revision = engine.revision();
        let variant = |pt: i32, ink: &str| {
            json!([
                {"operation":"art.text.set","arguments":{"art_id":art,"font":{"size_pt":pt}}},
                {"operation":"art.node.set","arguments":{"art_id":art,"fill":ink}}
            ])
        };
        let id = "manual-paper";
        let args = json!({"operation_id":id,"base_revision":revision,"title":"Title","rationale":"Try ink",
                          "steps":variant(32,"#112233"),"alternative_steps":variant(48,"#164977")});
        let result = parse(
            engine
                .invoke(
                    "agent.proposal.begin".into(),
                    args.to_string(),
                    Some(revision),
                    None,
                )
                .unwrap(),
        );
        assert_eq!(result["outcome"], "success", "{result}");
        let result = parse(
            engine
                .invoke(
                    "agent.proposal.preview".into(),
                    json!({"operation_id":id,"width":256,"height":340}).to_string(),
                    None,
                    None,
                )
                .unwrap(),
        );
        assert_eq!(result["outcome"], "success", "{result}");

        let cancel = crate::terrain::TerrainOperationControl::new().unwrap();
        let sheet = engine
            .proof_sheet(
                control.incarnation_id(),
                revision,
                id.into(),
                page["id"].as_str().unwrap().into(),
            )
            .unwrap();
        assert_eq!([sheet.width, sheet.height], [595., 842.]);
        assert!(!sheet.raster);
        let region = ProofRegion {
            generation: sheet.generation,
            incarnation: control.incarnation_id(),
            revision,
            operation: id.into(),
            page: page["id"].as_str().unwrap().into(),
            variant: "B".into(),
            x: 64,
            y: 96,
            width: 640,
            height: 180,
            scale: 2.,
        };
        let read = |r| engine.proof_region(r, cancel.clone());
        let full = read(ProofRegion {
            x: 0,
            y: 0,
            width: 1190,
            height: 1684,
            ..region.clone()
        })
        .unwrap();
        let crop = read(region.clone()).unwrap();
        assert_eq!(crop.len(), 640 * 180 * 4);
        assert!(crop.iter().any(|v| *v < 100));
        for (row, line) in crop.chunks_exact(640 * 4).enumerate() {
            let start = ((96 + row) * 1190 + 64) * 4;
            assert!(
                line == &full[start..start + line.len()],
                "unaligned row {row}"
            );
        }
        for variant in ["A", "Original"] {
            let other = read(ProofRegion {
                variant: variant.into(),
                ..region.clone()
            })
            .unwrap();
            assert_eq!(other.len(), crop.len());
            assert!(other != crop);
        }
        for bad in [
            ProofRegion {
                generation: 0,
                ..region.clone()
            },
            ProofRegion {
                scale: f64::NAN,
                ..region.clone()
            },
            ProofRegion {
                width: 2049,
                ..region.clone()
            },
            ProofRegion {
                x: u32::MAX,
                ..region.clone()
            },
            ProofRegion {
                page: "other".into(),
                ..region.clone()
            },
            ProofRegion {
                revision: revision + 1,
                ..region.clone()
            },
            ProofRegion {
                incarnation: "retired".into(),
                ..region.clone()
            },
            ProofRegion {
                variant: "C".into(),
                ..region.clone()
            },
        ] {
            assert!(read(bad).is_err());
        }
        cancel.cancel();
        assert!(read(region).is_err());
        assert_eq!(engine.revision(), revision);

        let admission = control.begin_native_edit().unwrap();
        assert!(
            engine
                .apply_manual_title_variant(
                    admission.clone(),
                    id.into(),
                    "B".into(),
                    "other".into(),
                    revision
                )
                .is_err()
        );
        assert!(
            engine
                .apply_manual_title_variant(
                    admission.clone(),
                    id.into(),
                    "B".into(),
                    art.into(),
                    revision + 1
                )
                .is_err()
        );
        assert_eq!(engine.revision(), revision);
        let result = parse(
            engine
                .apply_manual_title_variant(
                    admission.clone(),
                    id.into(),
                    "B".into(),
                    art.into(),
                    revision,
                )
                .unwrap(),
        );
        assert_eq!(result["outcome"], "success", "{result}");
        admission.finish();
        assert_eq!(engine.revision(), revision + 1);
        let receipts = control.take_history_receipts();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].origin, crate::ChangeOrigin::Manual);
        assert_eq!(receipts[0].label, "Apply Title Treatment B");
        assert_eq!(receipts[0].operation_id.as_deref(), Some(id));
    }
    #[test]
    fn native_proposal_apply_publishes_one_agent_history_receipt() {
        let engine = Engine::new();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trail.geojson");
        std::fs::write(&path,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}]}"#).unwrap();
        let layer = engine
            .import_vector(path.to_string_lossy().into_owned(), Some("Trail".into()))
            .unwrap();
        let revision = engine.revision();
        let control = engine.document_lifecycle_control();
        let prior = control.take_history_receipts();
        if let Some(last) = prior.last() {
            control.acknowledge_history_receipts(last.sequence);
        }
        let other = Engine::new();
        let foreign = other
            .document_lifecycle_control()
            .begin_native_edit()
            .unwrap();
        assert!(
            engine
                .apply_proposal(foreign.clone(), "native-proposal".into())
                .is_err()
        );
        foreign.finish();
        let revoked = control.begin_native_edit().unwrap();
        revoked.finish();
        assert!(
            engine
                .apply_proposal(revoked, "native-proposal".into())
                .is_err()
        );
        assert_eq!(engine.revision(), revision);
        let args = json!({"operation_id":"native-proposal","title":"Emphasize trail","rationale":"Legible in print","base_revision":revision,"steps":[{"operation":"layer.opacity.set","arguments":{"layer_id":layer.id,"opacity":0.5}}]});
        let stage: serde_json::Value = serde_json::from_str(
            &engine
                .invoke(
                    "agent.proposal.begin".into(),
                    args.to_string(),
                    Some(revision),
                    None,
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(stage["outcome"], "success");
        assert_eq!(engine.revision(), revision);
        assert!(control.take_history_receipts().is_empty());
        let preview = engine
            .invoke(
                "agent.proposal.preview".into(),
                json!({"operation_id":"native-proposal","width":32,"height":24}).to_string(),
                None,
                None,
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&preview).unwrap()["outcome"],
            "success"
        );
        let admission = control.begin_native_edit().unwrap();
        let result = engine
            .apply_proposal(admission.clone(), "native-proposal".into())
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&result).unwrap()["outcome"],
            "success",
            "{result}"
        );
        let after = engine.project_json().unwrap();
        let agent = engine.begin_agent_run(engine.document_id()).unwrap();
        let blocked = engine
            .invoke_agent_controlled(
                agent.clone(),
                "layer.opacity.set".into(),
                json!({"layer_id":layer.id,"opacity":0.75}).to_string(),
                Some(engine.revision()),
                None,
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&blocked).unwrap()["outcome"],
            "failed"
        );
        assert_eq!(engine.project_json().unwrap(), after);
        agent.stop();
        admission.finish();
        let receipts = control.take_history_receipts();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].origin, crate::ChangeOrigin::Agent);
        assert_eq!(receipts[0].label, "Assistant: Emphasize trail");
        let old = control.begin_native_edit().unwrap();
        let snapshot = engine.project_json().unwrap();
        engine.load_project_json(snapshot).unwrap();
        let replacement = engine.project_json().unwrap();
        assert!(
            engine
                .apply_proposal(old.clone(), "native-proposal".into())
                .is_err()
        );
        old.finish();
        assert_eq!(engine.project_json().unwrap(), replacement);
        let refused = engine
            .invoke(
                "agent.proposal.apply".into(),
                json!({"operation_id":"native-proposal"}).to_string(),
                None,
                None,
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&refused).unwrap()["outcome"],
            "unavailable"
        );
    }
    #[test]
    fn native_row_compensation_requires_exact_proof_and_emits_one_agent_receipt() {
        let engine = Engine::new();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trail.geojson");
        std::fs::write(&path,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}]}"#).unwrap();
        let layer = engine
            .import_vector(path.to_string_lossy().into_owned(), Some("Trail".into()))
            .unwrap();
        let owner = engine.document_lifecycle_control();
        let args = json!({"operation_id":"row-proof","title":"Fade trail","rationale":"Compare","base_revision":engine.revision(),"steps":[{"operation":"layer.opacity.set","arguments":{"layer_id":layer.id,"opacity":0.5}}]});
        engine
            .invoke("agent.proposal.begin".into(), args.to_string(), None, None)
            .unwrap();
        engine
            .invoke(
                "agent.proposal.preview".into(),
                json!({"operation_id":"row-proof","width":32,"height":24}).to_string(),
                None,
                None,
            )
            .unwrap();
        let apply = owner.begin_native_edit().unwrap();
        let applied: serde_json::Value = serde_json::from_str(
            &engine
                .apply_proposal(apply.clone(), "row-proof".into())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(applied["outcome"], "success");
        apply.finish();
        let receipts = owner.take_history_receipts();
        if let Some(last) = receipts.last() {
            owner.acknowledge_history_receipts(last.sequence);
        }
        let before = engine.project_json().unwrap();
        let revision = engine.revision();
        let spec = json!({"operation_id":"compensate","proposal_operation_id":"row-proof","row_id":0,"expected_revision":revision}).to_string();
        let other = Engine::new();
        let foreign = other
            .document_lifecycle_control()
            .begin_native_edit()
            .unwrap();
        assert!(
            engine
                .revert_proposal_row(foreign.clone(), spec.clone())
                .is_err()
        );
        foreign.finish();
        let revoked = owner.begin_native_edit().unwrap();
        revoked.finish();
        assert!(engine.revert_proposal_row(revoked, spec.clone()).is_err());
        let refused = engine
            .invoke("agent.proposal.revert".into(), spec.clone(), None, None)
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&refused).unwrap()["outcome"],
            "unavailable"
        );
        let wrapper = engine.invoke("capability.registry.run".into(), json!({"id":"agent.proposal.revert","arguments":serde_json::from_str::<serde_json::Value>(&spec).unwrap()}).to_string(), None, None).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&wrapper).unwrap()["outcome"],
            "unavailable"
        );
        assert_eq!(engine.project_json().unwrap(), before);
        let native = owner.begin_native_edit().unwrap();
        assert!(engine.revert_proposal_row(native.clone(), json!({"operation_id":"bad","proposal_operation_id":"row-proof","row_id":0,"expected_revision":revision,"inverse":{}}).to_string()).is_err());
        let result = engine
            .revert_proposal_row(native.clone(), spec.clone())
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&result).unwrap()["outcome"],
            "success"
        );
        let retry = engine.revert_proposal_row(native.clone(), spec).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&retry).unwrap()["outcome"],
            "success"
        );
        native.finish();
        assert_eq!(engine.revision(), revision + 1);
        let receipts = owner.take_history_receipts();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].origin, crate::ChangeOrigin::Agent);
        assert_eq!(receipts[0].label, "Assistant: Revert proposal change");
        let step = receipts[0].step_id.clone().unwrap();
        let undo = owner.begin_native_edit().unwrap();
        engine.undo_native_step(undo.clone(), step.clone()).unwrap();
        undo.finish();
        assert_eq!(engine.list_layers()[0].opacity, 0.5);
        let status: serde_json::Value = serde_json::from_str(
            &engine
                .invoke(
                    "agent.proposal.check".into(),
                    json!({"operation_id":"row-proof"}).to_string(),
                    None,
                    None,
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(status["result"]["rows"][0]["revert_state"], "conflict");
        let redo = owner.begin_native_edit().unwrap();
        engine.redo_native_step(redo.clone(), step).unwrap();
        redo.finish();
        assert_eq!(engine.list_layers()[0].opacity, 1.0);
        let stale = owner.begin_native_edit().unwrap();
        engine
            .load_project_json(engine.project_json().unwrap())
            .unwrap();
        assert!(engine.revert_proposal_row(stale.clone(), json!({"operation_id":"later","proposal_operation_id":"row-proof","row_id":0,"expected_revision":engine.revision()}).to_string()).is_err());
        stale.finish();
    }
}
