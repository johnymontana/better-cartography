//! The document library in Layout and the capability registry (#890).
//! Snapshots include the stable page users of nested definitions. Preparing
//! an edit has no side effects and committing publishes one history entry.
use crate::{Session, SessionError};
use carto_core::art::{ArtId, ArtKind, DefinitionId, PageId, group};
use carto_core::command::{Command, EditLibrary, LibraryEdit, LibraryResult, library_users};
use serde::Serialize;

#[derive(Serialize, schemars::JsonSchema)]
pub struct LibraryEntry {
    pub id: DefinitionId,
    pub name: String,
    pub version: u64,
    pub users: Vec<ArtId>,
    pub pages: Vec<PageId>,
    pub used_by: Vec<DefinitionId>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct ArtworkLibrary {
    pub revision: u64,
    pub incarnation: String,
    pub symbols: Vec<LibraryEntry>,
    pub graphic_styles: Vec<LibraryEntry>,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct LibraryPreview {
    pub revision: u64,
    pub title: String,
    pub affected_pages: Vec<PageId>,
}

#[derive(schemars::JsonSchema)]
#[allow(dead_code)]
struct LibrarySchemas {
    library: ArtworkLibrary,
    edit: LibraryEdit,
    preview: LibraryPreview,
    result: LibraryResult,
}

pub(crate) fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<LibrarySchemas>();
    carto_core::schema::to_file_contents(&schema)
}

impl Session {
    pub fn art_library_list(&self) -> ArtworkLibrary {
        let entry = |id, name: &str, version| {
            let users = library_users(&self.project, id);
            let mut pages = Vec::new();
            for &(page, _) in &users {
                if pages.last() != Some(&page) {
                    pages.push(page);
                }
            }
            let used_by = self
                .project
                .symbols
                .iter()
                .filter(|s| {
                    group::all_nodes(&s.items).iter().any(|n| {
                        n.graphic_style == Some(id)
                            || matches!(n.kind,ArtKind::SymbolInstance{symbol,..} if symbol==id)
                    })
                })
                .map(|s| s.id)
                .collect();
            LibraryEntry {
                id,
                name: name.to_owned(),
                version,
                users: users.into_iter().map(|(_, art)| art).collect(),
                pages,
                used_by,
            }
        };
        ArtworkLibrary {
            revision: self.revision(),
            incarnation: self.agent_document_control().incarnation_id().to_string(),
            symbols: self
                .project
                .symbols
                .iter()
                .map(|s| entry(s.id, &s.name, s.version))
                .collect(),
            graphic_styles: self
                .project
                .graphic_styles
                .iter()
                .map(|s| entry(s.id, &s.name, s.version))
                .collect(),
        }
    }

    pub fn art_library_preview(&self, edit: LibraryEdit) -> Result<LibraryPreview, SessionError> {
        let (mut change, result) =
            EditLibrary::prepare(&self.project, edit).map_err(SessionError::Other)?;
        let mut candidate = self.project.clone();
        change.apply(&mut candidate)?;
        check_size(candidate)?;
        Ok(LibraryPreview {
            title: change.label(),
            revision: self.revision(),
            affected_pages: result.affected_pages,
        })
    }

    pub fn art_library_apply(&mut self, edit: LibraryEdit) -> Result<LibraryResult, SessionError> {
        self.terrain_writable()?;
        let (change, result) =
            EditLibrary::prepare(&self.project, edit).map_err(SessionError::Other)?;
        self.history
            .transaction(&mut self.project, change.label(), |h, p| {
                h.execute(p, Box::new(change))?;
                check_size(p.clone())
            })?;
        Ok(result)
    }
}

fn check_size(p: carto_core::Project) -> Result<(), SessionError> {
    if !crate::package_io::fits_after_import(p)? {
        return Err(SessionError::Other("This library edit would exceed the 32 MiB project metadata limit. Simplify the artwork first.".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
