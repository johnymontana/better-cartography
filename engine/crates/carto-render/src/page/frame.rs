//! Map frames on a page (#844): the project's layers drawn in a frame's
//! box at the frame's own centre and scale, through the scene builder the
//! map view and every map export use.
//!
//! The scene is built in the frame CRS (#850): `view.crs` when the frame has
//! one, the project CRS otherwise. Layers are reprojected into it as the map
//! view reprojects them into the project CRS, with the same query windows
//! (`carto_data::layer_window`) and clamps. The scene cache keys on that
//! CRS, so a CRS edit rebuilds only its frame. The frame's overrides (#859,
//! `carto_core::art::frame_overrides`) hide layers or their labels in it
//! only. [`frame_project`] clones the project, with the frame CRS and the
//! overrides applied, only when the frame has either; every other frame
//! borrows it, so its scene is the one it always was. An override whose
//! layer is gone is skipped with a warning named after the frame. The
//! centre and scale come from the
//! frame's scale policy through `carto_core::art::frame::resolve`: a fixed
//! scale, or an extent fitted to the box.
//!
//! A frame's scene is built for a [`Viewport`] in points, one viewport
//! pixel a point, so strokes, markers and labels keep their point sizes at
//! any output resolution: the page's display list does not depend on the
//! DPI, which only the backends apply. The viewport's extent comes from ADR
//! 0015's frame view equation through `carto_core::art::frame`: `m` CRS
//! units a point about the frame's centre, its top-left corner at
//! frame-local `(0, 0)`. Viewport sides are whole points, so a frame whose
//! `w` or `h` is fractional gets a viewport of `ceil(w)` × `ceil(h)` points
//! grown from the top-left corner at the same `m`, and the clip cuts it
//! back to the box; the aspect is never refitted, which would change the
//! scale.
//!
//! The frame is one group under the node's transform: its fill, then the
//! map (clipped to `(0, 0)–(w, h)` unless `clip` is off), then its stroke,
//! the neatline, over the map. The scene's warnings join the page's, named
//! after the frame. The project's map view (`project.view`) is never read:
//! each frame shows only what its own view says.

use std::borrow::Cow;

use carto_core::art::frame_overrides::apply_overrides;
use carto_core::art::{ArtNode, FrameView, frame};
use carto_core::display_list::{Group, Item, Path};
use carto_core::geo::Bbox;
use carto_core::{LayerId, Project};
use carto_data::Database;

use super::PageCompileError;
use crate::{SceneOptions, Viewport, build_scene_with};

/// A frame's box drawn as the frame says: what [`frame_group`] needs of
/// the node, read once.
pub(super) struct FrameNode<'a> {
    pub node: &'a ArtNode,
    pub w: f64,
    pub h: f64,
    pub view: &'a FrameView,
    pub clip: bool,
}

/// The viewport, in points, a frame's scene is built for: `ceil(w)` ×
/// `ceil(h)` points (a side within 1e-6 of a whole point is that point),
/// its extent's top-left corner the box's and `m` CRS units a point, so
/// the box is the viewport's `(0, 0)–(w, h)`. The centre and `m` are the
/// view's [resolved](frame::resolve) ones: its own under a fixed scale, the
/// fit's under a fit extent.
pub fn frame_viewport(view: &FrameView, w: f64, h: f64, degrees_per_unit: Option<f64>) -> Viewport {
    let m = frame::resolved_units_per_point(view, w, h, degrees_per_unit);
    let whole = |v: f64| (v - 1e-6).ceil().max(1.0);
    let (vw, vh) = (whole(w), whole(h));
    let [x0, _, _, y1] = frame::extent(view, w, h, degrees_per_unit);
    Viewport {
        extent: Bbox::new(x0, y1 - vh * m, x0 + vw * m, y1),
        width_px: vw as u32,
        height_px: vh as u32,
    }
}

