//! Native image ownership. SkData, not a scene-cache entry, owns the IR lease.
use std::ffi::c_void;

use carto_core::display_list::{ImageItem, ImagePixels};
use skia_safe::{AlphaType, ColorType, Data, Image, ImageInfo, images, wrapper::PointerWrapper};

unsafe extern "C" fn release_pixels(_data: *const c_void, context: *mut c_void) {
    // SAFETY: data_for transfers exactly one Box here. SkData calls the release
    // proc once, after the last Image/Picture/Data reference disappears. Its
    // thread is unspecified, so ImagePixels only accepts Send + Sync owners.
    // Never unwind into C++ if an incorrectly implemented opaque owner panics.
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        drop(Box::from_raw(context.cast::<ImagePixels>()));
    }));
}

fn data_for(pixels: &ImagePixels) -> Option<Data> {
    let owner = Box::new(pixels.clone());
    let bytes = owner.as_ptr().cast::<c_void>();
    let length = owner.len();
    let context = Box::into_raw(owner).cast::<c_void>();
    // SAFETY: the context keeps immutable bytes alive until the native release
    // callback. The pinned SkData::MakeWithProc always constructs an owning
    // object, including zero-length data. The generated sk_sp has no Rust Drop;
    // PointerWrapper::wrap adopts fPtr without incrementing its reference count.
    let native =
        unsafe { skia_bindings::SkData_MakeWithProc(bytes, length, Some(release_pixels), context) };
    let data = Data::wrap(native.fPtr);
    if data.is_none() {
        // Defensive failure branch: no native object can own this context.
        // RasterFromData failure below instead drops Data normally; it must
        // never release this Box a second time.
        unsafe { release_pixels(bytes, context) };
    }
    data
}

pub(crate) fn image(item: &ImageItem) -> Option<Image> {
    let width = i32::try_from(item.width).ok().filter(|n| *n > 0)?;
    let height = i32::try_from(item.height).ok().filter(|n| *n > 0)?;
    let row_bytes = (item.width as usize).checked_mul(4)?;
    let required = row_bytes.checked_mul(item.height as usize)?;
    if item.rgba.len() < required {
        return None;
    }
    let info = ImageInfo::new(
        (width, height),
        ColorType::RGBA8888,
        AlphaType::Unpremul,
        None,
    );
    images::raster_from_data(&info, data_for(&item.rgba)?, row_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use skia_safe::{PictureRecorder, Rect};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct Lease(Arc<AtomicUsize>);
    impl Drop for Lease {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    fn fixture() -> (ImageItem, Arc<AtomicUsize>) {
        let drops = Arc::new(AtomicUsize::new(0));
        let item = ImageItem {
            width: 1,
            height: 1,
            rgba: ImagePixels::with_owner(vec![128, 64, 32, 127], Arc::new(Lease(drops.clone()))),
            dest: [0., 0., 1., 1.],
        };
        (item, drops)
    }

    #[test]
    fn native_data_shares_bytes_and_outlives_the_ir_without_losing_its_owner() {
        let (item, drops) = fixture();
        let original = item.rgba.as_ptr();
        let data = data_for(&item.rgba).unwrap();
        assert_eq!(
            data.as_bytes().as_ptr(),
            original,
            "no uncharged pixel copy"
        );
        let native_clone = data.clone();
        drop(item);
        drop(data);
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        // SkData is Send; its release callback may occur off the render thread.
        std::thread::spawn(move || drop(native_clone))
            .join()
            .unwrap();
        assert_eq!(drops.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn outer_picture_retains_pixels_after_inner_picture_and_scene_are_dropped() {
        let (item, drops) = fixture();
        let image = image(&item).unwrap();
        let bounds = Rect::from_wh(4., 4.);
        let mut inner = PictureRecorder::new();
        inner
            .begin_recording(bounds, false)
            .draw_image(&image, (0., 0.), None);
        let inner = inner.finish_recording_as_picture(None).unwrap();
        let mut outer = PictureRecorder::new();
        outer
            .begin_recording(bounds, false)
            .draw_picture(&inner, None, None);
        let outer = outer.finish_recording_as_picture(None).unwrap();
        let retained = outer.clone();
        drop(item);
        drop(image);
        drop(inner);
        drop(outer);
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        drop(retained);
        assert_eq!(drops.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn invalid_dimensions_never_transfer_or_leak_the_owner() {
        for (width, height) in [(0, 1), (1, 0), (2, 1), (u32::MAX, u32::MAX)] {
            let (mut item, drops) = fixture();
            item.width = width;
            item.height = height;
            assert!(image(&item).is_none());
            assert_eq!(drops.load(Ordering::SeqCst), 0);
            drop(item);
            assert_eq!(drops.load(Ordering::SeqCst), 1);
        }
    }
}
