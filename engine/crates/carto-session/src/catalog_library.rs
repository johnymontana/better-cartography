//! My Sources is an account preference. This Project stores its own list
//! in the document's Undo history. Neither is a source snapshot, a session
//! provider, or permission to open a URL or external file.
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use carto_catalog::library::{
    LibraryEdit, LibraryItem, LibraryPage, LibraryScope, SavedView, edition, version,
};
use carto_core::catalog_library::{SavedSource, SetCatalogSources, validate_sources};

use crate::catalog_service::invalid;
use crate::{FileCredentialStore, OfflineState, Session, SessionError, SourcePinning};

const FILE_LIMIT: u64 = 1024 * 1024;
const PAGE: usize = 5;

fn storage_error() -> SessionError {
    SessionError::Other("Cannot read or save My Sources. Check access to the local library.".into())
}

fn library_file() -> PathBuf {
    FileCredentialStore::default_path().with_file_name("catalog-library-v1.json")
}

fn read(path: &Path) -> Result<Vec<SavedSource>, SessionError> {
    let file = match File::open(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(storage_error()),
        Ok(file) => file,
    };
    if !file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= FILE_LIMIT)
    {
        return Err(storage_error());
    }
    let mut bytes = Vec::new();
    file.take(FILE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| storage_error())?;
    if bytes.len() as u64 > FILE_LIMIT {
        return Err(storage_error());
    }
    let data: Vec<SavedSource> = serde_json::from_slice(&bytes).map_err(|_| storage_error())?;
    validate_sources(&data).map_err(|_| storage_error())?;
    if data.iter().any(|s| s.folder_bookmark.is_some()) {
        return Err(storage_error());
    }
    Ok(data)
}

fn scope(value: &str) -> Result<LibraryScope, SessionError> {
    match value {
        "user" => Ok(LibraryScope::User),
        "project" => Ok(LibraryScope::Project),
        _ => Err(invalid("/scope", "range", "Choose user or project.")),
    }
}

impl Session {
    fn library_version(&self, scope: LibraryScope, entries: &[SavedSource]) -> String {
        // Include the project revision: even a user reference's displayed
        // dependency count can change while a confirmation is open.
        version(
            entries,
            &format!("{scope:?}:{}:{}", self.document_id(), self.revision()),
        )
    }

    /// Native-only duplicate hints for this inspection. Compare IDs in
    /// one pass without exposing any other library rows or private grants.
    pub fn catalog_inspection_duplicates(
        &self,
        report: &crate::ServiceInspection,
    ) -> Result<Vec<String>, SessionError> {
        let user = read(&library_file())?;
        let ids = user
            .iter()
            .chain(&self.project.catalog_sources)
            .filter_map(|s| s.dataset_id.as_deref())
            .collect::<std::collections::HashSet<_>>();
        Ok(report
            .description
            .datasets
            .iter()
            .filter(|d| ids.contains(d.id.as_str()))
            .map(|d| d.id.clone())
            .collect())
    }

    /// Read only the current account or this open document. The Assistant
    /// never sees disabled references, file grants or private service URLs.
    pub fn catalog_library_query(
        &self,
        source: &str,
        text: &str,
        offset: u32,
        include_disabled: bool,
    ) -> Result<LibraryPage, SessionError> {
        self.library_page(
            &library_file(),
            scope(source)?,
            text,
            offset,
            include_disabled,
        )
    }

