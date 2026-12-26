//! Frame grids (#872): list a map frame's graticules and projected grids
//! with what each draws, and replace them as one undo step
//! (`SetFrameGrids`). The CLI (`carto art grid`), the FFI
//! (`Engine.art_frame_grids`, `Engine.art_frame_grid_set`) and the
//! `page.frame_grid.*` rows call these.
//!
//! What a grid draws comes from the renderer's own generator
//! (`carto_render::page::grid`), so the listing reports exactly what the
//! page draws: the interval an automatic grid resolves to, the lines that
//! cross the frame and every portion that does not project. A grid that
//! draws nothing (a projected grid without a CRS of its own in a geographic
//! frame, an interval a later frame edit made too fine) is listed with the
//! warning the page gives, and never blocks an edit of the frame.

use carto_core::art::frame_grid::{self, MAX_GRID_LINES};
use carto_core::art::{
    AppearanceSlot, ArtId, ArtKind, FrameGrid, FrameView, GridInterval, GridKind, Paint,
};
use carto_core::command::SetFrameGrids;
use carto_core::{Appearance, Crs};
use carto_data::DataError;
use carto_render::page::grid::{Untransformable, frame_grid_lines, planned_lines};
use serde::{Deserialize, Serialize};

use crate::{Session, SessionError, ValidationProblem};

/// One of a map frame's grids, as `page.frame_grid.list` reports it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FrameGridRow {
    /// Its index in the frame's grids, bottom first.
    pub index: usize,
    pub kind: GridKind,
    pub interval: GridInterval,
    pub style: Appearance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<frame_grid::GridLabels>,
    /// The interval drawn (an automatic one resolved), in `unit`s; absent
    /// when the grid draws nothing (`warnings` says why).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_interval: Option<f64>,
    /// `degree` for a graticule; `metre`, or the size of the grid CRS's
    /// unit in metres (`0.3048 m`), for a projected grid.
    pub unit: String,
    /// How many of its lines cross the frame's box.
    pub line_count: usize,
    /// Edge labels placed or suppressed by the page renderer.
    #[serde(default)]
    pub placed_labels: usize,
    #[serde(default)]
    pub suppressed_labels: usize,
    /// The portions of its lines that do not project into the frame CRS,
    /// which are not drawn.
    pub untransformable: Vec<Untransformable>,
    /// Why it draws nothing, as the page's warnings say it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// A map frame's grids, as `page.frame_grid.list` reports them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FrameGrids {
    pub art_id: ArtId,
    /// The frame's name.
    pub name: String,
    /// The frame CRS the grids are drawn in, as an authority string.
    pub crs: String,
    pub grids: Vec<FrameGridRow>,
}

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

/// `style` with every paint's swatch link dropped (its value kept): a
/// grid's colours are its own, as a swatch edit does not reach them.
fn unlinked(style: &Appearance) -> Appearance {
    Appearance::from_slots(
        style
            .slots()
            .iter()
            .map(|slot| AppearanceSlot {
                paint: Paint::from_value(slot.paint.value().clone()),
                ..slot.clone()
            })
            .collect(),
    )
}

/// "Add Frame Grid", "Remove Frame Grids" or "Change Frame Grids".
fn label(before: &[FrameGrid], after: &[FrameGrid]) -> &'static str {
    match (before.len(), after.len()) {
        (_, 0) => "Remove Frame Grids",
        (b, a) if a > b && after.starts_with(before) => "Add Frame Grid",
        _ => "Change Frame Grids",
    }
}

