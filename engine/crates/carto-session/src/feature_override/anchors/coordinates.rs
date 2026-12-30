use super::*;
use carto_core::art::{
    FrameView, apply_transform, frame,
    transform::{Affine, invert},
};
use carto_core::display_list::{DisplayList, FeatureRef, FillRule, PathCmd};
use carto_render::{SceneOptions, VERTEX_BUDGET, build_scene_with, feature_pick};

pub(super) struct SurfaceCoordinates {
    pub(super) crs: String,
    placement: Placement,
    size: [f64; 2],
    pub(super) ancestor_clips: Vec<AnchorClip>,
    outlines: Vec<feature_pick::ClipOutline>,
}
enum Placement {
    Map(Viewport),
    Frame {
        view: Box<FrameView>,
        w: f64,
        h: f64,
        degrees: Option<f64>,
        world: Affine,
        inverse: Affine,
        clip: bool,
    },
}
impl SurfaceCoordinates {
    pub(super) fn new(s: &Session, surface: &AnchorSurface) -> Result<Self, SessionError> {
        let mut ancestor_clips = Vec::new();
        let mut outlines = Vec::new();
        let (crs, size, placement) = match surface {
            AnchorSurface::Map { width, height } => {
                if !(1..=32768).contains(width) || !(1..=32768).contains(height) {
                    return Err(problem(
                        "/surface",
                        "map width and height must be 1–32768 view points",
                    ));
                }
                (
                    s.project.crs.to_auth_string(),
                    [f64::from(*width), f64::from(*height)],
                    Placement::Map(Viewport::fit(s.project.view.extent, *width, *height)),
                )
            }
            AnchorSurface::Frame { page_id, frame_id } => {
                let page = s.existing_page(page_id)?;
                let id = frame_id
                    .parse()
                    .map_err(|_| SessionError::ArtNotFound(frame_id.clone()))?;
                let chain = s
                    .project
                    .art_chain(id)
                    .ok_or_else(|| SessionError::ArtNotFound(frame_id.clone()))?;
                if s.project.art_location(id).is_none_or(|l| l.page != page) {
                    return Err(problem(
                        "/surface",
                        "the selected frame is on a different page",
                    ));
                }
                if chain.iter().any(|n| !n.visible) {
                    return Err(problem(
                        "/surface",
                        "the selected frame or its parent group is hidden",
                    ));
                }
                if chain
                    .iter()
                    .any(|node| matches!(node.kind, ArtKind::Group { mask: Some(_), .. }))
                {
                    return Err(problem(
                        "/surface",
                        "Direct anchor editing cannot locate visible features through an artwork opacity mask. Use the layer’s representation editor.",
                    ));
                }
                for ancestor in &chain {
                    let ArtKind::Group { children, clip, .. } = &ancestor.kind else {
                        continue;
                    };
                    if let Some(by) = carto_core::art::mask::clip_child(children, *clip)
                        && let Some(outline) = carto_core::art::mask::clip_outline(by)
                    {
                        let affine = s
                            .project
                            .world_transform(ancestor.id)
                            .expect("resolved ancestor");
                        let page_point = |p: [f32; 2]| apply_transform(&affine, p.map(f64::from));
                        let commands = outline
                            .commands
                            .iter()
                            .map(|cmd| match *cmd {
                                PathCmd::MoveTo(p) => AnchorClipCommand::Move(page_point(p)),
                                PathCmd::LineTo(p) => AnchorClipCommand::Line(page_point(p)),
                                PathCmd::QuadTo(c, p) => {
                                    AnchorClipCommand::Quad([page_point(c), page_point(p)])
                                }
                                PathCmd::CubicTo(c, d, p) => AnchorClipCommand::Cubic([
                                    page_point(c),
                                    page_point(d),
                                    page_point(p),
                                ]),
                                PathCmd::Close => AnchorClipCommand::Close,
                            })
                            .collect();
                        ancestor_clips.push(AnchorClip {
                            even_odd: outline.fill_rule == FillRule::EvenOdd,
                            commands,
                        });
                        outlines.push(feature_pick::ClipOutline::new(&outline, affine));
                    }
                }
                let ArtKind::Frame { w, h, view, clip } = &chain.last().expect("frame chain").kind
                else {
                    return Err(problem("/surface", "select a map frame"));
                };
                let world = s.project.world_transform(id).expect("frame chain");
                let inverse = invert(&world)
                    .ok_or_else(|| problem("/surface", "the frame transform cannot be inverted"))?;
                let crs = view.crs.as_ref().unwrap_or(&s.project.crs).to_auth_string();
                let degrees = carto_data::geographic_degrees_per_unit(&crs);
                (
                    crs,
                    s.project.page(page).expect("existing page").size_pt,
                    Placement::Frame {
                        w: *w,
                        h: *h,
                        view: Box::new(view.clone()),
                        world,
                        inverse,
                        degrees,
                        clip: *clip,
                    },
                )
            }
        };
        Ok(Self {
            crs,
            size,
            placement,
            ancestor_clips,
            outlines,
        })
    }

    pub(super) fn scale(&self, s: &Session) -> f64 {
        match &self.placement {
            Placement::Map(vp) => carto_render::map_scale_denominator(&s.project, vp),
            Placement::Frame {
                w,
                h,
                view,
                degrees,
                ..
            } => carto_render::page::frame::frame_viewport(view, *w, *h, *degrees)
                .scale_denominator(*degrees),
        }
    }