    fn library_page(
        &self,
        path: &Path,
        scope: LibraryScope,
        text: &str,
        offset: u32,
        include_disabled: bool,
    ) -> Result<LibraryPage, SessionError> {
        if text.len() > 256 || offset > 512 {
            return Err(invalid(
                "/text",
                "range",
                "Use up to 256 bytes of search text and offset 0–512.",
            ));
        }
        let account;
        let refs = match scope {
            LibraryScope::User => {
                account = read(path)?;
                &account
            }
            LibraryScope::Project => &self.project.catalog_sources,
        };
        let mut selected: Vec<_> = refs
            .iter()
            .filter(|s| (include_disabled || s.enabled) && s.matches(text))
            .collect();
        selected.sort_by_key(|s| {
            (
                std::cmp::Reverse(s.favorite),
                std::cmp::Reverse(s.touched_at),
                &s.title,
                s.id,
            )
        });
        let mut items = Vec::new();
        for s in selected.iter().skip(offset as usize).take(PAGE) {
            let described = s.enabled
                && s.dataset_id
                    .as_ref()
                    .and_then(|id| self.catalog().describe(id))
                    .is_some_and(|d| s.edition_digest.as_ref() == Some(&edition(d)));
            items.push(LibraryItem {
                id: s.id,
                title: s.title.clone(),
                dataset_id: s.dataset_id.clone(),
                group: s.group.clone(),
                tags: s.tags.clone(),
                favorite: s.favorite,
                enabled: s.enabled,
                policy: s.policy,
                validated_at: s.validated_at,
                touched_at: s.touched_at,
                described,
                dependencies: 0,
                offline_draw: None,
                offline_export: None,
                sources_pinned: None,
            });
        }
        // One tree walk for this bounded page. Looking up each related
        // layer by id would be quadratic in maps with repeated imports.
        let mut unreadable_sources = 0;
        let mut pending: Vec<_> = self.project.layers.iter().collect();
        while let Some(layer) = pending.pop() {
            if let Some(children) = layer.children() {
                pending.extend(children);
            }
            let source = match crate::layer_source::parse_snapshot(layer) {
                Ok(Some(source)) => source,
                Ok(None) => continue,
                Err(_) => {
                    unreadable_sources += 1;
                    continue;
                }
            };
            let Some(item) = items
                .iter_mut()
                .find(|item| item.dataset_id.as_ref() == Some(&source.dataset_id))
            else {
                continue;
            };
            let status = self.layer_readiness(layer);
            item.dependencies += 1;
            let draw = matches!(status.state, OfflineState::Offline);
            let pinned = matches!(status.source_pinning, SourcePinning::Pinned { .. });
            item.offline_draw = Some(item.offline_draw.unwrap_or(true) && draw);
            item.sources_pinned = Some(item.sources_pinned.unwrap_or(true) && pinned);
        }
        Ok(LibraryPage {
            scope,
            version: self.library_version(scope, refs),
            total: selected.len(),
            items,
            unreadable_sources,
        })
    }

    /// Host-only lookup of this project's opaque grant token. The native
    /// host must still match the actual grant to the same document.
    pub fn catalog_folder_bookmark(&self, id: &str) -> Result<String, SessionError> {
        self.project
            .catalog_sources
            .iter()
            .find(|s| s.enabled && s.id.to_string() == id)
            .and_then(|s| s.folder_bookmark)
            .map(|id| id.to_string())
            .ok_or_else(|| invalid("/id", "missing_target", "Choose an enabled project folder."))
    }

    pub fn catalog_library_edit(
        &mut self,
        source: &str,
        expected: &str,
        edit: LibraryEdit,
    ) -> Result<bool, SessionError> {
        self.edit_library(&library_file(), scope(source)?, expected, edit)
    }

