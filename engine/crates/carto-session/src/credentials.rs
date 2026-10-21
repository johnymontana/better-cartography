//! Connection profiles and their secrets (#338, CAT-05).
//!
//! A plan, a snapshot, the job journal, a project file and the assistant
//! only ever see a profile by name ([`carto_catalog::CredentialRef`]). The
//! secret is resolved from a [`CredentialStore`] once, when an acquisition
//! begins, and is attached by the acquisition runner only to a request whose
//! authority is the descriptor's declared host
//! (`StageContext::bearer_for`).
//!
//! The engine keeps secrets only in process memory, behind the trait:
//!
//! - in the app the Keychain is the store of record and Swift owns it; it
//!   hands each profile's secret to the FFI's one process-wide
//!   [`MemoryCredentialStore`], which every document's session shares;
//! - the CLI uses [`FileCredentialStore`], a plain file in the user's
//!   config directory that must be mode 0600 and is refused otherwise.
//!
//! [`Secret`] zeroes its memory when dropped and has no `Display`,
//! `Serialize`, `Clone` or `PartialEq`; its `Debug` prints `<redacted>`. No
//! [`CredentialError`] carries a secret.

use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub use carto_catalog::{CatalogConnections, ConnectionProfile, is_profile_id};
use carto_catalog::{CredentialNeed, DatasetDescriptor};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::Session;

/// Most bytes a secret may have.
pub const MAX_SECRET_BYTES: usize = 4096;

/// The file [`FileCredentialStore::default_path`] names under the config
/// directory.
pub const CREDENTIALS_FILE: &str = "catalog-credentials.json";

/// The environment variable naming the CLI's config directory (tests).
pub const CONFIG_DIR_ENV: &str = "CARTO_CONFIG_DIR";

/// An API key, zeroed when dropped. See the module documentation.
pub struct Secret(Zeroizing<String>);

impl Secret {
    /// `value` as a secret. Refused when empty, longer than
    /// [`MAX_SECRET_BYTES`], or holding a control character (CR, LF and NUL
    /// among them: it becomes an HTTP header value). The error never
    /// contains the value, which is zeroed either way.
    pub fn new(value: String) -> Result<Secret, CredentialError> {
        let value = Zeroizing::new(value);
        let reason = if value.is_empty() {
            Some("the key is empty")
        } else if value.len() > MAX_SECRET_BYTES {
            Some("the key is longer than 4096 bytes")
        } else if value.chars().any(char::is_control) {
            Some("the key holds a line break or another control character")
        } else {
            None
        };
        match reason {
            Some(reason) => Err(CredentialError::InvalidSecret {
                reason: reason.into(),
            }),
            None => Ok(Secret(value)),
        }
    }

    /// The secret's text, for the one header that carries it.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// A copy, for a store handing a secret to an acquisition. Not `Clone`,
    /// so that copies are deliberate.
    pub(crate) fn duplicate(&self) -> Secret {
        Secret(Zeroizing::new(self.0.as_str().to_owned()))
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

/// Why a credential could not be stored or resolved. Never carries a secret.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum CredentialError {
    #[error("profile “{profile_id}” is not connected on this Mac")]
    NotConnected { profile_id: String },
    #[error(
        "“{profile_id}” is not a profile id: 1 to 64 of a-z, 0-9, _ and -, starting with a \
         letter or digit"
    )]
    InvalidProfileId { profile_id: String },
    #[error("the key cannot be used: {reason}")]
    InvalidSecret { reason: String },
    #[error("the credential store is unavailable: {reason}")]
    Unavailable { reason: String },
}

/// Where secrets are resolved from, by profile id. Implementations hold
/// secrets; nothing else in the engine does.
pub trait CredentialStore: Send + Sync {
    /// The secret of `profile_id`.
    fn resolve(&self, profile_id: &str) -> Result<Secret, CredentialError>;
    /// The stored profiles, names only, sorted by `profile_id`.
    fn profiles(&self) -> Vec<ConnectionProfile>;
}

fn check_profile(profile: &ConnectionProfile) -> Result<(), CredentialError> {
    for id in [&profile.profile_id, &profile.provider_profile] {
        if !is_profile_id(id) {
            return Err(CredentialError::InvalidProfileId {
                profile_id: id.clone(),
            });
        }
    }
    Ok(())
}