/// `project` as the frame draws it: with the frame's CRS as its map CRS
/// (#850) and the frame's layer overrides applied (#859). Borrowed when the
/// frame has no CRS of its own (or the project's) and no overrides,
/// otherwise a clone, as `carto_session`'s projection preview makes one.
/// The second value lists the overrides whose layer is not in the project,
/// which are skipped.
pub fn frame_project<'a>(
    project: &'a Project,
    view: &FrameView,
) -> (Cow<'a, Project>, Vec<LayerId>) {
    let crs = view.crs.as_ref().filter(|crs| **crs != project.crs);
    if crs.is_none() && view.overrides.is_empty() {
        return (Cow::Borrowed(project), Vec::new());
    }
    let mut framed = project.clone();
    if let Some(crs) = crs {
        framed.crs = crs.clone();
    }
    let missing = apply_overrides(&mut framed, &view.overrides);
    (Cow::Owned(framed), missing)
}

/// `(0, 0)–(w, h)`, the frame's clip.
fn box_path(w: f64, h: f64) -> Path {
    let (w, h) = (w as f32, h as f32);
    let mut p = Path::new();
    p.move_to([0.0, 0.0])
        .line_to([w, 0.0])
        .line_to([w, h])
        .line_to([0.0, h])
        .close();
    p
}

