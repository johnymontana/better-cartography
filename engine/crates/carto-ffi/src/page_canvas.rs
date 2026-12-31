//! The Layout canvas's page through the FFI (#843): `Engine.render_page_into_texture`
//! draws a page's compiled display list into the app's `MTKView` drawable
//! with the shared Skia Metal renderer, as `Engine.render_into_texture`
//! draws the map; `Engine.page_scene` summarizes that list as JSON
//! (`PageScene`, `schemas/art.schema.json`) for the app's tests and
//! diagnostics. Both are the `host.page_canvas.render` row.

use carto_session::{MetalTarget, SessionError};

use crate::{Engine, EngineError};

use std::sync::Arc;

fn metal_target(
    device: u64,
    queue: u64,
    texture: u64,
    width: u32,
    height: u32,
) -> Result<MetalTarget, EngineError> {
    if device == 0 || queue == 0 || texture == 0 {
        return Err(EngineError::Failed("null Metal object".into()));
    }
    let handle = |p: u64| std::ptr::with_exposed_provenance::<std::ffi::c_void>(p as usize);
    Ok(MetalTarget {
        device: handle(device),
        queue: handle(queue),
        texture: handle(texture),
        width,
        height,
    })
}

#[derive(uniffi::Record)]
pub struct NativeInkPlate {
    pub id: String,
    pub name: String,
    pub spot: bool,
    pub coverage: f64,
}

#[derive(uniffi::Object)]
pub struct NativeSeparations {
    inner: carto_session::Separations,
}

#[uniffi::export]
impl NativeSeparations {
    pub fn plates(&self) -> Vec<NativeInkPlate> {
        self.inner
            .plates
            .iter()
            .map(|plate| NativeInkPlate {
                id: plate.id.clone(),
                name: plate.name.clone(),
                spot: plate.spot,
                coverage: plate.coverage,
            })
            .collect()
    }
    pub fn warnings(&self) -> Vec<String> {
        self.inner.warnings.clone()
    }

    pub fn preview(&self, hidden: Vec<String>) -> Arc<NativePlateCanvas> {
        Arc::new(NativePlateCanvas {
            inner: carto_session::PlateCanvas(Arc::new(self.inner.preview(&hidden))),
        })
    }
}

#[derive(uniffi::Object)]
pub struct NativePlateCanvas {
    inner: carto_session::PlateCanvas,
}

#[uniffi::export]
impl NativePlateCanvas {
    #[allow(clippy::too_many_arguments)]
    pub fn render_into_texture(
        &self,
        device: u64,
        queue: u64,
        texture: u64,
        width: u32,
        height: u32,
        zoom: f64,
        offset_x: f64,
        offset_y: f64,
    ) -> Result<(), EngineError> {
        let target = metal_target(device, queue, texture, width, height)?;
        // SAFETY: the same live Metal objects as Engine::render_page_into_texture.
        unsafe { self.inner.render(&target, zoom, [offset_x, offset_y]) }?;
        Ok(())
    }
}

/// Both proof panes and all ink masks read the same offline display list.
#[derive(uniffi::Object)]
pub struct NativeProofPage {
    job: carto_session::SeparationJob,
}

#[derive(uniffi::Record)]
pub struct PlateWindow {
    pub x: f64,
    pub y: f64,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
}

#[uniffi::export]
impl NativeProofPage {
    pub fn artwork(&self) -> Arc<NativePlateCanvas> {
        Arc::new(NativePlateCanvas {
            inner: self.job.artwork(),
        })
    }

    pub fn separations(&self, overprint: bool) -> Result<Arc<NativeSeparations>, EngineError> {
        Ok(Arc::new(NativeSeparations {
            inner: self.job.run(overprint)?,
        }))
    }

    pub fn plate_region(
        &self,
        area: PlateWindow,
        overprint: bool,
        hidden: Vec<String>,
        control: Arc<crate::terrain::TerrainOperationControl>,
    ) -> Result<Arc<NativePlateCanvas>, EngineError> {
        let region = carto_session::PlateRegion {
            origin: [area.x, area.y],
            pixels: [area.width, area.height],
            scale: area.scale,
        };
        Ok(Arc::new(NativePlateCanvas {
            inner: self
                .job
                .plate_region(overprint, &hidden, region, &control.control)?,
        }))
    }
}

