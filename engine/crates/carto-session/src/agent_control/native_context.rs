//! Native selection synchronization bound to the captured document incarnation.
//! Preparing selection metadata may allocate; final publication moves its owner
//! under the same tiny epoch gate used by Close, then drops the old owner outside.

use crate::{HostContext, Session, SessionError};

use super::AgentDocumentControl;

impl Session {
    pub fn set_native_host_context_for_lifecycle(
        &mut self,
        control: &AgentDocumentControl,
        context: HostContext,
        expected_revision: u64,
    ) -> Result<(), SessionError> {
        self.publish_native_context(control, context, expected_revision, || {})
    }

    fn publish_native_context(
        &mut self,
        control: &AgentDocumentControl,
        context: HostContext,
        expected_revision: u64,
        before_publication: impl FnOnce(),
    ) -> Result<(), SessionError> {
        if control.is_closed() || !control.same_document(&self.agent_document_control()) {
            return Err(SessionError::Other(
                "Native document was closed or replaced".into(),
            ));
        }
        self.check_revision(Some(expected_revision))?;
        if context.revision != expected_revision {
            return Err(SessionError::Other(
                "Native context must keep its captured revision".into(),
            ));
        }
        let prepared = self.prepare_host_context(context)?;
        before_publication();
        let publication = control.epoch.publication();
        if control.is_closed() {
            drop(publication);
            return Err(SessionError::Other(
                "Native document was closed or replaced".into(),
            ));
        }
        // Engine.session still owns the document/revision check. Only Close can
        // interpose during preparation, and its exact epoch shares this gate.
        let displaced = std::mem::replace(&mut self.context, prepared);
        self.history.revision_clock().publish(expected_revision);
        drop(publication);
        drop(displaced);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    fn context(session: &Session, width: u32) -> HostContext {
        HostContext {
            document_id: session.document_id().to_string(),
            revision: session.revision(),
            selected_layer_ids: Vec::new(),
            selected_feature_ids: Vec::new(),
            selected_label_ids: Vec::new(),
            selected_art_ids: Vec::new(),
            active_page_id: None,
            selected_text_range: None,
            view_extent: session.view_extent(),
            canvas_size: (width, 480),
        }
    }

    #[test]
    fn old_native_selection_cannot_follow_same_uuid_replacement_at_the_current_revision() {
        let mut session = Session::new("Selection source");
        let control = session.agent_document_control();
        let saved = session.project_json().unwrap();
        session.load_project_json(&saved).unwrap();
        assert_eq!(session.document_id(), control.document_id());
        let revision = session.revision();
        let replacement_context = context(&session, 640);
        // Keep the request revision current so this proves the exact epoch
        // check independently of the reopen revision increment.
        assert!(
            session
                .set_native_host_context_for_lifecycle(&control, replacement_context, revision)
                .is_err()
        );
        assert!(session.host_context().is_none());
        let current = session.agent_document_control();
        let updated = context(&session, 900);
        session
            .set_native_host_context_for_lifecycle(&current, updated, revision)
            .unwrap();
        assert_eq!(session.host_context().unwrap().canvas_size, (900, 480));
        assert_eq!(session.revision(), revision);
    }

    #[test]
    fn close_between_native_context_preparation_and_publication_wins_without_session_wait() {
        let mut session = Session::new("Closing selection");
        let control = session.agent_document_control();
        let previous = context(&session, 640);
        session
            .set_native_host_context_for_lifecycle(&control, previous, 0)
            .unwrap();
        let next = context(&session, 900);
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let worker_control = control.clone();
        let worker_entered = entered.clone();
        let worker_release = release.clone();
        let worker = std::thread::spawn(move || {
            let result = session.publish_native_context(&worker_control, next, 0, || {
                worker_entered.wait();
                worker_release.wait();
            });
            (session, result)
        });
        entered.wait();
        control.invalidate();
        assert!(
            control.is_closed(),
            "Close acknowledges before the worker resumes"
        );
        release.wait();
        let (session, result) = worker.join().unwrap();
        assert!(result.is_err());
        assert_eq!(session.host_context().unwrap().canvas_size, (640, 480));
        assert_eq!(session.revision(), 0);
    }

    #[test]
    fn native_context_refuses_an_edited_revision_and_mismatched_payload_revision() {
        let mut session = Session::new("Revision source");
        let control = session.agent_document_control();
        let old = context(&session, 640);
        session.set_crs("EPSG:4326").unwrap();
        assert!(matches!(
            session.set_native_host_context_for_lifecycle(&control, old.clone(), 0),
            Err(SessionError::StaleRevision {
                expected: 0,
                actual: 1
            })
        ));
        assert!(
            session
                .set_native_host_context_for_lifecycle(&control, old, 1)
                .is_err()
        );
        assert!(session.host_context().is_none());
    }
}
