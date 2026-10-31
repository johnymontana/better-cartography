//! Frame overrides and the locator frame (#859): list how each layer shows
//! in one map frame, hide a layer or its labels in that frame only, and
//! add a locator frame. Each edit is one undo step: a `SetFrameOverride`,
//! or one `AddArt` in a step named "Add Locator Frame" whose node already
//! carries its overrides. The CLI (`carto art override`, `carto art add
//! locator`), the FFI (`Engine.art_frame_overrides`,
//! `Engine.art_frame_override_set`, `Engine.art_add_locator_frame`) and the
//! `art.frame_override.*` and `art.frame_locator.add` rows call these.
//!
//! An override is explicit and kept on the frame's view
//! (`carto_core::art::frame_overrides`): the shared layers, the map view
//! and every other frame are unchanged by it.
//!
//! # The locator recipe
//!
//! [`Session::add_locator_frame`] puts a frame in the top-right corner of
//! the page's margin box, a quarter of its width wide with the main
//! frame's aspect, in the main frame's CRS, centred where the main frame's
//! map is centred, at a fixed scale ten times smaller than the main frame's
//! (resolved, so also when the main frame fits an extent). Its overrides
//! turn off every layer's labels and hide the "detail layers": vector
//! layers whose table holds only points or lines (`ST_GeometryType`).
//! Polygons, rasters and terrain stay. Without map data open only the
//! labels are turned off.

use std::collections::BTreeMap;

use carto_core::art::frame_overrides::{layer_has_labels, style_has_labels};
use carto_core::art::group;
use carto_core::art::{
    ArtId, ArtKind, ArtNode, FrameLayerOverride, FrameView, IDENTITY, Paint, Stroke,
    frame as core_frame,
};
use carto_core::command::{AddArt, SetFrameOverride};
use carto_core::{Appearance, Color, Layer, LayerId, LayerKind, VectorSource};
use serde::{Deserialize, Serialize};

use super::{ArtRecord, refused};
use crate::{Session, SessionError, ValidationProblem};

/// The undo step of [`Session::add_locator_frame`].
pub const ADD_LOCATOR_FRAME: &str = "Add Locator Frame";
/// How many times smaller the locator's scale is than the main frame's.
pub const LOCATOR_SCALE_FACTOR: f64 = 10.0;
/// The locator's neatline width, in points.
const LOCATOR_NEATLINE_PT: f64 = 0.75;

/// How one layer shows in one map frame, as `art.frame_override.list`
/// reports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FrameOverrideRow {
    pub layer_id: LayerId,
    pub name: String,
    /// `vector`, `raster`, `terrain` or `group`.
    pub kind: String,
    /// 0 at the top level, one more inside each group.
    pub depth: u32,
    /// Whether the layer places labels (a vector layer whose style has a
    /// label, or a group holding one), so a labels override does anything.
    pub labels_available: bool,
    /// The layer's own visibility in the shared layers.
    pub shared_visible: bool,
    /// The layer's own visibility in this frame: the override's, else the
    /// shared one. A layer in a hidden group is not drawn either way.
    pub frame_visible: bool,
    /// Whether this frame places the layer's labels: its own labels
    /// override, else the nearest group's, else yes; `false` when it has
    /// none.
    pub frame_labels: bool,
    /// Whether the frame has an override for this layer.
    pub overridden: bool,
    /// The override's `visible`, when it sets one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    /// The override's `labels`, when it sets one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<bool>,
}

/// A map frame's overrides, as `art.frame_override.list` reports them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FrameOverrides {
    pub art_id: ArtId,
    /// The frame's name.
    pub name: String,
    /// One row per layer, in the layer tree's order (each group followed
    /// by its layers).
    pub layers: Vec<FrameOverrideRow>,
    /// Overrides whose layer is no longer in the project: skipped when the
    /// frame is drawn, and cleared by `art.frame_override.set` with
    /// `override` null.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_layers: Vec<LayerId>,
}

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

/// Whether a table of these `ST_GeometryType` names holds only points or
/// lines: the locator's detail layers.
fn points_or_lines_only(types: &[String]) -> bool {
    !types.is_empty()
        && types.iter().all(|t| {
            matches!(
                t.to_ascii_uppercase().as_str(),
                "POINT" | "MULTIPOINT" | "LINESTRING" | "MULTILINESTRING"
            )
        })
}

