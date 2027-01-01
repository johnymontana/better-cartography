//! Skia's Metal (Ganesh) backend: draws a display list straight into a Metal
//! texture, normally the current drawable of the app's `MTKView`.
//!
//! The Metal objects come from the app as raw Objective-C pointers
//! (`id<MTLDevice>`, `id<MTLCommandQueue>`, `id<MTLTexture>`). A
//! [`MetalRenderer`] wraps one device and queue in a Skia GPU context, which
//! is expensive to create (it compiles pipelines on first use), so the
//! process keeps one shared renderer ([`with_shared_renderer`]) for as long as
//! the app passes the same device and queue. Each frame wraps the texture as a
//! surface with 4× MSAA (Skia resolves its multisampled target into the
//! texture), draws through the same code as the CPU raster backend, or
//! replays the scene's cached pictures (`crate::picture`) when the caller
//! gives their keys, and submits the GPU work to the queue; the caller then
//! presents the drawable with a command buffer from that queue, which orders
//! it after the drawing.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use carto_core::display_list::DisplayList;
use carto_core::style::Color;
use skia_safe::ColorType;
use skia_safe::gpu::{self, DirectContext, SurfaceOrigin, mtl};
use skia_safe::{ConditionallySend, Sendable};

use crate::RenderError;
use crate::picture::{self, PictureKeys};
use crate::raster;
use crate::scene::ViewTransform;

#[cfg(any(test, feature = "offscreen"))]
pub mod offscreen;
mod submission;
pub use submission::TerrainSubmissionStats;

/// App-owned reservations for terrain uploads and in-flight canvas work. This
/// is workload admission, not a measurement of opaque native/driver memory.
pub fn terrain_submission_stats() -> TerrainSubmissionStats {
    submission::stats()
}

/// A raw Objective-C object pointer, as Skia takes it.
pub type Handle = *const c_void;

/// Where a frame goes: a texture of `device`, drawn by work submitted to
/// `queue`. The texture must be `width`×`height` pixels, `BGRA8Unorm`, usable
/// as a render target and not framebuffer-only (it is wrapped as a texture,
/// and blend modes read it back).
#[derive(Debug, Clone, Copy)]
pub struct MetalTarget {
    pub device: Handle,
    pub queue: Handle,
    pub texture: Handle,
    pub width: u32,
    pub height: u32,
}

/// A Skia GPU context on one Metal device and command queue.
pub struct MetalRenderer {
    /// Retains the device and queue for the renderer's lifetime, so their
    /// addresses below stay unique, and recreates the context if it is lost.
    backend: mtl::BackendContext,
    device: usize,
    queue: usize,
    /// `Sendable` only accepts a context nothing else references, which is
    /// what makes moving the renderer between threads (behind a lock) sound.
    /// It is taken out for the duration of a frame and put back afterwards.
    context: Option<Sendable<DirectContext>>,
    contexts_created: u32,
    /// Unique per renderer created in this process.
    id: u64,
    // Reserved lazily before the first terrain upload; retained at least as long
    // as the native context and its soft cache. In-flight work has separate
    // completion-owned reservations in the same process ledger.
    terrain_cache: Option<carto_terrain::TerrainMemoryReservation>,
    cache_allowance: usize,
}

/// Renderers created so far, for [`MetalRenderer::id`].
static RENDERERS_CREATED: AtomicU64 = AtomicU64::new(0);

impl std::fmt::Debug for MetalRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MetalRenderer")
            .field("id", &self.id)
            .field("device", &format_args!("{:#x}", self.device))
            .field("queue", &format_args!("{:#x}", self.queue))
            .field("contexts_created", &self.contexts_created)
            .finish()
    }
}

impl MetalRenderer {
    /// # Safety
    ///
    /// `device` and `queue` must be live `id<MTLDevice>` and
    /// `id<MTLCommandQueue>` pointers, the queue created by the device. Both
    /// are retained until the renderer is dropped.
    pub unsafe fn new(device: Handle, queue: Handle) -> Result<Self, RenderError> {
        // The canvas uses the process allowance. A preview may request less.
        // SAFETY: forwarded from the caller.
        unsafe { Self::with_cache_limit(device, queue, usize::MAX) }
    }

