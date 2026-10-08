//! Skia's Metal (Ganesh) backend: draws a display list straight into a Metal
//! texture, normally the current drawable of the app's `MTKView`.
//!
//! The Metal objects come from the app as raw Objective-C pointers
//! (`id<MTLDevice>`, `id<MTLCommandQueue>`, `id<MTLTexture>`). A
//! [`MetalRenderer`] wraps one device and queue in a Skia GPU context, which
//! is expensive to create (it compiles pipelines on first use), so the
//! process keeps one shared renderer ([`with_shared_renderer`]) for as long as
//! the app passes the same device and queue. Each frame wraps the texture as a
//! render target, draws through the same code as the CPU raster backend and
//! submits the GPU work to the queue; the caller then presents the drawable
//! with a command buffer from that queue, which orders it after the drawing.

use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};

use carto_core::display_list::DisplayList;
use carto_core::style::Color;
use skia_safe::ColorType;
use skia_safe::gpu::{self, DirectContext, SurfaceOrigin, backend_render_targets, mtl};
use skia_safe::{ConditionallySend, Sendable};

use crate::RenderError;
use crate::raster;
use crate::scene::ViewTransform;

#[cfg(any(test, feature = "testing"))]
pub mod offscreen;

/// A raw Objective-C object pointer, as Skia takes it.
pub type Handle = *const c_void;

/// Where a frame goes: a texture of `device`, drawn by work submitted to
/// `queue`. The texture must be `width`×`height` pixels, `BGRA8Unorm`, usable
/// as a render target and (for blend modes) not framebuffer-only.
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
}

impl std::fmt::Debug for MetalRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MetalRenderer")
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
        if !self.uses(target.device, target.queue) {
            return Err(RenderError::Gpu(
                "the target belongs to another Metal device or queue".into(),
            ));
        }
        if target.texture.is_null() || target.width == 0 || target.height == 0 {
            return Err(RenderError::Surface(target.width, target.height));
        }
        let mut context = self.take_context()?;
        // SAFETY: the caller guarantees the texture.
        let result = unsafe { draw_into(&mut context, target, dl, background, transform) };
        self.put_context(context);
        result
    }

    fn take_context(&mut self) -> Result<DirectContext, RenderError> {
        if let Some(mut context) = self.context.take().map(Sendable::into_inner)
            && !context.abandoned()
        {
            return Ok(context);
        }
        let context = gpu::direct_contexts::make_metal(&self.backend, None)
            .ok_or_else(|| RenderError::Gpu("could not create a Metal context".into()))?;
        self.contexts_created += 1;
        Ok(context)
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
    background: Option<Color>,
    transform: ViewTransform,
) -> Result<(), RenderError> {
    let (width, height) = (target.width as i32, target.height as i32);
    // SAFETY: the caller guarantees a live texture; Skia retains it while the
    // render target (and then its command buffer) uses it.
    let info = unsafe { mtl::TextureInfo::new(target.texture) };
    let render_target = backend_render_targets::make_mtl((width, height), &info);
    let mut surface = gpu::surfaces::wrap_backend_render_target(
        context,
        &render_target,
        SurfaceOrigin::TopLeft,
        ColorType::BGRA8888,
        None,
        None,
    )
    .ok_or(RenderError::Surface(target.width, target.height))?;
    let canvas = surface.canvas();
    canvas.translate((transform.translate[0] as f32, transform.translate[1] as f32));
    canvas.scale((transform.scale as f32, transform.scale as f32));
    raster::draw(canvas, dl, background);
    context.flush_and_submit();
    Ok(())
}

/// The process-wide renderer. One context serves every window: they all draw
/// on the main thread with the app's one device and queue.
static SHARED: Mutex<Option<MetalRenderer>> = Mutex::new(None);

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
    use crate::raster::render_rgba;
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
        DisplayList { root }
    }

    // Each test returns early, passing, on machines without a GPU.

    #[test]
    fn metal_matches_the_cpu_raster() {
        let Some(gpu) = Offscreen::system_default() else {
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

    #[test]
    fn transform_moves_and_scales_the_vectors() {
        let Some(gpu) = Offscreen::system_default() else {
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
        let Some(gpu) = Offscreen::system_default() else {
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

    #[test]
    fn the_shared_renderer_follows_the_device_and_queue() {
        let Some(gpu) = Offscreen::system_default() else {
            return;
        };
        let (device, queue) = gpu.handles();
        let first = unsafe { with_shared_renderer(device, queue, |r| Ok(r.uses(device, queue))) };
        assert!(first.unwrap());
        let other = gpu.other_queue();
        let other = Retained::as_ptr(&other).cast();
        let second = unsafe { with_shared_renderer(device, other, |r| Ok(r.uses(device, other))) };
        assert!(second.unwrap(), "a new queue replaces the shared renderer");
    }
}
