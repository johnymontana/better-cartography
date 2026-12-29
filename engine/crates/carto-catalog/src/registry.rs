//! Signed, offline health bulletins for the exact provider data this build
//! knows how to read. A publisher can withdraw a product or report a newer
//! edition. It cannot supply a new endpoint, code, rights grant or adapter.
//! Each envelope targets one product, so accepting it cannot change another.
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use base64::{Engine, engine::general_purpose::STANDARD};
use ring::signature::{ED25519, UnparsedPublicKey};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Catalog, DatasetDescriptor};

const LIMIT: usize = 64 * 1024;
const INVALID: &str =
    "Invalid registry data. Keep the current edition and request a compatible update.";
const STORAGE: &str = "Cannot access the local registry. Check permissions and free space.";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub publisher: String,
    pub product: String,
    pub edition: String,
    pub distribution: String,
    pub assets_sha256: String,
    pub terms_sha256: String,
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

impl Identity {
    fn of(d: &DatasetDescriptor) -> Self {
        // Each asset identity includes its canonical location, validators and
        // size. Commit to the whole list without echoing URLs into agent output.
        let mut assets = Sha256::new();
        for asset in d.pinned_assets.iter().chain(&d.part_index) {
            assets.update(Sha256::digest(serde_json::to_vec(asset).expect("asset")));
        }
        if let Some(boundary) = &d.boundary {
            // Commit to the viewpoint and source columns as well as the
            // pinned bytes. Preserve existing identities for other families.
            assets.update(Sha256::digest(
                serde_json::to_vec(boundary).expect("boundary edition"),
            ));
        }
        Identity {
            publisher: d.provider_id.clone(),
            product: d.id.clone(),
            edition: d.release.id.clone(),
            distribution: digest(
                &serde_json::to_vec(&(
                    &d.source_location,
                    &d.network,
                    &d.credential,
                    &d.xyz,
                    &d.service,
                    &d.columns,
                    &d.geometry,
                    d.release.pinned,
                ))
                .expect("distribution"),
            ),
            assets_sha256: format!("{:x}", assets.finalize()),
            terms_sha256: digest(
                &serde_json::to_vec(&(&d.licence, d.attribution_required)).expect("terms"),
            ),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Verified,
    Unreachable,
    Missing,
    Retired,
    SchemaChanged,
    TermsChanged,
    DestinationChanged,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub checked_at: u64,
    pub state: State,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Checks {
    pub metadata: Option<Check>,
    pub sample_asset: Option<Check>,
    pub export: Option<Check>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub schema_version: u32,
    pub version: u64,
    pub identity: Identity,
    pub checks: Checks,
    pub replacement_edition: Option<String>,
}

impl Record {
    fn validate(&self, id: &Identity, now: u64) -> Result<()> {
        if self.schema_version != 1 || self.version == 0 || self.identity != *id {
            return Err(INVALID);
        }
        if let Some(edition) = &self.replacement_edition
            && (edition.is_empty()
                || edition.len() > 64
                || edition == &id.edition
                || !edition
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c)))
        {
            return Err(INVALID);
        }
        let checked = [
            &self.checks.metadata,
            &self.checks.sample_asset,
            &self.checks.export,
        ];
        if checked.iter().all(|c| c.is_none())
            || checked
                .into_iter()
                .flatten()
                .any(|c| c.checked_at == 0 || c.checked_at > now)
        {
            return Err(INVALID);
        }
        Ok(())
    }

    // An export observation cannot erase the last known asset failure.
    // A temporary outage is not evidence that a withdrawal has been lifted.
    fn supersedes(&self, previous: &Self) -> bool {
        [
            (&previous.checks.metadata, &self.checks.metadata),
            (&previous.checks.sample_asset, &self.checks.sample_asset),
            (&previous.checks.export, &self.checks.export),
        ]
        .into_iter()
        .all(|(old, new)| match (old, new) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(a), Some(b)) => {
                (b.checked_at > a.checked_at
                    || (b.checked_at == a.checked_at && a.state == b.state))
                    && (b.state != State::Unreachable
                        || matches!(a.state, State::Verified | State::Unreachable))
            }
        })
    }

    pub fn blocker(&self) -> Option<&'static str> {
        use State::*;
        let states = [&self.checks.metadata, &self.checks.sample_asset]
            .into_iter()
            .flatten()
            .map(|c| c.state)
            .collect::<Vec<_>>();
        if states.contains(&Retired) {
            Some("Edition retired. Review a replacement or keep the existing local copy.")
        } else if states.contains(&TermsChanged) {
            Some("Usage terms changed. Review the new terms before acquiring.")
        } else if states.contains(&SchemaChanged) || states.contains(&DestinationChanged) {
            Some("Source schema or destination changed. A compatible provider update is required.")
        } else if states.contains(&Missing) {
            Some("Required source data is missing. Review the edition before retrying.")
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    payload: String,
    signature: String,
}

