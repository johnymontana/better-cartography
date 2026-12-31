//! Offscreen Metal targets (feature `offscreen`): the system GPU, a command
//! queue, textures to render into and a way to read them back. `carto render
//! --gpu`, the GPU tests, examples and benchmarks use them; the app passes its
//! own `MTKView` objects instead.

use std::io::Write;
use std::ptr::NonNull;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_metal::{
    MTLBlitCommandEncoder, MTLBuffer, MTLCommandBuffer, MTLCommandEncoder, MTLCommandQueue,
    MTLCreateSystemDefaultDevice, MTLDevice, MTLOrigin, MTLPixelFormat, MTLResourceOptions,
    MTLSize, MTLStorageMode, MTLTexture, MTLTextureDescriptor, MTLTextureUsage,
};

use super::{Handle, MetalTarget};

pub type Texture = Retained<ProtocolObject<dyn MTLTexture>>;

/// Allocated before rendering, so every exit after a possible submission can
/// wait for the same queue without needing another fallible GPU allocation.
pub struct CompletionFence {
    commands: Retained<ProtocolObject<dyn MTLCommandBuffer>>,
    committed: bool,
    finished: bool,
}
impl CompletionFence {
    pub fn wait(&mut self) -> Result<(), crate::RenderError> {
        if !self.committed {
            self.commands.commit();
            self.committed = true;
        }
        self.commands.waitUntilCompleted();
        self.finished = true;
        if self.commands.status() == objc2_metal::MTLCommandBufferStatus::Error {
            return Err(crate::RenderError::Gpu(
                "The GPU could not complete the preview; retry after releasing resources".into(),
            ));
        }
        Ok(())
    }
}
impl Drop for CompletionFence {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.wait();
        }
    }
}

/// Set to `1` to make GPU tests fail, rather than skip, without a GPU.
pub const REQUIRE_GPU: &str = "CARTO_REQUIRE_GPU";

pub struct Offscreen {
    device: Retained<ProtocolObject<dyn MTLDevice>>,
    queue: Retained<ProtocolObject<dyn MTLCommandQueue>>,
}

impl Offscreen {
    /// The system GPU and a new queue on it, or `None` on machines without a
    /// usable GPU (some CI virtual machines).
    pub fn system_default() -> Option<Self> {
        let device = MTLCreateSystemDefaultDevice()?;
        let queue = device.newCommandQueue()?;
        Some(Offscreen { device, queue })
    }

    /// The system GPU for the test `name`. Without one the test should return
    /// early: this reports it as skipped on stderr, so a log tells a skip from
    /// a pass. With `CARTO_REQUIRE_GPU=1` (`make test` sets it) a missing GPU
    /// fails the test instead, for machines that are expected to have one.
    pub fn for_test(name: &str) -> Option<Self> {
        if let Some(gpu) = Self::system_default() {
            return Some(gpu);
        }
        if std::env::var_os(REQUIRE_GPU).is_some_and(|v| v == "1") {
            panic!("{name}: no Metal device, and {REQUIRE_GPU}=1");
        }
        // Straight to the stderr handle: the test harness captures
        // `eprintln!` and only shows it for failing tests.
        let _ = writeln!(
            std::io::stderr(),
            "skipped {name}: no Metal device (set {REQUIRE_GPU}=1 to fail instead)"
        );
        None
    }

