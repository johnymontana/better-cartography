//! Bézier paths on pages (#842): add a path from nodes or SVG path data,
//! read it back with its path data and exact bounds, and replace its nodes.
//! Each edit is one undo step through `AddArt` or `SetArt`; the CLI
//! (`carto art add path`, `carto art get`, `carto art set --svg-d`), the FFI
//! (`Engine.art_add_path`, `Engine.art_path_get`,
//! `Engine.art_path_set_nodes`) and the `art.path.*` rows call these.
//!
//! The model and its conventions (absolute handles, cubic segments between
//! consecutive nodes, y down) are `carto_core::art::path`'s.

use carto_core::Appearance;
use carto_core::art::path::{self as core_path, parse_svg_d, to_svg_d};
use carto_core::art::{
    ArtError, ArtField, ArtKind, ArtNode, FillRule, IDENTITY, NodeMode, Stroke, Subpath,
    apply_transform,
};
use carto_core::color::PaintRef;
use carto_core::command::{AddArt, ArtPatch, DEFAULT_STROKE_WIDTH_PT, SetArt};
use serde::{Deserialize, Serialize};

use super::{ArtRecord, invalid, refused};
use crate::{Session, SessionError, ValidationProblem};

/// A new path: its nodes as `subpaths` or as SVG path data `svg_d` (exactly
/// one of them), and optionally where its local origin goes on the page,
/// its name, fill rule, fill, stroke and position among the page's items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PathSpec {
    /// "Path <n>" when absent.
    #[serde(default)]
    pub name: Option<String>,
    /// The nodes, as `ArtKind::Path` holds them (absolute handles in the
    /// path's own space).
    #[serde(default)]
    pub subpaths: Option<Vec<Subpath>>,
    /// SVG path data (`M`, `L`, `H`, `V`, `C`, `S`, `Q`, `T`, `Z`, absolute
    /// or relative; no arcs), read by `carto_core::art::path::parse_svg_d`:
    /// node ids from 1, modes inferred from the handles.
    #[serde(default)]
    pub svg_d: Option<String>,
    /// `[x, y]` on the page of the path's local origin, in points (the
    /// transform's translation); `[0, 0]` when absent, so the nodes are
    /// page points.
    #[serde(default)]
    pub at_pt: Option<[f64; 2]>,
    /// `nonzero` when absent.
    #[serde(default)]
    pub fill_rule: Option<FillRule>,
    #[serde(default)]
    pub fill: Option<PaintRef>,
    #[serde(default)]
    pub stroke: Option<PaintRef>,
    /// The stroke's width; 1 pt when a stroke colour is given without it.
    #[serde(default)]
    pub stroke_width_pt: Option<f64>,
    /// Zero-based position among the page's items (bottom first); on top
    /// when absent.
    #[serde(default)]
    pub index: Option<usize>,
}

/// A path's new nodes, replacing all of them: `subpaths` or `svg_d`
/// (exactly one), and optionally its fill rule.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PathNodes {
    #[serde(default)]
    pub subpaths: Option<Vec<Subpath>>,
    #[serde(default)]
    pub svg_d: Option<String>,
    /// Unchanged when absent.
    #[serde(default)]
    pub fill_rule: Option<FillRule>,
}

/// A path node as `art.path.get` reports it: its record (with the page
/// bounds), its geometry as SVG path data, its bounds in its own space and
/// how many nodes it has.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PathRecord {
    #[serde(flatten)]
    pub record: ArtRecord,
    /// The subpaths as absolute SVG path data in the path's own space
    /// (`carto_core::art::path::to_svg_d`); reading it back gives the same
    /// anchors and handles.
    pub svg_d: String,
    /// `[min_x, min_y, max_x, max_y]` in the path's own space, exact.
    pub local_bounds_pt: [f64; 4],
    /// Nodes over all subpaths.
    pub node_count: usize,
    /// Each subpath's `closed`, in order.
    pub closed: Vec<bool>,
    /// Every node on the page, subpath by subpath (#861): what the Layout
    /// path bar shows, `carto art get` prints and `art.path_node.move`
    /// takes.
    pub page_nodes: Vec<PageNode>,
}