impl Envelope {
    fn verify(&self, key: &[u8], id: &Identity, now: u64) -> Result<Record> {
        let sig = STANDARD.decode(&self.signature).map_err(|_| INVALID)?;
        UnparsedPublicKey::new(&ED25519, key)
            .verify(self.payload.as_bytes(), &sig)
            .map_err(|_| "Registry signature verification failed. Keep the current edition.")?;
        let record: Record = serde_json::from_str(&self.payload).map_err(|_| INVALID)?;
        record.validate(id, now)?;
        Ok(record)
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    highest: u64,
    active: Option<Envelope>,
    previous: Option<Envelope>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Review {
    pub active: Record,
    pub candidate: Option<Record>,
    pub fallback: bool,
    pub can_rollback: bool,
    pub trusted: bool,
    pub review_id: String,
    pub remedy: Option<String>,
}

fn read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(STORAGE);
    }
    let file = File::open(path).map_err(|_| STORAGE)?;
    let mut data = Vec::new();
    if !file.metadata().map_err(|_| STORAGE)?.is_file() {
        return Err(STORAGE);
    }
    file.take((limit + 1) as u64)
        .read_to_end(&mut data)
        .map_err(|_| STORAGE)?;
    if data.len() > limit {
        return Err(INVALID);
    }
    Ok(data)
}

/// Installed independently of any bulletin. Never accept a public key
/// from a payload, project, URL or Assistant argument.
pub struct Registry {
    root: PathBuf,
    identity: Identity,
    key: Option<Vec<u8>>,
    now: u64,
}

impl Registry {
    pub fn open(root: &Path, dataset: &str, now: u64) -> Result<Self> {
        let d = Catalog::bundled()
            .describe(dataset)
            .ok_or("Unknown bundled product.")?;
        let key = read(&root.join("publisher.pub"), 128)
            .ok()
            .and_then(|bytes| {
                STANDARD
                    .decode(std::str::from_utf8(&bytes).ok()?.trim())
                    .ok()
            })
            .filter(|key| key.len() == 32);
        Ok(Self {
            root: root.to_owned(),
            identity: Identity::of(d),
            key,
            now,
        })
    }

    fn path(&self) -> PathBuf {
        self.root.join(format!("{}.json", self.identity.product))
    }

    fn history(&self) -> Result<History> {
        let path = self.path();
        if !path.try_exists().map_err(|_| STORAGE)? {
            return Ok(History::default());
        }
        serde_json::from_slice(&read(&path, LIMIT * 2 + 256)?).map_err(|_| INVALID)
    }

    fn verify(&self, envelope: &Envelope) -> Result<Record> {
        let key = self
            .key
            .as_deref()
            .ok_or("Install the publisher’s verified public key before checking updates.")?;
        envelope.verify(key, &self.identity, self.now)
    }

    fn bundled(&self) -> Record {
        Record {
            schema_version: 1,
            version: 0,
            identity: self.identity.clone(),
            checks: Checks::default(),
            replacement_edition: None,
        }
    }

