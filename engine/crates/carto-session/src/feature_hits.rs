//! The feature hit-test's types (#327): what [`Session::features_at`]
//! takes and returns, for `view.feature.query`.
//!
//! [`Session::features_at`]: crate::Session::features_at

use schemars::JsonSchema;
use serde::Serialize;

/// Where to look for features, in the map CRS: the coordinate space of the
/// host context's `view_extent` (#323). The database's own type, so that
/// the session passes it through unchanged.
pub use carto_data::FeatureProbe;

/// One feature: its layer's id and its `rowid`, the id `table.page.query`,
/// `label.override.*`, the host context and `view.feature_extent.get` use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct FeatureRef {
    pub layer_id: String,
    pub feature_id: i64,
}

/// The features a probe found: top-most layer first, then by feature id;
/// `truncated` when more were found than the limit kept.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, JsonSchema)]
pub struct FeatureHits {
    pub features: Vec<FeatureRef>,
    pub truncated: bool,
}