    /// # Safety
    /// The same live device and queue contract as [Self::new].
    pub(crate) unsafe fn with_cache_limit(
        device: Handle,
        queue: Handle,
        cache_allowance: usize,
    ) -> Result<Self, RenderError> {
        carto_terrain::mark_native_runtime_started();
        if device.is_null() || queue.is_null() {
            return Err(RenderError::Gpu("null Metal device or queue".into()));
        }
        // SAFETY: the caller guarantees live device and queue pointers.
        let backend = unsafe { mtl::BackendContext::new(device, queue) };
        let mut renderer = MetalRenderer {
            backend,
            device: device.addr(),
            queue: queue.addr(),
            context: None,
            contexts_created: 0,
            id: RENDERERS_CREATED.fetch_add(1, Ordering::Relaxed) + 1,
            terrain_cache: None,
            cache_allowance: cache_allowance
                .min(carto_terrain::process_resources().skia_gpu_cache_bytes as usize),
        };
        // Create the context now so a bad device fails here, not mid-frame.
        let context = renderer.take_context()?;
        renderer.put_context(context);
        Ok(renderer)
    }

    /// Whether this renderer draws with `device` and `queue`.
    pub fn uses(&self, device: Handle, queue: Handle) -> bool {
        self.device == device.addr() && self.queue == queue.addr()
    }

    /// How many Skia contexts this renderer has created: 1 unless the GPU
    /// context was lost and rebuilt. For tests and diagnostics.
    pub fn contexts_created(&self) -> u32 {
        self.contexts_created
    }

    /// Identifies this renderer among all created in the process (from 1), so
    /// callers can tell a reused renderer from a new one. For tests and
    /// diagnostics.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Clear `target` to `background` and draw `dl` into it, mapping display
    /// list coordinates to texture pixels with `transform`. The GPU work is
    /// submitted to the queue but not waited for.
    ///
    /// # Safety
    ///
    /// `target.texture` must be a live `id<MTLTexture>` of this renderer's
    /// device, matching the rest of [`MetalTarget`]'s description.
    pub unsafe fn render(
        &mut self,
        target: &MetalTarget,
        dl: &DisplayList,
        background: Option<Color>,
        transform: ViewTransform,
    ) -> Result<(), RenderError> {
        // SAFETY: forwarded from the caller.
        unsafe { self.render_scene(target, dl, None, background, transform) }
    }

    /// [`render`](Self::render), drawing `dl` from pictures cached under
    /// `pictures` when given (`crate::picture`): recorded on first use and
    /// replayed by every later frame of the same scene, which is what keeps
    /// the canvas fast while a gesture moves a large scene.
    ///
    /// # Safety
    ///
    /// As for [`render`](Self::render).
    pub unsafe fn render_scene(
        &mut self,
        target: &MetalTarget,
        dl: &DisplayList,
        pictures: Option<&PictureKeys>,
        background: Option<Color>,
        transform: ViewTransform,
    ) -> Result<(), RenderError> {
        if !self.uses(target.device, target.queue) {
            return Err(RenderError::Gpu(
                "the target belongs to another Metal device or queue".into(),
            ));
        }
        if target.texture.is_null() || target.width == 0 || target.height == 0 {
            return Err(RenderError::Surface(target.width, target.height));
        }
        if self.terrain_cache.is_none()
            && (submission::uses_terrain(dl) || carto_terrain::native_resources_installed())
        {
            self.terrain_cache = Some(
                carto_terrain::process_terrain_budget()
                    .and_then(|budget| {
                        budget
                            .control()
                            .with_resource_context(carto_terrain::NativeResourceContext::preview())
                            .reserve_bytes(self.cache_allowance as u64)
                    })
                    .map_err(submission::resource_error)?,
            );
        }
        let mut context = self.take_context()?;
        // SAFETY: the caller guarantees the texture.
        let result =
            unsafe { draw_into(&mut context, target, dl, pictures, background, transform) };
        self.put_context(context);
        result
    }

    fn take_context(&mut self) -> Result<DirectContext, RenderError> {
        if let Some(mut context) = self.context.take().map(Sendable::into_inner)
            && !context.abandoned()
        {
            return Ok(context);
        }
        let mut context = gpu::direct_contexts::make_metal(&self.backend, None)
            .ok_or_else(|| RenderError::Gpu("could not create a Metal context".into()))?;
        // Pinned/in-flight resources may exceed this soft cache limit. Their
        // app-owned workload allowance is retained through native completion.
        context.set_resource_cache_limit(self.cache_allowance);
        self.contexts_created += 1;
        Ok(context)
    }