/// The group of one visible, validated frame (see the module
/// documentation). Without `db` the frame draws its fill and neatline and,
/// when the project has layers, a warning saying the map was not drawn.
pub(super) fn frame_group(
    f: &FrameNode<'_>,
    project: &Project,
    db: Option<&Database>,
    scene: &SceneOptions,
    warnings: &mut Vec<String>,
) -> Result<Group, PageCompileError> {
    let FrameNode {
        node,
        w,
        h,
        view,
        clip,
    } = *f;
    let mut items = frame::background_items(w, h, &node.appearance);
    match db {
        Some(db) => {
            let (project, missing) = frame_project(project, view);
            warnings.extend(missing.into_iter().map(|id| {
                format!(
                    "map frame “{}”: an override names layer {id}, which is not in the \
                     project; it was skipped",
                    node.name
                )
            }));
            // The frame's own feature overrides (#876) over the layer-wide ones;
            // cloned only when the frame has some.
            let project = carto_core::feature_override::for_frame(project, node.id);
            let degrees = carto_data::geographic_degrees_per_unit(&project.crs.to_auth_string());
            let vp = frame_viewport(view, w, h, degrees);
            let dl = build_scene_with(db, &project, &vp, scene.clone()).map_err(|e| {
                PageCompileError::Map {
                    id: node.id,
                    name: node.name.clone(),
                    message: e.to_string(),
                }
            })?;
            warnings.extend(
                dl.warnings
                    .into_iter()
                    .map(|w| format!("map frame “{}”: {w}", node.name)),
            );
            let mut map = dl.root;
            if clip {
                map.clip = Some(box_path(w, h));
            }
            items.push(Item::Group(map));
        }
        None if !project.layers.is_empty() => warnings.push(format!(
            "map frame “{}”: its map was not drawn because the project has no map data open",
            node.name
        )),
        None => {}
    }
    items.extend(super::grid::grid_group(f, project, warnings));
    items.extend(frame::neatline_items(w, h, &node.appearance));
    Ok(Group {
        name: Some(node.name.clone()),
        transform: node.transform.map(|v| v as f32),
        items,
        ..Group::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(scale: f64) -> FrameView {
        FrameView::fixed([652_049.037, 5_207_105.327], scale)
    }

    /// ADR0015-E2/E3: the viewport of E2's 288 × 216 pt frame puts the
    /// anchor at the ADR's frame-local point, at both scales, and its scale
    /// denominator is the frame's.
    #[test]
    fn adr0015_e2_e3_the_frame_viewport_places_the_anchor() {
        let anchor = (652_049.037 + 745.962, 5_207_105.327 + 575.073);
        for (scale, u, v) in [(25_000.0, 228.582, 42.795), (250_000.0, 152.458, 101.479)] {
            let vp = frame_viewport(&view(scale), 288.0, 216.0, None);
            assert_eq!((vp.width_px, vp.height_px), (288, 216));
            let [pu, pv] = vp.to_px(anchor.0, anchor.1);
            assert!(
                (f64::from(pu) - u).abs() < 1e-3 && (f64::from(pv) - v).abs() < 1e-3,
                "1:{scale}: ({pu}, {pv})"
            );
            assert!((vp.scale_denominator(None) - scale).abs() < 1e-6 * scale);
        }
    }

    /// A fractional box gets whole-point sides grown from its top-left
    /// corner at the exact scale: the corner and `m` are unchanged.
    #[test]
    fn a_fractional_box_grows_from_its_corner_at_the_same_scale() {
        let (w, h) = (288.4, 216.3);
        let exact = frame::extent(&view(25_000.0), w, h, None);
        let vp = frame_viewport(&view(25_000.0), w, h, None);
        assert_eq!((vp.width_px, vp.height_px), (289, 217));
        assert_eq!((vp.extent.min_x, vp.extent.max_y), (exact[0], exact[3]));
        let m = frame::units_per_point(25_000.0, None);
        assert!((vp.extent.width() / 289.0 - m).abs() < 1e-9);
        assert!((vp.extent.height() / 217.0 - m).abs() < 1e-9);
        assert!((vp.scale_denominator(None) - 25_000.0).abs() < 1e-6);
        // A side within rounding error of a whole point stays that point.
        let vp = frame_viewport(&view(25_000.0), 288.000_000_1, 216.0, None);
        assert_eq!(vp.width_px, 288);
    }

    /// #850: a fitted frame's viewport shows the extent centred, the box's
    /// aspect winning; a fractional box grows from its corner at the fit's
    /// `m`. The frame CRS replaces the project's only when it differs.
    #[test]
    fn a_fitted_frame_viewport_widens_the_extent_to_the_box() {
        let v = FrameView {
            fit_extent: Some([600_000.0, 5_100_000.0, 700_000.0, 5_300_000.0]),
            ..view(1.0)
        };
        let vp = frame_viewport(&v, 200.0, 200.0, None);
        assert_eq!((vp.width_px, vp.height_px), (200, 200));
        assert_eq!(
            [
                vp.extent.min_x,
                vp.extent.min_y,
                vp.extent.max_x,
                vp.extent.max_y
            ],
            [550_000.0, 5_100_000.0, 750_000.0, 5_300_000.0]
        );
        let (_, s) = frame::resolve(&v, 200.0, 200.0, None);
        assert!((vp.scale_denominator(None) - s).abs() < 1e-6 * s);
        let vp = frame_viewport(&v, 200.5, 100.0, None);
        assert_eq!((vp.width_px, vp.height_px), (201, 100));
        assert_eq!(vp.extent.max_y, 5_300_000.0);
        let mut project = Project::new("P");
        project.crs = carto_core::Crs::Epsg { code: 32632 };
        assert!(matches!(frame_project(&project, &v).0, Cow::Borrowed(_)));
        let same = FrameView {
            crs: Some(carto_core::Crs::Epsg { code: 32632 }),
            ..v.clone()
        };
        assert!(matches!(frame_project(&project, &same).0, Cow::Borrowed(_)));
        let other = FrameView {
            crs: Some(carto_core::Crs::WEB_MERCATOR),
            ..v.clone()
        };
        let (framed, missing) = frame_project(&project, &other);
        assert_eq!(framed.crs, carto_core::Crs::WEB_MERCATOR);
        assert!(missing.is_empty());
        assert_eq!(project.crs, carto_core::Crs::Epsg { code: 32632 });
        // #859: an override clones and applies; one whose layer is gone is
        // reported, not an error.
        let layer = carto_core::Layer::group("g", vec![]);
        let (kept, gone) = (layer.id, LayerId::new());
        project.layers.push(layer);
        let hide = carto_core::art::FrameLayerOverride {
            visible: Some(false),
            labels: None,
        };
        let mut overridden = v;
        overridden.overrides.insert(kept, hide);
        overridden.overrides.insert(gone, hide);
        let (framed, missing) = frame_project(&project, &overridden);
        assert!(matches!(framed, Cow::Owned(_)));
        assert!(!framed.layer(kept).unwrap().visible);
        assert!(
            project.layer(kept).unwrap().visible,
            "the project is untouched"
        );
        assert_eq!(missing, [gone]);
    }

    #[test]
    fn a_geographic_frame_counts_degrees_at_the_equator() {
        let v = FrameView {
            center: [11.0, 47.0],
            ..view(25_000.0)
        };
        let vp = frame_viewport(&v, 288.0, 216.0, Some(1.0));
        assert!((vp.scale_denominator(Some(1.0)) - 25_000.0).abs() < 1e-6);
    }
}