/// A path node on the page (#861): its anchor and handles through the
/// path's transform to the page (its groups' and its own), in page points,
/// y down. A pen-drawn path at the page's origin has the identity
/// transform, so these are its nodes as stored; a moved, rotated or
/// scaled path's differ.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct PageNode {
    pub id: u32,
    /// Zero-based index of its subpath.
    pub subpath: usize,
    pub mode: NodeMode,
    pub p: [f64; 2],
    /// The handle towards the previous node; absent when it has none.
    #[serde(rename = "in", default, skip_serializing_if = "Option::is_none")]
    pub in_handle: Option<[f64; 2]>,
    /// The handle towards the next node; absent when it has none.
    #[serde(rename = "out", default, skip_serializing_if = "Option::is_none")]
    pub out_handle: Option<[f64; 2]>,
}

/// The nodes of `subpaths` through `transform` (local to page).
pub(crate) fn page_nodes(subpaths: &[Subpath], transform: &[f64; 6]) -> Vec<PageNode> {
    let map = |p: [f64; 2]| apply_transform(transform, p);
    subpaths
        .iter()
        .enumerate()
        .flat_map(|(subpath, s)| {
            s.nodes.iter().map(move |n| PageNode {
                id: n.id,
                subpath,
                mode: n.mode,
                p: map(n.p),
                in_handle: n.in_handle.map(map),
                out_handle: n.out_handle.map(map),
            })
        })
        .collect()
}

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

/// The subpaths of `subpaths` or `svg_d`, exactly one given, checked.
fn nodes_of(
    subpaths: Option<Vec<Subpath>>,
    svg_d: Option<String>,
) -> Result<Vec<Subpath>, SessionError> {
    let check = |e: ArtError| refused("", e);
    match (subpaths, svg_d) {
        (Some(subpaths), None) => {
            core_path::validate_subpaths(&subpaths).map_err(check)?;
            Ok(subpaths)
        }
        (None, Some(d)) => parse_svg_d(&d).map_err(check),
        (Some(_), Some(_)) => Err(problem(
            "/svg_d",
            "format",
            "give subpaths or svg_d, not both",
        )),
        (None, None) => Err(problem(
            "/subpaths",
            "missing_required",
            "give the path's nodes as subpaths or svg_d",
        )),
    }
}

impl Session {
    /// Put a path on a page as one undo step and return its record.
    pub fn add_path(&mut self, page_id: &str, spec: PathSpec) -> Result<ArtRecord, SessionError> {
        self.terrain_writable()?;
        let command = self.prepare_add_path(page_id, spec)?;
        let id = command.node.id;
        self.execute_art_command(Box::new(command))?;
        self.art_record(id)
    }

    /// [`add_path`](Self::add_path)'s checks and command.
    fn prepare_add_path(&self, page_id: &str, spec: PathSpec) -> Result<AddArt, SessionError> {
        let page = self.existing_page(page_id)?;
        let name = match spec.name.as_deref().map(str::trim) {
            Some(name) => name.to_string(),
            None => {
                let paths = self
                    .project
                    .pages
                    .iter()
                    .flat_map(|p| carto_core::art::group::all_nodes(&p.items))
                    .filter(|n| matches!(n.kind, ArtKind::Path { .. }))
                    .count();
                format!("Path {}", paths + 1)
            }
        };
        if spec.stroke.is_none() && spec.stroke_width_pt.is_some() {
            return Err(invalid(
                "/stroke_width_pt",
                "a stroke width needs a stroke colour",
            ));
        }
        let subpaths = nodes_of(spec.subpaths, spec.svg_d)?;
        let mut node = ArtNode::new(
            name,
            ArtKind::Path {
                subpaths,
                fill_rule: spec.fill_rule.unwrap_or_default(),
            },
        );
        let [x, y] = spec.at_pt.unwrap_or([0.0, 0.0]);
        let mut transform = IDENTITY;
        (transform[4], transform[5]) = (x, y);
        node.transform = transform;
        node.appearance = Appearance::none()
            .with_fill(self.resolve_paint(spec.fill.as_ref(), ArtField::Fill)?)
            .with_stroke(
                self.resolve_paint(spec.stroke.as_ref(), ArtField::Stroke)?
                    .map(|paint| {
                        Stroke::new(
                            paint,
                            spec.stroke_width_pt.unwrap_or(DEFAULT_STROKE_WIDTH_PT),
                        )
                    }),
            );
        node.validate().map_err(|e| refused("/path", e))?;
        Ok(AddArt {
            page,
            node,
            index: spec.index,
        })
    }