    pub(super) fn pick(
        &self,
        s: &Session,
        surface: &AnchorSurface,
        layer: Option<LayerId>,
        point: [f64; 2],
        radius: f64,
    ) -> Result<Option<FeatureRef>, SessionError> {
        if !self.on_surface(point) {
            return Ok(None);
        }
        self.with_scene(s, surface, |scene, frame| {
            feature_pick::feature_at(scene, frame, layer, point, radius)
        })
    }

    pub(super) fn contains(
        &self,
        s: &Session,
        surface: &AnchorSurface,
        layer: LayerId,
        row: i64,
    ) -> Result<bool, SessionError> {
        self.with_scene(s, surface, |scene, frame| {
            feature_pick::contains_feature(
                scene,
                frame,
                self.size,
                FeatureRef {
                    layer,
                    feature_id: row,
                },
            )
        })
    }

    pub(super) fn on_surface(&self, p: [f64; 2]) -> bool {
        if p[0] < 0. || p[1] < 0. || p[0] > self.size[0] || p[1] > self.size[1] {
            return false;
        }
        if let Placement::Frame {
            clip: true,
            w,
            h,
            inverse,
            ..
        } = &self.placement
        {
            let [x, y] = apply_transform(inverse, p);
            if x < 0. || y < 0. || x > *w || y > *h {
                return false;
            }
        }
        self.outlines.iter().all(|clip| clip.contains(p))
    }

    fn with_scene<T>(
        &self,
        s: &Session,
        surface: &AnchorSurface,
        inspect: impl FnOnce(&DisplayList, Option<&str>) -> T,
    ) -> Result<T, SessionError> {
        match (&self.placement, surface) {
            (Placement::Map(vp), _) => {
                if let Some(dl) = s.scene.displayed_vectors(&s.project, vp)? {
                    return Ok(inspect(dl, None));
                }
                // A fresh CLI process has no displayed scene. Compile the same
                // table styles under the canvas budget without opening unrelated
                // raster, terrain or remote tile sources just to pick a vector.
                let mut project = s.project.clone();
                project.layers.retain_mut(keep_table_layers);
                let db = s.db.as_ref().ok_or(SessionError::NoDatabase)?;
                let scene = build_scene_with(
                    db,
                    &project,
                    vp,
                    SceneOptions {
                        offline: true,
                        vertex_budget: VERTEX_BUDGET,
                        ..s.export_scene_options()
                    },
                )?;
                Ok(inspect(&scene, None))
            }
            (Placement::Frame { .. }, AnchorSurface::Frame { page_id, frame_id }) => {
                let (_, scene) = s.compile_canvas_page(page_id)?;
                Ok(inspect(&scene, Some(frame_id)))
            }
            _ => unreachable!("resolved from the same surface"),
        }
    }
    pub(super) fn display_offset(&self, offset: [f64; 2]) -> [f64; 2] {
        match &self.placement {
            Placement::Map(_) => offset,
            Placement::Frame {
                world: [a, b, c, d, _, _],
                ..
            } => [a * offset[0] + c * offset[1], b * offset[0] + d * offset[1]],
        }
    }

    pub(super) fn clip_display(&self) -> Option<[[f64; 2]; 4]> {
        if let Placement::Frame {
            w,
            h,
            world,
            clip: true,
            ..
        } = &self.placement
        {
            Some([[0., 0.], [*w, 0.], [*w, *h], [0., *h]].map(|p| apply_transform(world, p)))
        } else {
            None
        }
    }

    pub(super) fn project(
        &self,
        path: &SourcePath,
        from: &str,
        offset: [f64; 2],
    ) -> Result<SourcePath, SessionError> {
        path::project(path, from, &self.crs, |p| match &self.placement {
            Placement::Map(v) => [
                (p[0] - v.extent.min_x) * v.scale() + offset[0],
                (v.extent.max_y - p[1]) * v.scale() + offset[1],
            ],
            Placement::Frame {
                view,
                w,
                h,
                degrees,
                world,
                ..
            } => {
                let [u, v] = frame::to_local(view, *w, *h, *degrees, p);
                apply_transform(world, [u + offset[0], v + offset[1]])
            }
        })
    }
    pub(super) fn unproject(
        &self,
        point: [f64; 2],
        to: &str,
        offset: [f64; 2],
    ) -> Result<[f64; 2], SessionError> {
        let xy = match &self.placement {
            Placement::Map(v) => [
                v.extent.min_x + (point[0] - offset[0]) / v.scale(),
                v.extent.max_y - (point[1] - offset[1]) / v.scale(),
            ],
            Placement::Frame {
                view,
                w,
                h,
                degrees,
                inverse,
                ..
            } => {
                let [u, v] = apply_transform(inverse, point);
                frame::from_local(view, *w, *h, *degrees, [u - offset[0], v - offset[1]])
            }
        };
        carto_data::transform_points(&[xy], &self.crs, to)[0].ok_or_else(|| {
            problem(
                "/point",
                "the chosen anchor cannot be transformed to the feature CRS",
            )
        })
    }
}

fn keep_table_layers(layer: &mut carto_core::Layer) -> bool {
    match &mut layer.kind {
        LayerKind::Group { children } => {
            children.retain_mut(keep_table_layers);
            !children.is_empty()
        }
        LayerKind::Vector {
            source: VectorSource::Table { .. },
            ..
        } => true,
        _ => false,
    }
}