/// "Hide Peaks in Frame", "Show Peaks Labels in Frame": what changed
/// between `before` and `after` in a frame where the shared layer `name`
/// is `shared_visible` and the groups above it leave its labels
/// `inherited_labels`.
fn override_label(
    name: &str,
    shared_visible: bool,
    inherited_labels: bool,
    before: Option<FrameLayerOverride>,
    after: Option<FrameLayerOverride>,
) -> String {
    let (before, after) = (before.unwrap_or_default(), after.unwrap_or_default());
    let shown = |o: FrameLayerOverride| o.visible.unwrap_or(shared_visible);
    let labelled = |o: FrameLayerOverride| o.labels.unwrap_or(inherited_labels);
    let verb = |on: bool| if on { "Show" } else { "Hide" };
    match (
        shown(before) != shown(after),
        labelled(before) != labelled(after),
    ) {
        (true, false) => format!("{} {name} in Frame", verb(shown(after))),
        (false, true) => format!("{} {name} Labels in Frame", verb(labelled(after))),
        _ => format!("Change {name} in Frame"),
    }
}

impl Session {
    /// The frame `art_id`, its view and name; a node of another kind is
    /// refused at `/art_id`.
    fn frame_view(&self, art_id: &str) -> Result<(ArtId, String, &FrameView), SessionError> {
        let id = self.existing_art(art_id)?;
        let node = self
            .project
            .art(id)
            .ok_or_else(|| SessionError::ArtNotFound(art_id.to_string()))?;
        match &node.kind {
            ArtKind::Frame { view, .. } => Ok((id, node.name.clone(), view)),
            other => Err(problem(
                "/art_id",
                "type",
                format!(
                    "artwork “{}” is a {}, not a map frame",
                    node.name,
                    other.noun()
                ),
            )),
        }
    }

    /// How each layer shows in the map frame `art_id` ([`FrameOverrides`]).
    /// A node of another kind is refused at `/art_id`.
    pub fn frame_overrides(&self, art_id: &str) -> Result<FrameOverrides, SessionError> {
        fn walk(
            layers: &[Layer],
            overrides: &BTreeMap<LayerId, FrameLayerOverride>,
            depth: u32,
            labels: bool,
            out: &mut Vec<FrameOverrideRow>,
        ) {
            for layer in layers {
                let own = overrides.get(&layer.id).copied();
                let labels = own.and_then(|o| o.labels).unwrap_or(labels);
                let available = layer_has_labels(layer);
                out.push(FrameOverrideRow {
                    layer_id: layer.id,
                    name: layer.name.clone(),
                    kind: layer.kind.type_name().into(),
                    depth,
                    labels_available: available,
                    shared_visible: layer.visible,
                    frame_visible: own.and_then(|o| o.visible).unwrap_or(layer.visible),
                    frame_labels: available && labels,
                    overridden: own.is_some(),
                    visible: own.and_then(|o| o.visible),
                    labels: own.and_then(|o| o.labels),
                });
                if let Some(children) = layer.children() {
                    walk(children, overrides, depth + 1, labels, out);
                }
            }
        }
        let (id, name, view) = self.frame_view(art_id)?;
        let mut layers = Vec::new();
        walk(&self.project.layers, &view.overrides, 0, true, &mut layers);
        let missing_layers = view
            .overrides
            .keys()
            .filter(|l| self.project.layer(**l).is_none())
            .copied()
            .collect();
        Ok(FrameOverrides {
            art_id: id,
            name,
            layers,
            missing_layers,
        })
    }