    fn preview(&self, h: &History, candidate: Option<&Envelope>) -> Result<Review> {
        let verified = h.active.as_ref().map(|a| self.verify(a)).transpose();
        let prior = h.previous.as_ref().and_then(|p| self.verify(p).ok());
        let fallback = verified.is_err();
        let active = verified
            .unwrap_or_else(|_| prior.clone())
            .unwrap_or_else(|| self.bundled());
        let candidate = candidate.map(|e| self.verify(e)).transpose()?;
        if let Some(c) = &candidate
            && c.version <= h.highest.max(active.version)
        {
            return Err("This registry version has already been reviewed or superseded.");
        }
        if let Some(c) = &candidate
            && !c.supersedes(&active)
        {
            return Err(
                "Update omits or regresses a previous observation. Keep the current record.",
            );
        }
        let review_id = digest(
            &serde_json::to_vec(&(h, &candidate, &self.identity, &self.key))
                .map_err(|_| INVALID)?,
        );
        let remedy = active.blocker().or_else(|| {
            let checks = &active.checks;
            if fallback {
                Some("Cached update failed validation. Using the last verified or bundled record.")
            }
            else if [&checks.metadata, &checks.sample_asset].into_iter().flatten().any(|c|c.state==State::Unreachable) {
                Some("Service temporarily unavailable. Retry later or use a local copy.")
            } else if checks.export.as_ref().is_some_and(|c|c.state!=State::Verified) {
                Some("Review export requirements before publication.")
            } else {None}
        }).map(str::to_owned);
        Ok(Review {
            active,
            candidate,
            fallback,
            can_rollback: h.active.is_some(),
            trusted: self.key.is_some(),
            review_id,
            remedy,
        })
    }

    /// Passing no file inspects cached evidence. Supplying a file previews it
    /// without changing the store. The host must echo the exact review id to
    /// commit either an installation or a rollback (no file).
    pub fn review(&self, file: Option<&Path>, approval: Option<&str>) -> Result<Review> {
        let candidate = file
            .map(|p| serde_json::from_slice::<Envelope>(&read(p, LIMIT)?).map_err(|_| INVALID))
            .transpose()?;
        if approval.is_none() && file.is_none() {
            return match self.history() {
                Ok(h) => self.preview(&h, None),
                Err(_) => {
                    let mut r = self.preview(&History::default(), None)?;
                    r.fallback = true;
                    r.remedy = Some(
                        "Cached registry unreadable. Using bundled data. Restore a trusted backup."
                            .into(),
                    );
                    Ok(r)
                }
            };
        }
        let Some(token) = approval else {
            return self.preview(&self.history()?, candidate.as_ref());
        };
        let guard = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.root.join(".lock"))
            .map_err(|_| STORAGE)?;
        guard
            .try_lock()
            .map_err(|_| "Registry is busy. Review the update again.")?;
        let mut history = self.history()?;
        let review = self.preview(&history, candidate.as_ref())?;
        if token != review.review_id {
            return Err("The registry or update changed. Review it again.");
        }
        if let Some(update) = review.candidate {
            history.highest = update.version;
            if !review.fallback {
                history.previous = history.active.take();
            }
            history.active = candidate;
        } else if review.can_rollback {
            history.active = history.previous.take().filter(|p| self.verify(p).is_ok());
        } else {
            return Err("Already using the bundled registry.");
        }
        let result = self.preview(&history, None)?;
        let mut tmp = tempfile::NamedTempFile::new_in(&self.root).map_err(|_| STORAGE)?;
        let bytes = serde_json::to_vec(&history).map_err(|_| INVALID)?;
        if bytes.len() > LIMIT * 2 + 256 {
            return Err(INVALID);
        }
        tmp.write_all(&bytes)
            .and_then(|_| tmp.as_file().sync_all())
            .map_err(|_| STORAGE)?;
        tmp.persist(self.path()).map_err(|_| STORAGE)?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use std::fs;

    fn signed(record: &Record, key: &Ed25519KeyPair) -> Vec<u8> {
        let payload = serde_json::to_string(record).unwrap();
        let signature = STANDARD.encode(key.sign(payload.as_bytes()));
        serde_json::to_vec(&Envelope { payload, signature }).unwrap()
    }

