//! A project may reference a saved dataset or an account-local folder grant.
//! No paths, endpoint URLs, credentials, file bytes or executable descriptors
//! belong here. A reference neither supplies authority nor proves acquisition.
use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::Project;
use crate::command::{ChangeFacet, ChangeSet, Command, CommandError};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UpdatePolicy {
    Pinned,
    Reviewed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SavedSource {
    pub id: Uuid,
    pub title: String,
    pub dataset_id: Option<String>,
    pub edition_digest: Option<String>,
    pub folder_bookmark: Option<Uuid>,
    pub group: String,
    pub tags: Vec<String>,
    pub favorite: bool,
    pub enabled: bool,
    pub policy: UpdatePolicy,
    pub validated_at: u64,
    pub touched_at: u64,
}

pub const MAX_SOURCES: usize = 512;

/// Only short labels can cross the project and inspection boundaries.
pub fn valid_label(text: &str, max: usize) -> bool {
    !text.trim().is_empty()
        && text.len() <= max
        && text == text.trim()
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || " -_().,'’+%".contains(c))
}

pub fn validate_sources(sources: &[SavedSource]) -> Result<(), String> {
    if sources.len() > MAX_SOURCES {
        return Err("A catalog library can hold at most 512 references.".into());
    }
    let mut ids = BTreeSet::new();
    let mut datasets = BTreeSet::new();
    let mut folders = BTreeSet::new();
    for s in sources {
        let valid = match (&s.dataset_id, &s.edition_digest, s.folder_bookmark) {
            (Some(id), Some(edition), None) => {
                id.len() <= 128
                    && id.split_once('.').is_some_and(|(provider, product)| {
                        !provider.is_empty()
                            && !product.is_empty()
                            && id.bytes().all(|b| {
                                b.is_ascii_lowercase() || b.is_ascii_digit() || b".-_".contains(&b)
                            })
                    })
                    && datasets.insert(id)
                    && edition.len() == 64
                    && edition.bytes().all(|b| b.is_ascii_hexdigit())
            }
            (None, None, Some(token)) => !token.is_nil() && folders.insert(token),
            _ => false,
        };
        if !valid
            || s.id.is_nil()
            || !ids.insert(s.id)
            || !valid_label(&s.title, 96)
            || (!s.group.is_empty() && !valid_label(&s.group, 48))
            || s.tags.len() > 6
            || !s.tags.iter().all(|t| valid_label(t, 24))
            || s.validated_at > s.touched_at
            || s.validated_at == 0
            || s.touched_at > 253_402_300_799
        {
            return Err(
                "Choose a unique saved source and short labels without paths or links.".into(),
            );
        }
    }
    Ok(())
}

/// Replace the bounded reference list in one history step, including a
/// multi-selection. Undo and Redo swap only metadata, never a file grant.
#[derive(Debug)]
pub struct SetCatalogSources(pub Vec<SavedSource>);

impl Command for SetCatalogSources {
    fn label(&self) -> String {
        "Edit project sources".into()
    }
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Document)
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        validate_sources(&self.0).map_err(CommandError::Other)?;
        std::mem::swap(&mut self.0, &mut project.catalog_sources);
        project.refresh_schema_version();
        Ok(())
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.apply(project)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_references_raise_the_reader_only_while_present() {
        let mut project = Project::new("Stations");
        let before = project.to_json().unwrap();
        let mut source = SavedSource {
            id: Uuid::new_v4(),
            title: "Water".into(),
            group: String::new(),
            tags: vec![],
            dataset_id: None,
            edition_digest: None,
            folder_bookmark: Some(Uuid::new_v4()),
            policy: UpdatePolicy::Reviewed,
            enabled: true,
            favorite: false,
            validated_at: 1,
            touched_at: 1,
        };
        let mut edit = SetCatalogSources(vec![source.clone()]);
        edit.apply(&mut project).unwrap();
        assert_eq!(project.schema_version, 31);
        let mut saved = serde_json::to_value(&project).unwrap();
        assert_eq!(Project::from_json(&saved.to_string()).unwrap(), project);
        saved["schema_version"] = 30.into();
        assert!(Project::from_json(&saved.to_string()).is_err());
        edit.revert(&mut project).unwrap();
        assert_eq!(project.to_json().unwrap(), before);
        for title in [
            "/Users/Maria/files",
            "https://test.invalid",
            "token=abc",
            "a\nb",
        ] {
            source.title = title.into();
            assert!(
                SetCatalogSources(vec![source.clone()])
                    .apply(&mut project)
                    .is_err()
            );
        }
        assert_eq!(project.to_json().unwrap(), before);
    }
}
