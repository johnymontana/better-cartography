//! Map frames on pages (#844): add a frame that shows the project's layers
//! at its own centre and fixed scale, read it back with the map extent it
//! shows, and change its view. Each edit is one undo step through `AddArt`
//! or `SetArt`; the CLI (`carto art add frame`, `carto art get`), the FFI
//! (`Engine.art_add_frame`, `Engine.art_frame_get`, `Engine.art_frame_set`)
//! and the `art.frame.*` rows call these.
//!
//! A frame's map is in the project CRS (a CRS of its own is #850's) and is
//! placed by ADR 0015's frame view equation (`carto_core::art::frame`). A
//! frame never reads or writes the project's map view: two frames on a page
//! and the map window are independent. Turning a frame, by its view's
//! rotation or by a transform that turns its box, is #895's and refused as
//! `unavailable`, naming it.

use carto_core::art::{ArtKind, ArtNode, FrameView, IDENTITY, Paint, Stroke, frame as core_frame};
use carto_core::command::{AddArt, ArtPatch, DEFAULT_STROKE_WIDTH_PT, SetArt};
use carto_core::{Appearance, Color};
use serde::{Deserialize, Serialize};

use super::{ArtRecord, invalid, refused};
use crate::{Session, SessionError, ValidationProblem};

/// A new map frame: where its top-left corner goes on the page, its size,
/// the map point at its centre and its scale, and optionally its name,
/// rotation (0 only, until #895), clip, fill, stroke (its neatline) and
/// position among the page's items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FrameSpec {
    /// "Map <n>" when absent.
    #[serde(default)]
    pub name: Option<String>,
    /// `[x, y]` of the top-left corner from the trim box's top-left, y
    /// down, in points.
    pub at_pt: [f64; 2],
    /// `[w, h]` of the frame's box, in points.
    pub size_pt: [f64; 2],
    /// `[x, y]` in the project CRS of the map point at the box's centre.
    pub center: [f64; 2],
    /// The N of 1 : N, nominal (in CRS units, ADR 0015).
    pub scale_denominator: f64,
    /// Degrees; only 0 until #895, which any other value names.
    #[serde(default)]
    pub rotation_deg: Option<f64>,
    /// Clip the map to the box; `true` when absent.
    #[serde(default)]
    pub clip: Option<bool>,
    /// Drawn under the map; none when absent.
    #[serde(default)]
    pub fill: Option<Color>,
    /// The neatline, drawn over the map and not clipped; none when absent.
    #[serde(default)]
    pub stroke: Option<Color>,
    /// The neatline's width; 1 pt when a stroke colour is given without it.
    #[serde(default)]
    pub stroke_width_pt: Option<f64>,
    /// Zero-based position among the page's items (bottom first); on top
    /// when absent.
    #[serde(default)]
    pub index: Option<usize>,
}

/// A change to a frame's view; absent fields are unchanged. Its size,
/// position, fill and neatline are `art.node.set`'s.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FramePatch {
    #[serde(default)]
    pub center: Option<[f64; 2]>,
    #[serde(default)]
    pub scale_denominator: Option<f64>,
    /// Only 0 until #895.
    #[serde(default)]
    pub rotation_deg: Option<f64>,
    #[serde(default)]
    pub clip: Option<bool>,
}

/// A map frame as `art.frame.get` reports it: its record (with the page
/// bounds) and what its map shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FrameRecord {
    #[serde(flatten)]
    pub record: ArtRecord,
    /// The CRS the map is drawn in: the project's (#850 adds a frame CRS).
    pub crs: String,
    /// `[min_x, min_y, max_x, max_y]` in `crs` of the map the box shows.
    pub extent: [f64; 4],
    /// CRS units one point of the box spans (ADR 0015's `m`).
    pub units_per_point: f64,
}

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

impl Session {
    /// Put a map frame on a page as one undo step and return its record.
    /// The project's map view is untouched.
    pub fn add_frame(&mut self, page_id: &str, spec: FrameSpec) -> Result<ArtRecord, SessionError> {
        let command = self.prepare_add_frame(page_id, spec)?;
        let id = command.node.id;
        self.execute_art_command(Box::new(command))?;
        self.art_record(id)
    }

