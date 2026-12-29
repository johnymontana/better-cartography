//! Local preferences for Place names. The durable snapshot contains only
//! selected source text and manual labels, never input paths or bookmarks.
//! Readers pin one immutable index per query. Reload lazily after a process
//! restart or an atomic replacement by a different process.
use crate::catalog_service::invalid;
use crate::{FileCredentialStore, Session, SessionError};
use carto_catalog::places::{
    MAX_BYTES, MAX_FILES, PlaceExtract, PlaceIndex, PlacePage, PlaceQuery, PlaceText, extract_text,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

type Result<T> = std::result::Result<T, SessionError>;
const MAX_STORE: usize = 2 * MAX_BYTES + 1024 * 1024;
const MAX_LABELS: usize = 2048;

fn storage_error() -> SessionError {
    SessionError::Other(
        "Cannot read or save offline place names. Check access to local settings.".into(),
    )
}
fn extract_error(message: &str) -> SessionError {
    invalid("/extracts", "range", message)
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Data {
    extracts: Vec<PlaceText>,
    labels: BTreeMap<String, String>,
}

struct Snapshot {
    index: Arc<PlaceIndex>,
    extracts: Arc<Vec<PlaceText>>,
    labels: BTreeMap<String, String>,
    version: String,
}

impl Snapshot {
    fn page(&self, q: &PlaceQuery) -> Result<PlacePage> {
        self.index
            .query(q, self.version.clone(), &self.labels)
            .map_err(|why| invalid("/text", "range", why))
    }
}

#[derive(PartialEq)]
struct Stamp {
    path: PathBuf,
    modified: SystemTime,
    len: u64,
    #[cfg(unix)]
    inode: u64,
}

impl Stamp {
    fn of(path: &Path, file: &File) -> Result<Self> {
        let meta = file.metadata().map_err(|_| storage_error())?;
        if !meta.is_file() || meta.len() > MAX_STORE as u64 {
            return Err(storage_error());
        }
        Ok(Self {
            path: path.to_owned(),
            modified: meta.modified().map_err(|_| storage_error())?,
            len: meta.len(),
            #[cfg(unix)]
            inode: std::os::unix::fs::MetadataExt::ino(&meta),
        })
    }
}

static CACHE: Mutex<Option<(Stamp, Arc<Snapshot>)>> = Mutex::new(None);

/// A trusted account handle, independent of an open project's undo history.
/// The native bridge can finish a cold open or import off the engine lock.
pub struct PlaceStore(PathBuf);

impl Session {
    pub fn catalog_place_store(&self) -> PlaceStore {
        PlaceStore(FileCredentialStore::default_path().with_file_name("catalog-places-v1.json"))
    }
}

fn version(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn regular(path: &Path, limit: usize) -> std::io::Result<File> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}

impl PlaceStore {
    fn load(&self) -> Result<Arc<Snapshot>> {
        let file = match regular(&self.0, MAX_STORE) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Arc::new(Snapshot {
                    extracts: Arc::default(),
                    labels: BTreeMap::new(),
                    index: Arc::default(),
                    version: "empty".into(),
                }));
            }
            other => other.map_err(|_| storage_error())?,
        };
        let stamp = Stamp::of(&self.0, &file)?;
        let mut cache = CACHE.lock().map_err(|_| storage_error())?;
        if let Some((old, snapshot)) = &*cache
            && *old == stamp
        {
            return Ok(snapshot.clone());
        }
        let mut bytes = Vec::new();
        file.take(MAX_STORE as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| storage_error())?;
        if bytes.len() > MAX_STORE {
            return Err(storage_error());
        }
        let data: Data = serde_json::from_slice(&bytes).map_err(|_| storage_error())?;
        let index = PlaceIndex::build(&data.extracts).map_err(|_| storage_error())?;
        if data.labels.len() > MAX_LABELS
            || data
                .labels
                .iter()
                .any(|(id, label)| !index.contains(id) || !valid_label(label))
        {
            return Err(storage_error());
        }
        let snapshot = Arc::new(Snapshot {
            index: Arc::new(index),
            extracts: Arc::new(data.extracts),
            labels: data.labels,
            version: version(&bytes),
        });
        *cache = Some((stamp, snapshot.clone()));
        Ok(snapshot)
    }

    pub fn query(&self, q: &PlaceQuery) -> Result<PlacePage> {
        self.load()?.page(q)
    }

    fn review(&self, expected: &str) -> Result<(File, Arc<Snapshot>)> {
        let dir = self.0.parent().ok_or_else(storage_error)?;
        fs::create_dir_all(dir).map_err(|_| storage_error())?;
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.0.with_extension("lock"))
            .map_err(|_| storage_error())?;
        lock.try_lock().map_err(|_| {
            SessionError::Other("Place names are being updated. Refresh and retry.".into())
        })?;
        let current = self.load()?;
        if current.version != expected {
            return Err(invalid(
                "/version",
                "stale",
                "Place names changed. Refresh and review again.",
            ));
        }
        Ok((lock, current))
    }

    fn write(
        &self,
        extracts: &[PlaceText],
        labels: &BTreeMap<String, String>,
    ) -> Result<(Stamp, String)> {
        #[derive(Serialize)]
        struct Stored<'a> {
            extracts: &'a [PlaceText],
            labels: &'a BTreeMap<String, String>,
        }
        let bytes =
            serde_json::to_vec(&Stored { extracts, labels }).map_err(|_| storage_error())?;
        if bytes.len() > MAX_STORE {
            return Err(storage_error());
        }
        let dir = self.0.parent().ok_or_else(storage_error)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|_| storage_error())?;
        temp.write_all(&bytes)
            .and_then(|_| temp.as_file().sync_all())
            .map_err(|_| storage_error())?;
        let stamp = Stamp::of(&self.0, temp.as_file())?;
        temp.persist(&self.0).map_err(|_| storage_error())?;
        Ok((stamp, version(&bytes)))
    }

    /// Replace the complete regional selection. A failure anywhere leaves
    /// the old index and labels intact. Never reopen a file on future search.
    pub fn prepare(&self, expected: &str, inputs: &[PlaceExtract]) -> Result<PlacePage> {
        if inputs.is_empty() || inputs.len() > MAX_FILES {
            return Err(extract_error("Choose one to twelve local extracts."));
        }
        let (_lock, current) = self.review(expected)?;
        let mut remaining = MAX_BYTES;
        let mut extracts = Vec::new();
        for input in inputs {
            let path = Path::new(&input.path);
            let file = regular(path, MAX_BYTES).map_err(|_| {
                extract_error("Select regular files no larger than 48 MiB. Check file access.")
            })?;
            let zipped = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
            let text = extract_text(file, zipped, remaining).map_err(extract_error)?;
            remaining -= text.len();
            extracts.push(PlaceText {
                format: input.format,
                edition: input.edition.clone(),
                text,
            });
        }
        let index = PlaceIndex::build(&extracts).map_err(extract_error)?;
        let mut labels = current.labels.clone();
        labels.retain(|id, _| index.contains(id));
        let (stamp, version) = self.write(&extracts, &labels)?;
        let snapshot = Arc::new(Snapshot {
            index: Arc::new(index),
            extracts: Arc::new(extracts),
            labels,
            version,
        });
        *CACHE.lock().map_err(|_| storage_error())? = Some((stamp, snapshot.clone()));
        snapshot.page(&PlaceQuery::default())
    }

    pub fn label(&self, expected: &str, source_id: &str, label: Option<String>) -> Result<String> {
        let (_lock, current) = self.review(expected)?;
        if !current.index.contains(source_id) {
            return Err(invalid(
                "/source_id",
                "missing_target",
                "Review a matching place first.",
            ));
        }
        let mut labels = current.labels.clone();
        match label {
            Some(value) if valid_label(&value) => {
                labels.insert(source_id.into(), value);
            }
            Some(_) => {
                return Err(invalid(
                    "/label",
                    "range",
                    "Choose a nonempty label of up to 256 UTF-8 bytes without control characters.",
                ));
            }
            None => {
                labels.remove(source_id);
            }
        }
        if labels.len() > MAX_LABELS {
            return Err(invalid(
                "/label",
                "range",
                "Remove an existing override before adding another.",
            ));
        }
        let (stamp, new_version) = self.write(&current.extracts, &labels)?;
        let snapshot = Arc::new(Snapshot {
            index: current.index.clone(),
            extracts: current.extracts.clone(),
            labels,
            version: new_version.clone(),
        });
        *CACHE.lock().map_err(|_| storage_error())? = Some((stamp, snapshot));
        Ok(new_version)
    }
}

