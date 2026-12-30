//! The feature hit-test's types (#327): what [`Session::features_at`]
//! takes and returns, for `view.feature.query`.
//!
//! [`Session::features_at`]: crate::Session::features_at

use crate::{Session, SessionError, Viewport};
use carto_core::{Bbox, display_list::DisplayList};
use carto_render::feature_pick;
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

impl Session {
    /// Only a matching live display list can answer an on-screen query.
    /// Never fall back to database geometry or a previously displayed view.
    fn displayed_map(&self, width: u32, height: u32) -> Result<&DisplayList, SessionError> {
        if !(1..=32768).contains(&width)
            || !(1..=32768).contains(&height)
            || self.scene.last_frame_was_stale()
        {
            return Err(SessionError::Other(
                "Wait for the map to finish drawing.".into(),
            ));
        }
        let viewport = Viewport::fit(self.project.view.extent, width, height);
        self.scene
            .displayed_vectors(&self.project, &viewport)?
            .ok_or_else(|| SessionError::Other("A settled canvas is required.".into()))
    }

    /// The front painted feature and its visible bounds in logical points.
    pub fn canvas_feature_at(
        &self,
        width: u32,
        height: u32,
        x: f64,
        y: f64,
    ) -> Result<Option<(FeatureRef, Bbox)>, SessionError> {
        let scene = self.displayed_map(width, height)?;
        if !(0.0..=f64::from(width)).contains(&x) || !(0.0..=f64::from(height)).contains(&y) {
            return Ok(None);
        }
        let Some(hit) = feature_pick::feature_at(scene, None, None, [x, y], 4.) else {
            return Ok(None);
        };
        Ok(
            feature_pick::painted_bounds(scene, [width, height], |f| f == hit).map(
                |[a, b, c, d]| {
                    (
                        FeatureRef {
                            layer_id: hit.layer.to_string(),
                            feature_id: hit.feature_id,
                        },
                        Bbox::new(a, b, c, d),
                    )
                },
            ),
        )
    }

    /// Painted selection bounds in logical points, independent of the
    /// source bounds used for navigation to offscreen features.
    pub fn canvas_selection_bounds(
        &self,
        width: u32,
        height: u32,
        layer: &str,
        ids: &[i64],
    ) -> Result<Option<Bbox>, SessionError> {
        let scene = self.displayed_map(width, height)?;
        let layer = self.existing_layer(layer)?;
        let keys: std::collections::HashSet<_> = ids.iter().copied().collect();
        Ok(feature_pick::painted_bounds(scene, [width, height], |f| {
            f.layer == layer && keys.contains(&f.feature_id)
        })
        .map(|[a, b, c, d]| Bbox::new(a, b, c, d)))
    }
}