    /// [`add_frame`](Self::add_frame)'s checks and command.
    fn prepare_add_frame(&self, page_id: &str, spec: FrameSpec) -> Result<AddArt, SessionError> {
        let page = self.existing_page(page_id)?;
        let name = match spec.name.as_deref().map(str::trim) {
            Some(name) => name.to_string(),
            None => {
                let frames = self
                    .project
                    .pages
                    .iter()
                    .flat_map(|p| &p.items)
                    .filter(|n| matches!(n.kind, ArtKind::Frame { .. }))
                    .count();
                format!("Map {}", frames + 1)
            }
        };
        if spec.stroke.is_none() && spec.stroke_width_pt.is_some() {
            return Err(invalid(
                "/stroke_width_pt",
                "a stroke width needs a stroke colour",
            ));
        }
        let [w, h] = spec.size_pt;
        let mut node = ArtNode::new(
            name,
            ArtKind::Frame {
                w,
                h,
                view: FrameView {
                    center: spec.center,
                    scale_denominator: spec.scale_denominator,
                    rotation_deg: spec.rotation_deg.unwrap_or(0.0),
                },
                clip: spec.clip.unwrap_or(true),
            },
        );
        let [x, y] = spec.at_pt;
        let mut transform = IDENTITY;
        (transform[4], transform[5]) = (x, y);
        node.transform = transform;
        node.appearance = Appearance::none()
            .with_fill(spec.fill.map(Paint::solid))
            .with_stroke(spec.stroke.map(|c| {
                Stroke::solid(c, spec.stroke_width_pt.unwrap_or(DEFAULT_STROKE_WIDTH_PT))
            }));
        node.validate().map_err(|e| refused("/frame", e))?;
        Ok(AddArt {
            page,
            node,
            index: spec.index,
        })
    }

    /// One map frame with the extent of the map it shows. A node of
    /// another kind is refused at `/art_id`.
    pub fn frame_get(&self, art_id: &str) -> Result<FrameRecord, SessionError> {
        let record = self.art_get(art_id)?;
        let ArtKind::Frame { w, h, view, .. } = &record.node.kind else {
            return Err(problem(
                "/art_id",
                "type",
                format!(
                    "artwork “{}” is a {}, not a map frame",
                    record.node.name,
                    record.node.kind.noun()
                ),
            ));
        };
        let crs = self.project.crs.to_auth_string();
        let degrees = carto_data::geographic_degrees_per_unit(&crs);
        Ok(FrameRecord {
            extent: core_frame::extent(view, *w, *h, degrees),
            units_per_point: core_frame::units_per_point(view.scale_denominator, degrees),
            crs,
            record,
        })
    }

    /// Change a frame's centre, scale, rotation (0 only, until #895) or
    /// clip as one undo step; `false`, and no step, when nothing changes.
    /// Refused for a locked node and for a node that is not a frame; a
    /// refused value changes nothing.
    pub fn set_frame(&mut self, art_id: &str, patch: FramePatch) -> Result<bool, SessionError> {
        let record = self.frame_get(art_id)?;
        let id = record.record.node.id;
        self.check_art_unlocked(id)?;
        let patch = ArtPatch {
            center: patch.center,
            scale_denominator: patch.scale_denominator,
            rotation_deg: patch.rotation_deg,
            clip: patch.clip,
            ..ArtPatch::default()
        };
        let node = &record.record.node;
        let next = patch.apply_to(node).map_err(|e| refused("", e))?;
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
    use carto_core::art::PT_PER_MM;
    use carto_core::command::ChangeFacet;

    /// ADR 0015's worked-example frame: 101.6 × 76.2 mm at (20 mm, 20 mm),
    /// centred on 11° E 47° N in EPSG:32632.
    pub(crate) fn adr_frame(scale: f64) -> FrameSpec {
        FrameSpec {
            name: None,
            at_pt: [20.0 * PT_PER_MM, 20.0 * PT_PER_MM],
            size_pt: [288.0, 216.0],
            center: [652_049.037, 5_207_105.327],
            scale_denominator: scale,
            rotation_deg: None,
            clip: None,
            fill: None,
            stroke: Some(Color::BLACK),
            stroke_width_pt: Some(0.5),
            index: None,
        }
    }

    fn session() -> (Session, String) {
        let mut s = Session::new("Frames");
        s.set_crs("EPSG:32632").unwrap();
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

    fn content(s: &Session) -> serde_json::Value {
        crate::revision::content_json(&s.project_json().unwrap())
    }

    fn refusal(result: Result<impl std::fmt::Debug, SessionError>) -> ValidationProblem {
        match result {
            Err(SessionError::Validation(problems)) => problems[0].clone(),
            other => panic!("{other:?}"),
        }
    }

    /// ADR0015-E2: the frame's record carries its view, the extent it shows
    /// in the project CRS and m; adding it is one undo step that leaves the
    /// project's map view alone.
    #[test]
    fn adr0015_e2_a_frame_is_added_with_its_view_and_extent() {
        let (mut s, page) = session();
        let view = s.view_extent();
        let before = content(&s);
        let record = s.add_frame(&page, adr_frame(25_000.0)).unwrap();
        assert_eq!(s.undo_label(), Some("Add map frame “Map 1”"));
        let events = s.take_change_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].document, [ChangeFacet::Page]);
        assert_eq!(s.view_extent(), view, "the map view is not the frame's");
        let ArtKind::Frame {
            w,
            h,
            view: v,
            clip,
        } = &record.node.kind
        else {
            panic!("{:?}", record.node.kind)
        };
        assert_eq!((*w, *h, *clip, v.rotation_deg), (288.0, 216.0, true, 0.0));
        let e = 20.0 * PT_PER_MM;
        assert_eq!(record.bounds_pt, [e, e, e + 288.0, e + 216.0]);
        let id = record.node.id.to_string();
        let got = s.frame_get(&id).unwrap();
        assert_eq!(got.record, record);
        assert_eq!(got.crs, "EPSG:32632");
        assert!((got.units_per_point - 8.819_444).abs() < 1e-6);
        // E10's top-left corner is the extent's, to the 0.001 the ADR's
        // table rounds the centre to.
        assert!(
            (got.extent[0] - 650_779.036_943).abs() < 1e-3,
            "{:?}",
            got.extent
        );
        assert!(
            (got.extent[3] - 5_208_057.827_141).abs() < 1e-3,
            "{:?}",
            got.extent
        );
        assert_eq!(s.art_list(None).unwrap(), std::slice::from_ref(&record));
        let json = serde_json::to_value(&got).unwrap();
        assert_eq!(json["node"]["kind"]["type"], "frame");
        assert_eq!(json["node"]["kind"]["view"]["scale_denominator"], 25_000.0);
        assert!(json["extent"].is_array() && json["page_id"].is_string());
        s.undo().unwrap();
        assert_eq!(content(&s), before);
    }