    /// Change how layer `layer_id` shows in the map frame `art_id`, as one
    /// undo step. `Some(patch)` sets the fields it gives and keeps the
    /// others; a field equal to what the frame would show without it (the
    /// layer's shared visibility, or labels on where no group above turns
    /// them off) is dropped, so turning a toggle back clears the override.
    /// `None` clears the layer's override. `false`, and no step, when
    /// nothing changes. Refused, with nothing changed, for a node that is
    /// not a frame (at `/art_id`), a locked frame, and a layer not in the
    /// project (at `/layer_id`), except to clear that layer's stale
    /// override.
    pub fn set_frame_override(
        &mut self,
        art_id: &str,
        layer_id: &str,
        patch: Option<FrameLayerOverride>,
    ) -> Result<bool, SessionError> {
        let (id, _, view) = self.frame_view(art_id)?;
        let layer: LayerId = layer_id
            .trim()
            .parse()
            .map_err(|_| SessionError::LayerNotFound(layer_id.to_string()))?;
        let current = view.overrides.get(&layer).copied();
        let Some(shared) = self.project.layer(layer) else {
            // A stale entry can be cleared; nothing else names a gone layer.
            if patch.is_some() || current.is_none() {
                return Err(SessionError::LayerNotFound(layer_id.to_string()));
            }
            self.check_art_unlocked(id)?;
            let label = "Clear Override of a Removed Layer in Frame";
            self.execute_art_command(Box::new(SetFrameOverride::new(id, layer, None, label)))?;
            return Ok(true);
        };
        let (name, shared_visible) = (shared.name.clone(), shared.visible);
        // Labels as the groups above the layer leave them in this frame.
        let inherited_labels = self
            .project
            .lineage(layer)
            .iter()
            .skip(1)
            .find_map(|group| view.overrides.get(&group.id).and_then(|o| o.labels))
            .unwrap_or(true);
        let next = patch.and_then(|patch| {
            let merged = FrameLayerOverride {
                visible: patch
                    .visible
                    .or(current.and_then(|o| o.visible))
                    .filter(|v| *v != shared_visible),
                labels: patch
                    .labels
                    .or(current.and_then(|o| o.labels))
                    .filter(|l| *l != inherited_labels),
            };
            (!merged.is_empty()).then_some(merged)
        });
        self.check_art_unlocked(id)?;
        if current == next {
            return Ok(false);
        }
        let label = override_label(&name, shared_visible, inherited_labels, current, next);
        self.execute_art_command(Box::new(SetFrameOverride::new(id, layer, next, label)))?;
        Ok(true)
    }

    /// Add a locator frame to page `page_id` for the map frame
    /// `main_art_id` (the page's first frame when `None`) as one undo step
    /// named [`ADD_LOCATOR_FRAME`], and return its record (see the module
    /// documentation for the recipe). Refused at `/main_art_id` when the
    /// page has no frame, or the node is not one or not on the page.
    pub fn add_locator_frame(
        &mut self,
        page_id: &str,
        main_art_id: Option<&str>,
    ) -> Result<ArtRecord, SessionError> {
        let command = self.prepare_add_locator_frame(page_id, main_art_id)?;
        let id = command.node.id;
        self.history
            .transaction(&mut self.project, ADD_LOCATOR_FRAME, |h, p| {
                h.execute(p, Box::new(command))
            })?;
        self.art_record(id)
    }

    fn prepare_add_locator_frame(
        &self,
        page_id: &str,
        main_art_id: Option<&str>,
    ) -> Result<AddArt, SessionError> {
        let page_id_parsed = self.existing_page(page_id)?;
        let page = self
            .project
            .page(page_id_parsed)
            .ok_or_else(|| SessionError::PageNotFound(page_id.to_string()))?;
        let main = match main_art_id {
            Some(art) => {
                let id = self.existing_art(art)?;
                // At the top of the page or inside a group (#855).
                group::all_nodes(&page.items)
                    .into_iter()
                    .find(|n| n.id == id)
                    .ok_or_else(|| {
                        problem(
                            "/main_art_id",
                            "range",
                            format!("artwork {art} is not on page “{}”", page.name),
                        )
                    })?
            }
            None => group::all_nodes(&page.items)
                .into_iter()
                .find(|n| matches!(n.kind, ArtKind::Frame { .. }))
                .ok_or_else(|| {
                    problem(
                        "/main_art_id",
                        "missing_target",
                        format!(
                            "page “{}” has no map frame to locate; add one first (Layout ▸ Add \
                             Map Frame)",
                            page.name
                        ),
                    )
                })?,
        };
        let ArtKind::Frame {
            w: main_w,
            h: main_h,
            view: main_view,
            ..
        } = &main.kind
        else {
            return Err(problem(
                "/main_art_id",
                "type",
                format!(
                    "artwork “{}” is a {}, not a map frame",
                    main.name,
                    main.kind.noun()
                ),
            ));
        };
        // The main frame's map: its CRS, and its centre and scale as resolved.
        let crs = main_view
            .crs
            .as_ref()
            .unwrap_or(&self.project.crs)
            .to_auth_string();
        let degrees = carto_data::geographic_degrees_per_unit(&crs);
        let (center, scale) = core_frame::resolve(main_view, *main_w, *main_h, degrees);
        let scale = (scale * LOCATOR_SCALE_FACTOR).min(core_frame::MAX_FRAME_SCALE);
        // A quarter of the margin box's width, the main frame's aspect, in
        // the margin box's top-right corner.
        let [top, right, bottom, left] = page.margins_pt;
        let [pw, ph] = page.size_pt;
        let (box_w, box_h) = (pw - left - right, ph - top - bottom);
        let (left, top, box_w) = if box_w > 0.0 && box_h > 0.0 {
            (left, top, box_w)
        } else {
            (0.0, 0.0, pw)
        };
        let w = box_w / 4.0;
        let h = w * main_h / main_w;
        let mut view = FrameView {
            crs: main_view.crs.clone(),
            ..FrameView::fixed(center, scale)
        };
        view.overrides = self.locator_overrides();
        let mut node = ArtNode::new(
            self.locator_name(),
            ArtKind::Frame {
                w,
                h,
                view,
                clip: true,
            },
        );
        let mut transform = IDENTITY;
        (transform[4], transform[5]) = (left + box_w - w, top);
        node.transform = transform;
        node.appearance = Appearance::fill(Paint::solid(Color::WHITE))
            .with_stroke(Some(Stroke::solid(Color::BLACK, LOCATOR_NEATLINE_PT)));
        node.validate().map_err(|e| refused("/frame", e))?;
        self.check_frame_scale(&node)
            .map_err(|e| refused("/frame", e))?;
        Ok(AddArt {
            page: page_id_parsed,
            node,
            index: None,
        })
    }

