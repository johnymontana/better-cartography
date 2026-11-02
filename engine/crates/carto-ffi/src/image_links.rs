//! Account-local grant resolution belongs to the host. These entry points accept
//! user-selected bytes, never a file path stored in a package.
use crate::{Engine, EngineError};
use carto_session::{ImageSpec, LinkedFile};
use std::path::Path;
fn fail(e: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(e.to_string())
}

fn input(
    bookmark: String,
    source_name: String,
    bytes: Vec<u8>,
    portability: String,
) -> Result<LinkedFile, EngineError> {
    LinkedFile::prepare(
        bookmark.parse().map_err(fail)?,
        source_name,
        bytes,
        serde_json::from_value(serde_json::Value::String(portability)).map_err(fail)?,
    )
    .map_err(fail)
}

#[uniffi::export]
impl Engine {
    pub fn asset_links(&self) -> Result<String, EngineError> {
        serde_json::to_string(&self.with(|s| Ok(s.image_links()))?).map_err(fail)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn art_add_linked_image(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        document_id: String,
        expected_revision: u64,
        page_id: String,
        spec_json: String,
        bookmark: String,
        source_name: String,
        bytes: Vec<u8>,
        portability: String,
    ) -> Result<String, EngineError> {
        let spec: ImageSpec = serde_json::from_str(&spec_json).map_err(fail)?;
        let file = input(bookmark, source_name, bytes, portability)?;
        serde_json::to_string(&self.with_native_edit(&admission, |s| {
            s.add_linked_image(&document_id, expected_revision, &page_id, spec, file)
        })?)
        .map_err(fail)
    }
    pub fn asset_link_observe(
        &self,
        document_id: String,
        instance: u64,
        expected_revision: u64,
        bookmark: String,
        expected_hash: String,
        bytes: Option<Vec<u8>>,
    ) -> Result<String, EngineError> {
        let observation = carto_session::LinkObservation::prepare(&expected_hash, bytes)?;
        let bookmark = bookmark.parse().map_err(fail)?;
        serde_json::to_string(&self.with(|s| {
            s.observe_image_link(
                &document_id,
                instance,
                expected_revision,
                bookmark,
                &expected_hash,
                observation,
            )
        })?)
        .map_err(fail)
    }
    pub fn asset_link_unverify(
        &self,
        document_id: String,
        instance: u64,
        expected_revision: u64,
        bookmark: String,
        expected_hash: String,
    ) -> Result<String, EngineError> {
        let bookmark = bookmark.parse().map_err(fail)?;
        serde_json::to_string(&self.with(|s| {
            s.unverify_image_link(
                &document_id,
                instance,
                expected_revision,
                bookmark,
                &expected_hash,
            )
        })?)
        .map_err(fail)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn asset_link_relink(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        document_id: String,
        instance: u64,
        expected_revision: u64,
        old_bookmark: String,
        bookmark: String,
        source_name: String,
        bytes: Vec<u8>,
        portability: String,
    ) -> Result<String, EngineError> {
        let old = old_bookmark.parse().map_err(fail)?;
        let file = input(bookmark, source_name, bytes, portability)?;
        serde_json::to_string(&self.with_native_edit(&admission, |s| {
            s.check_image_link_instance(instance)?;
            s.relink_image(&document_id, expected_revision, old, file)
        })?)
        .map_err(fail)
    }
    pub fn asset_link_embed(
        &self,
        admission: std::sync::Arc<crate::NativeEditAdmission>,
        document_id: String,
        instance: u64,
        expected_revision: u64,
        bookmark: String,
    ) -> Result<String, EngineError> {
        let bookmark = bookmark.parse().map_err(fail)?;
        serde_json::to_string(&self.with_native_edit(&admission, |s| {
            s.check_image_link_instance(instance)?;
            s.embed_image_link(&document_id, expected_revision, bookmark)
        })?)
        .map_err(fail)
    }
    pub fn save_as_portable(
        &self,
        document_id: String,
        instance: u64,
        expected_revision: u64,
        destination: String,
    ) -> Result<String, EngineError> {
        let (snapshot, lifecycle) = self.with(|s| {
            s.check_image_link_instance(instance)?;
            Ok((
                s.snapshot_portable_package(&document_id, expected_revision)?,
                s.agent_document_control().native_commit_control()?,
            ))
        })?;
        let prepared = snapshot.prepare()?;
        let contents = self.with(|s| s.complete_package_write(prepared))?;
        contents.write_portable_new_checked(Path::new(&destination), || {
            self.with(|s| {
                contents.check_portable_origin(s)?;
                let mut permit = lifecycle.admit()?;
                permit.published();
                Ok(())
            })
            .map_err(|e| carto_session::SessionError::Constraint(e.to_string()))
        })?;
        let p = contents.project();
        serde_json::to_string(
            &serde_json::json!({"document_id":p.document_id,"parent_document_id":p.parent_document_id,"revision":p.revision,"destination":destination}),
        ).map_err(fail)
    }
}
#[cfg(test)]
mod tests {
    use super::Engine;
    use serde_json::{Value, json};
    #[test]
    fn linked_image_ffi_preserves_native_admission_and_returns_typed_users() {
        let e = Engine::new();
        let p: Value = serde_json::from_str(
            &e.page_add(json!({"size_pt":[100,100]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let id = e.document_id();
        let bookmark = uuid::Uuid::new_v4().to_string();
        let lifecycle = e.document_lifecycle_control();
        let admission = lifecycle.begin_native_edit().unwrap();
        let before = e.revision();
        let bytes = carto_data::placed_image::test_images::quadrants("PNG", 4, 4, &[]);
        let _: Value = serde_json::from_str(
            &e.art_add_linked_image(
                admission.clone(),
                id.clone(),
                before,
                p["id"].as_str().unwrap().into(),
                json!({"path":""}).to_string(),
                bookmark.clone(),
                "lookout.png".into(),
                bytes,
                "permitted".into(),
            )
            .unwrap(),
        )
        .unwrap();
        admission.finish();
        let inv: Value = serde_json::from_str(&e.asset_links().unwrap()).unwrap();
        assert_eq!(inv["links"][0]["status"], "available");
        assert_eq!(inv["links"][0]["users"][0]["page_id"], p["id"]);
        let current = e.revision();
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("stale.bcarto");
        assert!(
            e.save_as_portable(
                id.clone(),
                inv["instance"].as_u64().unwrap().wrapping_add(1),
                current,
                dest.to_string_lossy().into()
            )
            .is_err()
        );
        assert!(!dest.exists());
        let admission = lifecycle.begin_native_edit().unwrap();
        let wrong_instance = inv["instance"].as_u64().unwrap().wrapping_add(1);
        assert!(
            e.asset_link_relink(
                admission.clone(),
                id.clone(),
                wrong_instance,
                current,
                bookmark.clone(),
                uuid::Uuid::new_v4().to_string(),
                "replacement.png".into(),
                carto_data::placed_image::test_images::quadrants("PNG", 8, 8, &[]),
                "permitted".into()
            )
            .is_err()
        );
        assert!(
            e.asset_link_embed(
                admission.clone(),
                id.clone(),
                wrong_instance,
                current,
                bookmark.clone()
            )
            .is_err()
        );
        assert_eq!(
            serde_json::from_str::<Value>(&e.asset_links().unwrap()).unwrap(),
            inv
        );
        assert_eq!(e.revision(), current);
        lifecycle.invalidate();
        assert!(
            e.asset_link_embed(
                admission.clone(),
                id,
                inv["instance"].as_u64().unwrap(),
                current,
                bookmark
            )
            .is_err()
        );
        assert_eq!(e.revision(), current);
        admission.finish();
    }
}