    /// Two frames at 1:25 000 and 1:250 000 are independent: editing one
    /// leaves the other and the map view as they were, and undo restores
    /// the edited one exactly.
    #[test]
    fn two_frames_are_independent_and_each_edit_is_one_undo_step() {
        let (mut s, page) = session();
        let view = s.view_extent();
        let near = s.add_frame(&page, adr_frame(25_000.0)).unwrap();
        let mut far_spec = adr_frame(250_000.0);
        far_spec.at_pt = [20.0 * PT_PER_MM, 120.0 * PT_PER_MM];
        let far = s.add_frame(&page, far_spec).unwrap();
        assert_eq!(far.node.name, "Map 2");
        let (near_id, far_id) = (near.node.id.to_string(), far.node.id.to_string());
        let before = content(&s);
        let patch = FramePatch {
            center: Some([652_000.0, 5_207_000.0]),
            scale_denominator: Some(10_000.0),
            clip: Some(false),
            rotation_deg: Some(0.0),
        };
        assert!(s.set_frame(&near_id, patch.clone()).unwrap());
        assert_eq!(s.undo_label(), Some("Edit “Map 1”"));
        assert!(!s.set_frame(&near_id, patch).unwrap(), "unchanged");
        assert_eq!(s.art_get(&far_id).unwrap(), far, "the other frame");
        assert_eq!(s.view_extent(), view);
        let ArtKind::Frame { view: v, clip, .. } = s.art_get(&near_id).unwrap().node.kind else {
            panic!()
        };
        assert_eq!((v.scale_denominator, clip), (10_000.0, false));
        s.undo().unwrap();
        assert_eq!(content(&s), before);
        // A frame's size goes through art.node.set's ArtPatch.
        assert!(
            s.set_art(
                &far_id,
                ArtPatch {
                    size_pt: Some([200.0, 100.0]),
                    ..ArtPatch::default()
                }
            )
            .unwrap()
        );
        assert_eq!(s.art_get(&near_id).unwrap(), near);
    }