/// Secrets in process memory: the FFI's process-wide store (filled from the
/// Keychain by the app) and the tests'.
/// The in-memory store's entries, by profile id.
type Entries = BTreeMap<String, (ConnectionProfile, Secret)>;

#[derive(Default)]
pub struct MemoryCredentialStore {
    entries: Mutex<Entries>,
}

impl MemoryCredentialStore {
    /// Store `secret` as `profile`, replacing a profile of the same id.
    pub fn set(&self, profile: ConnectionProfile, secret: Secret) -> Result<(), CredentialError> {
        check_profile(&profile)?;
        self.lock()?
            .insert(profile.profile_id.clone(), (profile, secret));
        Ok(())
    }

    /// Forget `profile_id`; whether it was stored.
    pub fn remove(&self, profile_id: &str) -> bool {
        self.lock()
            .map(|mut entries| entries.remove(profile_id).is_some())
            .unwrap_or(false)
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Entries>, CredentialError> {
        self.entries
            .lock()
            .map_err(|_| CredentialError::Unavailable {
                reason: "the in-memory store's lock is poisoned".into(),
            })
    }
}

impl CredentialStore for MemoryCredentialStore {
    fn resolve(&self, profile_id: &str) -> Result<Secret, CredentialError> {
        self.lock()?
            .get(profile_id)
            .map(|(_, secret)| secret.duplicate())
            .ok_or_else(|| CredentialError::NotConnected {
                profile_id: profile_id.into(),
            })
    }

    fn profiles(&self) -> Vec<ConnectionProfile> {
        self.lock()
            .map(|entries| entries.values().map(|(p, _)| p.clone()).collect())
            .unwrap_or_default()
    }
}

impl std::fmt::Debug for MemoryCredentialStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryCredentialStore")
            .field("profiles", &self.profiles())
            .finish()
    }
}

/// One entry of the CLI's file. Its secret is zeroed when dropped.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileEntry {
    profile_id: String,
    provider_profile: String,
    secret: String,
}

impl Drop for FileEntry {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.secret);
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct FileContents {
    profiles: Vec<FileEntry>,
}

/// The CLI's store: `{"profiles":[{"profile_id", "provider_profile",
/// "secret"}]}` in one file that only its owner may read (mode 0600, in a
/// 0700 directory). A file another user could read, or that another user
/// owns, is refused rather than used. Writes are atomic: a temporary file in
/// the same directory, renamed over the old one.
#[derive(Debug)]
pub struct FileCredentialStore {
    path: PathBuf,
}

impl FileCredentialStore {
    /// The store at `path`. A missing file is an empty store (created on the
    /// first [`set`](Self::set)); an existing one must be private.
    pub fn open(path: PathBuf) -> Result<Self, CredentialError> {
        let store = FileCredentialStore { path };
        if store.path.exists() {
            store.check_private()?;
        }
        Ok(store)
    }

