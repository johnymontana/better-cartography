//! Bounded 3D preview presentation. The CPU compiler resolves one physical
//! depth and primitive per sample before the existing image IR reaches Skia.
//! No map cache entry, page or final-quality raster is constructed here.
mod admission;
use crate::RenderError;
pub use carto_core::scene_mesh::{FocusPatch, SceneCamera, SceneHit, SurfaceGrid};
use carto_core::{
    display_list::{DisplayList, ImageItem, ImagePixels, Item},
    scene_mesh::{ResolvedSurface, resolve_refined_surface, resolve_surface},
    terrain::TerrainQuality,
};
use std::sync::Arc;

/// Retains the exact visibility solution of the displayed image. No later
/// camera state or unverified elevation file is consulted during a pick.
#[derive(Debug)]
pub struct ScenePreview {
    solution: ResolvedSurface,
    pixels: ImagePixels,
    warning: Option<String>,
    /// Conservative admission charge, distinct from measured process RSS.
    pub reserved_bytes: u64,
    /// Mesh solve through presentation and readback, excluding source I/O.
    pub render_micros: u64,
    pub spacing_m: f64,
    /// Native spacing in a local focus patch. The rest of the view keeps
    /// the coarser spacing above, including possible foreground occluders.
    pub focus_spacing_m: Option<f64>,
}

impl ScenePreview {
    pub fn pick(&self, x: u32, y: u32) -> Option<SceneHit> {
        self.solution.pick(x, y)
    }
    pub fn triangles(&self) -> u32 {
        self.solution.triangles
    }
    pub fn rgba(&self) -> &[u8] {
        &self.pixels
    }
    pub fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }
    pub fn backend(&self) -> &'static str {
        if self.warning.is_some() {
            "CPU reference"
        } else {
            "CPU mesh · Metal presentation"
        }
    }
}

fn display_list(width: u32, height: u32, pixels: ImagePixels) -> DisplayList {
    let mut list = DisplayList::default();
    list.root.items.push(Item::Image(ImageItem {
        width,
        height,
        rgba: pixels,
        dest: [0., 0., width as f32, height as f32],
    }));
    list
}

/// Admit the whole job before mesh allocation. The charge follows the image
/// through the native completion fence, readback, and any retained pick map.
pub fn render_preview(
    grid: SurfaceGrid<'_>,
    camera: SceneCamera,
    width: u32,
    height: u32,
    cancelled: impl Fn() -> bool,
) -> Result<ScenePreview, RenderError> {
    render_with(grid, None, camera, width, height, cancelled, submit)
}

/// A partial patch never stands in for the rest of the scene. Both grids
/// share the renderer admission, depth solution and completion fence.
pub fn render_refined_preview(
    overview: SurfaceGrid<'_>,
    patch: FocusPatch<'_>,
    camera: SceneCamera,
    width: u32,
    height: u32,
    cancelled: impl Fn() -> bool,
) -> Result<ScenePreview, RenderError> {
    render_with(
        overview,
        Some(patch),
        camera,
        width,
        height,
        cancelled,
        submit,
    )
}

fn submit(list: &DisplayList, width: u32, height: u32) -> Result<Vec<u8>, RenderError> {
    let _fence_slot = admission::GPU
        .try_take(1)
        .ok_or_else(|| RenderError::Gpu("Metal preview queue is busy".into()))?;
    present(list, width, height)
}