    /// A turned frame, by its view or by its transform, is `unavailable`
    /// naming #895 and changes nothing; out-of-range values are `range` at
    /// their field; a rectangle is not a frame.
    #[test]
    fn rotation_is_unavailable_until_895_and_bad_values_change_nothing() {
        let (mut s, page) = session();
        let frame = s.add_frame(&page, adr_frame(25_000.0)).unwrap();
        let id = frame.node.id.to_string();
        let before = content(&s);
        let revision = s.revision();
        let turned = FramePatch {
            rotation_deg: Some(30.0),
            ..FramePatch::default()
        };
        let p = refusal(s.set_frame(&id, turned));
        assert_eq!(
            (p.path.as_str(), p.code.as_str()),
            ("/rotation_deg", "unavailable")
        );
        assert!(p.message.contains("#895"), "{}", p.message);
        let (c, sn) = (30f64.to_radians().cos(), 30f64.to_radians().sin());
        let p = refusal(s.set_art(
            &id,
            ArtPatch {
                transform: Some([c, sn, -sn, c, 50.0, 50.0]),
                ..ArtPatch::default()
            },
        ));
        assert_eq!(
            (p.path.as_str(), p.code.as_str()),
            ("/transform", "unavailable")
        );
        assert!(p.message.contains("#895"), "{}", p.message);
        let spec = FrameSpec {
            rotation_deg: Some(30.0),
            ..adr_frame(25_000.0)
        };
        let p = refusal(s.add_frame(&page, spec));
        assert_eq!(
            (p.path.as_str(), p.code.as_str()),
            ("/rotation_deg", "unavailable")
        );
        for (spec, path) in [
            (
                FrameSpec {
                    scale_denominator: 0.0,
                    ..adr_frame(1.0)
                },
                "/scale_denominator",
            ),
            (
                FrameSpec {
                    size_pt: [0.0, 10.0],
                    ..adr_frame(1e4)
                },
                "/size_pt",
            ),
            (
                FrameSpec {
                    center: [f64::NAN, 0.0],
                    ..adr_frame(1e4)
                },
                "/center",
            ),
            (
                FrameSpec {
                    at_pt: [1e9, 0.0],
                    ..adr_frame(1e4)
                },
                "/at_pt",
            ),
            (
                FrameSpec {
                    stroke: None,
                    ..adr_frame(1e4)
                },
                "/stroke_width_pt",
            ),
        ] {
            let p = refusal(s.add_frame(&page, spec));
            assert_eq!(
                (p.path.as_str(), p.code.as_str()),
                (path, "range"),
                "{}",
                p.message
            );
        }
        let p = refusal(s.set_frame(
            &id,
            FramePatch {
                scale_denominator: Some(-1.0),
                ..FramePatch::default()
            },
        ));
        assert_eq!(
            (p.path.as_str(), p.code.as_str()),
            ("/scale_denominator", "range")
        );
        assert_eq!(content(&s), before, "nothing changed");
        assert_eq!(s.revision(), revision);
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
        let p = refusal(s.frame_get(&rect));
        assert_eq!((p.path.as_str(), p.code.as_str()), ("/art_id", "type"));
        let p = refusal(s.set_frame(&rect, FramePatch::default()));
        assert_eq!(p.code, "type");
        // A locked frame takes no view edit.
        s.set_art_locked(&id, true).unwrap();
        assert!(matches!(
            s.set_frame(
                &id,
                FramePatch {
                    clip: Some(false),
                    ..FramePatch::default()
                }
            ),
            Err(SessionError::Locked(_))
        ));
    }

    /// The Natural Earth countries in EPSG:3857 with two frames over the
    /// Alps on an A4 page, or `None` (the test passes) when the fixture or
    /// DuckDB's spatial extension is absent.
    fn natural_earth_session(test: &str) -> Option<(Session, String)> {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/natural-earth/ne_110m_admin_0_countries.geojson");
        if !file.exists() || carto_data::Database::open_in_memory().is_err() {
            eprintln!("skipped {test}: run `make fixtures`");
            return None;
        }
        let mut s = Session::new("Frames");
        s.set_crs("EPSG:3857").unwrap();
        s.import_vector(&file, Some("countries")).unwrap();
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
        for (at_mm, scale) in [([20.0, 20.0], 10_000_000.0), ([20.0, 120.0], 40_000_000.0)] {
            let spec = FrameSpec {
                at_pt: at_mm.map(|v| v * PT_PER_MM),
                center: [1_224_514.399, 5_942_074.072],
                fill: Some(Color::WHITE),
                ..adr_frame(scale)
            };
            s.add_frame(&page, spec).unwrap();
        }
        Some((s, page))
    }

    fn png(dpi: f64) -> crate::PageExportOptions {
        crate::PageExportOptions {
            dpi,
            ..crate::PageExportOptions::default()
        }
    }

