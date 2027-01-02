//! Page copies keep their internal artwork references and frame-specific layer edits.
use super::*;
use carto_core::art::{
    AttributionScope, group,
    page_links::{PageDependent, all_layers},
};
use carto_core::command::{MovePage, RemoveArt, SetFrameScopes};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub struct PageTarget {
    pub id: ArtId,
    pub page: PageId,
    pub name: String,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct PageAssignment {
    pub name: String,
    pub owner_page: Option<PageId>,
    pub catalog: String,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct PageDependencies {
    pub document_id: String,
    pub incarnation: String,
    pub revision: u64,
    pub page: PageId,
    pub dependants: Vec<PageDependent>,
    pub missing_targets: Vec<carto_core::art::page_links::MissingPageTarget>,
    pub replacements: BTreeMap<String, PageAssignment>,
    pub catalogs: BTreeMap<String, Vec<PageTarget>>,
}

#[derive(Debug, Clone, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum PageDisposition {
    Remove,
    Retarget { targets: BTreeMap<String, ArtId> },
}

impl Session {
    /// Compare the snapshot captured by a confirmation sheet or local drag
    /// under the same session lock as the edit.
    pub fn check_page_snapshot(
        &self,
        incarnation: &str,
        revision: u64,
    ) -> Result<(), SessionError> {
        if self.agent_document_control().incarnation_id().to_string() != incarnation
            || self.revision() != revision
        {
            return Err(SessionError::Other(
                "The document changed. Review the current pages and try again.".into(),
            ));
        }
        Ok(())
    }

    /// Describe external references, including layer-side overrides on a deleted frame.
    pub fn page_dependencies(&self, page_id: &str) -> Result<PageDependencies, SessionError> {
        let page = self.existing_page(page_id)?;
        let source = self.project.page(page).expect("existing page");
        let dependants = self.project.page_dependants(source);
        let mut replacements = BTreeMap::new();
        let removed: BTreeMap<_, _> = group::all_nodes(&source.items)
            .into_iter()
            .map(|n| (n.id, n))
            .collect();
        let mut catalogs = BTreeMap::<String, Vec<PageTarget>>::new();
        // All layer-owned edits can move to any surviving frame. A surviving
        // page label/furniture item must be assigned a target on its own page.
        for dep in &dependants {
            replacements
                .entry(dep.assignment.clone())
                .or_insert_with(|| {
                    let kind = if matches!(removed[&dep.target].kind, ArtKind::Path { .. }) {
                        "path"
                    } else {
                        "frame"
                    };
                    let catalog = dep
                        .page
                        .map_or_else(|| kind.to_owned(), |owner| format!("{kind}@{owner}"));
                    catalogs.entry(catalog.clone()).or_default();
                    PageAssignment {
                        name: dep.target_name.clone(),
                        owner_page: dep.page,
                        catalog,
                    }
                });
        }
        for other in self.project.pages.iter().filter(|p| p.id != page) {
            for node in group::all_nodes(&other.items) {
                let kind = match node.kind {
                    ArtKind::Frame { .. } => "frame",
                    ArtKind::Path { .. } => "path",
                    _ => continue,
                };
                for catalog in [kind.to_owned(), format!("{kind}@{}", other.id)] {
                    if let Some(choices) = catalogs.get_mut(&catalog) {
                        choices.push(PageTarget {
                            id: node.id,
                            page: other.id,
                            name: node.name.clone(),
                        });
                    }
                }
            }
        }
        for choices in catalogs.values_mut() {
            choices.sort_unstable_by_key(|target| target.id);
        }
        Ok(PageDependencies {
            document_id: self.document_id().to_string(),
            incarnation: self.agent_document_control().incarnation_id().to_string(),
            revision: self.revision(),
            page,
            dependants,
            missing_targets: carto_core::art::page_links::validate_references(&self.project.pages)
                .map_err(SessionError::Other)?
                .into_iter()
                .filter(|m| m.page == page)
                .collect(),
            replacements,
            catalogs,
        })
    }

    pub(super) fn frame_scope_commands(
        &self,
        targets: &BTreeMap<ArtId, Option<ArtId>>,
        duplicate: bool,
    ) -> Result<Vec<SetFrameScopes>, SessionError> {
        let mut commands = Vec::new();
        for layer in all_layers(&self.project.layers) {
            if let Some(command) = SetFrameScopes::prepare(layer, targets, duplicate)? {
                self.check_unlocked(layer.id)?;
                commands.push(command);
            }
        }
        Ok(commands)
    }

    pub fn duplicate_page(
        &mut self,
        page_id: &str,
        name: Option<String>,
    ) -> Result<PageSummary, SessionError> {
        self.terrain_writable()?;
        let source = self.existing_page(page_id)?;
        let index = self.project.page_index(source).expect("existing page");
        let old = &self.project.pages[index];
        self.check_frame_copies(&old.items, false)?;
        let name = name.map(|n| n.trim().to_owned()).unwrap_or_else(|| {
            let suffix = " copy";
            let max = carto_core::art::MAX_NAME_BYTES - suffix.len();
            let end = old.name.floor_char_boundary(max.min(old.name.len()));
            format!("{}{suffix}", old.name[..end].trim_end())
        });
        let (copy, ids) = old
            .duplicate_with_links(name)
            .map_err(SessionError::Other)?;
        let replacements = group::all_nodes(&old.items)
            .into_iter()
            .filter(|n| matches!(n.kind, ArtKind::Frame { .. }))
            .map(|n| (n.id, Some(ids[&n.id])))
            .collect();
        let scopes = self.frame_scope_commands(&replacements, true)?;
        let id = copy.id;
        self.history
            .transaction(&mut self.project, "Duplicate Page", |h, p| {
                h.execute(
                    p,
                    Box::new(AddPage {
                        page: copy,
                        index: Some(index + 1),
                    }),
                )?;
                for command in scopes {
                    h.execute(p, Box::new(command))?;
                }
                Ok::<_, SessionError>(())
            })?;
        self.page_summary(id)
    }

    pub fn move_page(&mut self, page_id: &str, index: usize) -> Result<bool, SessionError> {
        self.terrain_writable()?;
        let page = self.existing_page(page_id)?;
        let previous = self.project.page_index(page).expect("existing page");
        if index >= self.project.pages.len() {
            return Err(SessionError::Other(
                "Page index is outside the document".into(),
            ));
        }
        if index == previous {
            return Ok(false);
        }
        self.execute_art_command(Box::new(MovePage {
            page,
            index,
            previous,
        }))?;
        Ok(true)
    }

    pub fn remove_page_with(
        &mut self,
        page_id: &str,
        disposition: Option<PageDisposition>,
    ) -> Result<(), SessionError> {
        self.terrain_writable()?;
        let report = self.page_dependencies(page_id)?;
        let mut commands: Vec<Box<dyn Command>> = Vec::new();
        let mut targets = BTreeMap::new();
        if !report.dependants.is_empty() && disposition.is_none() {
            return Err(SessionError::Other(format!(
                "Page has {} external dependencies. Inspect page dependencies, then retarget or remove them.",
                report.dependants.len()
            )));
        }
        let supplied = match &disposition {
            Some(PageDisposition::Retarget { targets }) => Some(targets),
            _ => None,
        };
        if let Some(supplied) = supplied
            && (supplied.len() != report.replacements.len()
                || !report.replacements.iter().all(|(key, rule)| {
                    supplied.get(key).is_some_and(|id| {
                        report.catalogs[&rule.catalog]
                            .binary_search_by_key(id, |t| t.id)
                            .is_ok()
                    })
                }))
        {
            return Err(SessionError::Other(
                "Choose a compatible surviving target for each reported assignment".into(),
            ));
        }
        for dep in &report.dependants {
            let replacement = supplied.map(|targets| targets[&dep.assignment]);
            if dep.layer.is_some() {
                targets.insert(dep.target, replacement);
            }
            let Some(id) = dep.artwork else { continue };
            self.check_art_unlocked(id)?;
            let node = self.project.art(id).expect("reported item");
            if let Some(new) = replacement {
                let mut patch = ArtPatch::default();
                match &node.kind {
                    ArtKind::Text { frame, .. } => {
                        let mut frame = frame.clone();
                        if let carto_core::art::TextFrame::OnPath { path, .. } = &mut frame {
                            *path = new;
                        }
                        patch.frame = Some(frame);
                    }
                    ArtKind::Attribution { .. } => {
                        patch.scope = Some(AttributionScope::Frame { id: new })
                    }
                    _ => patch.linked_frame = Some(new),
                }
                commands.push(Box::new(SetArt::new(id, patch)));
            } else {
                self.check_not_clipping(id, "/disposition")?;
                commands.push(Box::new(RemoveArt::new(id)));
            }
        }
        for command in self.frame_scope_commands(&targets, false)? {
            commands.push(Box::new(command));
        }
        let source = self.project.page(report.page).expect("reported page");
        if let Some(node) = source.items.iter().find_map(group::find_locked) {
            return Err(SessionError::Locked(format!(
                "artwork “{}” on the page is locked",
                node.name
            )));
        }
        if commands.is_empty() {
            return self.execute_art_command(Box::new(RemovePage::new(report.page)));
        }
        let label = format!("Remove page “{}”", source.name);
        commands.push(Box::new(RemovePage::new(report.page)));
        self.history.transaction(&mut self.project, label, |h, p| {
            for command in commands {
                h.execute(p, command)?;
            }
            Ok::<_, SessionError>(())
        })
    }
}