fn render_with(
    grid: SurfaceGrid<'_>,
    patch: Option<FocusPatch<'_>>,
    camera: SceneCamera,
    width: u32,
    height: u32,
    cancelled: impl Fn() -> bool,
    submit: impl FnOnce(&DisplayList, u32, u32) -> Result<Vec<u8>, RenderError>,
) -> Result<ScenePreview, RenderError> {
    if cancelled() {
        return Err(RenderError::Build("Scene preview cancelled.".into()));
    }
    let start = std::time::Instant::now();
    let _worker = admission::CPU.try_take(1).ok_or_else(|| {
        RenderError::Build("Two terrain previews already running. Retry when one completes.".into())
    })?;
    let bytes = grid
        .preview_bytes(width, height)
        .map_err(RenderError::Geometry)?;
    let retained = admission::FRAMES.try_take(bytes).ok_or_else(|| {
        RenderError::Build("Preview memory is full. Close another preview and retry.".into())
    })?;
    let control = carto_terrain::process_terrain_budget()
        .map_err(|e| RenderError::Build(e.to_string()))?
        .control()
        .with_resource_context(carto_terrain::NativeResourceContext::preview());
    let reservation = control
        .reserve_bytes(bytes)
        .map_err(|e| RenderError::Build(e.to_string()))?;
    let owner = Arc::new((reservation, retained));
    let mut reserved_bytes = bytes;
    let mut solution = if let Some(focus) = patch {
        let extra = focus.scratch_bytes(grid).map_err(RenderError::Geometry)?;
        // Discard transient planes before presentation. Only the single
        // immutable image and pick map survive in the previous-frame slot.
        let _scratch = control
            .reserve_bytes(extra)
            .map_err(|e| RenderError::Build(e.to_string()))?;
        reserved_bytes += extra;
        resolve_refined_surface(grid, focus, camera, width, height, &cancelled)
    } else {
        resolve_surface(grid, camera, width, height, &cancelled)
    }
    .map_err(RenderError::Geometry)?;
    let reference = ImagePixels::with_terrain_owner(
        std::mem::take(&mut solution.rgba),
        owner.clone(),
        TerrainQuality::Preview,
    );
    let list = display_list(width, height, reference.clone());
    if cancelled() {
        return Err(RenderError::Build("Scene preview cancelled.".into()));
    }
    let result = submit(&list, width, height);
    if cancelled() {
        return Err(RenderError::Build("Scene preview cancelled.".into()));
    }
    // A pixel altered by presentation could misrepresent the retained
    // depth/ID solution. Even alpha rounding takes the explicit fallback.
    let (pixels, warning) = match result {
        Ok(bytes) if bytes.as_slice() == &*reference => (
            ImagePixels::with_terrain_owner(bytes, owner, TerrainQuality::Preview),
            None,
        ),
        Ok(_) => (
            reference,
            Some("Metal readback differed from the reference. Showing CPU preview.".into()),
        ),
        Err(e) => (
            reference,
            Some(format!("{e}. Showing CPU preview. Retry to check Metal.")),
        ),
    };
    Ok(ScenePreview {
        solution,
        pixels,
        warning,
        reserved_bytes,
        render_micros: start.elapsed().as_micros() as u64,
        spacing_m: grid.step_m,
        focus_spacing_m: patch.map(|p| p.grid.step_m),
    })
}

#[cfg(not(any(test, feature = "offscreen")))]
fn present(_: &DisplayList, _: u32, _: u32) -> Result<Vec<u8>, RenderError> {
    Err(RenderError::Gpu(
        "Offscreen Metal is disabled in this build".into(),
    ))
}

