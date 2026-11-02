//! Ruler guide edits and read-only, page-space snapping (#869).

use std::collections::HashSet;

use carto_core::Project;
use carto_core::art::{
    ArtId, ArtKind, ArtNode, Guide, GuideAxis, IDENTITY, Page, apply_transform, transform,
};
use carto_core::command::PagePatch;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{invalid, shaped_bounds_in};
use crate::{Session, SessionError};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, tag = "type", rename_all = "snake_case")]
pub enum GuideEdit {
    Add { guide: Guide },
    Move { index: usize, position_pt: f64 },
    Remove { index: usize },
}

/// Distances are in logical screen points, independent of Retina backing scale.
/// A grid is opt-in; its origin is the trim's top-left.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct SnapSettings {
    pub zoom: f64,
    pub tolerance_px: f64,
    pub guides: bool,
    pub items: bool,
    pub nodes: bool,
    pub grid_spacing_pt: Option<f64>,
}

impl Default for SnapSettings {
    fn default() -> Self {
        Self {
            zoom: 1.,
            tolerance_px: 6.,
            guides: true,
            items: true,
            nodes: true,
            grid_spacing_pt: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SnapRequest {
    pub point_pt: [f64; 2],
    /// The bounds at the proposed translation, before snapping. When absent
    /// the pen anchor, pointer or resize handle in point_pt is the probe.
    #[serde(default)]
    pub moving_bounds_pt: Option<[f64; 4]>,
    #[serde(default)]
    pub exclude: Vec<ArtId>,
    #[serde(default)]
    pub settings: SnapSettings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SnapSource {
    Guide { index: usize },
    Node { art_id: ArtId, node_id: u32 },
    Edge { art_id: ArtId },
    Center { art_id: ArtId },
    Grid,
}
impl SnapSource {
    fn priority(self) -> u8 {
        match self {
            Self::Guide { .. } => 0,
            Self::Node { .. } => 1,
            Self::Edge { .. } | Self::Center { .. } => 2,
            Self::Grid => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SnapTarget {
    pub position_pt: f64,
    pub source: SnapSource,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SnapResult {
    /// Corrected translation pointer, resize handle or pen anchor.
    pub point_pt: [f64; 2],
    /// One smart line per matched axis, through the target in page points.
    pub x: Option<SnapTarget>,
    pub y: Option<SnapTarget>,
}

#[derive(Clone, Copy)]
struct Match {
    target: SnapTarget,
    offset: f64,
    distance: f64,
}

struct Search {
    anchors: [[f64; 3]; 2],
    best: [Option<Match>; 2],
    tolerance: f64,
}

impl Search {
    // Among eligible targets choose guide > node > artwork > grid; within a
    // priority, nearest first. Exact ties keep page-guide order, topmost
    // artwork and then leading edge, centre, trailing edge probe order.
    fn consider(
        &mut self,
        axis: usize,
        position: f64,
        source: SnapSource,
        probe: f64,
        distance: f64,
    ) {
        if distance <= self.tolerance
            && self.best[axis].is_none_or(|m| {
                (source.priority(), distance) < (m.target.source.priority(), m.distance)
            })
        {
            self.best[axis] = Some(Match {
                target: SnapTarget {
                    position_pt: position,
                    source,
                },
                offset: position - probe,
                distance,
            });
        }
    }

    fn line(&mut self, axis: usize, position: f64, source: SnapSource) {
        for probe in self.anchors[axis] {
            self.consider(axis, position, source, probe, (position - probe).abs());
        }
    }

    fn node(&mut self, p: [f64; 2], source: SnapSource) {
        // A node is a two-dimensional target: both coordinates must belong
        // to the same nearby anchor, never two distant vertices' axes.
        let nearest = |a: [f64; 3], value: f64| {
            a.into_iter()
                .min_by(|x, y| (x - value).abs().total_cmp(&(y - value).abs()))
                .unwrap_or(value)
        };
        let probe = [
            nearest(self.anchors[0], p[0]),
            nearest(self.anchors[1], p[1]),
        ];
        let distance = (probe[0] - p[0]).hypot(probe[1] - p[1]);
        for axis in 0..2 {
            self.consider(axis, p[axis], source, probe[axis], distance);
        }
    }
}

fn bounds_anchors(b: [f64; 4]) -> [[f64; 3]; 2] {
    [
        [b[0], b[0].midpoint(b[2]), b[2]],
        [b[1], b[1].midpoint(b[3]), b[3]],
    ]
}

fn mark_exclusions(
    node: &ArtNode,
    excluded: &HashSet<ArtId>,
    ancestors: &mut HashSet<ArtId>,
    found: &mut usize,
) -> bool {
    let mut contains = excluded.contains(&node.id);
    if contains {
        *found += 1;
    }
    if let ArtKind::Group { children, .. } = &node.kind {
        for child in children {
            if mark_exclusions(child, excluded, ancestors, found) {
                ancestors.insert(node.id);
                contains = true;
            }
        }
    }
    contains
}

struct Artwork<'a> {
    project: &'a Project,
    page: &'a Page,
    settings: SnapSettings,
    excluded: HashSet<ArtId>,
    ancestors: HashSet<ArtId>,
}

impl Artwork<'_> {
    fn visit(&self, search: &mut Search, node: &ArtNode, parent: &[f64; 6]) -> Option<[f64; 4]> {
        if !node.visible || self.excluded.contains(&node.id) {
            return None;
        }
        let t = transform::compose(parent, &node.transform);
        let bounds = match &node.kind {
            ArtKind::Group {
                children,
                clip: None,
                mask: None,
            } => children
                .iter()
                .rev()
                .filter_map(|child| self.visit(search, child, &t))
                .reduce(|a, b| {
                    [
                        a[0].min(b[0]),
                        a[1].min(b[1]),
                        a[2].max(b[2]),
                        a[3].max(b[3]),
                    ]
                })?,
            // An active mask/clip is a single object: avoid targeting a
            // hidden construction child or nodes outside the clip.
            _ if self.settings.items => {
                shaped_bounds_in(self.project, node, parent, &self.page.items)
            }
            _ => [0.; 4],
        };
        if self.settings.nodes
            && let ArtKind::Path { subpaths, .. } = &node.kind
        {
            for anchor in subpaths.iter().flat_map(|p| &p.nodes) {
                search.node(
                    apply_transform(&t, anchor.p),
                    SnapSource::Node {
                        art_id: node.id,
                        node_id: anchor.id,
                    },
                );
            }
        }
        if self.settings.items && !self.ancestors.contains(&node.id) {
            for (axis, anchors) in bounds_anchors(bounds).into_iter().enumerate() {
                let edge = SnapSource::Edge { art_id: node.id };
                search.line(axis, anchors[0], edge);
                search.line(axis, anchors[1], SnapSource::Center { art_id: node.id });
                search.line(axis, anchors[2], edge);
            }
        }
        Some(bounds)
    }
}

impl Session {
    /// Edit a guide against the exact inspected page revision. Indices are
    /// scoped to that revision. One validated SetPage command publishes it.
    pub fn edit_page_guide(
        &mut self,
        page_id: &str,
        expected_revision: u64,
        edit: GuideEdit,
    ) -> Result<bool, SessionError> {
        self.terrain_writable()?;
        self.check_revision(Some(expected_revision))?;
        let id = self.existing_page(page_id)?;
        let page = self
            .project()
            .page(id)
            .ok_or_else(|| SessionError::PageNotFound(page_id.into()))?;
        let mut guides = page.guides.clone();
        let absent = || invalid("/edit/index", "guide index is outside this page");
        match edit {
            GuideEdit::Add { guide } => guides.push(guide),
            GuideEdit::Move { index, position_pt } => {
                guides.get_mut(index).ok_or_else(absent)?.position_pt = position_pt
            }
            GuideEdit::Remove { index } => {
                if index >= guides.len() {
                    return Err(absent());
                }
                guides.remove(index);
            }
        }
        self.set_page(
            page_id,
            PagePatch {
                guides: Some(guides),
                ..Default::default()
            },
        )
    }

    /// Inspect the nearest eligible guide, node, item bounds/centre or grid
    /// targets at the specified view scale without changing any page state.
    pub fn snap(&self, page_id: &str, request: SnapRequest) -> Result<SnapResult, SessionError> {
        let id = self.existing_page(page_id)?;
        let page = self
            .project()
            .page(id)
            .ok_or_else(|| SessionError::PageNotFound(page_id.into()))?;
        let SnapRequest {
            point_pt: p,
            moving_bounds_pt,
            exclude,
            settings,
        } = request;
        let b = moving_bounds_pt.unwrap_or([p[0], p[1], p[0], p[1]]);
        if !b.into_iter().chain(p).all(f64::is_finite) || b[0] > b[2] || b[1] > b[3] {
            return Err(invalid(
                "/point_pt",
                "point and ordered moving bounds must be finite",
            ));
        }
        let tolerance = settings.tolerance_px / settings.zoom;
        if !settings.zoom.is_finite()
            || settings.zoom <= 0.
            || !tolerance.is_finite()
            || tolerance < 0.
        {
            return Err(invalid(
                "/settings",
                "zoom must be positive and tolerance a finite nonnegative screen distance",
            ));
        }
        if settings
            .grid_spacing_pt
            .is_some_and(|s| !s.is_finite() || s <= 0.)
        {
            return Err(invalid(
                "/settings/grid_spacing_pt",
                "grid spacing must be positive and finite",
            ));
        }
        let mut search = Search {
            anchors: bounds_anchors(b),
            best: [None; 2],
            tolerance,
        };
        if settings.guides {
            for (index, guide) in page.guides.iter().enumerate() {
                let axis = usize::from(guide.axis == GuideAxis::Horizontal);
                search.line(axis, guide.position_pt, SnapSource::Guide { index });
            }
        }
        let mut artwork = Artwork {
            project: self.project(),
            page,
            settings,
            excluded: exclude.into_iter().collect(),
            ancestors: HashSet::new(),
        };
        // Find the ancestors of all moving nodes in one tree walk. In
        // particular, selecting every top-level object stays linear.
        if !artwork.excluded.is_empty() {
            let mut found = 0;
            for item in &page.items {
                mark_exclusions(item, &artwork.excluded, &mut artwork.ancestors, &mut found);
            }
            if found != artwork.excluded.len() {
                return Err(invalid(
                    "/exclude",
                    "excluded artwork is missing from this page",
                ));
            }
        }
        if settings.items || settings.nodes {
            for item in page.items.iter().rev() {
                artwork.visit(&mut search, item, &IDENTITY);
            }
        }
        if let Some(spacing) = settings.grid_spacing_pt {
            for axis in 0..2 {
                for probe in search.anchors[axis] {
                    let position = (probe / spacing).round() * spacing;
                    search.consider(
                        axis,
                        position,
                        SnapSource::Grid,
                        probe,
                        (position - probe).abs(),
                    );
                }
            }
        }
        let point_pt =
            std::array::from_fn(|axis| p[axis] + search.best[axis].map_or(0., |m| m.offset));
        if !point_pt.into_iter().all(f64::is_finite) {
            return Err(invalid(
                "/point_pt",
                "snap correction is outside the finite page extent",
            ));
        }
        let [x, y] = search.best.map(|m| m.map(|m| m.target));
        Ok(SnapResult { point_pt, x, y })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn transformed_nodes_win_nearby_in_two_dimensions_and_a_grid_uses_page_units() {
        let mut s = Session::new("Snap");
        let page = s
            .add_page(serde_json::from_value(json!({"size_pt":[400.,300.]})).unwrap())
            .unwrap()
            .id
            .to_string();
        let path = s
            .add_path(
                &page,
                serde_json::from_value(
                    json!({"at_pt":[85.,35.],"svg_d":"M4 2 L30 50 L50 80","stroke":"#000"}),
                )
                .unwrap(),
            )
            .unwrap()
            .node
            .id;
        let query = |v| s.snap(&page, serde_json::from_value(v).unwrap()).unwrap();
        let r = query(json!({"point_pt":[90.,38.],"settings":{"grid_spacing_pt":1.}}));
        assert_eq!(r.point_pt, [89., 37.]);
        assert_eq!(
            r.x.unwrap().source,
            SnapSource::Node {
                art_id: path,
                node_id: 1
            }
        );
        assert_eq!(
            r.y.unwrap().source,
            SnapSource::Node {
                art_id: path,
                node_id: 1
            }
        );
        let r = query(json!({"point_pt":[115.,290.],"settings":{"items":false}}));
        assert!(
            r.x.is_none() && r.y.is_none(),
            "a distant vertex is not an axial node target"
        );
        let r = query(
            json!({"point_pt":[90.8,38.7],"exclude":[path],"settings":{"grid_spacing_pt":2.}}),
        );
        assert_eq!(r.point_pt, [90., 38.]);
        assert_eq!(r.x.unwrap().source, SnapSource::Grid);
        assert_eq!(r.y.unwrap().source, SnapSource::Grid);
        let r = query(
            json!({"point_pt":[50.,60.],"moving_bounds_pt":[55.,23.,90.,44.],"settings":{"nodes":false}}),
        );
        assert_eq!(r.point_pt[0], 49.);
        assert_eq!(r.x.unwrap().source, SnapSource::Edge { art_id: path });
        assert!(
            s.snap(
                &page,
                serde_json::from_value(json!({"point_pt":[0.,0.],"exclude":[ArtId::new()]}))
                    .unwrap()
            )
            .is_err()
        );
        for bad in [
            json!({"zoom":0.}),
            json!({"tolerance_px":-0.1}),
            json!({"grid_spacing_pt":0.}),
        ] {
            assert!(
                s.snap(
                    &page,
                    serde_json::from_value(json!({"point_pt":[0.,0.],"settings":bad})).unwrap()
                )
                .is_err()
            );
        }
    }
}