    /// #844's acceptance on the session, on the Natural Earth fixture: the
    /// page's display list is the same at 150 and 300 dpi (labels and
    /// strokes in points), its frames' maps are drawn, and an export leaves
    /// `project.view` and `view.extent.get` byte-identical; the Layout
    /// canvas draws the frames' maps as the export does.
    #[test]
    fn frames_export_the_same_list_at_any_dpi_and_never_move_the_map_view() {
        let test = "frames_export_the_same_list_at_any_dpi_and_never_move_the_map_view";
        let Some((mut s, page)) = natural_earth_session(test) else {
            return;
        };
        let view_json = |s: &Session| -> String {
            let project: serde_json::Value =
                serde_json::from_str(&s.project_json().unwrap()).unwrap();
            project["view"].to_string()
        };
        let extent_get = |s: &mut Session| -> String {
            let outcome = s.invoke(crate::InvokeRequest::new(
                "view.extent.get",
                serde_json::json!({}),
            ));
            match outcome {
                crate::Outcome::Success { result, .. } => result.to_string(),
                other => panic!("{}", other.to_json()),
            }
        };
        let (view, extent) = (view_json(&s), extent_get(&mut s));
        let at150 = s.prepare_page_export(&page, &png(150.0)).unwrap();
        let at300 = s.prepare_page_export(&page, &png(300.0)).unwrap();
        assert_eq!(at150.display_list(), at300.display_list());
        assert_eq!(at150.pixel_size(), Some((1240, 1754)));
        assert_eq!(at300.pixel_size(), Some((2480, 3508)));
        let dl = at150.display_list();
        assert!(dl.warnings.is_empty(), "{:?}", dl.warnings);
        for item in &dl.root.items {
            let carto_core::display_list::Item::Group(frame) = item else {
                panic!("{item:?}")
            };
            let carto_core::display_list::Item::Group(map) = &frame.items[1] else {
                panic!("{:?}", frame.items)
            };
            assert!(!map.items.is_empty(), "the countries are drawn");
        }
        // The Layout canvas (#843) compiles the page with the export's
        // scene options, so it draws the frames' maps too: more paths than
        // the two frames' fills and neatlines.
        let scene = s.page_scene(&page).unwrap();
        assert_eq!(scene.item_count, 2);
        assert!(scene.path_count > 4, "{scene:?}");
        let dir = tempfile::tempdir().unwrap();
        for dpi in [150.0, 300.0] {
            let out = dir.path().join(format!("p{dpi}.png"));
            s.export_page(
                &page,
                &out,
                &png(dpi),
                crate::JobRequest::default(),
                &mut |_| true,
            )
            .unwrap();
            assert!(out.exists());
        }
        assert_eq!(view_json(&s), view, "project.view");
        assert_eq!(extent_get(&mut s), extent, "view.extent.get");
    }

    /// A frame in a project without layers exports its box alone and with
    /// no warning; in a project whose layers have no database open it
    /// warns, and the page's warnings become the session's render warnings
    /// (`carto_render::page::frame` covers the frame's items without data).
    #[test]
    fn a_frame_without_layers_exports_its_box_and_records_the_warnings() {
        let (mut s, page) = session();
        s.add_frame(&page, adr_frame(25_000.0)).unwrap();
        let job = s.prepare_page_export(&page, &png(150.0)).unwrap();
        assert!(job.display_list().warnings.is_empty());
        let carto_core::display_list::Item::Group(frame) = &job.display_list().root.items[0] else {
            panic!()
        };
        assert_eq!(frame.items.len(), 1, "the neatline; no fill was given");
        assert!(s.last_render_warnings().is_empty());
        // A layer, but no database: the frame draws its box and warns.
        s.project.layers.push(carto_core::Layer::vector(
            "Countries",
            carto_core::VectorSource::Table {
                table: "countries".into(),
                geometry_column: "geom".into(),
                crs: carto_core::Crs::parse_auth_string("EPSG:4326"),
                derived: None,
            },
            carto_core::VectorStyle::default_polygon(),
        ));
        let job = s.prepare_page_export(&page, &png(150.0)).unwrap();
        let warnings = &job.display_list().warnings;
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("no map data open"), "{warnings:?}");
        assert_eq!(&s.last_render_warnings(), warnings);
        // A clean export clears them again.
        s.project.layers.clear();
        s.prepare_page_export(&page, &png(150.0)).unwrap();
        assert!(s.last_render_warnings().is_empty());
    }

    #[test]
    fn a_frame_survives_saving_and_reopening_the_package() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("p.bcarto");
        let (mut s, page) = session();
        let added = s.add_frame(&page, adr_frame(25_000.0)).unwrap();
        s.save_package(&package).unwrap();
        let reopened = Session::open_package(&package).unwrap();
        assert_eq!(reopened.art_list(None).unwrap(), [added]);
    }
}
