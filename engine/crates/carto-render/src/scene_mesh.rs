//! Bounded terrain preview. Compute and reference compilers both produce an
//! image and its matching physical pick map before presentation through the IR.
//! No map cache entry, page or final-quality raster is constructed here.
mod admission;
#[cfg(any(test, feature = "offscreen"))]
mod compute;
use crate::RenderError;
use carto_core::scene_mesh::features::FeatureOverlay;
pub use carto_core::scene_mesh::{FocusPatch, SceneCamera, SceneHit, SurfaceGrid};
use carto_core::{
    Bbox,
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
    /// Frame and successful solver budget. Excludes presentation cache,
    /// submission reservations, discarded attempts and opaque driver memory.
    pub reserved_bytes: u64,
    /// Mesh solve through the final image, including any offscreen readback.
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
    pub fn width(&self) -> u32 {
        self.solution.dimensions()[0]
    }
    pub fn height(&self) -> u32 {
        self.solution.dimensions()[1]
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
        if self.focus_spacing_m.is_some() {
            "CPU reference · mixed resolution"
        } else if self.warning.is_some() {
            "CPU reference"
        } else {
            "Metal compute"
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

/// A single, pixel-aligned IR image can be handed to Studio as-is after
/// compute completion. Check the entire remaining list against the default
/// so a future group effect, clip or transform cannot be silently skipped.
/// The general renderer reads back premultiplied RGBA. Only take the direct
/// path when those bytes equal straight alpha, including transparent sky.
fn present_preview(
    mut list: DisplayList,
    width: u32,
    height: u32,
    resolved: &ImagePixels,
    render: impl FnOnce(&DisplayList, u32, u32) -> Result<Vec<u8>, RenderError>,
) -> Result<ImagePixels, RenderError> {
    let items = std::mem::take(&mut list.root.items);
    if let [Item::Image(image)] = items.as_slice()
        && list == DisplayList::default()
        && width > 0
        && height > 0
        && (image.width, image.height) == (width, height)
        && image.dest == [0., 0., width as f32, height as f32]
        && image.rgba.cache_identity() == resolved.cache_identity()
        && (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            == Some(image.rgba.len())
        && image
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .all(|p| p[3] == 255 || *p == [0; 4])
    {
        // The IR owns the same immutable bytes and terrain reservation as
        // the pick solution. There is no extra texture or submission here.
        return Ok(image.rgba.clone());
    }
    list.root.items = items;
    let presented = render(&list, width, height)?;
    if presented.as_slice() != resolved.as_ref() {
        return Err(RenderError::Gpu(
            "Metal presentation changed the resolved pixels".into(),
        ));
    }
    Ok(resolved.clone())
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
    render_preview_features(grid, camera, width, height, &[], None, cancelled)
}

pub fn render_preview_features(
    grid: SurfaceGrid<'_>,
    camera: SceneCamera,
    width: u32,
    height: u32,
    features: &[FeatureOverlay],
    crop: Option<Bbox>,
    cancelled: impl Fn() -> bool,
) -> Result<ScenePreview, RenderError> {
    render_with(
        grid,
        camera,
        [width, height],
        features,
        crop,
        cancelled,
        |grid, stop| {
            #[cfg(any(test, feature = "offscreen"))]
            {
                compute::solve(grid, camera, width, height, stop)
            }
            #[cfg(not(any(test, feature = "offscreen")))]
            {
                let _ = (grid, stop);
                Err(RenderError::Gpu(
                    "Offscreen Metal is disabled in this build".into(),
                ))
            }
        },
    )
}

fn reserve(bytes: u64) -> Result<carto_terrain::TerrainMemoryReservation, RenderError> {
    carto_terrain::process_terrain_budget()
        .and_then(|budget| {
            budget
                .control()
                .with_resource_context(carto_terrain::NativeResourceContext::preview())
                .reserve_bytes(bytes)
        })
        .map_err(|e| RenderError::Build(e.to_string()))
}

struct PreviewBudget {
    _worker: admission::Permit<'static>,
    _working: carto_terrain::TerrainMemoryReservation,
    owner: Arc<dyn Send + Sync>,
    bytes: u64,
}

fn admit(grid: SurfaceGrid<'_>, width: u32, height: u32) -> Result<PreviewBudget, RenderError> {
    let worker = admission::CPU.try_take(1).ok_or_else(|| {
        RenderError::Build("Two terrain previews already running. Retry when one completes.".into())
    })?;
    let bytes = grid
        .preview_bytes(width, height)
        .map_err(RenderError::Geometry)?;
    let retained = admission::FRAMES.try_take(bytes).ok_or_else(|| {
        RenderError::Build("Preview memory is full. Close another preview and retry.".into())
    })?;
    // Keep the pick map (12), RGBA (4) and two bridge copies (8) per
    // pixel with the frame. The other 24 bytes cover transient work such
    // as the GPU hit/colour buffers (12) and texture/readback (8) which
    // must never stay pinned by a previously displayed frame.
    let transient = u64::from(width * height) * 24;
    Ok(PreviewBudget {
        _worker: worker,
        _working: reserve(transient)?,
        owner: Arc::new((reserve(bytes - transient)?, retained)),
        bytes,
    })
}

fn check_stop(cancelled: &dyn Fn() -> bool) -> Result<(), RenderError> {
    if cancelled() {
        return Err(RenderError::Build("Scene preview cancelled.".into()));
    }
    Ok(())
}

/// The compute kernel indexes one regular lattice. Resolve the stitched
/// topology on CPU with its own frame-wide depth and colour solution. Both
/// levels already carry the same saved-view crop. Point and route overlays
/// require uniform terrain interpolation and use render_preview_features.
pub fn render_refined_preview(
    overview: SurfaceGrid<'_>,
    patch: FocusPatch<'_>,
    camera: SceneCamera,
    width: u32,
    height: u32,
    cancelled: impl Fn() -> bool,
) -> Result<ScenePreview, RenderError> {
    check_stop(&cancelled)?;
    let start = std::time::Instant::now();
    let budget = admit(overview, width, height)?;
    let extra = patch
        .scratch_bytes(overview)
        .map_err(RenderError::Geometry)?;
    let mut solution = {
        let _scratch = reserve(extra)?;
        resolve_refined_surface(overview, patch, camera, width, height, &cancelled)
            .map_err(RenderError::Geometry)?
    };
    let reference = ImagePixels::with_terrain_owner(
        std::mem::take(&mut solution.rgba),
        budget.owner.clone(),
        TerrainQuality::Preview,
    );
    check_stop(&cancelled)?;
    let list = display_list(width, height, reference.clone());
    let result = present_preview(list, width, height, &reference, |list, w, h| {
        let _slot = admission::GPU
            .try_take(1)
            .ok_or_else(|| RenderError::Gpu("Metal preview queue is busy".into()))?;
        present(list, w, h)
    });
    check_stop(&cancelled)?;
    // A failed presentation can still show the exact CPU solution. Never
    // substitute a fresh uniform render that omits the patch or overview.
    let (pixels, warning) = match result {
        Ok(pixels) => (pixels, None),
        Err(error) => (
            reference,
            Some(format!("{error}. Showing the CPU reference.")),
        ),
    };
    Ok(ScenePreview {
        solution,
        pixels,
        warning,
        reserved_bytes: budget.bytes + extra,
        render_micros: start.elapsed().as_micros() as u64,
        spacing_m: overview.step_m,
        focus_spacing_m: Some(patch.grid.step_m),
    })
}

fn render_with(
    grid: SurfaceGrid<'_>,
    camera: SceneCamera,
    [width, height]: [u32; 2],
    features: &[FeatureOverlay],
    crop: Option<Bbox>,
    cancelled: impl Fn() -> bool,
    solve: impl FnOnce(SurfaceGrid<'_>, &dyn Fn() -> bool) -> Result<ResolvedSurface, RenderError>,
) -> Result<ScenePreview, RenderError> {
    let check = || check_stop(&cancelled);
    check()?;
    let start = std::time::Instant::now();
    let budget = admit(grid, width, height)?;
    let bytes = budget.bytes;
    camera.validate().map_err(RenderError::Geometry)?;
    let draped;
    let grid = if features.is_empty() {
        grid
    } else {
        draped = grid
            .drape_areas(features, &cancelled)
            .map_err(RenderError::Geometry)?;
        SurfaceGrid {
            rgba: &draped,
            ..grid
        }
    };
    // Only one outstanding command stream. Charge transient buffers separately
    // so a displayed pick map does not pin bins or GPU scratch for the next view.
    // The compact face lists and their upload occupy at most 13 MiB.
    // Allow for offsets, allocation rounding and per-vertex data as well.
    let scratch = (16 << 20) + u64::from(grid.width * grid.height) * 128;
    let finish = |mut solution: ResolvedSurface| {
        check()?;
        solution
            .draw_features(grid, features, crop, &cancelled)
            .map_err(RenderError::Geometry)?;
        let pixels = ImagePixels::with_terrain_owner(
            std::mem::take(&mut solution.rgba),
            budget.owner.clone(),
            TerrainQuality::Preview,
        );
        check()?;
        Ok::<_, RenderError>((solution, pixels))
    };
    let attempt = || {
        let _slot = admission::GPU
            .try_take(1)
            .ok_or_else(|| RenderError::Gpu("Metal preview queue is busy".into()))?;
        let solution = {
            let _scratch = reserve(scratch)?;
            solve(grid, &cancelled)?
        };
        let (solution, pixels) = finish(solution)?;
        let list = display_list(width, height, pixels.clone());
        let pixels = present_preview(list, width, height, &pixels, present)?;
        check()?;
        Ok::<_, RenderError>((solution, pixels))
    };
    let (solution, pixels, warning, reserved_bytes) = match attempt() {
        Ok((solution, pixels)) => (solution, pixels, None, bytes + scratch),
        Err(error) => {
            // Discard the entire failed frame, including any GPU pick map.
            // Stop must never start a fresh CPU compute.
            check()?;
            let reference = resolve_surface(grid, camera, width, height, &cancelled)
                .map_err(RenderError::Geometry)?;
            let (solution, pixels) = finish(reference)?;
            (
                solution,
                pixels,
                Some(format!(
                    "{error}. Showing CPU reference. Retry to check Metal."
                )),
                bytes,
            )
        }
    };
    Ok(ScenePreview {
        solution,
        pixels,
        warning,
        reserved_bytes,
        render_micros: start.elapsed().as_micros() as u64,
        spacing_m: grid.step_m,
        focus_spacing_m: None,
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

    // These tests exercise the public, nonblocking one-slot queue.
    // A competing test would exercise the busy fallback instead of the
    // chosen device failure or numerical edge case.
    static PREVIEW_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn identity_image_keeps_its_owner_and_needs_no_second_submission() {
        let owner = Arc::new(());
        let weak = Arc::downgrade(&owner);
        let pixels = ImagePixels::with_terrain_owner(
            vec![15, 29, 44, 255, 0, 0, 0, 0],
            owner,
            TerrainQuality::Preview,
        );
        let list = display_list(2, 1, pixels.clone());
        let shown =
            present_preview(list, 2, 1, &pixels, |_, _, _| panic!("extra submission")).unwrap();
        assert_eq!(shown.cache_identity(), pixels.cache_identity());
        drop(pixels);
        assert!(weak.upgrade().is_some());
        drop(shown);
        assert!(weak.upgrade().is_none());
    }

    #[test]
    fn nonidentity_or_ambiguous_alpha_still_uses_checked_readback() {
        use carto_core::display_list::{BlendMode, Effect, Group, Mask};
        let pixels = ImagePixels::from(vec![0, 31, 52, 255]);
        let original = display_list(1, 1, pixels.clone());
        let general = |list: DisplayList, resolved: &ImagePixels| {
            let saved = list.clone();
            let result = present_preview(list, 1, 1, resolved, |received, w, h| {
                assert_eq!((w, h), (1, 1));
                assert_eq!(received, &saved);
                Err(RenderError::Gpu("device lost".into()))
            });
            assert!(result.unwrap_err().to_string().contains("device lost"));
        };
        let edits: [fn(&mut Group); 6] = [
            |g| g.opacity = 0.5,
            |g| g.transform[4] = 1.,
            |g| g.blend = BlendMode::Multiply,
            |g| g.mask = Some(Mask::default()),
            |g| g.effects.push(Effect::Blur { sigma: 1. }),
            |g| g.items.push(g.items[0].clone()),
        ];
        for edit in edits {
            let mut list = original.clone();
            edit(&mut list.root);
            general(list, &pixels);
        }
        let mut moved = original.clone();
        let Item::Image(image) = &mut moved.root.items[0] else {
            unreachable!()
        };
        image.dest[0] = 1.;
        general(moved.clone(), &pixels);
        general(display_list(2, 1, pixels.clone()), &pixels);
        general(original, &ImagePixels::from(pixels.to_vec()));
        for rgba in [vec![1, 2, 3], vec![1, 2, 3, 0], vec![1, 2, 3, 127]] {
            let partial = ImagePixels::from(rgba);
            general(display_list(1, 1, partial.clone()), &partial);
        }
        let mismatch = present_preview(moved, 1, 1, &pixels, |_, _, _| Ok(vec![0; 4]));
        assert!(
            mismatch
                .unwrap_err()
                .to_string()
                .contains("changed the resolved pixels")
        );
    }

    #[test]
    fn mixed_preview_retains_the_same_depth_and_charges_for_both_grids() {
        let _guard = PREVIEW_TEST.lock().unwrap_or_else(|e| e.into_inner());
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
        // A direct IR frame does not need a device stream. Non-binary alpha
        // still requests one and falls back to the same mixed CPU solution.
        let _busy = admission::GPU.try_take(1).unwrap();
        let frame = render_refined_preview(grid, patch, camera, 63, 49, || false).unwrap();
        assert_eq!(frame.rgba(), expected.rgba);
        assert!(frame.pick(31, 24).is_some());
        assert_eq!(frame.pick(31, 24), expected.pick(31, 24));
        assert_eq!(frame.focus_spacing_m, Some(1.));
        assert_eq!(frame.spacing_m, 2.);
        assert_eq!(
            frame.reserved_bytes,
            grid.preview_bytes(63, 49).unwrap() + patch.scratch_bytes(grid).unwrap()
        );
        assert_eq!(frame.backend(), "CPU reference · mixed resolution");
        assert_eq!(frame.warning(), None);
        let mut translucent = patch;
        translucent.grid.rgba = &[127; 196];
        let expected =
            resolve_refined_surface(grid, translucent, camera, 63, 49, || false).unwrap();
        let fallback = render_refined_preview(grid, translucent, camera, 63, 49, || false).unwrap();
        assert!(fallback.warning().unwrap().contains("queue is busy"));
        assert_eq!(fallback.backend(), "CPU reference · mixed resolution");
        assert_eq!(fallback.rgba(), expected.rgba);
        assert_eq!(fallback.pick(31, 24), expected.pick(31, 24));
    }

    #[test]
    fn overhead_and_tilt_present_the_resolved_image_without_filling_sky() {
        let _guard = PREVIEW_TEST.lock().unwrap_or_else(|e| e.into_inner());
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
            // Float interpolation can round a colour one level differently.
            assert_eq!(preview.rgba().len(), resolved.rgba.len());
            for (i, (&got, &expected)) in preview.rgba().iter().zip(&resolved.rgba).enumerate() {
                assert!(
                    got.abs_diff(expected) <= u8::from(i % 4 != 3),
                    "channel {i}: {got} vs {expected}"
                );
            }
            let failed = render_with(
                grid,
                camera,
                [160, 120],
                &[],
                None,
                || false,
                |_, _| Err(RenderError::Gpu("test device disconnected".into())),
            )
            .unwrap();
            assert!(
                failed
                    .warning()
                    .unwrap()
                    .contains("test device disconnected")
            );
            assert_eq!(failed.backend(), "CPU reference");
            assert_eq!(failed.rgba(), resolved.rgba);
            assert_eq!(failed.pick(80, 60), resolved.pick(80, 60));
            let closed = std::cell::Cell::new(false);
            let late = render_with(
                grid,
                camera,
                [160, 120],
                &[],
                None,
                || closed.get(),
                |_, _| {
                    closed.set(true);
                    Err(RenderError::Gpu("interrupted".into()))
                },
            );
            assert!(late.unwrap_err().to_string().contains("cancelled"));
            assert_eq!(preview.triangles(), 4);
            assert_eq!(preview.pick(0, 0), None);
            assert!(preview.pick(80, 60).is_some());
            if Offscreen::for_test("terrain scene presentation").is_some() {
                assert_eq!(preview.warning(), None);
                assert_eq!(preview.backend(), "Metal compute");
                // Compare the direct result to a real, fenced offscreen draw
                // in tests, without paying for this check in every orbit.
                let list = display_list(160, 120, preview.pixels.clone());
                assert_eq!(present(&list, 160, 120).unwrap(), preview.rgba());
            } else {
                assert!(preview.warning().is_some());
            }
        }
    }

    #[test]
    fn grazing_face_never_returns_an_unreliable_finite_pick() {
        let _guard = PREVIEW_TEST.lock().unwrap_or_else(|e| e.into_inner());
        if Offscreen::for_test("grazing scene picks").is_none() {
            return;
        }
        for (height, target_h_m) in [
            (140.1312f32, 49.39072387360156),
            (140.1313, 49.390761257634765),
        ] {
            let grid = SurfaceGrid {
                width: 2,
                height: 2,
                west_m: 0.,
                north_m: 0.,
                step_m: 240.,
                elevations_m: &[Some(0.), Some(0.), Some(height), Some(height)],
                rgba: &[255; 16],
                baked: true,
            };
            let camera = SceneCamera {
                target_e_m: 167.75042640311023,
                target_n_m: -83.81193280526499,
                target_h_m,
                pivot_m: 0.,
                exaggeration: 1.,
                width_m: 600.,
                heading_deg: 37.,
                depression_deg: 25.,
            };
            let cpu = resolve_surface(grid, camera, 960, 640, || false).unwrap();
            let reference = cpu.pick(480, 320).unwrap();
            let device = render_preview(grid, camera, 960, 640, || false).unwrap();
            let hit = device.pick(480, 320).unwrap();
            assert_eq!(hit.triangle_id, reference.triangle_id);
            assert!(
                (hit.depth_m - reference.depth_m).abs() < 0.01,
                "{hit:?} vs {reference:?}"
            );
            if let Some(warning) = device.warning() {
                assert!(warning.contains("depth precision"), "{warning}");
            }
        }
    }

    #[test]
    fn compute_matches_the_physical_pick_map_on_ridges_and_voids() {
        if Offscreen::for_test("terrain compute parity").is_none() {
            return;
        }
        // A foreground wall obscures the back slope at low depression.
        // Use an off-centre target so no sample sits on a shared edge.
        let mut heights = [Some(25.0); 35];
        heights[1] = None;
        heights[18] = None;
        for (col, z) in heights[21..28].iter_mut().enumerate() {
            *z = Some(80. + col as f32 * 7.);
        }
        let colors: Vec<u8> = (0..35u8)
            .flat_map(|i| [i * 7, i * 3, 210 - i, 255])
            .collect();
        let grid = SurfaceGrid {
            width: 7,
            height: 5,
            west_m: 500_000.,
            north_m: 4_834_000.,
            step_m: 30.,
            elevations_m: &heights,
            rgba: &colors,
            baked: true,
        };
        let (w, h) = (239, 157);
        for (pitch, heading) in [(10., 7.), (25., 279.), (90., 0.)] {
            let camera = SceneCamera {
                target_e_m: 500_094.26,
                target_n_m: 4_833_941.7,
                target_h_m: 43.,
                pivot_m: 3005.,
                exaggeration: 1.2,
                width_m: 346.7,
                heading_deg: heading,
                depression_deg: pitch,
            };
            let reference = resolve_surface(grid, camera, w, h, || false).unwrap();
            let device = compute::solve(grid, camera, w, h, &|| false).unwrap();
            assert_eq!(reference.triangles, device.triangles);
            let mut covered = 0;
            for y in 0..h {
                for x in 0..w {
                    let cpu = reference.pick(x, y);
                    let metal = device.pick(x, y);
                    assert_eq!(
                        metal.map(|p| p.triangle_id),
                        cpu.map(|p| p.triangle_id),
                        "visibility at {x},{y} pitch {pitch}"
                    );
                    if let (Some(a), Some(b)) = (cpu, metal) {
                        covered += 1;
                        assert!((a.depth_m - b.depth_m).abs() < 0.01);
                        assert!((a.height_m - b.height_m).abs() < 0.01);
                        assert!((a.east_m - b.east_m).hypot(a.north_m - b.north_m) < 0.01);
                    }
                }
            }
            assert!(covered > 0 && covered < w * h);
            for (i, (&got, &wanted)) in device.rgba.iter().zip(&reference.rgba).enumerate() {
                assert!(
                    got.abs_diff(wanted) <= u8::from(i % 4 != 3),
                    "colour at {i} pitch {pitch}"
                );
            }
        }
    }
}