    #[test]
    fn registry_rejects_tampering_drift_stale_and_unreviewed_updates() {
        let dir = tempfile::tempdir().unwrap();
        let key = Ed25519KeyPair::from_seed_unchecked(&[5; 32]).unwrap();
        let open = || Registry::open(dir.path(), "overture.buildings", 200).unwrap();
        let path = dir.path().join("new.json");
        assert!(!open().review(None, None).unwrap().trusted);
        fs::write(
            dir.path().join("publisher.pub"),
            STANDARD.encode(key.public_key()),
        )
        .unwrap();
        let mut r = open().bundled();
        r.version = 1;
        r.checks.metadata = Some(Check {
            checked_at: 100,
            state: State::Verified,
        });
        r.checks.sample_asset = Some(Check {
            checked_at: 110,
            state: State::Missing,
        });
        let install = |record: &Record| {
            fs::write(&path, signed(record, &key)).unwrap();
            let before = open().review(Some(&path), None).unwrap();
            open().review(Some(&path), Some(&before.review_id)).unwrap()
        };
        let one = install(&r);
        assert_eq!(one.active.version, 1);
        assert!(one.active.checks.export.is_none());
        assert!(one.active.blocker().is_some());
        assert!(open().review(Some(&path), None).is_err());
        r.version = 2;
        let mut bad = r.clone();
        for change in 0..6 {
            bad.clone_from(&r);
            match change {
                0 => bad.schema_version = 2,
                1 => bad.identity.terms_sha256.clear(),
                2 => bad.identity.distribution = "https://untrusted.invalid".into(),
                3 => bad.replacement_edition = Some("run tool".into()),
                4 => bad.identity.assets_sha256.clear(),
                _ => bad.checks.metadata.as_mut().unwrap().checked_at = 201,
            }
            fs::write(&path, signed(&bad, &key)).unwrap();
            assert!(open().review(Some(&path), None).is_err());
        }
        let forged = Ed25519KeyPair::from_seed_unchecked(&[9; 32]).unwrap();
        fs::write(&path, signed(&r, &forged)).unwrap();
        assert!(open().review(Some(&path), None).is_err());
        let mut invalid: Envelope = serde_json::from_slice(&signed(&r, &key)).unwrap();
        invalid.payload.insert_str(1, r#""version":5,"#);
        invalid.signature = STANDARD.encode(key.sign(invalid.payload.as_bytes()));
        fs::write(&path, serde_json::to_vec(&invalid).unwrap()).unwrap();
        assert!(open().review(Some(&path), None).is_err());
        fs::write(&path, signed(&r, &key)).unwrap();
        let review = open().review(Some(&path), None).unwrap();
        assert_eq!(review.active.version, 1);
        for observation in [
            None,
            Some(Check {
                checked_at: 109,
                state: State::Verified,
            }),
            Some(Check {
                checked_at: 110,
                state: State::Verified,
            }),
            Some(Check {
                checked_at: 111,
                state: State::Unreachable,
            }),
        ] {
            bad.clone_from(&r);
            bad.checks.sample_asset = observation;
            bad.checks.export = Some(Check {
                checked_at: 111,
                state: State::Verified,
            });
            fs::write(&path, signed(&bad, &key)).unwrap();
            assert!(open().review(Some(&path), None).is_err());
        }
        r.checks.sample_asset = Some(Check {
            checked_at: 111,
            state: State::Retired,
        });
        fs::write(&path, signed(&r, &key)).unwrap();
        assert!(open().review(Some(&path), Some(&review.review_id)).is_err());
        let two = install(&r);
        assert!(two.active.blocker().unwrap().contains("retired"));
        assert!(open().review(None, Some(&one.review_id)).is_err());
        let previous = open().review(None, Some(&two.review_id)).unwrap();
        assert_eq!(previous.active.version, 1);
        assert!(open().review(Some(&path), None).is_err());
        let bundled = open().review(None, Some(&previous.review_id)).unwrap();
        assert_eq!(bundled.active.version, 0);
        assert!(open().review(Some(&path), None).is_err());
        fs::write(open().path(), b"broken").unwrap();
        let fallback = open().review(None, None).unwrap();
        assert!(fallback.fallback);
        assert_eq!(fallback.active.version, 0);
    }
}