fn valid_label(label: &str) -> bool {
    label.trim() == label
        && !label.is_empty()
        && label.len() <= 256
        && !label.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_testkit::catalog::gazetteer;

    #[test]
    fn places_replace_atomically_and_keep_the_reviewed_label() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let root = tempfile::tempdir().unwrap();
        let store = PlaceStore(root.path().join("local.json"));
        let before = store.query(&PlaceQuery::default()).unwrap();
        let mut inputs: Vec<PlaceExtract> =
            serde_json::from_value(gazetteer::extracts().into()).unwrap();
        let page = store.prepare(&before.version, &inputs).unwrap();
        let query = |name: &str| {
            store
                .query(&PlaceQuery {
                    text: name.into(),
                    ..Default::default()
                })
                .unwrap()
        };
        let old = query("Monachium").hits.remove(0);
        let id = &old.candidate.source_id;
        let version = store
            .label(&page.version, id, Some("My town".into()))
            .unwrap();
        assert!(store.label(&page.version, id, None).is_err());
        assert!(store.prepare(&page.version, &inputs).is_err());
        assert!(store.label(&version, "gnis:999", None).is_err());
        assert_eq!(query("My town").total, 0);
        let labelled = query("Monachium");
        let aliases = fs::read_to_string(&inputs[2].path)
            .unwrap()
            .replace("Monachium", "Historic name");
        let file = root.path().join("aliases.txt");
        inputs[2].path = file.to_string_lossy().into_owned();
        fs::write(
            &file,
            include_str!("../../../../testdata/gazetteer/refused.txt"),
        )
        .unwrap();
        assert!(store.prepare(&version, &inputs).is_err());
        assert_eq!(query("Monachium").version, version);
        fs::write(
            &file,
            format!("{aliases}\n8002\t1001\tde\tHistoric name\t1\t\t\t\t\t\n"),
        )
        .unwrap();
        assert!(store.prepare(&version, &inputs).is_err());
        *CACHE.lock().unwrap() = None;
        let retained = query("Monachium");
        assert_eq!(retained.version, version);
        assert_eq!(retained, labelled);
        assert_eq!(retained.hits[0].matched, old.matched);
        assert_eq!(retained.hits[0].manual_label.as_deref(), Some("My town"));
        assert_eq!(query("Historic name").total, 0);
        fs::write(&file, aliases).unwrap();
        for input in &mut inputs {
            input.edition = "2026-12-01".into();
        }
        let next = store.prepare(&version, &inputs).unwrap();
        fs::remove_file(file).unwrap();
        *CACHE.lock().unwrap() = None;
        assert_eq!(query("Monachium").total, 0);
        let refreshed = query("Historic name").hits.remove(0);
        assert_eq!(refreshed.title, old.title);
        assert_eq!(refreshed.candidate.source_id, *id);
        assert_eq!(refreshed.credit, old.credit);
        assert_eq!(refreshed.manual_label.as_deref(), Some("My town"));
        assert_eq!(refreshed.candidate.edition, "2026-12-01");
        assert!(
            !fs::read_to_string(&store.0)
                .unwrap()
                .contains(root.path().to_str().unwrap())
        );
        store.label(&next.version, id, None).unwrap();
        assert!(query("Historic name").hits[0].manual_label.is_none());
    }
}