    /// "Locator", or "Locator <n>" for the first n from 2 no artwork is
    /// named yet.
    fn locator_name(&self) -> String {
        let taken = |name: &str| {
            self.project
                .pages
                .iter()
                .flat_map(|p| &p.items)
                .any(|n| n.name == name)
        };
        if !taken("Locator") {
            return "Locator".into();
        }
        (2..)
            .map(|n| format!("Locator {n}"))
            .find(|name| !taken(name))
            .expect("some number is free")
    }

    /// The locator's overrides: labels off on every layer that places
    /// labels, and its detail layers (points or lines only) hidden.
    fn locator_overrides(&self) -> BTreeMap<LayerId, FrameLayerOverride> {
        fn walk(s: &Session, layers: &[Layer], out: &mut BTreeMap<LayerId, FrameLayerOverride>) {
            for layer in layers {
                match &layer.kind {
                    LayerKind::Group { children } => walk(s, children, out),
                    LayerKind::Vector { source, style, .. } => {
                        let o = FrameLayerOverride {
                            visible: s.is_detail_layer(source).then_some(false),
                            labels: style_has_labels(style).then_some(false),
                        };
                        if !o.is_empty() {
                            out.insert(layer.id, o);
                        }
                    }
                    LayerKind::Raster { .. } | LayerKind::Terrain { .. } => {}
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(self, &self.project.layers, &mut out);
        out
    }

    /// Whether a vector layer's table holds only points or lines; `false`
    /// without map data, for other sources and when the types cannot be
    /// read.
    fn is_detail_layer(&self, source: &VectorSource) -> bool {
        let (
            Some(db),
            VectorSource::Table {
                table,
                geometry_column,
                ..
            },
        ) = (self.db.as_ref(), source)
        else {
            return false;
        };
        db.geometry_types(table, geometry_column)
            .is_ok_and(|types| points_or_lines_only(&types))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FrameSpec, PageSize, PageSpec};
    use carto_core::command::ChangeFacet;

    const PEAKS: &str = r#"{"type":"FeatureCollection","features":[
      {"type":"Feature","properties":{"name":"Peak"},"geometry":{"type":"Point","coordinates":[11.0,47.0]}}]}"#;
    const LAKES: &str = r#"{"type":"FeatureCollection","features":[
      {"type":"Feature","properties":{"name":"Lake"},"geometry":{"type":"Polygon","coordinates":
        [[[10.99,46.99],[11.01,46.99],[11.01,47.01],[10.99,46.99]]]}}]}"#;
    const ROADS: &str = r#"{"type":"FeatureCollection","features":[
      {"type":"Feature","properties":{"name":"Road"},"geometry":{"type":"LineString","coordinates":
        [[10.98,46.98],[11.02,47.02]]}}]}"#;
    const LABELLED: &str = r##"{"rules": [{"name": "r", "symbol": {"layers": [
      {"type": "marker", "shape": "circle", "size": 4, "fill": "#333333"},
      {"type": "label", "text": {"sql": "name"}, "size": 9}]}}]}"##;

    fn content(s: &Session) -> serde_json::Value {
        crate::revision::content_json(&s.project_json().unwrap())
    }

    fn refusal(result: Result<impl std::fmt::Debug, SessionError>) -> ValidationProblem {
        match result {
            Err(SessionError::Validation(problems)) => problems[0].clone(),
            other => panic!("{other:?}"),
        }
    }

    /// A session in EPSG:32632 with peaks (labelled points), lakes
    /// (polygons with labels) and roads (lines) imported, an A4 page with
    /// 20 pt margins and one frame: (session, dir, page, frame, [peaks,
    /// lakes, roads]). `None` without DuckDB's spatial extension.
    fn session() -> Option<(Session, tempfile::TempDir, String, String, [String; 3])> {
        if carto_data::Database::open_in_memory().is_err() {
            eprintln!("skipped: spatial extension unavailable");
            return None;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session::new("Overrides");
        s.set_crs("EPSG:32632").unwrap();
        let mut ids = Vec::new();
        for (name, json) in [("peaks", PEAKS), ("lakes", LAKES), ("roads", ROADS)] {
            let path = dir.path().join(format!("{name}.geojson"));
            std::fs::write(&path, json).unwrap();
            let id = s.import_vector(&path, Some(name)).unwrap().id;
            if name != "roads" {
                s.set_style_json(&id, LABELLED).unwrap();
            }
            ids.push(id);
        }
        let page = s
            .add_page(PageSpec {
                name: None,
                size_pt: PageSize::A4.size_pt(false),
                margins_pt: Some([20.0; 4]),
                bleed_pt: None,
                index: None,
            })
            .unwrap()
            .id
            .to_string();
        let frame = s
            .add_frame(
                &page,
                FrameSpec {
                    name: Some("Main".into()),
                    at_pt: Some([20.0, 20.0]),
                    size_pt: Some([400.0, 300.0]),
                    center: Some([652_049.037, 5_207_105.327]),
                    scale_denominator: Some(25_000.0),
                    rotation_deg: None,
                    clip: None,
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
        let ids: [String; 3] = ids.try_into().unwrap();
        Some((s, dir, page, frame, ids))
    }

    fn hide() -> Option<FrameLayerOverride> {
        Some(FrameLayerOverride {
            visible: Some(false),
            labels: None,
        })
    }

    fn no_labels() -> Option<FrameLayerOverride> {
        Some(FrameLayerOverride {
            visible: None,
            labels: Some(false),
        })
    }

    #[test]
    fn overrides_are_listed_set_and_cleared_one_undo_step_each() {
        let Some((mut s, _dir, _page, frame, [peaks, lakes, roads])) = session() else {
            return;
        };
        let view = s.view_extent();
        let layers = s.list_layers();
        let list = s.frame_overrides(&frame).unwrap();
        assert_eq!(list.name, "Main");
        assert_eq!(
            list.layers
                .iter()
                .map(|r| r.layer_id.to_string())
                .collect::<Vec<_>>(),
            layers.iter().map(|l| l.id.clone()).collect::<Vec<_>>(),
            "one row per layer in tree order"
        );
        let row = |s: &Session, id: &str| {
            s.frame_overrides(&frame)
                .unwrap()
                .layers
                .into_iter()
                .find(|r| r.layer_id.to_string() == id)
                .unwrap()
        };
        let r = row(&s, &peaks);
        assert!(r.labels_available && r.frame_labels && r.frame_visible && !r.overridden);
        assert!(!row(&s, &roads).labels_available && !row(&s, &roads).frame_labels);

        let before = content(&s);
        assert!(s.set_frame_override(&frame, &peaks, no_labels()).unwrap());
        assert_eq!(s.undo_label(), Some("Hide peaks Labels in Frame"));
        let events = s.take_change_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].document, [ChangeFacet::Page]);
        let r = row(&s, &peaks);
        assert!(r.overridden && !r.frame_labels && r.frame_visible);
        assert_eq!((r.visible, r.labels), (None, Some(false)));
        // The same again is no step.
        let revision = s.revision();
        assert!(!s.set_frame_override(&frame, &peaks, no_labels()).unwrap());
        assert_eq!(s.revision(), revision);

        assert!(s.set_frame_override(&frame, &lakes, hide()).unwrap());
        assert_eq!(s.undo_label(), Some("Hide lakes in Frame"));
        assert!(!row(&s, &lakes).frame_visible && row(&s, &lakes).shared_visible);
        // A patch keeps the fields it does not give.
        assert!(s.set_frame_override(&frame, &lakes, no_labels()).unwrap());
        assert_eq!(s.undo_label(), Some("Hide lakes Labels in Frame"));
        let r = row(&s, &lakes);
        assert_eq!((r.visible, r.labels), (Some(false), Some(false)));
        // Back to what the shared layer shows drops the field: showing the
        // labels again leaves only the hidden layer.
        let labels_on = Some(FrameLayerOverride {
            visible: None,
            labels: Some(true),
        });
        assert!(s.set_frame_override(&frame, &lakes, labels_on).unwrap());
        assert_eq!(s.undo_label(), Some("Show lakes Labels in Frame"));
        let r = row(&s, &lakes);
        assert_eq!((r.visible, r.labels), (Some(false), None));
        // Showing it again clears the override: no entry, as before.
        let shown = Some(FrameLayerOverride {
            visible: Some(true),
            labels: None,
        });
        assert!(s.set_frame_override(&frame, &lakes, shown).unwrap());
        assert_eq!(s.undo_label(), Some("Show lakes in Frame"));
        assert!(!row(&s, &lakes).overridden);
        // Clearing what is not there changes nothing.
        assert!(!s.set_frame_override(&frame, &lakes, None).unwrap());

        // The shared layers and the map view never moved.
        assert_eq!(s.list_layers(), layers);
        assert_eq!(s.view_extent(), view);
        s.undo().unwrap();
        assert!(row(&s, &lakes).overridden);
        for _ in 0..4 {
            s.undo().unwrap();
        }
        assert_eq!(content(&s), before, "undo restores the project exactly");
        s.redo().unwrap();
        assert!(!row(&s, &peaks).frame_labels);
    }

    #[test]
    fn bad_overrides_are_refused_atomically_at_their_argument() {
        let Some((mut s, _dir, page, frame, [peaks, ..])) = session() else {
            return;
        };
        let before = content(&s);
        let revision = s.revision();
        // An unknown layer: missing at /layer_id.
        let unknown = LayerId::new().to_string();
        assert!(matches!(
            s.set_frame_override(&frame, &unknown, hide()),
            Err(SessionError::LayerNotFound(_))
        ));
        assert!(matches!(
            s.set_frame_override(&frame, "not-a-uuid", hide()),
            Err(SessionError::LayerNotFound(_))
        ));
        // A node that is not a frame: /art_id.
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
        let before_rect = content(&s);
        assert_eq!(
            refusal(s.set_frame_override(&rect, &peaks, hide())).path,
            "/art_id"
        );
        assert_eq!(refusal(s.frame_overrides(&rect)).path, "/art_id");
        assert_eq!(content(&s), before_rect);
        s.undo().unwrap();
        assert_eq!(content(&s), before);
        // A locked frame refuses, and nothing changes.
        s.set_art_locked(&frame, true).unwrap();
        let locked = content(&s);
        assert!(matches!(
            s.set_frame_override(&frame, &peaks, hide()),
            Err(SessionError::Locked(_))
        ));
        assert_eq!(content(&s), locked);
        s.undo().unwrap();
        // The rect add, its undo, the lock and its undo: no refused call committed.
        assert_eq!(s.revision(), revision + 4);
        assert_eq!(content(&s), before);
    }

    /// The Layout canvas's compiled page is rebuilt after an override (its
    /// key holds the project): hiding the lakes in the frame drops their
    /// paths from what the canvas draws, and undo brings them back.
    #[test]
    fn the_canvas_page_is_rebuilt_after_an_override() {
        let Some((mut s, _dir, page, frame, [_, lakes, _])) = session() else {
            return;
        };
        let before = s.page_scene(&page).unwrap();
        assert!(s.set_frame_override(&frame, &lakes, hide()).unwrap());
        let hidden = s.page_scene(&page).unwrap();
        assert!(
            hidden.path_count < before.path_count,
            "{} paths, then {}",
            before.path_count,
            hidden.path_count
        );
        s.undo().unwrap();
        assert_eq!(s.page_scene(&page).unwrap(), before);
    }

    /// A stale override (its layer removed) is listed as missing and can
    /// be cleared; nothing else can name the gone layer.
    #[test]
    fn a_stale_override_is_listed_and_can_be_cleared() {
        let Some((mut s, _dir, _page, frame, [peaks, lakes, _])) = session() else {
            return;
        };
        s.set_frame_override(&frame, &lakes, hide()).unwrap();
        s.remove_layer(&lakes).unwrap();
        let list = s.frame_overrides(&frame).unwrap();
        assert_eq!(list.missing_layers.len(), 1);
        assert_eq!(list.missing_layers[0].to_string(), lakes);
        assert!(matches!(
            s.set_frame_override(&frame, &lakes, hide()),
            Err(SessionError::LayerNotFound(_))
        ));
        assert!(s.set_frame_override(&frame, &lakes, None).unwrap());
        assert!(s.frame_overrides(&frame).unwrap().missing_layers.is_empty());
        let _ = peaks;
    }

    /// #859's recipe: top-right of the margin box, a quarter of its width,
    /// the main frame's aspect, CRS and centre, ten times its scale; labels
    /// off everywhere and the point and line layers hidden; one undo step
    /// named "Add Locator Frame"; the main frame and the map view unchanged.
    #[test]
    fn the_locator_frame_follows_the_recipe_in_one_undo_step() {
        let Some((mut s, _dir, page, main, [peaks, lakes, roads])) = session() else {
            return;
        };
        let view = s.view_extent();
        let main_before = s.art_get(&main).unwrap();
        let before = content(&s);
        let locator = s.add_locator_frame(&page, None).unwrap();
        assert_eq!(s.undo_label(), Some(ADD_LOCATOR_FRAME));
        assert_eq!(locator.node.name, "Locator");
        let events = s.take_change_events();
        assert_eq!(events.len(), 1, "one commit");
        let ArtKind::Frame {
            w,
            h,
            view: v,
            clip,
        } = &locator.node.kind
        else {
            panic!()
        };
        let box_w = PageSize::A4.size_pt(false)[0] - 40.0;
        assert!(*clip);
        assert!((w - box_w / 4.0).abs() < 1e-9);
        assert!((h - w * 300.0 / 400.0).abs() < 1e-9);
        assert_eq!(locator.node.transform[4], 20.0 + box_w - w);
        assert_eq!(locator.node.transform[5], 20.0);
        assert_eq!(v.center, [652_049.037, 5_207_105.327]);
        assert_eq!(v.scale_denominator, 250_000.0);
        assert_eq!(v.crs, None);
        let id = |t: &str| t.parse::<LayerId>().unwrap();
        assert_eq!(
            v.overrides.get(&id(&peaks)).copied(),
            Some(FrameLayerOverride {
                visible: Some(false),
                labels: Some(false)
            }),
            "points: hidden, labels off"
        );
        assert_eq!(v.overrides.get(&id(&lakes)).copied(), no_labels());
        assert_eq!(v.overrides.get(&id(&roads)).copied(), hide());
        assert_eq!(s.art_get(&main).unwrap(), main_before);
        assert_eq!(s.view_extent(), view);
        // A second one is "Locator 2".
        assert_eq!(
            s.add_locator_frame(&page, Some(&main)).unwrap().node.name,
            "Locator 2"
        );
        s.undo().unwrap();
        s.undo().unwrap();
        assert_eq!(content(&s), before, "one undo removes it exactly");
    }

    /// A fitted main frame in its own CRS: the locator takes the CRS and
    /// ten times the scale the fit resolves to, at the fit's centre.
    #[test]
    fn a_locator_of_a_fitted_frame_in_its_own_crs_takes_its_resolved_view() {
        let Some((mut s, _dir, page, main, _)) = session() else {
            return;
        };
        let patch = crate::FramePatch {
            crs: Some(Some("EPSG:3035".into())),
            fit_extent: Some(Some([4_400_000.0, 2_600_000.0, 4_500_000.0, 2_700_000.0])),
            ..crate::FramePatch::default()
        };
        s.set_frame(&main, patch).unwrap();
        let resolved = s.frame_get(&main).unwrap();
        let locator = s.add_locator_frame(&page, None).unwrap();
        let ArtKind::Frame { view: v, .. } = &locator.node.kind else {
            panic!()
        };
        assert_eq!(v.crs, Some(carto_core::Crs::Epsg { code: 3035 }));
        assert_eq!(v.center, resolved.center);
        assert!((v.scale_denominator - 10.0 * resolved.scale_denominator).abs() < 1e-6);
        assert!(v.fit_extent.is_none(), "a fixed scale");
    }

    #[test]
    fn a_locator_needs_a_main_frame_and_without_data_only_labels_go() {
        let mut s = Session::new("No data");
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
        let before = content(&s);
        let e = refusal(s.add_locator_frame(&page, None));
        assert_eq!(e.path, "/main_art_id");
        assert!(e.message.contains("Add Map Frame"), "{}", e.message);
        assert!(matches!(
            s.add_locator_frame(&page, Some(&ArtId::new().to_string())),
            Err(SessionError::ArtNotFound(_))
        ));
        // A frame on another page is not this page's main frame.
        let other = s
            .add_page(PageSpec {
                name: None,
                size_pt: PageSize::A5.size_pt(false),
                margins_pt: None,
                bleed_pt: None,
                index: None,
            })
            .unwrap()
            .id
            .to_string();
        let elsewhere = s
            .add_frame(
                &other,
                FrameSpec {
                    name: None,
                    at_pt: None,
                    size_pt: None,
                    center: Some([0.0, 0.0]),
                    scale_denominator: Some(1e6),
                    rotation_deg: None,
                    clip: None,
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
        assert_eq!(
            refusal(s.add_locator_frame(&page, Some(&elsewhere))).path,
            "/main_art_id"
        );
        s.undo().unwrap();
        s.undo().unwrap();
        assert_eq!(content(&s), before);
        // No database: no geometry types, so only labels are turned off.
        let mut p: carto_core::Project =
            carto_core::Project::from_json(&s.project_json().unwrap()).unwrap();
        let labelled = carto_core::Layer::vector(
            "points",
            VectorSource::Table {
                table: "points".into(),
                geometry_column: "geom".into(),
                crs: carto_core::Crs::WGS84,
                derived: None,
            },
            carto_core::VectorStyle::from_json(LABELLED).unwrap(),
        );
        let layer = labelled.id;
        p.layers.push(labelled);
        s.project = p;
        s.add_frame(
            &page,
            FrameSpec {
                name: None,
                at_pt: None,
                size_pt: None,
                center: Some([0.0, 0.0]),
                scale_denominator: Some(1e6),
                rotation_deg: None,
                clip: None,
                fill: None,
                stroke: None,
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap();
        let locator = s.add_locator_frame(&page, None).unwrap();
        let ArtKind::Frame { view, .. } = &locator.node.kind else {
            panic!()
        };
        assert_eq!(view.overrides.get(&layer).copied(), no_labels());
    }

    #[test]
    fn a_locator_finds_a_main_frame_inside_a_group() {
        // #855 lists grouped frames on the page, so the app offers Add
        // Locator Frame for them; the engine must find them too.
        let mut s = Session::new("Grouped");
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
        let frame = s
            .add_frame(
                &page,
                FrameSpec {
                    name: None,
                    at_pt: None,
                    size_pt: None,
                    center: Some([0.0, 0.0]),
                    scale_denominator: Some(1e6),
                    rotation_deg: None,
                    clip: None,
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
        s.art_group(std::slice::from_ref(&frame), None).unwrap();
        for main in [None, Some(frame.as_str())] {
            let locator = s.add_locator_frame(&page, main).unwrap();
            let ArtKind::Frame { view, .. } = &locator.node.kind else {
                panic!()
            };
            assert_eq!(view.scale_denominator, 1e7, "{main:?}");
            s.undo().unwrap();
        }
    }

    #[test]
    fn detail_layers_hold_only_points_or_lines() {
        let t =
            |v: &[&str]| points_or_lines_only(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert!(t(&["POINT"]) && t(&["LINESTRING", "MULTILINESTRING"]) && t(&["MULTIPOINT"]));
        assert!(!t(&[]) && !t(&["POLYGON"]) && !t(&["POINT", "POLYGON"]));
        assert!(!t(&["GEOMETRYCOLLECTION"]));
        assert_eq!(
            override_label("Peaks", true, true, None, hide()),
            "Hide Peaks in Frame"
        );
        assert_eq!(
            override_label("Peaks", true, true, no_labels(), None),
            "Show Peaks Labels in Frame"
        );
        let show = Some(FrameLayerOverride {
            visible: Some(true),
            labels: None,
        });
        assert_eq!(
            override_label("Peaks", false, true, None, show),
            "Show Peaks in Frame"
        );
        let both = Some(FrameLayerOverride {
            visible: Some(false),
            labels: Some(false),
        });
        assert_eq!(
            override_label("Peaks", true, true, None, both),
            "Change Peaks in Frame"
        );
    }
}