    /// `$CARTO_CONFIG_DIR`, else `$XDG_CONFIG_HOME/better-cartography`, else
    /// `~/.config/better-cartography`, then `/catalog-credentials.json`.
    pub fn default_path() -> PathBuf {
        let non_empty = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
        let dir = if let Some(dir) = non_empty(CONFIG_DIR_ENV) {
            PathBuf::from(dir)
        } else if let Some(xdg) = non_empty("XDG_CONFIG_HOME") {
            PathBuf::from(xdg).join("better-cartography")
        } else {
            PathBuf::from(non_empty("HOME").unwrap_or_default())
                .join(".config")
                .join("better-cartography")
        };
        dir.join(CREDENTIALS_FILE)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Store `secret` as `profile`, replacing a profile of the same id.
    pub fn set(&self, profile: ConnectionProfile, secret: Secret) -> Result<(), CredentialError> {
        check_profile(&profile)?;
        let mut contents = self.read()?;
        contents
            .profiles
            .retain(|e| e.profile_id != profile.profile_id);
        contents.profiles.push(FileEntry {
            profile_id: profile.profile_id,
            provider_profile: profile.provider_profile,
            secret: secret.expose().to_owned(),
        });
        contents
            .profiles
            .sort_by(|a, b| a.profile_id.cmp(&b.profile_id));
        self.write(&contents)
    }

    /// Forget `profile_id`; whether it was stored.
    pub fn remove(&self, profile_id: &str) -> Result<bool, CredentialError> {
        let mut contents = self.read()?;
        let before = contents.profiles.len();
        contents.profiles.retain(|e| e.profile_id != profile_id);
        if contents.profiles.len() == before {
            return Ok(false);
        }
        self.write(&contents)?;
        Ok(true)
    }

    fn unavailable(&self, what: &str, error: impl std::fmt::Display) -> CredentialError {
        CredentialError::Unavailable {
            reason: format!("{what} {}: {error}", self.path.display()),
        }
    }

    /// The file is a regular file of this user that no one else can read or
    /// write.
    fn check_private(&self) -> Result<(), CredentialError> {
        use std::os::unix::fs::MetadataExt;
        let meta =
            std::fs::symlink_metadata(&self.path).map_err(|e| self.unavailable("reading", e))?;
        if !meta.file_type().is_file() {
            return Err(CredentialError::Unavailable {
                reason: format!("{} is not a regular file", self.path.display()),
            });
        }
        if meta.uid() != unsafe { libc::geteuid() } {
            return Err(CredentialError::Unavailable {
                reason: format!("{} belongs to another user", self.path.display()),
            });
        }
        let mode = meta.mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(CredentialError::Unavailable {
                reason: format!(
                    "{} can be read by other users (mode {mode:o}); run `chmod 600` on it, or \
                     delete it and connect again",
                    self.path.display()
                ),
            });
        }
        Ok(())
    }

    fn read(&self) -> Result<FileContents, CredentialError> {
        if !self.path.exists() {
            return Ok(FileContents::default());
        }
        self.check_private()?;
        let text = Zeroizing::new(
            std::fs::read_to_string(&self.path).map_err(|e| self.unavailable("reading", e))?,
        );
        // serde_json's error names a line and column, never the text.
        serde_json::from_str(&text).map_err(|e| self.unavailable("parsing", e))
    }

    fn write(&self, contents: &FileContents) -> Result<(), CredentialError> {
        use std::os::unix::fs::PermissionsExt;
        let dir = self
            .path
            .parent()
            .filter(|d| !d.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        if !dir.exists() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(|e| self.unavailable("creating the directory of", e))?;
        }
        let text = Zeroizing::new(
            serde_json::to_string_pretty(contents).map_err(|e| self.unavailable("encoding", e))?,
        );
        // tempfile creates the file 0600; set it again in case of a umask
        // surprise, before a byte is written.
        let mut file = tempfile::Builder::new()
            .prefix(".catalog-credentials-")
            .tempfile_in(dir)
            .map_err(|e| self.unavailable("writing", e))?;
        file.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|e| self.unavailable("writing", e))?;
        file.write_all(text.as_bytes())
            .and_then(|()| file.as_file().sync_all())
            .map_err(|e| self.unavailable("writing", e))?;
        file.persist(&self.path)
            .map_err(|e| self.unavailable("writing", e.error))?;
        Ok(())
    }
}

impl CredentialStore for FileCredentialStore {
    fn resolve(&self, profile_id: &str) -> Result<Secret, CredentialError> {
        let contents = self.read()?;
        let entry = contents
            .profiles
            .iter()
            .find(|e| e.profile_id == profile_id)
            .ok_or_else(|| CredentialError::NotConnected {
                profile_id: profile_id.into(),
            })?;
        Secret::new(entry.secret.as_str().to_owned())
    }