impl Session {
    /// The frame `art_id`: its id, name, box and view; a node of another
    /// kind is refused at `/art_id`.
    fn grid_frame(
        &self,
        art_id: &str,
    ) -> Result<(ArtId, String, f64, f64, &FrameView), SessionError> {
        let id = self.existing_art(art_id)?;
        let node = self
            .project
            .art(id)
            .ok_or_else(|| SessionError::ArtNotFound(art_id.to_string()))?;
        match &node.kind {
            ArtKind::Frame { w, h, view, .. } => Ok((id, node.name.clone(), *w, *h, view)),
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

    /// Replace only the configuration the native sheet originally inspected.
    pub fn set_frame_grids_if_current(
        &mut self,
        incarnation: &str,
        art_id: &str,
        expected: &[FrameGrid],
        grids: Vec<FrameGrid>,
    ) -> Result<bool, SessionError> {
        if self.agent_document_control().incarnation_id().to_string() != incarnation {
            return Err(problem(
                "/art_id",
                "stale",
                "The document was replaced. Reopen the grid editor.",
            ));
        }
        if self.grid_frame(art_id)?.4.grids != expected {
            return Err(problem(
                "/grids",
                "stale",
                "The frame’s grids changed. Reopen the grid editor to use the current settings.",
            ));
        }
        self.set_frame_grids(art_id, grids)
    }

    /// The map frame `art_id`'s grids and what each draws ([`FrameGrids`]).
    /// A node of another kind is refused at `/art_id`.
    pub fn frame_grids(&self, art_id: &str) -> Result<FrameGrids, SessionError> {
        let (id, name, w, h, view) = self.grid_frame(art_id)?;
        let drawn = frame_grid_lines(view, w, h, &self.project.crs);
        let counts = if view.grids.iter().any(|grid| grid.labels.is_some()) {
            carto_render::page::grid::frame_grid_label_counts_with_assets(
                &self.project,
                id,
                &drawn,
                &self.assets,
            )
        } else {
            vec![(0, 0); view.grids.len()]
        };
        let grids = view
            .grids
            .iter()
            .zip(drawn.grids)
            .zip(counts)
            .map(
                |((grid, d), (placed_labels, suppressed_labels))| FrameGridRow {
                    index: d.index,
                    kind: grid.kind.clone(),
                    interval: grid.interval,
                    style: grid.style.clone(),
                    labels: grid.labels.clone(),
                    resolved_interval: d.interval,
                    unit: d.unit,
                    line_count: d.line_count,
                    placed_labels,
                    suppressed_labels,
                    untransformable: d.untransformable,
                    warnings: d.warnings,
                },
            )
            .collect();
        Ok(FrameGrids {
            art_id: id,
            name,
            crs: view
                .crs
                .as_ref()
                .unwrap_or(&self.project.crs)
                .to_auth_string(),
            grids,
        })
    }

    /// Give the map frame `art_id` the grids `grids`, bottom first (none
    /// removes them), as one undo step; `false`, and no step, when nothing
    /// changes. Paints keep their colour without a swatch link. Refused,
    /// with nothing changed, for a node that is not a frame (at `/art_id`),
    /// a locked frame, and a grid that does not validate, at
    /// `/grids/<i>/kind` (a grid CRS GDAL cannot read, or one that is
    /// geographic), `/grids/<i>/interval` (not more than 0, or a fixed
    /// interval making more than `MAX_GRID_LINES` lines in the frame) or
    /// `/grids/<i>/style` (anything but valid, centred strokes).
    pub fn set_frame_grids(
        &mut self,
        art_id: &str,
        grids: Vec<FrameGrid>,
    ) -> Result<bool, SessionError> {
        let (id, _, w, h, view) = self.grid_frame(art_id)?;
        frame_grid::validate(&grids).map_err(|e| problem(&e.path(), "range", e.message))?;
        let grids: Vec<FrameGrid> = grids
            .into_iter()
            .map(|g| FrameGrid {
                style: unlinked(&g.style),
                ..g
            })
            .collect();
        for (i, grid) in grids.iter().enumerate() {
            if let GridKind::Projected { crs: Some(crs) } = &grid.kind {
                check_grid_crs(i, crs)?;
            }
            // A changed fixed interval may not swamp the frame; one a later
            // frame edit made too fine is kept, drawn as nothing, and warned.
            if let GridInterval::Value(v) = grid.interval
                && view.grids.get(i) != Some(grid)
                && let Some((_, lines)) = planned_lines(view, w, h, &self.project.crs, grid)
                && lines > MAX_GRID_LINES
            {
                return Err(problem(
                    &format!("/grids/{i}/interval"),
                    "range",
                    format!(
                        "an interval of {v} makes {lines} lines in this frame; a grid draws at \
                         most {MAX_GRID_LINES}"
                    ),
                ));
            }
        }
        self.check_art_unlocked(id)?;
        if view.grids == grids {
            return Ok(false);
        }
        let label = label(&view.grids, &grids);
        self.execute_art_command(Box::new(SetFrameGrids::new(id, grids, label)))?;
        Ok(true)
    }
}

/// Refuse grid `index`'s CRS when GDAL cannot read it or it is geographic,
/// at `/grids/<index>/kind`.
fn check_grid_crs(index: usize, crs: &Crs) -> Result<(), SessionError> {
    let path = format!("/grids/{index}/kind");
    let definition = crs.to_auth_string();
    match carto_data::validate_crs(&definition) {
        Ok(()) => {}
        Err(e @ DataError::InvalidCrs { .. }) => {
            return Err(problem(&path, "range", e.to_string()));
        }
        Err(e) => return Err(e.into()),
    }
    if carto_data::is_geographic(&definition) {
        return Err(problem(
            &path,
            "range",
            format!(
                "{definition} is a geographic CRS; a projected grid needs a projected CRS (a \
                 graticule draws degrees)"
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use carto_core::Color;
    use carto_core::art::{PageSize, Stroke};
    use carto_core::color::ColorValue;
    use carto_core::display_list::{DisplayList, Group, Item};

    use super::*;
    use crate::{FramePatch, FrameSpec, JobRequest, PageExportFormat, PageExportOptions, PageSpec};

    /// A frame spec at `at_pt`, `size_pt`, centred on `center` at 1:`scale`.
    fn spec(
        name: &str,
        at_pt: [f64; 2],
        size_pt: [f64; 2],
        center: [f64; 2],
        scale: f64,
    ) -> FrameSpec {
        FrameSpec {
            name: Some(name.into()),
            at_pt: Some(at_pt),
            size_pt: Some(size_pt),
            center: Some(center),
            scale_denominator: Some(scale),
            rotation_deg: None,
            clip: None,
            fill: None,
            stroke: Some(Color::BLACK.into()),
            stroke_width_pt: Some(0.5),
            index: None,
        }
    }

    /// A session in `crs` with an A4 page: (session, page).
    pub(crate) fn session(crs: &str) -> (Session, String) {
        let mut s = Session::new("Grids");
        s.set_crs(crs).unwrap();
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

    /// A UTM session with a 1:25 000 frame on its page: (session, page,
    /// frame).
    pub(crate) fn utm_frame() -> (Session, String, String) {
        let (mut s, page) = session("EPSG:32632");
        let frame = s
            .add_frame(
                &page,
                spec(
                    "Map",
                    [40.0, 40.0],
                    [288.0, 216.0],
                    [652_049.037, 5_207_105.327],
                    25_000.0,
                ),
            )
            .unwrap()
            .node
            .id
            .to_string();
        s.take_change_events();
        (s, page, frame)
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

    fn km(v: f64) -> FrameGrid {
        FrameGrid::projected(None, GridInterval::Value(v * 1000.0))
    }

    #[test]
    fn grids_are_set_listed_and_undone_one_step_each() {
        let (mut s, _page, frame) = utm_frame();
        let start = content(&s);
        assert!(s.frame_grids(&frame).unwrap().grids.is_empty());
        let revision = s.revision();
        assert!(!s.set_frame_grids(&frame, Vec::new()).unwrap(), "no step");
        assert_eq!(s.revision(), revision);

        assert!(s.set_frame_grids(&frame, vec![km(1.0)]).unwrap());
        assert_eq!(s.undo_label(), Some("Add Frame Grid"));
        assert!(
            !s.set_frame_grids(&frame, vec![km(1.0)]).unwrap(),
            "unchanged"
        );
        let list = s.frame_grids(&frame).unwrap();
        assert_eq!(
            (list.name.as_str(), list.crs.as_str()),
            ("Map", "EPSG:32632")
        );
        let [row] = list.grids.as_slice() else {
            panic!("{list:?}")
        };
        assert_eq!(row.resolved_interval, Some(1000.0));
        assert_eq!(row.unit, "metre");
        // 288 × 216 pt at 1:25 000 is 2540 × 1905 m: 2 or 3 eastings and 2
        // northings cross it.
        assert!((4..=5).contains(&row.line_count), "{row:?}");
        assert!(row.untransformable.is_empty() && row.warnings.is_empty());

        let both = vec![km(0.5), FrameGrid::graticule(GridInterval::Auto)];
        assert!(s.set_frame_grids(&frame, both.clone()).unwrap());
        assert_eq!(s.undo_label(), Some("Change Frame Grids"));
        let list = s.frame_grids(&frame).unwrap();
        assert_eq!(list.grids[1].unit, "degree");
        assert!(list.grids[1].resolved_interval.is_some());
        assert!(list.grids[1].line_count >= 3, "{:?}", list.grids[1]);
        assert!(s.set_frame_grids(&frame, Vec::new()).unwrap());
        assert_eq!(s.undo_label(), Some("Remove Frame Grids"));
        assert_eq!(content(&s), start, "byte-identical without grids");
        s.undo().unwrap();
        assert_eq!(s.frame_grids(&frame).unwrap().grids.len(), 2);
        s.undo().unwrap();
        s.undo().unwrap();
        assert_eq!(content(&s), start);
        s.redo().unwrap();
        assert_eq!(s.frame_grids(&frame).unwrap().grids[0].kind, km(1.0).kind);
    }

    #[test]
    fn bad_grids_locked_frames_and_other_kinds_change_nothing() {
        let (mut s, page, frame) = utm_frame();
        s.set_frame_grids(&frame, vec![km(1.0)]).unwrap();
        let before = s.project_json().unwrap();
        let (undo, revision) = (s.undo_label().map(str::to_owned), s.revision());
        for (grids, path, words) in [
            (
                vec![FrameGrid::graticule(GridInterval::Value(0.0))],
                "/grids/0/interval",
                "more than 0",
            ),
            (
                vec![km(1.0), FrameGrid::graticule(GridInterval::Value(f64::NAN))],
                "/grids/1/interval",
                "more than 0",
            ),
            // 1 m over 2.5 km: about 4 400 lines.
            (
                vec![FrameGrid::projected(None, GridInterval::Value(1.0))],
                "/grids/0/interval",
                "at most 1000",
            ),
            (
                vec![FrameGrid::projected(
                    Some(Crs::WGS84),
                    GridInterval::Value(1000.0),
                )],
                "/grids/0/kind",
                "geographic",
            ),
            (
                vec![FrameGrid::projected(
                    Some(Crs::Proj {
                        definition: "+proj=nonsense".into(),
                    }),
                    GridInterval::Auto,
                )],
                "/grids/0/kind",
                "",
            ),
            (
                vec![FrameGrid {
                    style: Appearance::fill(Paint::solid(Color::BLACK)),
                    ..km(1.0)
                }],
                "/grids/0/style",
                "not a fill",
            ),
        ] {
            let p = refusal(s.set_frame_grids(&frame, grids));
            assert_eq!(p.path, path, "{p:?}");
            assert_eq!(p.code, "range", "{p:?}");
            assert!(p.message.contains(words), "{p:?}");
            assert_eq!(s.project_json().unwrap(), before, "byte-identical");
            assert_eq!(s.undo_label().map(str::to_owned), undo, "no step");
            assert_eq!(s.revision(), revision);
        }
        // Locked: refused, naming the lock.
        s.set_art_locked(&frame, true).unwrap();
        let locked = s.set_frame_grids(&frame, vec![km(2.0)]).unwrap_err();
        assert!(matches!(locked, SessionError::Locked(_)), "{locked:?}");
        s.set_art_locked(&frame, false).unwrap();
        // A rectangle is not a frame.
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
        let p = refusal(s.set_frame_grids(&rect, vec![km(1.0)]));
        assert_eq!((p.path.as_str(), p.code.as_str()), ("/art_id", "type"));
        assert_eq!(refusal(s.frame_grids(&rect)).path, "/art_id");
        assert!(matches!(
            s.frame_grids("00000000-0000-0000-0000-000000000000"),
            Err(SessionError::ArtNotFound(_))
        ));
    }

    /// Grids are kept across a frame CRS change (art.frame.set), which
    /// they never block: a projected grid without a CRS of its own in a
    /// geographic frame warns and draws nothing. A swatch link is dropped.
    #[test]
    fn grids_survive_a_frame_crs_change_and_a_geographic_frame_warns() {
        let (mut s, page, frame) = utm_frame();
        let swatch = s
            .swatch_add(crate::SwatchSpec {
                name: "Grid".into(),
                value: ColorValue::cmyk(0.0, 0.0, 0.0, 60.0),
                global: true,
            })
            .unwrap();
        let linked = Paint::linked(ColorValue::cmyk(0.0, 0.0, 0.0, 60.0), swatch.id);
        let grids = vec![
            FrameGrid {
                style: Appearance::none().with_stroke(Some(Stroke::new(linked, 0.3))),
                ..km(1.0)
            },
            FrameGrid::graticule(GridInterval::Value(0.01)),
        ];
        s.set_frame_grids(&frame, grids).unwrap();
        let stored = s.frame_grids(&frame).unwrap().grids[0].style.clone();
        assert_eq!(stored.stroke().unwrap().paint().swatch(), None, "unlinked");
        assert!(
            stored.stroke().unwrap().paint().is_tagged(),
            "the CMYK value stays"
        );
        assert!(
            s.set_frame(
                &frame,
                FramePatch {
                    crs: Some(Some("EPSG:4326".into())),
                    ..FramePatch::default()
                }
            )
            .unwrap()
        );
        let list = s.frame_grids(&frame).unwrap();
        assert_eq!(list.crs, "EPSG:4326");
        assert_eq!(list.grids.len(), 2, "kept across the CRS change");
        let projected = &list.grids[0];
        assert_eq!(projected.resolved_interval, None);
        assert_eq!(projected.line_count, 0);
        assert!(
            projected.warnings[0].contains("geographic"),
            "{projected:?}"
        );
        assert!(list.grids[1].line_count >= 3, "the graticule draws");
        // The page says so, named after the frame and the grid.
        let job = s
            .prepare_page_export(&page, &PageExportOptions::default())
            .unwrap();
        let warnings = &job.display_list().warnings;
        assert!(
            warnings
                .iter()
                .any(|w| w.starts_with("map frame “Map”: grid 1: the frame is in EPSG:4326")),
            "{warnings:?}"
        );
        // Back to UTM, both draw again.
        s.undo().unwrap();
        assert!(s.frame_grids(&frame).unwrap().grids[0].line_count > 0);
    }

    #[test]
    fn grids_survive_saving_and_reopening_the_package() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("g.bcarto");
        let (mut s, _page, frame) = utm_frame();
        let grids = vec![
            km(1.0),
            FrameGrid::projected(Some(Crs::Epsg { code: 3035 }), GridInterval::Auto),
            FrameGrid::graticule(GridInterval::Value(0.01)),
        ];
        s.set_frame_grids(&frame, grids).unwrap();
        let listed = s.frame_grids(&frame).unwrap();
        s.save_package(&package).unwrap();
        let reopened = Session::open_package(&package).unwrap();
        assert_eq!(reopened.frame_grids(&frame).unwrap(), listed);
    }

    fn frames(dl: &DisplayList) -> Vec<&Group> {
        dl.root
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Group(g) => Some(g),
                _ => None,
            })
            .collect()
    }

    /// A meridian 40 pt east of centre crosses the top of this 300 × 200
    /// box at x = 150 + (40 + 100 sin θ) / cos θ, or the right at y = 140
    /// after a quarter turn. Tick paths and upright text are in page points.
    #[test]
    fn turned_grid_ticks_and_labels_match_canvas_and_exports_after_reopen() {
        use carto_core::art::FontSpec;
        use carto_core::art::frame_grid::{GridLabelFormat, GridLabels, GridSide};
        use carto_core::display_list::PathCmd;

        let (mut s, page) = session("EPSG:3857");
        let frame = s
            .add_frame(
                &page,
                spec(
                    "Map",
                    [80.0, 80.0],
                    [300.0, 200.0],
                    [-40_000.0, 0.0],
                    1000.0 * 72.0 / 0.0254,
                ),
            )
            .unwrap()
            .node
            .id
            .to_string();
        let mut grid = FrameGrid::graticule(GridInterval::Value(10.0));
        grid.labels = Some(GridLabels {
            sides: [GridSide::Top, GridSide::Right].into_iter().collect(),
            format: GridLabelFormat::DecimalDegrees,
            precision: 0,
            inside: false,
            offset_pt: 2.0,
            font: FontSpec::new("Helvetica", 8.0),
            color: Color::BLACK,
        });
        s.set_frame_grids(&frame, vec![grid]).unwrap();
        let dir = tempfile::tempdir().unwrap();
        for (turn, start, end) in [
            (0.0, [270.0, 80.0], [270.0, 77.0]),
            (30.0, [333.923_03, 80.0], [333.923_03, 77.0]),
            (90.0, [380.0, 220.0], [383.0, 220.0]),
        ] {
            s.set_frame(
                &frame,
                FramePatch {
                    rotation_deg: Some(turn),
                    ..FramePatch::default()
                },
            )
            .unwrap();
            let (_, canvas) = s.compile_canvas_page(&page).unwrap();
            let frame_group = frames(&canvas)[0];
            let group = |name: &str| {
                frame_group
                    .items
                    .iter()
                    .find_map(|item| match item {
                        Item::Group(g) if g.name.as_deref() == Some(name) => Some(g),
                        _ => None,
                    })
                    .unwrap()
            };
            assert!(group("grids").clip.is_some());
            let labels = group("grid-labels");
            assert!(labels.clip.is_none());
            let (tick, caption) = labels
                .items
                .chunks_exact(2)
                .find_map(|pair| match pair {
                    [Item::Path(tick), Item::Text(text)] if text.text == "0°E" => {
                        Some((tick, text))
                    }
                    _ => None,
                })
                .expect("prime meridian label");
            let [PathCmd::MoveTo(from), PathCmd::LineTo(to)] = tick.path.commands.as_slice() else {
                panic!("expected a single tick");
            };
            for (actual, expected) in [(*from, start), (*to, end)] {
                assert!(
                    (actual[0] - expected[0]).hypot(actual[1] - expected[1]) < 0.001,
                    "{turn}°: {actual:?} vs {expected:?}"
                );
            }
            if turn == 90.0 {
                assert!(caption.origin[0] > end[0]);
            } else {
                assert!(caption.origin[1] < end[1]);
            }
            let package = dir.path().join(format!("turned-{turn}.bcarto"));
            s.save_package(&package).unwrap();
            let reopened = Session::open_package(&package).unwrap();
            assert_eq!(reopened.compile_canvas_page(&page).unwrap().1, canvas);
            for format in [
                PageExportFormat::Svg,
                PageExportFormat::Png,
                PageExportFormat::Pdf,
            ] {
                let options = PageExportOptions {
                    format,
                    ..PageExportOptions::default()
                };
                let job = reopened.prepare_page_export(&page, &options).unwrap();
                assert_eq!(job.display_list(), canvas.as_ref(), "{turn}°, {format:?}");
            }
        }
    }

    /// Disposable macOS QA. Keep the source and saved projects private, and
    /// expose only actual exports of the reopened copies for inspection.
    #[test]
    #[ignore = "requires macOS Generic CMYK, spatial, and a fresh CARTO_POSTER_DIR"]
    fn one_poster_import_grid_and_print() {
        use crate::{NorthArrowSpec, ProfileRequest, SvgImportSpec, SvgUnit};
        use carto_core::art::frame_grid::{GridLabelFormat, GridLabels, GridSide};
        use carto_core::art::{FontSpec, NorthMode, SlotId, SlotKind};
        use carto_core::color_profile::{ColorLocation, value_at};
        use carto_core::display_list::PathCmd;
        use std::fs;

        let output = std::path::PathBuf::from(
            std::env::var_os("CARTO_POSTER_DIR").expect("set CARTO_POSTER_DIR"),
        );
        fs::create_dir_all(&output).unwrap();
        assert!(
            fs::read_dir(&output).unwrap().next().is_none(),
            "use an empty CARTO_POSTER_DIR"
        );
        let output = output.canonicalize().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let icc = fs::read("/System/Library/ColorSync/Profiles/Generic CMYK Profile.icc")
            .expect("Generic CMYK is required for this test");
        let (mut s, page) = session("EPSG:3857");
        // As in profile_changes_include_the_frame_and_each_grid_stroke,
        // exercise the known Little CMS round trip under two asset names.
        for name in ["press-a.icc", "press-b.icc"] {
            s.add_asset(name, icc.clone()).unwrap();
        }
        let point = dir.path().join("origin.geojson");
        fs::write(
            &point,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature",
            "properties":{"name":"Origin"},"geometry":{"type":"Point","coordinates":[0,0]}}]}"#,
        )
        .unwrap();
        s.import_vector(&point, Some("Origin")).unwrap();
        s.set_crs("EPSG:3857").unwrap();
        let navy = ColorValue::cmyk(100.0, 72.0, 0.0, 6.0);
        let spot = |value| ColorValue::spot("Grid Ink", 40.0, value);
        let mut map = spec(
            "Map",
            [80.0, 80.0],
            [300.0, 200.0],
            [-40_000.0, 0.0],
            1000.0 * 72.0 / 0.0254,
        );
        map.stroke = Some(navy.clone().into());
        map.stroke_width_pt = Some(1.25);
        let art = s.add_frame(&page, map).unwrap().node.id;
        let frame = art.to_string();
        let mut grid = FrameGrid::graticule(GridInterval::Value(10.0));
        let slot = SlotId::LEGACY_STROKE;
        let inner = SlotId::new();
        grid.style = Appearance::from_slots(vec![
            AppearanceSlot::new(
                slot,
                SlotKind::stroke(1.25),
                Paint::from_value(navy.clone()),
            ),
            AppearanceSlot::new(
                inner,
                SlotKind::stroke(0.5),
                Paint::from_value(spot(navy.clone())),
            ),
        ]);
        grid.labels = Some(GridLabels {
            sides: [GridSide::Top, GridSide::Right].into_iter().collect(),
            format: GridLabelFormat::DecimalDegrees,
            precision: 0,
            inside: false,
            offset_pt: 2.0,
            font: FontSpec::new("Helvetica", 8.0),
            color: Color::BLACK,
        });
        s.set_frame_grids(&frame, vec![grid]).unwrap();
        let north = s
            .add_north_arrow(
                &page,
                NorthArrowSpec {
                    name: Some("Grid north".into()),
                    frame: frame.clone(),
                    at_pt: [440.0, 120.0],
                    size_pt: Some(64.0),
                    mode: Some(NorthMode::Grid),
                    reference: None,
                    style: None,
                    font: None,
                    fill: None,
                    index: None,
                },
            )
            .unwrap()
            .record
            .node
            .id
            .to_string();

        let original = dir.path().join("source.bcarto");
        s.save_package(&original).unwrap();
        let file = original.join("project.json");
        let saved = fs::read(&file).unwrap();
        let svg = |name: &str, paths: &str| {
            let path = dir.path().join(name);
            fs::write(&path, format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="160" height="64">{paths}</svg>"#)).unwrap();
            SvgImportSpec {
                path: path.to_str().unwrap().into(),
                at_pt: Some([80.0, 330.0]),
                name: None,
                index: None,
            }
        };
        let accepted = s
            .import_svg(
                &page,
                svg(
                    "ridge.svg",
                    r##"<path fill="#df6337" d="M0 64 L46 6 L72 42 L116 0 L160 64 Z"/>"##,
                ),
            )
            .unwrap();
        assert!(accepted.report.unsupported.is_empty());
        let with_svg = content(&s);
        s.undo().unwrap();
        assert!(s.project().art(accepted.art_id).is_none());
        s.take_change_events();
        let before = s.project_json().unwrap();
        let undo = s.undo_label().map(str::to_owned);
        let redo = s.redo_label().map(str::to_owned);
        let large = svg(
            "large.svg",
            &r#"<path d="M0 0 L1 0 L1 1 L0 1 Z"/>"#.repeat(40_000),
        );
        let problem = refusal(s.import_svg(&page, large));
        assert_eq!(
            (problem.path.as_str(), problem.code.as_str()),
            ("/path", "range")
        );
        assert!(problem.message.contains("32 MiB"), "{problem:?}");
        assert_eq!(s.project_json().unwrap(), before);
        assert_eq!(s.undo_label(), undo.as_deref());
        assert_eq!(s.redo_label(), redo.as_deref());
        assert!(s.take_change_events().is_empty());
        s.redo().unwrap();
        assert_eq!(content(&s), with_svg);

        let profile = |to: &str| ProfileRequest {
            to: to.into(),
            intent: None,
        };
        let locations = [
            ColorLocation::Paint { art, slot },
            ColorLocation::GridPaint { art, grid: 0, slot },
            ColorLocation::GridPaint {
                art,
                grid: 0,
                slot: inner,
            },
        ];
        let pages = s.project().pages.clone();
        let report = s
            .color_profile_assign(profile("asset:press-a.icc"), false)
            .unwrap();
        assert!(report.applied && report.values.iter().all(|v| v.before == v.after));
        assert_eq!(
            report.values.iter().map(|v| v.location).collect::<Vec<_>>(),
            locations
        );
        assert_eq!(s.project().pages, pages);
        let assigned = content(&s);
        let preview = s
            .color_profile_convert(profile("asset:press-b.icc"), true)
            .unwrap();
        assert_eq!(content(&s), assigned);
        let report = s
            .color_profile_convert(profile("asset:press-b.icc"), false)
            .unwrap();
        assert!(report.applied);
        assert_eq!(report.values, preview.values);
        let blue = ColorValue::cmyk(96.03, 69.73, 4.1, 7.89);
        let paints = [blue.clone(), blue.clone(), spot(blue)];
        for (location, paint) in locations.into_iter().zip(&paints) {
            assert_eq!(value_at(s.project(), location), Some(paint));
        }
        let converted = content(&s);
        s.undo().unwrap();
        assert_eq!(content(&s), assigned);
        s.redo().unwrap();
        assert_eq!(content(&s), converted);

        // The red point is a real layer at 0°E, 0°N. Measure its centre
        // separately from the tick generated by the graticule.
        fn marker(group: &Group) -> Option<[f32; 2]> {
            let [x, y] = group.items.iter().find_map(|item| match item {
                Item::Group(g) => marker(g),
                Item::Path(p) if p.fill.is_some() => {
                    let [x0, y0, x1, y1] = p.path.bounds()?;
                    Some([(x0 + x1) / 2.0, (y0 + y1) / 2.0])
                }
                _ => None,
            })?;
            // Rotated views draw the layer inside a turned map group.
            let [a, b, c, d, e, f] = group.transform;
            Some([a * x + c * y + e, b * x + d * y + f])
        }
        for (turn, centre, start, end) in [
            (0.0, [190.0, 100.0], [270.0, 80.0], [270.0, 77.0]),
            (
                30.0,
                [184.641_02, 120.0],
                [333.923_03, 80.0],
                [333.923_03, 77.0],
            ),
            (90.0, [150.0, 140.0], [380.0, 220.0], [383.0, 220.0]),
        ] {
            let previous = content(&s);
            let changed = s
                .set_frame(
                    &frame,
                    FramePatch {
                        rotation_deg: Some(turn),
                        ..Default::default()
                    },
                )
                .unwrap();
            assert_eq!(changed, turn != 0.0);
            if changed {
                s.undo().unwrap();
                assert_eq!(content(&s), previous);
                s.redo().unwrap();
            }
            let (_, before_save) = s.compile_canvas_page(&page).unwrap();
            let copy = s
                .complete_package_write(s.snapshot_package_write().unwrap().prepare().unwrap())
                .unwrap()
                .with_new_document_identity()
                .unwrap();
            let package = dir.path().join(format!("poster-{turn}.bcarto"));
            copy.write_atomic_new(&package).unwrap();
            let reopened = Session::open_package(&package).unwrap();
            assert_ne!(s.document_id(), reopened.document_id());
            assert_eq!(reopened.project().pages, s.project().pages);
            assert_eq!(reopened.project().color, s.project().color);
            assert!(reopened.project().art(accepted.art_id).is_some());
            assert_eq!(fs::read(&file).unwrap(), saved);
            let arrow = reopened.north_arrow_get(&north).unwrap().measured.unwrap();
            assert!((arrow.drawn_deg - turn).abs() < 0.001);
            let (_, canvas) = reopened.compile_canvas_page(&page).unwrap();
            assert_eq!(canvas, before_save);
            let map = frames(&canvas)[0];
            let Item::Group(layer) = &map.items[0] else {
                panic!("missing map layer")
            };
            let point = marker(layer).expect("the reference point was drawn");
            let labels = map
                .items
                .iter()
                .find_map(|item| match item {
                    Item::Group(g) if g.name.as_deref() == Some("grid-labels") => Some(g),
                    _ => None,
                })
                .expect("missing grid labels");
            let (tick, caption) = labels
                .items
                .chunks_exact(2)
                .find_map(|pair| match pair {
                    [Item::Path(tick), Item::Text(text)] if text.text == "0°E" => {
                        Some((tick, text))
                    }
                    _ => None,
                })
                .expect("missing prime meridian label");
            let [PathCmd::MoveTo(from), PathCmd::LineTo(to)] = tick.path.commands.as_slice() else {
                panic!("expected a single tick");
            };
            for (actual, expected) in [(point, centre), (*from, start), (*to, end)] {
                assert!(
                    (actual[0] - expected[0]).hypot(actual[1] - expected[1]) < 0.001,
                    "{turn}°: {actual:?} vs {expected:?}"
                );
            }
            assert!(if turn == 90.0 {
                caption.origin[0] > end[0]
            } else {
                caption.origin[1] < end[1]
            });
            for format in [
                PageExportFormat::Png,
                PageExportFormat::Svg,
                PageExportFormat::Pdf,
            ] {
                let path = output.join(format!("poster-{turn}.{}", format.name()));
                let options = PageExportOptions {
                    format,
                    dpi: 288.0,
                    svg_unit: SvgUnit::Pt,
                    ..Default::default()
                };
                let job = reopened.prepare_page_export(&page, &options).unwrap();
                assert_eq!(job.display_list(), canvas.as_ref(), "{turn}° {format:?}");
                let result = job
                    .run_registered(&reopened.jobs, JobRequest::default(), &path, &mut |_| true)
                    .unwrap();
                assert!(matches!(result, crate::Started::New(_)));
                assert!(fs::metadata(&path).unwrap().len() > 100);
                println!("Wrote {}", path.display());
            }
        }
    }

    fn pixels(group: &Group) -> Vec<u8> {
        let dl = DisplayList {
            root: Group {
                items: vec![Item::Group(group.clone())],
                ..Group::default()
            },
            warnings: Vec::new(),
        };
        let mut rgba = Vec::new();
        carto_render::render_tiled(
            &dl,
            150.0 / 72.0,
            (1240, 1754),
            Some(Color::WHITE),
            carto_render::DEFAULT_TILE,
            &mut |strip| {
                rgba.extend_from_slice(&strip.rgba);
                Ok(true)
            },
        )
        .unwrap();
        rgba
    }

    /// #872's acceptance through the session: changing one frame's grid
    /// interval re-renders only it. The other frame's group is equal and
    /// its pixels byte-identical, and this frame's map is the same group.
    #[test]
    fn changing_the_interval_re_renders_only_that_frame() {
        let (mut s, _dir, _layer) = crate::capabilities::conformance::session_with_layer();
        s.set_crs("EPSG:3857").unwrap();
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
        let centre = [55_660.0, 55_800.0];
        let main = s
            .add_frame(
                &page,
                spec("Main", [40.0, 40.0], [300.0, 200.0], centre, 1e6),
            )
            .unwrap()
            .node
            .id
            .to_string();
        let other = s
            .add_frame(
                &page,
                spec("Other", [40.0, 300.0], [200.0, 200.0], centre, 2e6),
            )
            .unwrap()
            .node
            .id
            .to_string();
        s.set_frame_grids(&main, vec![km(10.0)]).unwrap();
        s.set_frame_grids(&other, vec![FrameGrid::graticule(GridInterval::Value(0.5))])
            .unwrap();
        let compile = |s: &Session| {
            s.prepare_page_export(&page, &PageExportOptions::default())
                .unwrap()
                .display_list()
                .clone()
        };
        let before = compile(&s);
        assert!(before.warnings.is_empty(), "{:?}", before.warnings);
        let [main_before, other_before] = frames(&before)[..] else {
            panic!()
        };
        assert!(
            matches!(&main_before.items[0], Item::Group(map) if !map.items.is_empty()),
            "the square draws in the main frame"
        );
        let other_pixels = pixels(other_before);
        assert!(s.set_frame_grids(&main, vec![km(20.0)]).unwrap());
        let after = compile(&s);
        let [main_after, other_after] = frames(&after)[..] else {
            panic!()
        };
        assert_eq!(other_after, other_before, "the other frame is untouched");
        assert_eq!(pixels(other_after), other_pixels, "byte-identical");
        assert_eq!(main_after.items[0], main_before.items[0], "the same map");
        assert_ne!(
            main_after.items[1], main_before.items[1],
            "its grid changed"
        );
    }

    /// D-4: grids reach every output through the display list: an SVG
    /// `<path>` in the grid's colour, and a PDF that prints its CMYK stroke
    /// (the page blends in DeviceCMYK only with it).
    #[test]
    fn locator_pan_updates_the_clipped_canvas_and_svg_and_undo_restores_it() {
        use carto_core::art::frame::ExtentIndicator;
        use carto_core::command::ArtPatch;
        let (mut s, page) = session("EPSG:3857");
        let position = [-12_245_144., 9_608_371.];
        let source = s
            .add_frame(
                &page,
                spec("Detail", [35., 35.], [260., 200.], position, 2e7),
            )
            .unwrap()
            .node
            .id;
        s.set_frame(
            &source.to_string(),
            FramePatch {
                center: Some([-110., 65.]),
                crs: Some(Some("EPSG:4326".into())),
                rotation_deg: Some(30.),
                ..Default::default()
            },
        )
        .unwrap();
        let locator = s
            .add_frame(
                &page,
                spec("Locator", [35., 280.], [450., 350.], position, 4e7),
            )
            .unwrap()
            .node
            .id;
        s.set_art(
            &locator.to_string(),
            ArtPatch {
                extent_indicators: Some(vec![ExtentIndicator {
                    of: source,
                    style: Default::default(),
                }]),
                ..Default::default()
            },
        )
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let draw = |s: &Session, name: &str| {
            let (_, canvas) = s.compile_canvas_page(&page).unwrap();
            let outline = frames(&canvas)
                .into_iter()
                .flat_map(|f| &f.items)
                .find_map(|item| match item {
                    Item::Group(g) if g.name.as_deref() == Some("extent indicators") => Some(g),
                    _ => None,
                })
                .unwrap();
            assert!(outline.clip.is_some() && !outline.items.is_empty());
            let output = dir.path().join(name);
            s.export_page(
                &page,
                &output,
                &PageExportOptions {
                    format: PageExportFormat::Svg,
                    ..Default::default()
                },
                JobRequest::default(),
                &mut |_| true,
            )
            .unwrap();
            let svg = std::fs::read_to_string(output).unwrap();
            svg.lines()
                .find(|line| line.contains("<path") && line.contains("stroke=\"#b73a1f\""))
                .unwrap()
                .to_owned()
        };
        let before = draw(&s, "before.svg");
        s.set_frame(
            &source.to_string(),
            FramePatch {
                center: Some([-109., 65.]),
                ..Default::default()
            },
        )
        .unwrap();
        assert_ne!(draw(&s, "moved.svg"), before);
        s.undo().unwrap();
        assert_eq!(draw(&s, "restored.svg"), before);
    }

    #[test]
    fn a_grid_is_in_the_svg_and_the_pdf() {
        let (mut s, page, frame) = utm_frame();
        let dir = tempfile::tempdir().unwrap();
        let export = |s: &Session, name: &str, format| {
            let path = dir.path().join(name);
            s.export_page(
                &page,
                &path,
                &PageExportOptions {
                    format,
                    ..PageExportOptions::default()
                },
                JobRequest::default(),
                &mut |_| true,
            )
            .unwrap();
            std::fs::read(path).unwrap()
        };
        let has = |bytes: &[u8], needle: &str| {
            bytes.windows(needle.len()).any(|w| w == needle.as_bytes())
        };
        let plain_pdf = export(&s, "plain.pdf", PageExportFormat::Pdf);
        let plain_svg = export(&s, "plain.svg", PageExportFormat::Svg);
        assert!(!has(&plain_svg, "#ff00aa") && !has(&plain_pdf, "/CS /DeviceCMYK"));
        let pink = FrameGrid {
            style: Appearance::none()
                .with_stroke(Some(Stroke::solid(Color::rgb(0xff, 0x00, 0xaa), 0.5))),
            ..km(1.0)
        };
        let cmyk = FrameGrid {
            style: Appearance::none().with_stroke(Some(Stroke::new(
                Paint::from_value(ColorValue::cmyk(0.0, 0.0, 0.0, 60.0)),
                0.25,
            ))),
            ..FrameGrid::graticule(GridInterval::Auto)
        };
        s.set_frame_grids(&frame, vec![pink, cmyk]).unwrap();
        let svg = String::from_utf8(export(&s, "grid.svg", PageExportFormat::Svg)).unwrap();
        assert!(
            svg.lines()
                .any(|l| l.contains("<path") && l.contains("stroke=\"#ff00aa\"")),
            "{svg}"
        );
        let pdf = export(&s, "grid.pdf", PageExportFormat::Pdf);
        assert!(has(&pdf, "/CS /DeviceCMYK"), "the CMYK grid prints in CMYK");
        assert!(pdf.len() > plain_pdf.len());
    }
}