    /// A `BGRA8Unorm` render target like an `MTKView` drawable's.
    pub fn texture(&self, width: u32, height: u32) -> Texture {
        // SAFETY: plain values; Metal validates the descriptor.
        let desc = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                MTLPixelFormat::BGRA8Unorm,
                width as usize,
                height as usize,
                false,
            )
        };
        desc.setUsage(MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead);
        desc.setStorageMode(MTLStorageMode::Private);
        self.device
            .newTextureWithDescriptor(&desc)
            .expect("Metal texture allocation")
    }

    pub fn completion_fence(&self) -> Result<CompletionFence, crate::RenderError> {
        let commands = self.queue.commandBuffer().ok_or_else(|| {
            crate::RenderError::Gpu(
                "Cannot prepare preview GPU completion; release resources and retry".into(),
            )
        })?;
        Ok(CompletionFence {
            commands,
            committed: false,
            finished: false,
        })
    }

    /// Fallible production target allocation. Tests/benchmarks retain texture()
    /// above; agent previews report allocation refusal instead of panicking.
    pub fn try_texture(&self, width: u32, height: u32) -> Result<Texture, crate::RenderError> {
        if width == 0 || height == 0 {
            return Err(crate::RenderError::Surface(width, height));
        }
        // SAFETY: finite bounded dimensions are validated by the preview caller.
        let desc = unsafe {
            MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
                MTLPixelFormat::BGRA8Unorm,
                width as usize,
                height as usize,
                false,
            )
        };
        desc.setUsage(MTLTextureUsage::RenderTarget | MTLTextureUsage::ShaderRead);
        desc.setStorageMode(MTLStorageMode::Private);
        self.device.newTextureWithDescriptor(&desc).ok_or_else(|| {
            crate::RenderError::Gpu(
                "Cannot allocate the preview texture; release resources or reduce dimensions"
                    .into(),
            )
        })
    }

    /// Fallible readback, retaining texture/buffer owners until actual GPU
    /// completion. Cancellation may discard the result, never those owners early.
    /// The result is premultiplied RGBA8 (identical to straight RGBA for
    /// a surface with binary alpha and transparent black in uncovered pixels).
    pub fn try_read_rgba(&self, texture: &Texture) -> Result<Vec<u8>, crate::RenderError> {
        let (w, h) = (texture.width(), texture.height());
        let len = w
            .checked_mul(h)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or(crate::RenderError::Surface(w as u32, h as u32))?;
        let failure = || {
            crate::RenderError::Gpu(
                "Cannot allocate or submit preview readback; release resources and retry".into(),
            )
        };
        let buffer = self
            .device
            .newBufferWithLength_options(len, MTLResourceOptions::StorageModeShared)
            .ok_or_else(failure)?;
        let commands = self.queue.commandBuffer().ok_or_else(failure)?;
        let blit = commands.blitCommandEncoder().ok_or_else(failure)?;
        // SAFETY: the complete texture is copied into a buffer of exactly len
        // bytes. Both owners remain alive through the command completion wait.
        unsafe {
            blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toBuffer_destinationOffset_destinationBytesPerRow_destinationBytesPerImage(
            texture, 0, 0, MTLOrigin {x:0,y:0,z:0}, MTLSize {width:w,height:h,depth:1}, &buffer, 0, w*4, len);
        }
        blit.endEncoding();
        commands.commit();
        commands.waitUntilCompleted();
        if commands.status() == objc2_metal::MTLCommandBufferStatus::Error {
            return Err(crate::RenderError::Gpu(
                "The GPU could not complete preview readback; retry after releasing resources"
                    .into(),
            ));
        }
        let contents: NonNull<u8> = buffer.contents().cast();
        let mut rgba = Vec::new();
        rgba.try_reserve_exact(len)
            .map_err(|error| crate::RenderError::Build(error.to_string()))?;
        // SAFETY: GPU work completed, and the retained shared buffer holds len bytes.
        rgba.extend_from_slice(unsafe { std::slice::from_raw_parts(contents.as_ptr(), len) });
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        Ok(rgba)
    }

    /// Encode an opaque canvas after fallible, completion-ordered readback.
    pub fn try_read_png(&self, texture: &Texture) -> Result<Vec<u8>, crate::RenderError> {
        let (w, h) = (texture.width(), texture.height());
        let rgba = self.try_read_rgba(texture)?;
        let info = skia_safe::ImageInfo::new(
            (w as i32, h as i32),
            skia_safe::ColorType::RGBA8888,
            skia_safe::AlphaType::Unpremul,
            None,
        );
        let image =
            skia_safe::images::raster_from_data(&info, skia_safe::Data::new_copy(&rgba), w * 4)
                .ok_or(crate::RenderError::Encode)?;
        let png = image
            .encode(None, skia_safe::EncodedImageFormat::PNG, 100)
            .ok_or(crate::RenderError::Encode)?;
        let mut encoded = Vec::new();
        encoded
            .try_reserve_exact(png.as_bytes().len())
            .map_err(|error| crate::RenderError::Build(error.to_string()))?;
        encoded.extend_from_slice(png.as_bytes());
        Ok(encoded)
    }

    /// The target describing `texture` on this device and queue. The pointers
    /// are valid while `self` and `texture` live.
    pub fn target(&self, texture: &Texture) -> MetalTarget {
        MetalTarget {
            device: Retained::as_ptr(&self.device).cast(),
            queue: Retained::as_ptr(&self.queue).cast(),
            texture: Retained::as_ptr(texture).cast(),
            width: texture.width() as u32,
            height: texture.height() as u32,
        }
    }

    /// The device and queue pointers, as passed to the renderer.
    pub fn handles(&self) -> (Handle, Handle) {
        (
            Retained::as_ptr(&self.device).cast(),
            Retained::as_ptr(&self.queue).cast(),
        )
    }

    /// A second queue on the same device.
    pub fn other_queue(&self) -> Retained<ProtocolObject<dyn MTLCommandQueue>> {
        self.device.newCommandQueue().expect("Metal command queue")
    }

    /// Wait until the GPU has finished drawing `texture` and return its
    /// pixels as unpremultiplied-equivalent RGBA bytes (the canvas is opaque).
    /// The blit reads the texture, so Metal orders it after the drawing that
    /// was submitted to the queue before it.
    pub fn read_rgba(&self, texture: &Texture) -> Vec<u8> {
        let (w, h) = (texture.width(), texture.height());
        let bgra = self.copy_region(texture, w, h);
        bgra.chunks_exact(4)
            .flat_map(|p| [p[2], p[1], p[0], p[3]])
            .collect()
    }

    /// [`Self::read_rgba`], encoded as PNG.
    pub fn read_png(&self, texture: &Texture) -> Result<Vec<u8>, crate::RenderError> {
        let (w, h) = (texture.width() as i32, texture.height() as i32);
        let info = skia_safe::ImageInfo::new(
            (w, h),
            skia_safe::ColorType::RGBA8888,
            skia_safe::AlphaType::Unpremul,
            None,
        );
        let data = skia_safe::Data::new_copy(&self.read_rgba(texture));
        let image = skia_safe::images::raster_from_data(&info, data, w as usize * 4)
            .ok_or(crate::RenderError::Encode)?;
        let png = image
            .encode(None, skia_safe::EncodedImageFormat::PNG, 100)
            .ok_or(crate::RenderError::Encode)?;
        Ok(png.as_bytes().to_vec())
    }

    /// Wait until the GPU has finished drawing `texture` (reads back one
    /// pixel). For timing whole frames, CPU and GPU.
    pub fn finish(&self, texture: &Texture) {
        self.copy_region(texture, 1, 1);
    }

    fn copy_region(&self, texture: &Texture, w: usize, h: usize) -> Vec<u8> {
        let len = w * h * 4;
        let buffer = self
            .device
            .newBufferWithLength_options(len, MTLResourceOptions::StorageModeShared)
            .expect("Metal buffer allocation");
        let commands = self.queue.commandBuffer().expect("Metal command buffer");
        let blit = commands.blitCommandEncoder().expect("Metal blit encoder");
        // SAFETY: the region lies inside the texture, the buffer holds `len`
        // bytes, and both outlive the wait below.
        unsafe {
            blit.copyFromTexture_sourceSlice_sourceLevel_sourceOrigin_sourceSize_toBuffer_destinationOffset_destinationBytesPerRow_destinationBytesPerImage(
                texture,
                0,
                0,
                MTLOrigin { x: 0, y: 0, z: 0 },
                MTLSize {
                    width: w,
                    height: h,
                    depth: 1,
                },
                &buffer,
                0,
                w * 4,
                len,
            );
        }
        blit.endEncoding();
        commands.commit();
        commands.waitUntilCompleted();
        let contents: NonNull<u8> = buffer.contents().cast();
        // SAFETY: a shared buffer of `len` bytes the GPU has finished writing.
        unsafe { std::slice::from_raw_parts(contents.as_ptr(), len) }.to_vec()
    }
}
