//! Restore durable constraint facts, never approval or fresh user authority.

use super::*;
use crate::{AgentRunControl, Outcome};
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConstraintFacts {
    conversation_id: uuid::Uuid,
    records: Vec<ConstraintRecord>,
    retired_ids: Vec<String>,
}

impl Session {
    /// Host-only bootstrap from the document's private conversation store.
    /// Original scope, lifetime and provenance survive; removed layers become
    /// stale targets. This grants no operation, approval or user-event receipt.
    pub fn restore_agent_constraint_facts(
        &mut self,
        control: &AgentRunControl,
        json: &str,
        expected_revision: u64,
    ) -> Outcome {
        const SCOPE: &str = "host.constraint_facts.restore";
        if let Err(refusal) = self.check_agent_control(control, SCOPE) {
            return refusal;
        }
        if self.revision() != expected_revision {
            return Outcome::StaleRevision {
                expected: expected_revision,
                actual: self.revision(),
            };
        }
        let facts: ConstraintFacts = match serde_json::from_str(json) {
            Ok(facts) => facts,
            Err(error) => {
                return Outcome::Failed {
                    message: format!("Invalid stored constraint facts: {error}"),
                };
            }
        };
        let mut ids = BTreeSet::new();
        for record in &facts.records {
            // A missing layer is historical data, not permission to widen to
            // the whole document. Validate other fields before marking it stale.
            let mut semantic = record.clone();
            semantic.scope.layer_ids.clear();
            if record.id.is_empty()
                || !ids.insert(record.id.clone())
                || record.lifetime.kind == LifetimeKind::Document
                || self.constraint_problem(&semantic).is_some()
            {
                return Outcome::Failed { message: "Stored constraint facts do not match this document or their original lifetime/shape.".into() };
            }
        }
        if facts.retired_ids.iter().any(|id| {
            self.context.constraints.iter().any(|record| {
                record.id == *id && record.lifetime.kind != LifetimeKind::Conversation
            })
        }) {
            return Outcome::Denied {
                diagnostic: Some("Only an actual conversation switch ends conversation-lifetime facts. Revoke other constraints explicitly.".into()),
                reason_code: "host.constraint_lifetime".into(), scope: SCOPE.into(),
            };
        }
        let mut prepared = self.context.clone();
        let switched = prepared
            .conversation
            .is_some_and(|id| id != facts.conversation_id);
        let mut retired = facts.retired_ids.into_iter().collect::<BTreeSet<_>>();
        prepared.constraints.retain(|record| {
            let ended = record.lifetime.kind == LifetimeKind::Conversation
                && (switched || retired.contains(&record.id));
            if ended {
                retired.insert(record.id.clone());
            }
            !ended
        });
        let mut expired = BTreeSet::new();
        for record in facts.records {
            // Current in-memory results are newer than a persisted snapshot.
            // In particular, an old expiry must not retire a newly extended fact.
            if prepared
                .constraints
                .iter()
                .any(|current| current.id == record.id)
            {
                continue;
            }
            if record.active && !record.is_live(expected_revision) {
                expired.insert(record.id.clone());
                continue;
            }
            prepared.constraints.push(record);
        }
        for record in &prepared.constraints {
            if record.active && !record.is_live(expected_revision) {
                expired.insert(record.id.clone());
            }
        }
        prepared.conversation = Some(facts.conversation_id);
        prepared.mark_removed(&self.project, expected_revision);
        let displaced = match self.claim_agent_external_effect(control, SCOPE, |session| {
            std::mem::replace(&mut session.context, prepared)
        }) {
            Ok(displaced) => displaced,
            Err(refusal) => return refusal,
        };
        drop(displaced);
        let live: Vec<_> = self
            .context
            .constraints
            .iter()
            .filter(|record| record.is_live(expected_revision))
            .collect();
        Outcome::Success {
            revision: expected_revision,
            result: json!({
                "conversation_id": facts.conversation_id,
                "constraints": live,
                "retired_ids": retired,
                "expired_ids": expired,
            }),
            summary:
                "Revalidated stored constraint facts; restored no approval or execution authority."
                    .into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(session: &Session, id: &str, kind: LifetimeKind) -> ConstraintRecord {
        ConstraintRecord {
            id: id.into(),
            kind: ConstraintKind::PreserveManualLabels,
            region_crs: Some("EPSG:3857".into()),
            text: "Keep my manual placements".into(),
            value: None,
            scope: ConstraintScope {
                document_id: session.document_id().to_string(),
                layer_ids: vec![],
                region: None,
                stale_layer_ids: vec![],
            },
            provenance: ConstraintProvenance {
                source: ConstraintSource::UserConfirmed,
                event_id: Some(17),
                stated_at_revision: u64::MAX,
            },
            lifetime: Lifetime {
                kind,
                expires_at_revision: Some(u64::MAX),
            },
            active: true,
        }
    }

    fn restore(
        session: &mut Session,
        conversation: uuid::Uuid,
        records: &[ConstraintRecord],
        retired: &[&str],
    ) -> Outcome {
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        session.restore_agent_constraint_facts(
            &control,
            &json!({"conversation_id": conversation, "records": records, "retired_ids": retired})
                .to_string(),
            session.revision(),
        )
    }

    #[test]
    fn durable_constraint_restore_keeps_exact_host_facts_and_stale_targets_without_authority() {
        let original = Session::new("Stored facts");
        let project = original.project_json().unwrap();
        let mut fact = record(
            &original,
            "original-opaque-constraint-id",
            LifetimeKind::UntilRevoked,
        );
        let removed = uuid::Uuid::new_v4().to_string();
        fact.scope.layer_ids.push(removed.clone());
        let mut reopened = Session::new("Fresh process");
        reopened.load_project_json(&project).unwrap();
        let revision = reopened.revision();
        let conversation = uuid::Uuid::new_v4();
        assert!(matches!(
            restore(&mut reopened, conversation, &[fact.clone()], &[]),
            Outcome::Success { .. }
        ));
        let actual = &reopened.constraints()[0];
        assert_eq!(actual.id, fact.id);
        assert_eq!(actual.provenance, fact.provenance);
        assert_eq!(actual.lifetime, fact.lifetime);
        assert_eq!(actual.region_crs, fact.region_crs);
        assert!(actual.scope.layer_ids.is_empty());
        assert_eq!(actual.scope.stale_layer_ids, [removed]);
        assert_eq!(reopened.revision(), revision);
        assert!(!reopened.can_undo());
        assert!(reopened.pending_approvals().is_empty());
        // A fresh run has no trusted user-event lease just because an old fact
        // carries a real event id. The ordinary dispatcher still asks approval.
        let request = crate::InvokeRequest::new("agent.constraint.remove", json!({"id": fact.id}));
        assert!(matches!(
            reopened.invoke(request),
            Outcome::NeedsApproval { .. }
        ));
    }

    #[test]
    fn lifetime_restoration_only_ends_actual_conversations_and_keeps_newer_engine_state() {
        let mut session = Session::new("Lifetimes");
        let first = uuid::Uuid::new_v4();
        let conversation = record(&session, "conversation", LifetimeKind::Conversation);
        let durable = record(&session, "until-revoked", LifetimeKind::UntilRevoked);
        assert!(matches!(
            restore(&mut session, first, &[conversation, durable.clone()], &[]),
            Outcome::Success { .. }
        ));
        let mut current = durable.clone();
        current.text = "The actual engine update is newer".into();
        session
            .context
            .constraints
            .iter_mut()
            .find(|c| c.id == current.id)
            .unwrap()
            .text = current.text.clone();
        assert!(matches!(
            restore(&mut session, uuid::Uuid::new_v4(), &[durable], &[]),
            Outcome::Success { .. }
        ));
        assert_eq!(session.constraints(), [current]);
        assert!(matches!(
            restore(&mut session, first, &[], &["until-revoked"]),
            Outcome::Denied { .. }
        ));
        let document = record(&session, "document", LifetimeKind::Document);
        assert!(matches!(
            restore(&mut session, first, &[document], &[]),
            Outcome::Failed { .. }
        ));
        assert_eq!(session.constraints().len(), 1);
    }

    #[test]
    fn stored_constraint_restore_refuses_foreign_replaced_stopped_and_stale_admission() {
        let mut session = Session::new("Admission");
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let mut foreign = record(&session, "foreign", LifetimeKind::UntilRevoked);
        foreign.scope.document_id = uuid::Uuid::new_v4().to_string();
        let json =
            json!({"conversation_id":uuid::Uuid::new_v4(),"records":[foreign],"retired_ids":[]})
                .to_string();
        assert!(matches!(
            session.restore_agent_constraint_facts(&control, &json, session.revision()),
            Outcome::Failed { .. }
        ));
        assert!(matches!(
            session.restore_agent_constraint_facts(&control, &json, session.revision() + 1),
            Outcome::StaleRevision { .. }
        ));
        control.stop();
        assert!(matches!(
            session.restore_agent_constraint_facts(&control, &json, session.revision()),
            Outcome::Cancelled { .. }
        ));
        let control = session
            .begin_agent_run(&session.document_id().to_string())
            .unwrap();
        let saved = session.project_json().unwrap();
        session.load_project_json(&saved).unwrap();
        assert!(matches!(
            session.restore_agent_constraint_facts(&control, &json, session.revision()),
            Outcome::Denied { .. }
        ));
        assert!(session.constraints().is_empty());
    }
}
