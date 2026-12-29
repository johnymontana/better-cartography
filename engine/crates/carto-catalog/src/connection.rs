//! Connection profiles by name (#338): what a credential store lists and
//! `catalog.connection.list` returns. Pure data: a profile names a stored
//! credential and the provider profile it is for, never the secret, which
//! only the host's store (the Keychain in the app, a 0600 file for the CLI)
//! and carto-session's in-memory store hold.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// One stored credential, by name only. In M4 a provider has one profile,
/// whose id is the provider profile's name (`opentopography`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectionProfile {
    /// `^[a-z0-9][a-z0-9_-]{0,63}$`; what a plan's
    /// [`crate::CredentialRef::Profile`] names.
    pub profile_id: String,
    /// The descriptor's `CredentialNeed::ApiKey.provider_profile` it serves.
    pub provider_profile: String,
}

/// The connected profiles, names only, sorted by `profile_id`:
/// `{"profiles":[{"profile_id":"opentopography","provider_profile":"opentopography"}]}`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CatalogConnections {
    pub profiles: Vec<ConnectionProfile>,
}

/// Disclosure only. The host must still start the operation and resolve this
/// account against the installed destination. A cost disclosure is never consent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectionScope {
    pub profile_id: String,
    pub provider_profile: String,
    pub destination_host: String,
    pub intended_use: ConnectionUse,
    pub cost: ConnectionCost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionUse {
    AcquireSnapshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionCost {
    NoCharge,
    AwsRequesterPays,
}

/// Whether `id` is a profile id: 1 to 64 of `a-z 0-9 _ -`, starting with a
/// letter or digit (`^[a-z0-9][a-z0-9_-]{0,63}$`).
pub fn is_profile_id(id: &str) -> bool {
    let mut chars = id.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && id.len() <= 64
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_ids_follow_the_pattern() {
        for ok in [
            "opentopography",
            "a",
            "0x",
            "fixture-profile",
            "a_b",
            &"a".repeat(64),
        ] {
            assert!(is_profile_id(ok), "{ok}");
        }
        for bad in [
            "",
            "-a",
            "_a",
            "A",
            "a b",
            "a.b",
            "é",
            &"a".repeat(65),
            "a\n",
        ] {
            assert!(!is_profile_id(bad), "{bad:?}");
        }
    }
}
