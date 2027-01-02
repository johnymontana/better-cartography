//! Draft page previews. Capture one bounded terrain per distinct scene.
//! A gesture owns a temporary image only. It never mutates the document.
use crate::{
    Session, SessionError,
    scene_surface::{LIMIT, PreviewPose, SceneSurface, SceneSurfaceSnapshot},
};
use carto_core::{
    ArtId, ArtKind, ArtNode, PageId, SceneId,
    art::terrain_frame::resolve,
    display_list::{ImageItem, ImagePixels},
    scene_mesh::SceneCamera,
    scene_view::ScenePose,
    terrain::TerrainQuality,
};
use carto_render::page::{TerrainArtwork, TerrainImages};
pub(crate) mod labels;
mod routes;
use carto_terrain::{TerrainMemoryReservation, TerrainReadControl};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

pub(crate) fn visible(items: &[ArtNode], visit: &mut impl FnMut(&ArtNode)) {
    for item in items.iter().filter(|n| n.visible) {
        match &item.kind {
            ArtKind::TerrainFrame { .. } => visit(item),
            ArtKind::Group {
                children,
                clip,
                mask,
            } => {
                for child in children
                    .iter()
                    .filter(|n| carto_core::art::mask::draws_in_group(n, *clip, mask.as_ref()))
                {
                    visible(std::slice::from_ref(child), visit);
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn require_printable(page: &carto_core::Page) -> Result<(), SessionError> {
    let mut blocked = None;
    visible(&page.items, &mut |node| {
        blocked.get_or_insert(node.id);
    });
    if let Some(id) = blocked {
        return Err(SessionError::Other(format!(
            "Terrain Frame {id} has only a screen preview. Hide it or choose a different page before printing or exporting."
        )));
    }
    Ok(())
}

fn stale() -> SessionError {
    SessionError::Other("The page or camera changed. Prepare the visible frames again.".into())
}

#[derive(Clone, Copy, PartialEq)]
struct Scope {
    page: PageId,
    revision: u64,
    data: Option<crate::DataVersion>,
}

impl Scope {
    fn current(self, s: &Session, page: PageId) -> bool {
        self.page == page && self.revision == s.revision() && self.data == s.mask_version()
    }
}

#[derive(Clone)]
pub(crate) struct Frame {
    pub(crate) scene: SceneId,
    pub(crate) pose: ScenePose,
    pub(crate) size: [u32; 2],
    pub(crate) size_pt: [f64; 2],
    pub(crate) lettering: Option<Arc<crate::scene_labels::LabelContext>>,
}

// Keep the destination aspect, including portrait compositions. A long
// side of 1024 keeps at most a megapixel per solved image. The entire
// page has its own limit in addition to the process-wide renderer budget.
pub(crate) fn raster_size(w: f64, h: f64) -> [u32; 2] {
    let scale = (1024. / w.max(h)).min(2.);
    [w, h].map(|d| (d * scale).round().clamp(1., 1024.) as u32)
}

struct Surface {
    grid: SceneSurface,
    routes: Vec<carto_core::scene_mesh::features::FeatureOverlay>,
    _reservation: TerrainMemoryReservation,
}

/// Place route paths and shaped lettering once for the specified film.
pub(crate) struct FrameOverlays {
    pub(crate) items: Vec<carto_core::display_list::Item>,
    pub(crate) bytes: u64,
    pub(crate) warnings: Vec<String>,
}

pub(crate) fn frame_overlays(
    grid: &SceneSurface,
    routes: &[carto_core::scene_mesh::features::FeatureOverlay],
    frame: &Frame,
    control: &TerrainReadControl,
) -> Result<FrameOverlays, SessionError> {
    let (mut overlays, mut bytes) = routes::overlay(grid, routes, frame, control)?;
    let mut warnings = Vec::new();
    if let Some(context) = &frame.lettering
        && context.has_labels()
    {
        let rows =
            crate::scene_labels::review_labels(grid, frame.pose, frame.size_pt, context, control)?;
        warnings = labels::draw(&rows, &context.obstacles, &mut overlays);
        // Reserve the IR, compiled copy, small leader paths and UTF-8 text.
        bytes += rows
            .iter()
            .filter(|r| r.id.is_some())
            .map(|r| 8192 + 2 * r.text.len() as u64)
            .sum::<u64>();
    }
    Ok(FrameOverlays {
        items: overlays,
        bytes,
        warnings,
    })
}

impl Surface {
    // After settling native lettering, retain only the bounded interactive
    // lattice. Keep the same north-west phase for every registered plane.
    fn reduce_for_drag(&mut self, control: &TerrainReadControl) -> Result<(), SessionError> {
        let grid = &mut self.grid;
        let stride = grid.width.max(grid.height).div_ceil(LIMIT);
        if stride <= 1 {
            return Ok(());
        }
        let size = [grid.width, grid.height].map(|n| n.div_ceil(stride));
        let grant = SceneSurface::cache_grant(size, grid.features.iter().chain(&self.routes))?;
        let step = stride as usize;
        let count = (size[0] * size[1]) as usize;
        let mut heights = Vec::with_capacity(count);
        for row in grid.heights_m.chunks(grid.width as usize).step_by(step) {
            control.check_cancelled()?;
            heights.extend(row.iter().step_by(step).copied());
        }
        let reduce = |bytes: &mut Vec<u8>, channels: usize| {
            let mut draft = Vec::with_capacity(count * channels);
            for row in bytes.chunks(grid.width as usize * channels).step_by(step) {
                for pixel in row.chunks(channels).step_by(step) {
                    draft.extend_from_slice(pixel);
                }
            }
            *bytes = draft;
        };
        reduce(&mut grid.rgba, 4);
        if let Some(t) = &mut grid.textures {
            reduce(&mut t.land_albedo_rgba, 4);
            reduce(&mut t.albedo_rgba, 4);
            reduce(&mut t.shaded_rgba, 4);
            reduce(&mut t.water_mask, 1);
        }
        grid.valid_count = heights.iter().flatten().count() as u32;
        grid.heights_m = heights;
        [grid.width, grid.height] = size;
        grid.stride *= stride;
        self._reservation = grant;
        control.check_cancelled()?;
        Ok(())
    }

    fn draw(
        &self,
        frame: &Frame,
        control: &TerrainReadControl,
    ) -> Result<(TerrainArtwork, Vec<String>), SessionError> {
        let [width, height] = frame.size;
        let FrameOverlays {
            items: overlays,
            bytes,
            warnings,
        } = frame_overlays(&self.grid, &self.routes, frame, control)?;
        let size = u64::from(width) * u64::from(height) * 4 + bytes;
        let lease = carto_terrain::process_terrain_budget()?
            .control()
            .reserve_bytes(size)?;
        let pixels = if self.grid.width.max(self.grid.height) > LIMIT {
            // The interactive renderer only accepts 257 samples per side.
            // Use one bounded proof tile with the draft's 5-pixel markers.
            let (plate, _hold) = self
                .grid
                .prepare_page_mesh(frame, 144., frame.size, control)?;
            let resolved =
                plate.resolve([0, 0, width, height], || control.check_cancelled().is_err());
            control.check_cancelled()?;
            resolved.map_err(SessionError::Other)?.rgba
        } else {
            self.grid
                .preview_at(PreviewPose::View(frame.pose), width, height, control)?
                .image
                .rgba()
                .to_vec()
        };
        let rgba =
            ImagePixels::with_terrain_owner(pixels, Arc::new(lease), TerrainQuality::Preview);
        Ok((
            TerrainArtwork {
                overlays: overlays.into(),
                image: ImageItem {
                    width,
                    height,
                    rgba,
                    dest: [0.; 4],
                },
            },
            warnings,
        ))
    }
}

struct Ready {
    scope: Scope,
    frames: BTreeMap<ArtId, Frame>,
    scenes: BTreeMap<SceneId, Arc<Surface>>,
    committed: TerrainImages,
    drag: Option<(ArtId, TerrainArtwork)>,
}

#[derive(Default)]
pub(crate) struct PageTerrain {
    owner: Option<TerrainReadControl>,
    request: Arc<()>,
    gesture: Arc<()>,
    ready: Option<Ready>,
}

impl PageTerrain {
    pub(crate) fn images(&self, s: &Session, page: PageId) -> TerrainImages {
        let Some(r) = self.ready.as_ref().filter(|r| r.scope.current(s, page)) else {
            return TerrainImages::new();
        };
        let mut images = r.committed.clone();
        if let Some((id, image)) = &r.drag {
            images.insert(*id, image.clone());
        }
        images
    }
}

pub struct PageTerrainBuild {
    request: Arc<()>,
    ready: Ready,
    warnings: Vec<String>,
    control: TerrainReadControl,
}

impl PageTerrainBuild {
    pub fn scenes(&self) -> BTreeSet<SceneId> {
        self.ready.frames.values().map(|f| f.scene).collect()
    }
    pub fn snapshot(&self, s: &Session, id: SceneId) -> Result<SceneSurfaceSnapshot, SessionError> {
        self.check(s)?;
        if !self.ready.frames.values().any(|f| f.scene == id) {
            return Err(stale());
        }
        let lettering = self
            .ready
            .frames
            .values()
            .any(|f| f.scene == id && f.lettering.is_some());
        s.snapshot_page_surface(
            &id.to_string(),
            lettering,
            self.ready.scope.revision,
            self.control.clone(),
        )
    }
    pub fn unavailable(&mut self, id: SceneId, reason: String) {
        self.warnings.push(format!(
            "Terrain scene {id} could not be previewed. {reason}"
        ));
    }
    pub fn render(
        &mut self,
        mut grid: SceneSurface,
        reservation: TerrainMemoryReservation,
    ) -> Result<(), SessionError> {
        self.control.check_cancelled()?;
        let scene = grid.scene_id.parse::<SceneId>().map_err(|_| stale())?;
        // Never draw Workbench's illustrative raster route underneath a
        // clipped vector. Keep area drapes and markers in the base image.
        use carto_core::feature_override::SourcePath;
        let (routes, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut grid.features)
            .into_iter()
            .partition(|f| {
                matches!(
                    &f.path,
                    SourcePath::LineString(_) | SourcePath::MultiLineString(_)
                )
            });
        grid.features = rest;
        for route in &routes {
            if !crate::scene_surface::scene_routes::supported(route) {
                self.warnings.push(format!(
                    "Route {} cannot be drawn. Review its ground height and style.",
                    route.feature_id
                ));
            }
        }
        let mut surface = Surface {
            routes,
            grid,
            _reservation: reservation,
        };
        // A pin cannot change the resolution of any other unlettered
        // placement. Render those from the same draft used for dragging.
        let mut render = |surface: &Surface, lettering: bool| -> Result<(), SessionError> {
            for (&id, frame) in self
                .ready
                .frames
                .iter()
                .filter(|(_, f)| f.scene == scene && f.lettering.is_some() == lettering)
            {
                match surface.draw(frame, &self.control) {
                    Ok((image, warnings)) => {
                        self.warnings.extend(warnings);
                        self.ready.committed.insert(id, image);
                    }
                    Err(err) => {
                        self.control.check_cancelled()?;
                        self.warnings
                            .push(format!("Terrain Frame {id} could not be drawn. {err}"));
                    }
                }
            }
            Ok(())
        };
        render(&surface, true)?;
        surface.reduce_for_drag(&self.control)?;
        render(&surface, false)?;
        self.ready.scenes.insert(scene, Arc::new(surface));
        Ok(())
    }
    fn check(&self, s: &Session) -> Result<(), SessionError> {
        self.control.check_cancelled()?;
        if !self.ready.scope.current(s, self.ready.scope.page)
            || !Arc::ptr_eq(&self.request, &s.page_terrain.borrow().request)
        {
            return Err(stale());
        }
        Ok(())
    }
}

pub struct PageTerrainDrag {
    gesture: Arc<()>,
    surface: Arc<Surface>,
    frame: Frame,
    art: ArtId,
    scope: Scope,
    control: TerrainReadControl,
}

pub struct PageTerrainImage {
    drag: PageTerrainDrag,
    image: TerrainArtwork,
}

impl PageTerrainDrag {
    pub fn render(self) -> Result<PageTerrainImage, SessionError> {
        let (image, _) = self.surface.draw(&self.frame, &self.control)?;
        Ok(PageTerrainImage { drag: self, image })
    }
}

impl Session {
    pub fn begin_page_terrain(
        &self,
        page_id: &str,
        expected_revision: u64,
        control: TerrainReadControl,
    ) -> Result<PageTerrainBuild, SessionError> {
        self.check_revision(Some(expected_revision))?;
        control.check_cancelled()?;
        let page = self.existing_page(page_id)?;
        let scope = Scope {
            page,
            revision: self.revision(),
            data: self.mask_version(),
        };
        let mut warnings = Vec::new();
        let mut frames = BTreeMap::new();
        let mut pixels = 0u64;
        let mut limited = false;
        let source = self.project.page(page).ok_or_else(stale)?;
        visible(&source.items, &mut |node| {
            let ArtKind::TerrainFrame {
                scene_id,
                w,
                h,
                labels,
                ..
            } = &node.kind
            else {
                return;
            };
            let size = raster_size(*w, *h);
            let count = u64::from(size[0]) * u64::from(size[1]);
            if pixels + count > 8 * 1024 * 1024 || frames.len() >= 32 {
                limited = true;
                return;
            }
            match resolve(&self.project, &node.kind) {
                Ok(pose) => {
                    let lettering = if labels.is_empty() {
                        None
                    } else {
                        match crate::scene_labels::capture_label_context(&self.project, node.id) {
                            Ok(context) => Some(Arc::new(context)),
                            Err(err) => {
                                warnings.push(format!(
                                    "Terrain Frame “{}” needs label review. {err}",
                                    node.name
                                ));
                                return;
                            }
                        }
                    };
                    frames.insert(
                        node.id,
                        Frame {
                            scene: *scene_id,
                            pose,
                            size,
                            size_pt: [*w, *h],
                            lettering,
                        },
                    );
                    pixels += count;
                }
                Err(why) => warnings.push(format!("Terrain Frame “{}”. {why}", node.name)),
            }
        });
        if limited {
            warnings.push("Some frames exceed the page preview budget. Hide other frames or reduce their size.".into());
        }
        let request = Arc::new(());
        self.page_terrain.replace(PageTerrain {
            owner: Some(control.clone()),
            request: request.clone(),
            ..Default::default()
        });
        self.page_canvas.take();
        Ok(PageTerrainBuild {
            request,
            control,
            warnings,
            ready: Ready {
                scope,
                frames,
                scenes: BTreeMap::new(),
                committed: TerrainImages::new(),
                drag: None,
            },
        })
    }

    pub fn finish_page_terrain(
        &self,
        mut build: PageTerrainBuild,
    ) -> Result<Vec<String>, SessionError> {
        build.check(self)?;
        // All placements share one verified scene. An unavailable label
        // target can also be a drape or marker on a different, unlabelled
        // frame. Report it once even if no lettering is drawn on this page.
        for (id, surface) in &build.ready.scenes {
            let scene = self.project.scene(*id).ok_or_else(stale)?;
            for feature in scene.features.iter().filter(|f| f.visible && !f.suppressed) {
                if !surface
                    .grid
                    .features
                    .iter()
                    .chain(&surface.routes)
                    .any(|o| o.feature_id == feature.id)
                {
                    build.warnings.push(format!(
                        "Scene feature “{}” could not be verified and was omitted. Review its link in Scene Layers.",
                        feature.key
                    ));
                }
            }
        }
        self.page_terrain.borrow_mut().ready = Some(build.ready);
        self.page_canvas.take();
        Ok(build.warnings)
    }

    pub fn begin_page_terrain_drag(
        &self,
        page: &str,
        art: &str,
        revision: u64,
        camera: SceneCamera,
        control: TerrainReadControl,
    ) -> Result<PageTerrainDrag, SessionError> {
        self.check_revision(Some(revision))?;
        control.check_cancelled()?;
        camera.validate().map_err(SessionError::Other)?;
        let page = self.existing_page(page)?;
        let art = self.existing_art(art)?;
        let mut cache = self.page_terrain.borrow_mut();
        let ready = cache
            .ready
            .as_ref()
            .filter(|r| r.scope.current(self, page))
            .ok_or_else(stale)?;
        let mut frame = ready.frames.get(&art).ok_or_else(stale)?.clone();
        frame.pose.camera = camera;
        let surface = ready.scenes.get(&frame.scene).ok_or_else(stale)?.clone();
        if surface.grid.stride != 1 {
            // The drag draft cannot establish a native endpoint.
            frame.lettering = None;
        }
        let scope = ready.scope;
        let gesture = Arc::new(());
        cache.gesture = gesture.clone();
        Ok(PageTerrainDrag {
            gesture,
            surface,
            frame,
            art,
            scope,
            control,
        })
    }

    pub fn finish_page_terrain_drag(&self, prepared: PageTerrainImage) -> Result<(), SessionError> {
        let PageTerrainImage { drag, image } = prepared;
        drag.control.check_cancelled()?;
        let mut cache = self.page_terrain.borrow_mut();
        if !Arc::ptr_eq(&cache.gesture, &drag.gesture) {
            return Err(stale());
        }
        let ready = cache
            .ready
            .as_mut()
            .filter(|r| r.scope == drag.scope && r.scope.current(self, drag.scope.page))
            .ok_or_else(stale)?;
        ready.drag = Some((drag.art, image));
        self.page_canvas.take();
        Ok(())
    }

    /// Releasing a view can race a newer preparation, including one of the
    /// same page and revision. Only the owner may retire the cached surfaces.
    pub fn retire_page_terrain(&self, control: &TerrainReadControl) {
        let mut current = self.page_terrain.borrow_mut();
        if current
            .owner
            .as_ref()
            .is_some_and(|owner| owner.same_job(control))
        {
            *current = PageTerrain::default();
            self.page_canvas.take();
        }
    }

    pub fn clear_page_terrain_preview(&self, page: &str) -> Result<(), SessionError> {
        let page = self.existing_page(page)?;
        let mut cache = self.page_terrain.borrow_mut();
        if let Some(ready) = cache.ready.as_mut().filter(|r| r.scope.page == page) {
            if ready.drag.take().is_some() {
                self.page_canvas.take();
            }
            cache.gesture = Arc::new(());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        PageSpec, terrain::test_support::terrain_session, terrain_frame::TerrainFrameSpec,
    };
    use carto_core::scene_view::ViewEdit;

    fn control() -> TerrainReadControl {
        TerrainReadControl::new(256 << 20).unwrap()
    }

    #[test]
    fn terrain_frame_page_keeps_distinct_aspects_and_discards_stale_gestures() {
        let (_dir, mut s, layer) = terrain_session();
        let page = s
            .add_page(PageSpec {
                name: None,
                size_pt: [600., 800.],
                margins_pt: None,
                bleed_pt: None,
                index: None,
            })
            .unwrap()
            .id
            .to_string();
        let scene_id = s
            .create_terrain_scene(&layer, "Guide", None, None, s.revision())
            .unwrap()
            .scene_id;
        let mut camera = SceneCamera {
            target_e_m: 2_600_080.,
            target_n_m: 1_199_920.,
            target_h_m: 75.,
            heading_deg: 0.,
            depression_deg: 35.,
            width_m: 225.,
            pivot_m: 0.,
            exaggeration: 1.,
        };
        let pose = ScenePose {
            camera,
            crop: None,
            show_colors: true,
        };
        let view_id = s
            .edit_scene_view(
                &scene_id,
                ViewEdit::Save {
                    name: "West".into(),
                    pose,
                },
                s.revision(),
            )
            .unwrap()
            .unwrap();
        let mut spec = TerrainFrameSpec {
            x: 20.,
            y: 30.,
            width: 200.,
            height: 120.,
            scene_id,
            view_id,
            copy_map_id: None,
        };
        let a = s
            .add_terrain_frame(&page, spec.clone(), s.revision())
            .unwrap();
        spec.x = 260.;
        spec.width = 95.;
        spec.height = 190.;
        let b = s.add_terrain_frame(&page, spec, s.revision()).unwrap();
        let key = s.existing_page(&page).unwrap();
        let rev = s.revision();
        let earlier = s.begin_page_terrain(&page, rev, control()).unwrap();
        let older_owner = earlier.control.clone();
        let owner = control();
        let mut batch = s.begin_page_terrain(&page, rev, owner.clone()).unwrap();
        s.retire_page_terrain(&older_owner);
        assert!(s.finish_page_terrain(earlier).is_err());
        let ids = batch.scenes();
        assert_eq!(ids.len(), 1, "two frames share one surface");
        for id in ids {
            let snapshot = batch.snapshot(&s, id).unwrap();
            let (prepared, lease) = snapshot.prepare().unwrap().reserve_cache().unwrap();
            batch
                .render(s.finish_scene_surface(prepared).unwrap(), lease)
                .unwrap();
        }
        assert!(s.finish_page_terrain(batch).unwrap().is_empty());
        let images = |s: &Session| s.page_terrain.borrow().images(s, key);
        let original = images(&s);
        let first = s.existing_art(&a.art_id).unwrap();
        let second = s.existing_art(&b.art_id).unwrap();
        assert_eq!(
            [original[&first].image.width, original[&first].image.height],
            [400, 240]
        );
        assert_eq!(
            [
                original[&second].image.width,
                original[&second].image.height
            ],
            [190, 380]
        );
        let (_, dl) = s.compile_canvas_page(&page).unwrap();
        let mut drawn = 0;
        for item in &dl.root.items {
            let carto_core::display_list::Item::Group(group) = item else {
                continue;
            };
            for inner in &group.items {
                let carto_core::display_list::Item::Group(clip) = inner else {
                    continue;
                };
                if let [carto_core::display_list::Item::Image(image)] = clip.items.as_slice() {
                    assert!(clip.clip.is_some() && image.rgba.has_owner());
                    assert!(image.rgba.chunks_exact(4).any(|p| p[3] > 0));
                    drawn += 1;
                }
            }
        }
        assert_eq!(drawn, 2);
        assert!(s.capture_print_job(&page).is_err());
        camera.heading_deg = 40.;
        let begin = |s: &Session| {
            s.begin_page_terrain_drag(&page, &a.art_id, rev, camera, control())
                .unwrap()
        };
        let first_drag = begin(&s);
        let second_drag = begin(&s);
        assert!(
            s.finish_page_terrain_drag(first_drag.render().unwrap())
                .is_err()
        );
        s.finish_page_terrain_drag(second_drag.render().unwrap())
            .unwrap();
        assert_ne!(
            images(&s)[&first].image.rgba.cache_identity(),
            original[&first].image.rgba.cache_identity()
        );
        assert_eq!(images(&s)[&second], original[&second]);
        let pending = begin(&s);
        s.clear_page_terrain_preview(&page).unwrap();
        assert!(
            s.finish_page_terrain_drag(pending.render().unwrap())
                .is_err()
        );
        assert_eq!(images(&s), original);
        assert_eq!(s.revision(), rev);
        let pending = begin(&s);
        s.undo().unwrap();
        assert!(
            s.finish_page_terrain_drag(pending.render().unwrap())
                .is_err()
        );
        assert!(images(&s).is_empty());
        assert!(s.page_terrain.borrow().ready.is_some());
        s.retire_page_terrain(&owner);
        assert!(s.page_terrain.borrow().ready.is_none());
        assert!(s.page_canvas.borrow().is_none());
        let in_flight = s
            .begin_page_terrain(&page, s.revision(), control())
            .unwrap();
        s.retire_page_terrain(&in_flight.control);
        assert!(s.finish_page_terrain(in_flight).is_err());

        // Even outside a group clip the node still participates in the
        // publication gate. A hidden group disables both checks.
        let items = &mut s.project.page_mut(key).unwrap().items;
        let child = items.pop().unwrap();
        let clip = ArtNode::new(
            "Clip",
            ArtKind::Rect {
                w: 1.,
                h: 1.,
                corner: 0.,
            },
        );
        let group = ArtNode::new(
            "Clipped",
            ArtKind::Group {
                clip: Some(clip.id),
                mask: None,
                children: vec![clip, child],
            },
        );
        items.push(group);
        for visible in [true, false] {
            s.project.page_mut(key).unwrap().items[0].visible = visible;
            let report = s
                .preflight_run(&crate::PreflightRequest {
                    profile: crate::PreflightProfile::Proof,
                    scope: crate::PreflightScope::Page { page_id: key },
                    output_intent: None,
                    effect_dpi: None,
                    include_bleed: false,
                })
                .unwrap();
            assert_eq!(
                report
                    .findings
                    .iter()
                    .any(|f| f.evidence["reason"] == "terrain_frame_preview_only"),
                visible
            );
            assert_eq!(
                require_printable(s.project.page(key).unwrap()).is_err(),
                visible
            );
        }
    }
}