#[uniffi::export]
impl Engine {
    /// Each source is checked at the live document boundary. Native terrain
    /// reads and every projection happen between short engine calls.
    pub fn prepare_page_terrain(
        &self,
        page_id: String,
        expected_revision: u64,
        control: Arc<crate::TerrainOperationControl>,
    ) -> Result<Vec<String>, EngineError> {
        let mut build = self
            .with(|s| s.begin_page_terrain(&page_id, expected_revision, control.control.clone()))?;
        for id in build.scenes() {
            let load = || -> Result<_, EngineError> {
                let snapshot = self.with(|s| build.snapshot(s, id))?;
                let (prepared, lease) = snapshot.prepare()?.reserve_cache()?;
                let surface = self.with(|s| s.finish_scene_surface(prepared))?;
                Ok((surface, lease))
            };
            match load() {
                Ok((surface, lease)) => build.render(surface, lease)?,
                Err(error) => build.unavailable(id, error.to_string()),
            }
        }
        self.with(|s| s.finish_page_terrain(build))
    }

    pub fn preview_page_terrain(
        &self,
        page_id: String,
        art_id: String,
        expected_revision: u64,
        camera: crate::SceneCamera,
        control: Arc<crate::TerrainOperationControl>,
    ) -> Result<(), EngineError> {
        let job = self.with(|s| {
            s.begin_page_terrain_drag(
                &page_id,
                &art_id,
                expected_revision,
                camera.into(),
                control.control.clone(),
            )
        })?;
        let rendered = job.render()?;
        self.with(|s| s.finish_page_terrain_drag(rendered))
    }

    pub fn retire_page_terrain(
        &self,
        control: Arc<crate::TerrainOperationControl>,
    ) -> Result<(), EngineError> {
        self.with(|s| {
            s.retire_page_terrain(&control.control);
            Ok(())
        })
    }

    pub fn clear_page_terrain_preview(&self, page_id: String) -> Result<(), EngineError> {
        self.with(|s| s.clear_page_terrain_preview(&page_id))
    }

    pub fn capture_print_page(
        &self,
        page_id: String,
        revision: u64,
        control: Arc<crate::terrain::TerrainOperationControl>,
    ) -> Result<Arc<NativeProofPage>, EngineError> {
        let capture = self.with(|s| {
            if s.revision() != revision || s.agent_document_control().is_closed() {
                return Err(SessionError::Other(
                    "The document changed. Reopen Print Review.".into(),
                ));
            }
            s.capture_print_job(&page_id)
        })?;
        let job = capture.prepare(&control.control)?;
        Ok(Arc::new(NativeProofPage { job }))
    }
    pub fn page_separations(
        &self,
        page_id: String,
        overprint: bool,
        control: Arc<crate::terrain::TerrainOperationControl>,
    ) -> Result<Arc<NativeSeparations>, EngineError> {
        let capture = self.with(|s| s.capture_print_job(&page_id))?;
        let job = capture.prepare(&control.control)?;
        Ok(Arc::new(NativeSeparations {
            inner: job.run(overprint)?,
        }))
    }

    /// A 33³ RGBA float32 cube, native byte order, red varying fastest.
    /// For the final canvas composite only. ICC data stays local.
    pub fn page_proof_cube(
        &self,
        profile: Vec<u8>,
        intent: String,
        paper: bool,
        black: bool,
    ) -> Result<Vec<u8>, EngineError> {
        self.with(|s| s.page_proof_cube(&profile, &intent, paper, black))
    }

    /// What the Layout canvas draws of page `page_id`, as `PageScene` JSON:
    /// the nodes and paths drawn and their bounds in page points.
    pub fn page_scene(&self, page_id: String) -> Result<String, EngineError> {
        let scene = self.with(|s| s.page_scene(&page_id))?;
        serde_json::to_string(&scene).map_err(|e| EngineError::from(SessionError::from(e)))
    }

