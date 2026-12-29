//! The assistant's catalog plan proposal (#362) through the FFI, as JSON
//! text like the other catalog calls: an offline inspection that sends
//! nothing, starts no job and commits nothing.

use carto_session::{ProposalRequest, SessionError};

use crate::{Engine, EngineError};

#[uniffi::export]
impl Engine {
    /// A `CatalogProposal` for `request_json`, a `ProposalRequest`
    /// (`{"text": "Get trails and huts for this valley", "area": {"kind":
    /// "map_extent"}}`): the datasets that match the request's words, each
    /// planned for one area frozen at the document's current revision.
    pub fn catalog_propose(&self, request_json: String) -> Result<String, EngineError> {
        let request: ProposalRequest = serde_json::from_str(&request_json)
            .map_err(|e| EngineError::Failed(format!("catalog proposal request: {e}")))?;
        let proposal = self.with(|s| s.catalog_propose(request))?;
        serde_json::to_string(&proposal).map_err(|e| EngineError::from(SessionError::from(e)))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::Engine;

    #[test]
    fn hydrosheds_ffi_replans_and_refuses_uncovered_archives() {
        let e = Engine::new();
        let revision = e.revision();
        let area = json!({"kind":"typed_bounds","bounds":{"west":-110.85,"south":43.65,"east":-110.70,"north":43.8}});
        let q = json!({"text":"rivers and lakes in this watershed","area":area});
        let p: carto_session::CatalogProposal =
            serde_json::from_str(&e.catalog_propose(q.to_string()).unwrap()).unwrap();
        assert_eq!(p.candidates.len(), 2);
        for (c, id) in p
            .candidates
            .iter()
            .zip(["hydrosheds.rivers-na", "hydrosheds.lakes"])
        {
            assert_eq!(c.dataset_id, id);
            let plan: serde_json::Value = serde_json::from_str(
                &e.catalog_plan(serde_json::to_string(&c.plan_request).unwrap())
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(plan["plan_id"], c.plan_id);
            assert_eq!(plan["attribution"], c.attribution.as_deref().unwrap());
        }
        let mut refused = p.candidates[0].plan_request.clone();
        refused.dataset_id = "hydrosheds.rivers-gr".into();
        let plan: serde_json::Value = serde_json::from_str(
            &e.catalog_plan(serde_json::to_string(&refused).unwrap())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(plan["acquirable"], false);
        assert_eq!(e.revision(), revision);
    }

    #[test]
    fn catalog_ffi_propose_round_trips_and_replans() {
        let engine = Engine::new();
        let revision = engine.revision();
        let request = json!({"text": "Get trails and huts for this valley",
                             "area": {"kind": "map_extent"}});
        let reply = engine.catalog_propose(request.to_string()).unwrap();
        let direct = engine
            .with(|s| s.catalog_propose(serde_json::from_value(request).unwrap()))
            .unwrap();
        // The reply is the engine's JSON exactly, as `carto catalog propose
        // --json` and catalog.proposal.get return it.
        assert_eq!(reply, serde_json::to_string(&direct).unwrap());
        let value: serde_json::Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(value["candidates"][0]["dataset_id"], "overture.places");
        assert_eq!(
            value["candidates"][1]["dataset_id"],
            "overture.transportation"
        );
        // Each candidate's plan request, sent to Engine.catalog_plan as the
        // catalog sends it, gives the same plan id.
        for candidate in value["candidates"].as_array().unwrap() {
            let plan = engine
                .catalog_plan(candidate["plan_request"].to_string())
                .unwrap();
            let plan: serde_json::Value = serde_json::from_str(&plan).unwrap();
            assert_eq!(plan["plan_id"], candidate["plan_id"]);
        }
        let old =
            json!({"text":"Get buildings from 2026-09-23.1 here", "area":{"kind":"map_extent"}});
        let proposal: carto_session::CatalogProposal =
            serde_json::from_str(&engine.catalog_propose(old.to_string()).unwrap()).unwrap();
        let c = &proposal.candidates[0];
        let review = c.release_review.as_ref().unwrap();
        assert_eq!(review.retired, "2026-09-23.1");
        assert_eq!(review.replacement, c.release_id);
        assert_eq!(engine.revision(), revision);
        assert!(engine.job_list().is_empty());
        assert!(engine.catalog_propose("{".into()).is_err());
        let empty = json!({"text": "", "area": {"kind": "map_extent"}});
        assert!(engine.catalog_propose(empty.to_string()).is_err());
    }
}