#[cfg(any(test, feature = "offscreen"))]
fn present(list: &DisplayList, width: u32, height: u32) -> Result<Vec<u8>, RenderError> {
    use crate::metal::{MetalRenderer, offscreen::Offscreen};
    let gpu = Offscreen::system_default()
        .ok_or_else(|| RenderError::Gpu("No Metal device is available".into()))?;
    let texture = gpu.try_texture(width, height)?;
    let target = gpu.target(&texture);
    let (device, queue) = gpu.handles();
    // SAFETY: The dedicated queue and device outlive this renderer. The main
    // canvas keeps its own context, in-flight commands and picture cache.
    // One image, one submission and no cross-frame cache reuse. Keep the
    // full submission grant and fence, with a small one-shot Skia cache.
    let mut renderer = unsafe { MetalRenderer::with_cache_limit(device, queue, 4 << 20) }?;
    // The preallocated fence also drains the queue if a submission fails.
    let mut fence = gpu.completion_fence()?;
    // SAFETY: This live texture belongs to the same device and matches the
    // target dimensions. No resource owner drops before the completion fence.
    let submitted = unsafe { renderer.render(&target, list, None, crate::ViewTransform::IDENTITY) };
    fence.wait()?;
    submitted?;
    gpu.try_read_rgba(&texture)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metal::offscreen::Offscreen;

    #[test]
    fn mixed_fallback_retains_the_same_depth_and_charges_for_both_grids() {
        let grid = SurfaceGrid {
            width: 5,
            height: 5,
            west_m: 0.,
            north_m: 8.,
            step_m: 2.,
            elevations_m: &[Some(1.); 25],
            rgba: &[255; 100],
            baked: true,
        };
        let patch = FocusPatch {
            start: [0, 0],
            stride: 2,
            grid: SurfaceGrid {
                width: 7,
                height: 7,
                step_m: 1.,
                elevations_m: &[Some(1.); 49],
                rgba: &[255; 196],
                ..grid
            },
        };
        let camera = grid.fit_camera(63, 49, 25.).unwrap();
        let expected = resolve_refined_surface(grid, patch, camera, 63, 49, || false).unwrap();
        let frame = render_with(
            grid,
            Some(patch),
            camera,
            63,
            49,
            || false,
            |_, _, _| Err(RenderError::Gpu("disconnected".into())),
        )
        .unwrap();
        assert_eq!(frame.rgba(), expected.rgba);
        assert!(frame.pick(31, 24).is_some());
        assert_eq!(frame.pick(31, 24), expected.pick(31, 24));
        assert_eq!(frame.focus_spacing_m, Some(1.));
        assert_eq!(frame.spacing_m, 2.);
        assert_eq!(
            frame.reserved_bytes,
            grid.preview_bytes(63, 49).unwrap() + patch.scratch_bytes(grid).unwrap()
        );
        assert_eq!(frame.backend(), "CPU reference");
    }

    #[test]
    fn overhead_and_tilt_present_the_resolved_image_without_filling_sky() {
        let grid = SurfaceGrid {
            baked: true,
            width: 3,
            height: 2,
            west_m: 500_000.,
            north_m: 4_850_000.,
            step_m: 30.,
            elevations_m: &[Some(3.), Some(4.), Some(8.), Some(2.), Some(2.), Some(7.)],
            rgba: &[
                10, 30, 60, 255, 20, 30, 40, 255, 120, 90, 60, 255, 5, 130, 160, 255, 54, 75, 31,
                255, 214, 230, 206, 255,
            ],
        };
        for angle in [90., 25.] {
            let camera = grid.fit_camera(160, 120, angle).unwrap();
            let resolved = resolve_surface(grid, camera, 160, 120, || false).unwrap();
            let preview = render_preview(grid, camera, 160, 120, || false).unwrap();
            assert_eq!(preview.rgba(), resolved.rgba);
            let failed = render_with(
                grid,
                None,
                camera,
                160,
                120,
                || false,
                |_, _, _| Err(RenderError::Gpu("test device disconnected".into())),
            )
            .unwrap();
            assert!(
                failed
                    .warning()
                    .unwrap()
                    .contains("test device disconnected")
            );
            assert_eq!(failed.rgba(), resolved.rgba);
            let closed = std::cell::Cell::new(false);
            let late = render_with(
                grid,
                None,
                camera,
                160,
                120,
                || closed.get(),
                |_, _, _| {
                    closed.set(true);
                    Ok(resolved.rgba.clone())
                },
            );
            assert!(late.unwrap_err().to_string().contains("cancelled"));
            assert_eq!(preview.triangles(), 4);
            assert_eq!(preview.pick(0, 0), None);
            assert!(preview.pick(80, 60).is_some());
            if Offscreen::for_test("terrain scene presentation").is_some() {
                assert_eq!(preview.warning(), None);
            } else {
                assert!(preview.warning().is_some());
            }
        }
    }
}