    fn poll_completed_work(&mut self) {
        if let Some(mut context) = self.context.take().map(Sendable::into_inner) {
            context.check_async_work_completion();
            self.put_context(context);
        }
    }

    fn put_context(&mut self, context: DirectContext) {
        // Every surface of the frame is gone, so this is the only reference;
        // if something still held one, drop ours and build a new context on
        // the next frame rather than share it across threads.
        self.context = context.wrap_send().ok();
    }
}

/// # Safety
///
/// See [`MetalRenderer::render`].
unsafe fn draw_into(
    context: &mut DirectContext,
    target: &MetalTarget,
    dl: &DisplayList,
    pictures: Option<&PictureKeys>,
    background: Option<Color>,
    transform: ViewTransform,
) -> Result<(), RenderError> {
    context.check_async_work_completion();
    let (width, height) = (target.width as i32, target.height as i32);
    // SAFETY: the caller guarantees a live texture; Skia retains it while the
    // surface (and then its command buffer) uses it.
    let info = unsafe { mtl::TextureInfo::new(target.texture) };
    // SAFETY: as above; the texture is valid for its size.
    let texture = unsafe {
        gpu::backend_textures::make_mtl((width, height), gpu::Mipmapped::No, &info, "canvas")
    };
    // Multisampled: without MSAA Ganesh rasterizes the masks of large
    // anti-aliased paths (a coastline, a country) on the CPU on every frame;
    // with it, it tessellates them on the GPU. Skia renders into a
    // multisampled texture of its own and resolves it into `target`.
    let max_samples =
        if context.max_surface_sample_count_for_color_type(ColorType::BGRA8888) >= MSAA {
            MSAA
        } else {
            1
        };
    let (lease, samples) = submission::reserve(dl, target.width, target.height, max_samples)?;
    let mut surface = gpu::surfaces::wrap_backend_texture(
        context,
        &texture,
        SurfaceOrigin::TopLeft,
        samples,
        ColorType::BGRA8888,
        None,
        None,
    )
    .ok_or(RenderError::Surface(target.width, target.height))?;
    let canvas = surface.canvas();
    canvas.translate((transform.translate[0] as f32, transform.translate[1] as f32));
    canvas.scale((transform.scale as f32, transform.scale as f32));
    match pictures.and_then(|keys| picture::scene_picture(dl, keys)) {
        Some(picture) => {
            canvas.clear(raster::sk_color(background.unwrap_or(Color::TRANSPARENT)));
            raster::with_matte(canvas, &dl.root, background, || {
                canvas.draw_picture(&picture, None, None);
            });
        }
        None => raster::draw(canvas, dl, background),
    }
    if let Some(lease) = lease {
        // Resolve this wrapped MSAA surface into the caller's texture before
        // the context-wide tracking flush. A context flush alone does not
        // request the surface resolve, leaving the drawable unchanged.
        // This flush has no callback, so early surface-return paths cannot
        // lose ownership of the submission lease.
        context.flush_surface(&mut surface);
        // Only context-wide flush unconditionally adopts finishedProc. A
        // surface/image overload can return early without taking ownership.
        let info = lease.transfer_to_flush();
        context.flush(&info);
        // No manual release after transfer, including failed submit: the
        // native callback (or context teardown) now owns the reservation.
        if !context.submit(gpu::SyncCpu::No) {
            return Err(RenderError::Gpu(
                "terrain canvas GPU submission failed".into(),
            ));
        }
    } else {
        context.flush_and_submit_surface(&mut surface, None);
    }
    Ok(())
}

/// Samples per pixel of the canvas.
const MSAA: usize = 4;

/// The process-wide renderer. One context serves every window: they all draw
/// on the main thread with the app's one device and queue.
static SHARED: Mutex<Option<MetalRenderer>> = Mutex::new(None);

/// Let Skia deliver completion callbacks even if entering a preview or an
/// export sheet stopped the canvas drawing. Never wait on a frame, create a
/// context, release a lease ourselves or change the process budget.
pub fn poll_completed_canvas_work() {
    if let Ok(mut shared) = SHARED.try_lock()
        && let Some(renderer) = shared.as_mut()
    {
        renderer.poll_completed_work();
    }
}