    /// One path node with its SVG path data, local bounds and node count.
    /// A node of another kind is refused at `/art_id`.
    pub fn path_get(&self, art_id: &str) -> Result<PathRecord, SessionError> {
        let record = self.art_get(art_id)?;
        let ArtKind::Path { subpaths, .. } = &record.node.kind else {
            return Err(problem(
                "/art_id",
                "type",
                format!(
                    "artwork “{}” is a {}, not a path",
                    record.node.name,
                    record.node.kind.noun()
                ),
            ));
        };
        let world = self
            .project
            .world_transform(record.node.id)
            .unwrap_or(IDENTITY);
        Ok(PathRecord {
            svg_d: to_svg_d(subpaths),
            local_bounds_pt: core_path::bounds(subpaths, &IDENTITY),
            node_count: subpaths.iter().map(|s| s.nodes.len()).sum(),
            closed: subpaths.iter().map(|s| s.closed).collect(),
            page_nodes: page_nodes(subpaths, &world),
            record,
        })
    }

    /// Replace a path's nodes (and optionally its fill rule) as one undo
    /// step; `false`, and no step, when nothing changes. Refused for a
    /// locked node and for a node of another kind; invalid nodes change
    /// nothing.
    pub fn set_path_nodes(&mut self, art_id: &str, nodes: PathNodes) -> Result<bool, SessionError> {
        let record = self.path_get(art_id)?;
        let id = record.record.node.id;
        self.check_art_unlocked(id)?;
        let subpaths = nodes_of(nodes.subpaths, nodes.svg_d)?;
        let patch = ArtPatch {
            subpaths: Some(subpaths),
            fill_rule: nodes.fill_rule,
            ..ArtPatch::default()
        };
        let node = &record.record.node;
        let next = patch
            .apply_to(node, &self.project.swatches)
            .map_err(|e| refused("", e))?;
        if next == *node {
            return Ok(false);
        }
        self.execute_art_command(Box::new(SetArt::new(id, patch)))?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PageSize, PageSpec};
    use carto_core::Color;
    use carto_core::art::{NodeMode, PathNode};
    use carto_core::command::ChangeFacet;
    use carto_testkit::tolerance::{self, Geometry};

    const ISSUE_D: &str = "M10 10 C40 0 60 40 90 10";

    fn session() -> (Session, String) {
        let mut s = Session::new("Paths");
        let page = s
            .add_page(PageSpec {
                name: None,
                size_pt: PageSize::A4.size_pt(false),
                margins_pt: None,
                bleed_pt: None,
                index: None,
            })
            .unwrap()
            .id
            .to_string();
        s.take_change_events();
        (s, page)
    }

    fn spec(d: &str) -> PathSpec {
        PathSpec {
            name: None,
            subpaths: None,
            svg_d: Some(d.into()),
            at_pt: None,
            fill_rule: None,
            fill: None,
            stroke: Some(Color::BLACK.into()),
            stroke_width_pt: None,
            index: None,
        }
    }

    fn content(s: &Session) -> serde_json::Value {
        crate::revision::content_json(&s.project_json().unwrap())
    }

