//! A saved source describes a choice, never a credential, imported layer,
//! licence or entitlement. Hosts keep connection and file grants separately.
use carto_core::catalog_library::{SavedSource, UpdatePolicy, valid_label, validate_sources};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{Catalog, DatasetDescriptor};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LibraryScope {
    User,
    Project,
}

/// Optimistic concurrency for multiple windows. Never replace a stale library.
pub fn version(sources: &[SavedSource], owner: &str) -> String {
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(owner, sources)).expect("references"))
    )
}

/// Bind the update decision to the distribution, collection, reported
/// release and columns. A service UUID or hash never replaces licence review.
pub fn edition(d: &DatasetDescriptor) -> String {
    let key = (
        &d.id,
        &d.source_location,
        &d.release.id,
        &d.columns,
        &d.geometry,
        &d.network,
        d.service
            .as_ref()
            .map(|s| (&s.service_url, &s.collection, &s.capabilities.sha256)),
    );
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&key).expect("descriptor"))
    )
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum LibraryEdit {
    Save {
        dataset_ids: Vec<String>,
    },
    Folder {
        bookmark: Uuid,
        title: String,
    },
    Relink {
        id: Uuid,
        bookmark: Uuid,
    },
    Edit {
        id: Uuid,
        title: String,
        group: String,
        tags: Vec<String>,
        favorite: bool,
        enabled: bool,
        policy: UpdatePolicy,
    },
    Remove {
        id: Uuid,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LibraryPage {
    pub scope: LibraryScope,
    pub version: String,
    pub total: usize,
    pub items: Vec<LibraryItem>,
    pub unreadable_sources: usize,
}

/// Safe projection. No file bookmark, service URL, credential, remote
/// description or acquisition authority leaves through a library query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LibraryItem {
    pub id: Uuid,
    pub title: String,
    pub dataset_id: Option<String>,
    pub group: String,
    pub tags: Vec<String>,
    pub favorite: bool,
    pub enabled: bool,
    pub policy: UpdatePolicy,
    pub validated_at: u64,
    pub touched_at: u64,
    pub described: bool,
    pub dependencies: usize,
    /// Aggregate evidence applies only to matching imported layers.
    pub offline_draw: Option<bool>,
    /// Export needs an independent preflight.
    pub offline_export: Option<bool>,
    /// True only if all matching layers have checked source copies.
    pub sources_pinned: Option<bool>,
}

impl SavedView for SavedSource {
    fn matches(&self, text: &str) -> bool {
        let words = format!(
            "{} {} {} {}",
            self.title,
            self.group,
            self.tags.join(" "),
            self.dataset_id.as_deref().unwrap_or_default()
        )
        .to_lowercase();
        text.to_lowercase()
            .split_whitespace()
            .all(|word| words.contains(word))
    }
}

pub trait SavedView {
    fn matches(&self, text: &str) -> bool;
}

fn display_title(title: &str, id: &str) -> String {
    if valid_label(title, 96) {
        title.to_owned()
    } else if valid_label(id, 96) {
        id.to_owned()
    } else {
        format!(
            "Dataset {}",
            &format!("{:x}", Sha256::digest(id.as_bytes()))[..12]
        )
    }
}

fn new_reference(title: String, now: u64) -> SavedSource {
    SavedSource {
        id: Uuid::new_v4(),
        title,
        dataset_id: None,
        edition_digest: None,
        folder_bookmark: None,
        group: String::new(),
        tags: vec![],
        favorite: false,
        enabled: true,
        policy: UpdatePolicy::Reviewed,
        touched_at: now,
        validated_at: now,
    }
}

impl LibraryEdit {
    /// Pure preparation. A missing selection, bad label, stale edition or
    /// invalid grant leaves all existing metadata untouched.
    pub fn prepare(
        self,
        catalog: &Catalog,
        current: &[SavedSource],
        now: u64,
    ) -> Result<Vec<SavedSource>, String> {
        let mut next = current.to_vec();
        let find = |id| {
            current
                .iter()
                .position(|s| s.id == id)
                .ok_or("Saved source not found. Refresh My Sources.")
        };
        match self {
            Self::Save { dataset_ids } => {
                if dataset_ids.is_empty() || dataset_ids.len() > 64 {
                    return Err("Select between one and 64 described collections.".into());
                }
                for id in dataset_ids {
                    let d = catalog
                        .describe(&id)
                        .ok_or("Describe the selected collection again before saving.")?;
                    let digest = edition(d);
                    if let Some(item) = next.iter_mut().find(|s| s.dataset_id.as_ref() == Some(&id))
                    {
                        if item.edition_digest.as_ref() != Some(&digest) {
                            if item.policy == UpdatePolicy::Pinned {
                                return Err("An edition changed. Review it and change the pin before saving.".into());
                            }
                            item.edition_digest = Some(digest);
                            item.validated_at = now;
                            item.touched_at = now;
                        }
                    } else {
                        let title = display_title(&d.title, &id);
                        next.push(SavedSource {
                            dataset_id: Some(id),
                            edition_digest: Some(digest),
                            ..new_reference(title, now)
                        });
                    }
                }
            }
            Self::Folder { bookmark, title } => {
                next.push(SavedSource {
                    folder_bookmark: Some(bookmark),
                    ..new_reference(title, now)
                });
            }
            Self::Relink { id, bookmark } => {
                let item = &mut next[find(id)?];
                if item.folder_bookmark.is_none() {
                    return Err("Choose a folder reference.".into());
                }
                item.folder_bookmark = Some(bookmark);
                item.validated_at = now;
                item.touched_at = now;
            }
            Self::Edit {
                id,
                title,
                group,
                tags,
                favorite,
                enabled,
                policy,
            } => {
                let item = &mut next[find(id)?];
                item.title = title;
                item.group = group;
                item.tags = tags;
                item.favorite = favorite;
                item.enabled = enabled;
                item.policy = policy;
                if current[find(id)?] != *item {
                    item.touched_at = now;
                }
            }
            Self::Remove { id } => {
                next.remove(find(id)?);
            }
        }
        validate_sources(&next)?;
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn library_saves_exact_selections_atomically_without_source_data() {
        let long = format!("ogc-features.{}", "a".repeat(110));
        assert!(valid_label(
            &display_title("https://secret.invalid", &long),
            96
        ));
        let c = Catalog::bundled();
        let save = LibraryEdit::Save {
            dataset_ids: vec!["overture.buildings".into(), "overture.places".into()],
        };
        let refs = save.clone().prepare(c, &[], 100).unwrap();
        assert_eq!(refs.len(), 2);
        assert_eq!(save.prepare(c, &refs, 101).unwrap(), refs);
        let bytes = serde_json::to_string(&refs).unwrap();
        for forbidden in ["https:", "s3:", "sample_rows", "licence", "columns"] {
            assert!(!bytes.contains(forbidden));
        }
        assert!(
            LibraryEdit::Save {
                dataset_ids: vec!["overture.places".into(), "unknown".into()]
            }
            .prepare(c, &[], 100)
            .is_err()
        );
        let mut pinned = refs.clone();
        pinned[0].policy = UpdatePolicy::Pinned;
        pinned[0].edition_digest = Some("a".repeat(64));
        assert!(
            LibraryEdit::Save {
                dataset_ids: vec!["overture.buildings".into()]
            }
            .prepare(c, &pinned, 101)
            .is_err()
        );
        assert_ne!(version(&refs, "user"), version(&refs, "project"));
        assert_eq!(
            LibraryEdit::Remove { id: refs[0].id }
                .prepare(c, &refs, 102)
                .unwrap(),
            refs[1..]
        );
    }
}