/// Run `f` with the shared renderer for `device` and `queue`, creating it on
/// first use and replacing it when the app passes a different device or queue.
///
/// # Safety
///
/// As for [`MetalRenderer::new`].
pub unsafe fn with_shared_renderer<R>(
    device: Handle,
    queue: Handle,
    f: impl FnOnce(&mut MetalRenderer) -> Result<R, RenderError>,
) -> Result<R, RenderError> {
    let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
    let renderer = match &mut *shared {
        Some(r) if r.uses(device, queue) => r,
        slot => {
            // Release the old context before creating its replacement.
            *slot = None;
            // SAFETY: forwarded from the caller.
            slot.insert(unsafe { MetalRenderer::new(device, queue)? })
        }
    };
    f(renderer)
}

#[cfg(test)]
mod tests {
    use super::offscreen::Offscreen;
    use super::*;
    use crate::raster::{render_rgba, samples};
    use carto_core::display_list::{Group, Item, Path, PathItem, Stroke};
    use objc2::rc::Retained;

    fn pixel(buf: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * width + x) * 4) as usize;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    fn square_scene() -> DisplayList {
        let mut root = Group::default();
        root.push(Item::Path(PathItem {
            path: Path::polygon(&[[8.0, 8.0], [56.0, 8.0], [56.0, 56.0], [8.0, 56.0]]),
            fill: Some(Color::rgb(255, 0, 0).into()),
            stroke: Some(Stroke::new(Color::rgb(0, 0, 255), 4.0)),
            feature: None,
        }));
        DisplayList {
            root,
            ..Default::default()
        }
    }

    // Without a GPU each test reports itself skipped and returns early (see
    // `Offscreen::for_test`).

    #[test]
    fn metal_matches_the_cpu_raster() {
        let Some(gpu) = Offscreen::for_test("metal_matches_the_cpu_raster") else {
            return;
        };
        let dl = square_scene();
        let tex = gpu.texture(64, 64);
        let t = gpu.target(&tex);
        let mut renderer = unsafe { MetalRenderer::new(t.device, t.queue) }.unwrap();
        unsafe { renderer.render(&t, &dl, Some(Color::WHITE), ViewTransform::IDENTITY) }.unwrap();
        let on_gpu = gpu.read_rgba(&tex);
        let on_cpu = render_rgba(&dl, 64, 64, Some(Color::WHITE)).unwrap();

        assert_eq!(
            pixel(&on_gpu, 64, 32, 32),
            [255, 0, 0, 255],
            "center is the fill"
        );
        assert_eq!(
            pixel(&on_gpu, 64, 8, 32),
            [0, 0, 255, 255],
            "edge is the stroke"
        );
        assert_eq!(
            pixel(&on_gpu, 64, 2, 2),
            [255, 255, 255, 255],
            "outside is background"
        );
        // The GPU and CPU rasterizers anti-alias edges slightly differently;
        // everything else must agree.
        let differing = on_gpu
            .chunks_exact(4)
            .zip(on_cpu.chunks_exact(4))
            .filter(|(g, c)| g.iter().zip(c.iter()).any(|(a, b)| a.abs_diff(*b) > 8))
            .count();
        assert!(
            differing <= 64 * 64 / 50,
            "{differing} of {} pixels differ from the CPU raster",
            64 * 64
        );
    }

    /// The canvas draws text through the same code as the CPU raster: halo
    /// and glyphs along a path come out alike, up to anti-aliasing.
    #[test]
    fn metal_draws_curved_haloed_text_like_the_cpu_raster() {
        let Some(gpu) = Offscreen::for_test("metal_draws_curved_haloed_text_like_the_cpu_raster")
        else {
            return;
        };
        let grey = Color::rgb(128, 128, 128);
        let dl = samples::scene([samples::sea_on_arc([150.0, 150.0], 120.0)]);
        let tex = gpu.texture(300, 180);
        let t = gpu.target(&tex);
        let mut renderer = unsafe { MetalRenderer::new(t.device, t.queue) }.unwrap();
        unsafe { renderer.render(&t, &dl, Some(grey), ViewTransform::IDENTITY) }.unwrap();
        let on_gpu = gpu.read_rgba(&tex);
        let on_cpu = render_rgba(&dl, 300, 180, Some(grey)).unwrap();

        let count = |buf: &[u8], keep: fn(u8) -> bool| {
            buf.chunks_exact(4).filter(|p| keep(p[0])).count() as f32
        };
        for (what, keep) in [
            ("glyph", (|v| v < 64) as fn(u8) -> bool),
            ("halo", |v| v > 230),
        ] {
            let (g, c) = (count(&on_gpu, keep), count(&on_cpu, keep));
            assert!(c > 300.0, "{c} {what} pixels on the CPU");
            assert!(
                (g - c).abs() <= 0.1 * c,
                "{g} {what} pixels on the GPU, {c} on the CPU"
            );
        }
    }

    #[test]
    fn transform_moves_and_scales_the_vectors() {
        let Some(gpu) = Offscreen::for_test("transform_moves_and_scales_the_vectors") else {
            return;
        };
        let dl = square_scene();
        let tex = gpu.texture(128, 128);
        let t = gpu.target(&tex);
        let mut renderer = unsafe { MetalRenderer::new(t.device, t.queue) }.unwrap();
        // The 8..56 square, doubled and moved up/left by 16: 0..96.
        let transform = ViewTransform {
            scale: 2.0,
            translate: [-16.0, -16.0],
        };
        unsafe { renderer.render(&t, &dl, Some(Color::WHITE), transform) }.unwrap();
        let px = gpu.read_rgba(&tex);
        assert_eq!(pixel(&px, 128, 48, 48), [255, 0, 0, 255], "fill");
        assert_eq!(
            pixel(&px, 128, 120, 120),
            [255, 255, 255, 255],
            "background"
        );
        // The stroke is redrawn at the new scale, not stretched: 4 → 8 px
        // wide, centred on the right edge at x = 96.
        for x in [93, 96, 99] {
            assert_eq!(
                pixel(&px, 128, x, 48),
                [0, 0, 255, 255],
                "stroke at x = {x}"
            );
        }
        assert_eq!(
            pixel(&px, 128, 90, 48),
            [255, 0, 0, 255],
            "fill inside the stroke"
        );
        assert_eq!(
            pixel(&px, 128, 102, 48),
            [255, 255, 255, 255],
            "outside the stroke"
        );
    }

    #[test]
    fn one_context_serves_many_frames() {
        let Some(gpu) = Offscreen::for_test("one_context_serves_many_frames") else {
            return;
        };
        let dl = square_scene();
        let (device, queue) = gpu.handles();
        let mut renderer = unsafe { MetalRenderer::new(device, queue) }.unwrap();
        for size in [32, 64, 48] {
            let tex = gpu.texture(size, size);
            let t = gpu.target(&tex);
            unsafe { renderer.render(&t, &dl, None, ViewTransform::IDENTITY) }.unwrap();
        }
        assert_eq!(renderer.contexts_created(), 1);

        let other = gpu.other_queue();
        let tex = gpu.texture(8, 8);
        let t = MetalTarget {
            queue: Retained::as_ptr(&other).cast(),
            ..gpu.target(&tex)
        };
        let err = unsafe { renderer.render(&t, &dl, None, ViewTransform::IDENTITY) };
        assert!(err.is_err(), "a target on another queue is refused");
    }

    /// The app's path: every frame goes through `with_shared_renderer`. This is
    /// the only test in the crate that touches the process-wide renderer, so
    /// no other test swaps it between the calls below.
    #[test]
    fn the_shared_renderer_is_reused_until_the_queue_changes() {
        let Some(gpu) =
            Offscreen::for_test("the_shared_renderer_is_reused_until_the_queue_changes")
        else {
            return;
        };
        let dl = square_scene();
        let tex = gpu.texture(16, 16);
        let target = gpu.target(&tex);
        // One frame through the shared renderer: its id, its context count and
        // whether it draws with the target's device and queue.
        let frame = |t: &MetalTarget| {
            unsafe {
                with_shared_renderer(t.device, t.queue, |r| {
                    r.render(t, &dl, None, ViewTransform::IDENTITY)?;
                    Ok((r.id(), r.contexts_created(), r.uses(t.device, t.queue)))
                })
            }
            .unwrap()
        };

        let (first, contexts, uses) = frame(&target);
        assert!(uses);
        assert_eq!(contexts, 1);
        for _ in 0..3 {
            assert_eq!(
                frame(&target),
                (first, 1, true),
                "the same device and queue reuse the renderer and its context"
            );
        }

        let other = gpu.other_queue();
        let on_other = MetalTarget {
            queue: Retained::as_ptr(&other).cast(),
            ..target
        };
        let (replaced, contexts, uses) = frame(&on_other);
        assert!(uses);
        assert_eq!(contexts, 1);
        assert_ne!(replaced, first, "a new queue replaces the shared renderer");
        assert_eq!(frame(&on_other).0, replaced, "which is then reused");
    }
}
