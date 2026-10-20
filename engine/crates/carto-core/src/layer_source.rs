//! Where a layer's data came from (#57, CAT-06A): the source record an
//! acquisition stores with the layer it adds, saved in `project.json` and
//! kept through Undo, Save and reopen.
//!
//! The catalog snapshot is stored as the exact JSON of
//! `carto_catalog::SourceSnapshot` (`catalog.schema.json#/$defs/SourceSnapshot`)
//! rather than as that type, because `carto-catalog` depends on this crate.
//! `carto-session` reads it back typed (`Session::layer_source`); a record
//! this build cannot parse is reported there as an error, never dropped.

use serde::{Deserialize, Serialize};

/// A layer's source record. Layers without one (a local file, a tile
/// source, a group) have no `source` field at all.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LayerSource {
    /// Added from the data catalog: what the acquisition delivered.
    Catalog {
        /// `catalog.schema.json#/$defs/SourceSnapshot`, as the job returned it.
        snapshot: serde_json::Value,
    },
}