    fn profiles(&self) -> Vec<ConnectionProfile> {
        let mut profiles: Vec<ConnectionProfile> = self
            .read()
            .map(|c| {
                c.profiles
                    .iter()
                    .map(|e| ConnectionProfile {
                        profile_id: e.profile_id.clone(),
                        provider_profile: e.provider_profile.clone(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        profiles.sort();
        profiles
    }
}

/// The provider profile `descriptor` needs a credential of, as the plan's
/// blocker names it: an API key's profile, or the provider for an account.
pub(crate) fn needed_profile(descriptor: &DatasetDescriptor) -> Option<&str> {
    match &descriptor.credential {
        CredentialNeed::None => None,
        CredentialNeed::ApiKey { provider_profile } => Some(provider_profile),
        CredentialNeed::Account => Some(&descriptor.provider_id),
    }
}

impl Session {
    /// Resolve connection profiles from `store` (`None`: no profile is
    /// connected). Kept when another document is opened in this session,
    /// like the acquisition catalog. The app installs the FFI's process-wide
    /// in-memory store; the CLI its 0600 file.
    pub fn set_credential_store(&mut self, store: Option<Arc<dyn CredentialStore>>) {
        self.credential_store = store;
    }

    /// The connected profiles, names only, sorted by profile id:
    /// `catalog.connection.list`. Never a secret.
    pub fn catalog_connections(&self) -> CatalogConnections {
        let mut profiles = self
            .credential_store
            .as_ref()
            .map(|store| store.profiles())
            .unwrap_or_default();
        profiles.sort();
        profiles.dedup();
        CatalogConnections { profiles }
    }

    /// The connected profile for `provider_profile`: the one whose id is the
    /// provider profile's name, else the first by id.
    pub(crate) fn connected_profile_for(&self, provider_profile: &str) -> Option<String> {
        let profiles = self.catalog_connections().profiles;
        let mut matching = profiles
            .iter()
            .filter(|p| p.provider_profile == provider_profile);
        let first = matching.next()?;
        Some(
            std::iter::once(first)
                .chain(matching)
                .find(|p| p.profile_id == provider_profile)
                .unwrap_or(first)
                .profile_id
                .clone(),
        )
    }

    /// The stored profile `profile_id`, by name.
    pub(crate) fn connected_profile(&self, profile_id: &str) -> Option<ConnectionProfile> {
        self.catalog_connections()
            .profiles
            .into_iter()
            .find(|p| p.profile_id == profile_id)
    }

    /// The secret of `profile_id`, or why it cannot be had.
    pub(crate) fn resolve_credential(&self, profile_id: &str) -> Result<Secret, CredentialError> {
        match &self.credential_store {
            Some(store) => store.resolve(profile_id),
            None => Err(CredentialError::NotConnected {
                profile_id: profile_id.into(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    const KEY: &str = "sk-test-0123456789abcdef";

    fn profile(id: &str, provider: &str) -> ConnectionProfile {
        ConnectionProfile {
            profile_id: id.into(),
            provider_profile: provider.into(),
        }
    }

    #[test]
    fn debug_is_redacted() {
        let secret = Secret::new(KEY.into()).unwrap();
        assert_eq!(format!("{secret:?}"), "<redacted>");
        assert_eq!(format!("{:?}", Some(&secret)), "Some(<redacted>)");
        let store = MemoryCredentialStore::default();
        store.set(profile("ot", "opentopography"), secret).unwrap();
        let debug = format!("{store:?}");
        assert!(debug.contains("ot") && !debug.contains(KEY), "{debug}");
        let file = FileCredentialStore::open(PathBuf::from("/nonexistent/x.json")).unwrap();
        assert!(!format!("{file:?}").contains(KEY));
    }

    #[test]
    fn secret_rejects_header_injection() {
        for bad in [
            String::new(),
            format!("{KEY}\r\nX-Evil: 1"),
            format!("{KEY}\n"),
            format!("{KEY}\0"),
            format!("{KEY}\t"),
            "k".repeat(MAX_SECRET_BYTES + 1),
        ] {
            let error = Secret::new(bad.clone()).unwrap_err();
            assert!(matches!(error, CredentialError::InvalidSecret { .. }));
            let text = error.to_string();
            assert!(bad.is_empty() || !text.contains(KEY), "{text}");
            assert!(!text.contains(&"k".repeat(64)), "{text}");
        }
        assert_eq!(
            Secret::new("k".repeat(MAX_SECRET_BYTES))
                .unwrap()
                .expose()
                .len(),
            MAX_SECRET_BYTES
        );
        // Profile ids are checked too.
        let store = MemoryCredentialStore::default();
        let error = store
            .set(profile("Bad Id", "p"), Secret::new(KEY.into()).unwrap())
            .unwrap_err();
        assert!(matches!(error, CredentialError::InvalidProfileId { .. }));
    }

    #[test]
    fn file_store_refuses_group_readable_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CREDENTIALS_FILE);
        std::fs::write(&path, r#"{"profiles":[]}"#).unwrap();
        for mode in [0o640, 0o604, 0o660, 0o644] {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            let error = FileCredentialStore::open(path.clone()).unwrap_err();
            assert!(
                matches!(&error, CredentialError::Unavailable { reason } if reason.contains("chmod 600")),
                "{error}"
            );
        }
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let store = FileCredentialStore::open(path.clone()).unwrap();
        store
            .set(
                profile("ot", "opentopography"),
                Secret::new(KEY.into()).unwrap(),
            )
            .unwrap();
        // Loosened after opening: refused at the next read.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            store.resolve("ot"),
            Err(CredentialError::Unavailable { .. })
        ));
        assert!(store.profiles().is_empty());
    }

    #[test]
    fn file_store_writes_0600_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config").join("better-cartography");
        let path = config.join(CREDENTIALS_FILE);
        let store = FileCredentialStore::open(path.clone()).unwrap();
        assert!(store.profiles().is_empty());
        assert!(matches!(
            store.resolve("ot"),
            Err(CredentialError::NotConnected { .. })
        ));
        store
            .set(
                profile("ot", "opentopography"),
                Secret::new(KEY.into()).unwrap(),
            )
            .unwrap();
        store
            .set(
                profile("fixture", "fixture"),
                Secret::new("k2".into()).unwrap(),
            )
            .unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&config), 0o700);
        // Only the file: no temporary left behind.
        let names: Vec<_> = std::fs::read_dir(&config)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, [CREDENTIALS_FILE]);
        let reopened = FileCredentialStore::open(path.clone()).unwrap();
        assert_eq!(reopened.resolve("ot").unwrap().expose(), KEY);
        assert_eq!(
            reopened.profiles(),
            [
                profile("fixture", "fixture"),
                profile("ot", "opentopography")
            ]
        );
        // Replacing keeps one entry; removing reports whether it existed.
        reopened
            .set(
                profile("ot", "opentopography"),
                Secret::new("new".into()).unwrap(),
            )
            .unwrap();
        assert_eq!(reopened.resolve("ot").unwrap().expose(), "new");
        assert!(reopened.remove("ot").unwrap());
        assert!(!reopened.remove("ot").unwrap());
        assert_eq!(mode(&path), 0o600);
        assert_eq!(reopened.profiles(), [profile("fixture", "fixture")]);
    }

    #[test]
    fn memory_store_lists_names_only() {
        let store = Arc::new(MemoryCredentialStore::default());
        store
            .set(
                profile("ot", "opentopography"),
                Secret::new(KEY.into()).unwrap(),
            )
            .unwrap();
        store
            .set(
                profile("a-second", "opentopography"),
                Secret::new("k2".into()).unwrap(),
            )
            .unwrap();
        let mut s = Session::new("Connections");
        assert!(s.catalog_connections().profiles.is_empty());
        s.set_credential_store(Some(store.clone()));
        let listed = s.catalog_connections();
        let json = serde_json::to_string(&listed).unwrap();
        assert_eq!(
            json,
            r#"{"profiles":[{"profile_id":"a-second","provider_profile":"opentopography"},{"profile_id":"ot","provider_profile":"opentopography"}]}"#
        );
        assert!(!json.contains(KEY));
        // The profile named after the provider profile is preferred; else
        // the first by id.
        assert_eq!(
            s.connected_profile_for("opentopography").as_deref(),
            Some("a-second")
        );
        store
            .set(
                profile("opentopography", "opentopography"),
                Secret::new("k3".into()).unwrap(),
            )
            .unwrap();
        assert_eq!(
            s.connected_profile_for("opentopography").as_deref(),
            Some("opentopography")
        );
        assert_eq!(s.connected_profile_for("other"), None);
        assert!(store.remove("ot"));
        assert!(!store.remove("ot"));
        assert_eq!(s.resolve_credential("a-second").unwrap().expose(), "k2");
        assert!(matches!(
            s.resolve_credential("ot"),
            Err(CredentialError::NotConnected { .. })
        ));
        // Kept across opening another document.
        s.replace_document(Session::new("Other")).unwrap();
        assert_eq!(s.catalog_connections().profiles.len(), 2);
    }
}