    #[test]
    fn the_issue_curve_is_added_with_its_nodes_handles_and_exact_bounds() {
        let (mut s, page) = session();
        let record = s.add_path(&page, spec(ISSUE_D)).unwrap();
        assert_eq!(s.undo_label(), Some("Add path “Path 1”"));
        let events = s.take_change_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].document, [ChangeFacet::Page]);
        let ArtKind::Path {
            subpaths,
            fill_rule,
        } = &record.node.kind
        else {
            panic!("{:?}", record.node.kind);
        };
        assert_eq!(*fill_rule, FillRule::Nonzero);
        assert_eq!(
            subpaths[0].nodes,
            [
                PathNode {
                    id: 1,
                    p: [10.0, 10.0],
                    in_handle: None,
                    out_handle: Some([40.0, 0.0]),
                    mode: NodeMode::Corner,
                },
                PathNode {
                    id: 2,
                    p: [90.0, 10.0],
                    in_handle: Some([60.0, 40.0]),
                    out_handle: None,
                    mode: NodeMode::Corner,
                },
            ]
        );
        // y' = 0 at t = (5 ∓ √13)/12; the hull would give 0 and 40.
        let y = |t: f64| {
            core_path::cubic_point([[10.0, 10.0], [40.0, 0.0], [60.0, 40.0], [90.0, 10.0]], t)[1]
        };
        let r = 13f64.sqrt();
        let analytic = [10.0, y((5.0 - r) / 12.0), 90.0, y((5.0 + r) / 12.0)];
        tolerance::bounds(analytic, record.bounds_pt, Geometry::Analytic).assert("page bounds");
        let got = s.path_get(&record.node.id.to_string()).unwrap();
        assert_eq!(got.record, record);
        assert_eq!(got.svg_d, ISSUE_D);
        assert_eq!((got.node_count, got.closed.as_slice()), (2, &[false][..]));
        assert_eq!(got.local_bounds_pt, record.bounds_pt, "at the origin");
        // art_list and art_get report the same record.
        assert_eq!(s.art_list(None).unwrap(), std::slice::from_ref(&record));
        // The flattened JSON: the record's fields and the path's.
        let json = serde_json::to_value(&got).unwrap();
        assert_eq!(json["node"]["kind"]["type"], "path");
        assert_eq!(json["svg_d"], ISSUE_D);
        assert!(json["bounds_pt"].is_array() && json["page_id"].is_string());
    }

    #[test]
    fn subpaths_json_at_pt_and_appearance_place_and_paint_the_path() {
        let (mut s, page) = session();
        let ring = parse_svg_d("M0 0 C0 -10 10 -10 10 0 C10 10 0 10 0 0 Z").unwrap();
        let record = s
            .add_path(
                &page,
                PathSpec {
                    name: Some(" Lens ".into()),
                    subpaths: Some(ring.clone()),
                    svg_d: None,
                    at_pt: Some([100.0, 200.0]),
                    fill_rule: Some(FillRule::Evenodd),
                    fill: Some(Color::rgb(0x33, 0x66, 0x99).into()),
                    stroke: Some(Color::BLACK.into()),
                    stroke_width_pt: Some(0.5),
                    index: Some(0),
                },
            )
            .unwrap();
        assert_eq!(record.node.name, "Lens");
        assert_eq!(record.node.transform, [1.0, 0.0, 0.0, 1.0, 100.0, 200.0]);
        assert_eq!(
            record.node.kind,
            ArtKind::Path {
                subpaths: ring,
                fill_rule: FillRule::Evenodd
            }
        );
        assert_eq!(record.node.appearance.stroke().unwrap().width_pt(), 0.5);
        let got = s.path_get(&record.node.id.to_string()).unwrap();
        // y extremes of the lens arcs at t = 1/2: ∓7.5.
        tolerance::bounds(
            [0.0, -7.5, 10.0, 7.5],
            got.local_bounds_pt,
            Geometry::Analytic,
        )
        .assert("local");
        tolerance::bounds(
            [100.0, 192.5, 110.0, 207.5],
            got.record.bounds_pt,
            Geometry::Analytic,
        )
        .assert("page");
        assert_eq!(got.closed, [true]);
    }

    #[test]
    fn invalid_input_fails_without_mutating_anything() {
        let (mut s, page) = session();
        let rect = s
            .add_rect(
                &page,
                crate::RectSpec {
                    name: None,
                    at_pt: [0.0, 0.0],
                    size_pt: [10.0, 10.0],
                    corner_pt: None,
                    fill: None,
                    stroke: None,
                    stroke_width_pt: None,
                    index: None,
                },
            )
            .unwrap()
            .node
            .id
            .to_string();
        s.take_change_events();
        let before = content(&s);
        let revision = s.revision();
        let at = |e: SessionError| match e {
            SessionError::Validation(p) => (p[0].path.clone(), p[0].code.clone()),
            other => panic!("{other}"),
        };
        for (spec, path) in [
            (spec("M10 10"), "/svg_d"),
            (spec("M0 0 A1 1 0 0 1 2 2"), "/svg_d"),
            (spec("L1 1"), "/svg_d"),
            (spec("M0 0 L1e999 0"), "/svg_d"),
            (
                PathSpec {
                    svg_d: None,
                    ..spec("")
                },
                "/subpaths",
            ),
            (
                PathSpec {
                    subpaths: Some(vec![]),
                    ..spec(ISSUE_D)
                },
                "/svg_d",
            ),
            (
                PathSpec {
                    subpaths: Some(vec![]),
                    svg_d: None,
                    ..spec("")
                },
                "/subpaths",
            ),
            (
                PathSpec {
                    at_pt: Some([f64::NAN, 0.0]),
                    ..spec(ISSUE_D)
                },
                "/at_pt",
            ),
            (
                PathSpec {
                    stroke: None,
                    stroke_width_pt: Some(2.0),
                    ..spec(ISSUE_D)
                },
                "/stroke_width_pt",
            ),
        ] {
            let (got, _) = at(s.add_path(&page, spec.clone()).unwrap_err());
            assert_eq!(got, path, "{spec:?}");
        }
        assert!(matches!(
            s.add_path("00000000-0000-0000-0000-000000000000", spec(ISSUE_D)),
            Err(SessionError::PageNotFound(_))
        ));
        // A rectangle has no path nodes.
        assert_eq!(
            at(s.path_get(&rect).unwrap_err()),
            ("/art_id".to_string(), "type".to_string())
        );
        assert!(
            s.set_path_nodes(
                &rect,
                PathNodes {
                    svg_d: Some(ISSUE_D.into()),
                    ..PathNodes::default()
                }
            )
            .is_err()
        );
        assert_eq!(content(&s), before);
        assert_eq!(s.revision(), revision);
        assert!(s.take_change_events().is_empty());
    }

    #[test]
    fn replacing_nodes_is_one_step_and_undo_restores_the_previous_nodes_exactly() {
        let (mut s, page) = session();
        let id = s
            .add_path(&page, spec(ISSUE_D))
            .unwrap()
            .node
            .id
            .to_string();
        let original = s.art_get(&id).unwrap();
        let before = content(&s);
        let closed = "M0 0 C0 -10 10 -10 10 0 C10 10 0 10 0 0 Z";
        assert!(
            s.set_path_nodes(
                &id,
                PathNodes {
                    svg_d: Some(closed.into()),
                    fill_rule: Some(FillRule::Evenodd),
                    ..PathNodes::default()
                }
            )
            .unwrap()
        );
        assert_eq!(s.undo_label(), Some("Edit “Path 1”"));
        let edited = s.path_get(&id).unwrap();
        assert_eq!(edited.svg_d, closed);
        assert_eq!(edited.closed, [true]);
        let after = content(&s);
        // Unchanged nodes record no step.
        let revision = s.revision();
        assert!(
            !s.set_path_nodes(
                &id,
                PathNodes {
                    svg_d: Some(closed.into()),
                    ..PathNodes::default()
                }
            )
            .unwrap()
        );
        assert_eq!(s.revision(), revision);
        // Invalid nodes change nothing.
        for nodes in [
            PathNodes {
                svg_d: Some("M0 0".into()),
                ..PathNodes::default()
            },
            PathNodes::default(),
            PathNodes {
                subpaths: Some(vec![Subpath {
                    closed: false,
                    nodes: vec![
                        PathNode::corner(1, [0.0, 0.0]),
                        PathNode::corner(1, [1.0, 1.0]),
                    ],
                }]),
                ..PathNodes::default()
            },
        ] {
            assert!(s.set_path_nodes(&id, nodes).is_err());
            assert_eq!(content(&s), after);
        }
        s.undo().unwrap();
        assert_eq!(content(&s), before);
        assert_eq!(
            s.art_get(&id).unwrap(),
            original,
            "the previous nodes, exactly"
        );
        s.redo().unwrap();
        assert_eq!(content(&s), after);
        // A locked path takes no node edit.
        s.set_art_locked(&id, true).unwrap();
        assert!(matches!(
            s.set_path_nodes(
                &id,
                PathNodes {
                    svg_d: Some(ISSUE_D.into()),
                    ..PathNodes::default()
                }
            ),
            Err(SessionError::Locked(_))
        ));
    }

    #[test]
    fn a_path_survives_saving_and_reopening_the_package() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("p.bcarto");
        let (mut s, page) = session();
        let added = s.add_path(&page, spec(ISSUE_D)).unwrap();
        s.save_package(&package).unwrap();
        let reopened = Session::open_package(&package).unwrap();
        assert_eq!(reopened.art_list(None).unwrap(), [added]);
    }
}