    fn edit_library(
        &mut self,
        path: &Path,
        scope: LibraryScope,
        expected: &str,
        edit: LibraryEdit,
    ) -> Result<bool, SessionError> {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let prepare = |current: &[SavedSource]| {
            if self.library_version(scope, current) != expected {
                return Err(invalid(
                    "/version",
                    "stale",
                    "The library or map changed. Refresh before editing.",
                ));
            }
            edit.prepare(self.catalog(), current, now)
                .map_err(|message| invalid("/edit", "range", message))
        };
        match scope {
            LibraryScope::Project => {
                let next = prepare(&self.project.catalog_sources)?;
                if next == self.project.catalog_sources {
                    return Ok(false);
                }
                self.history
                    .execute(&mut self.project, Box::new(SetCatalogSources(next)))?;
            }
            LibraryScope::User => {
                let dir = path.parent().ok_or_else(storage_error)?;
                fs::create_dir_all(dir).map_err(|_| storage_error())?;
                let guard = File::options()
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(path.with_extension("lock"))
                    .map_err(|_| storage_error())?;
                guard.try_lock().map_err(|_| {
                    SessionError::Other(
                        "My Sources is busy in another window. Refresh and retry.".into(),
                    )
                })?;
                let current = read(path)?;
                let next = prepare(&current)?;
                if next == current {
                    return Ok(false);
                }
                if next.iter().any(|s| s.folder_bookmark.is_some()) {
                    return Err(invalid(
                        "/scope",
                        "conflict",
                        "Add a folder to This Project.",
                    ));
                }
                let data = serde_json::to_vec(&next)?;
                if data.len() as u64 > FILE_LIMIT {
                    return Err(storage_error());
                }
                let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|_| storage_error())?;
                temp.write_all(&data)
                    .and_then(|_| temp.as_file().sync_all())
                    .map_err(|_| storage_error())?;
                temp.persist(path).map_err(|_| storage_error())?;
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog_service::tests::serve_ogc;
    use carto_catalog::service_product_id;
    use carto_testkit::catalog::server::FaultServer;

    #[test]
    fn catalog_folder_grants_are_host_only_and_follow_undo() {
        let mut session = Session::new("No layer");
        let first = uuid::Uuid::new_v4();
        let second = uuid::Uuid::new_v4();
        let query = |s: &Session| s.catalog_library_query("project", "", 0, false).unwrap();
        let save = LibraryEdit::Folder {
            bookmark: first,
            title: "Field notes".into(),
        };
        session
            .catalog_library_edit("project", &query(&session).version, save)
            .unwrap();
        let page = query(&session);
        let item = &page.items[0];
        let id = item.id.to_string();
        assert!(
            !serde_json::to_string(&page)
                .unwrap()
                .contains(&first.to_string())
        );
        assert_eq!(
            session.catalog_folder_bookmark(&id).unwrap(),
            first.to_string()
        );
        let relink = LibraryEdit::Relink {
            id: item.id,
            bookmark: second,
        };
        session
            .catalog_library_edit("project", &page.version, relink)
            .unwrap();
        assert_eq!(
            session.catalog_folder_bookmark(&id).unwrap(),
            second.to_string()
        );
        session.undo().unwrap();
        assert_eq!(
            session.catalog_folder_bookmark(&id).unwrap(),
            first.to_string()
        );
        let disable = LibraryEdit::Edit {
            id: item.id,
            title: "Archive".into(),
            group: "Hikes".into(),
            tags: vec!["winter".into()],
            favorite: true,
            enabled: false,
            policy: item.policy,
        };
        session
            .catalog_library_edit("project", &query(&session).version, disable)
            .unwrap();
        assert_eq!(query(&session).total, 0);
        assert!(session.catalog_folder_bookmark(&id).is_err());
        let host = session
            .catalog_library_query("project", "winter", 0, true)
            .unwrap();
        assert!(host.items[0].favorite);
        session
            .catalog_library_edit(
                "project",
                &host.version,
                LibraryEdit::Remove { id: item.id },
            )
            .unwrap();
        assert!(session.project.catalog_sources.is_empty());
        assert!(session.list_layer_sources().sources.is_empty());
    }

    #[test]
    fn catalog_libraries_reopen_independently_offline() {
        let server = FaultServer::start();
        let url = serve_ogc(&server);
        let mut one = Session::new("One");
        let mut described = one.catalog_describe_service(&url).unwrap();
        let template = described.datasets[0].clone();
        described.datasets = (0..40)
            .map(|n| {
                let mut d = template.clone();
                let collection = format!("station_{n}");
                d.product = service_product_id(&url, &collection);
                d.id = format!("{}.{}", d.provider_id, d.product);
                d.service.as_mut().unwrap().collection = collection;
                d.title = format!("Station {n}");
                d
            })
            .collect();
        let choices = one.catalog_add_service(described).unwrap();
        let select = |index: usize| choices[index].id.clone();
        let save = LibraryEdit::Save {
            dataset_ids: vec![select(1), select(39)],
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("account.json");
        let two = Session::new("Two");
        let query = |s: &Session, scope| s.library_page(&path, scope, "station", 0, false).unwrap();
        use LibraryScope::{Project, User};
        let first = query(&one, User).version;
        assert!(one.edit_library(&path, User, &first, save.clone()).unwrap());
        assert!(one.edit_library(&path, User, &first, save.clone()).is_err());
        assert!(
            !one.edit_library(&path, User, &query(&one, User).version, save)
                .unwrap()
        );
        assert_eq!(one.revision(), 0);
        assert!(
            one.edit_library(
                &path,
                Project,
                &query(&one, Project).version,
                LibraryEdit::Save {
                    dataset_ids: vec![select(2)]
                }
            )
            .unwrap()
        );
        let json = one.project_json().unwrap();
        assert!(!json.contains(&url));
        assert!(!fs::read_to_string(&path).unwrap().contains(&url));
        assert!(one.undo().unwrap().is_some());
        assert_eq!(query(&one, Project).total, 0);
        let _offline = carto_data::http::NetworkDenied::enter();
        for (saved, expected) in [(json, 1), (two.project_json().unwrap(), 0)] {
            let mut reopened = Session::new("Reopened");
            reopened.load_project_json(&saved).unwrap();
            let page = query(&reopened, User);
            assert_eq!(page.total, 2);
            assert!(
                page.items
                    .iter()
                    .all(|i| !i.described && i.dependencies == 0 && i.offline_draw.is_none())
            );
            assert_eq!(query(&reopened, Project).total, expected);
            assert!(reopened.list_layer_sources().sources.is_empty());
        }
        fs::write(&path, b"invalid").unwrap();
        assert!(one.library_page(&path, User, "", 0, false).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"invalid");
    }
}