    /// Clear `texture` (a `width`×`height` `BGRA8Unorm` drawable of `device`,
    /// not framebuffer-only) to transparent and draw page `page_id`'s
    /// artwork into it, page point `p` at pixel `p × zoom + (offset_x,
    /// offset_y)`; the GPU work is submitted to `queue`, which the caller
    /// then presents the drawable on, as for `render_into_texture`. Pass the
    /// same device and queue as the map canvas: the engine keeps one GPU
    /// context for them. Call from one thread (the main thread in the app).
    /// A missing page, a zoom not in (0, 128] or a non-finite offset fails
    /// and draws nothing.
    #[allow(clippy::too_many_arguments)]
    pub fn render_page_into_texture(
        &self,
        page_id: String,
        device: u64,
        queue: u64,
        texture: u64,
        width: u32,
        height: u32,
        zoom: f64,
        offset_x: f64,
        offset_y: f64,
    ) -> Result<(), EngineError> {
        let target = metal_target(device, queue, texture, width, height)?;
        // SAFETY: the Swift caller passes live Metal objects as documented
        // above; UniFFI cannot express that contract in the signature.
        self.with(|s| unsafe {
            s.render_page_into_texture(&page_id, &target, zoom, [offset_x, offset_y])
        })
    }
}

#[cfg(test)]
mod tests {
    use carto_render::metal::offscreen::Offscreen;
    use serde_json::{Value, json};

    use crate::Engine;

    /// A page with one rectangle and one path reports both in its scene and
    /// draws them into an offscreen texture through the engine; a missing
    /// page and null Metal objects fail without drawing.
    #[test]
    fn the_page_canvas_draws_through_the_engine_and_reports_its_scene() {
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt": [200.0, 100.0]}).to_string())
                .unwrap(),
        )
        .unwrap();
        let page_id = page["id"].as_str().unwrap().to_string();
        engine
            .art_add_rect(
                page_id.clone(),
                json!({"at_pt": [20.0, 10.0], "size_pt": [60.0, 40.0], "fill": "#cc3333"})
                    .to_string(),
            )
            .unwrap();
        engine
            .art_add_path(
                page_id.clone(),
                json!({"svg_d": "M100 20 L180 20 L180 80", "stroke": "#000000"}).to_string(),
            )
            .unwrap();
        let scene: Value =
            serde_json::from_str(&engine.page_scene(page_id.clone()).unwrap()).unwrap();
        assert_eq!(scene["page_id"], page["id"]);
        assert_eq!(
            (scene["item_count"].as_u64(), scene["path_count"].as_u64()),
            (Some(2), Some(2))
        );
        assert_eq!(scene["bounds_pt"], json!([20.0, 10.0, 180.0, 80.0]));
        assert!(engine.page_scene("not-a-page".into()).is_err());
        assert!(
            engine
                .render_page_into_texture(page_id.clone(), 0, 0, 0, 1, 1, 1.0, 0.0, 0.0)
                .is_err()
        );

        let Some(gpu) =
            Offscreen::for_test("the_page_canvas_draws_through_the_engine_and_reports_its_scene")
        else {
            return;
        };
        let texture = gpu.texture(100, 50);
        let target = gpu.target(&texture);
        let as_u64 = |p: *const std::ffi::c_void| p.expose_provenance() as u64;
        // Half size: the rectangle covers (10, 5)–(40, 25) px.
        engine
            .render_page_into_texture(
                page_id.clone(),
                as_u64(target.device),
                as_u64(target.queue),
                as_u64(target.texture),
                100,
                50,
                0.5,
                0.0,
                0.0,
            )
            .unwrap();
        let rgba = gpu.read_rgba(&texture);
        let px = |x: usize, y: usize| &rgba[(y * 100 + x) * 4..(y * 100 + x) * 4 + 4];
        assert_eq!(px(25, 15), [0xcc, 0x33, 0x33, 0xff], "inside the rectangle");
        assert_eq!(
            px(5, 40)[3],
            0,
            "transparent outside the artwork: the paper is the view's"
        );
        let missing = carto_core::art::PageId::new().to_string();
        assert!(
            engine
                .render_page_into_texture(
                    missing,
                    as_u64(target.device),
                    as_u64(target.queue),
                    as_u64(target.texture),
                    100,
                    50,
                    1.0,
                    0.0,
                    0.0,
                )
                .is_err()
        );
    }
}
