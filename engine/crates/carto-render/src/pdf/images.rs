//! Images (#863): an [`ImageItem`] as an image XObject at its own pixel
//! size, never resampled for the PDF.
//!
//! The pixels are written as they are: DeviceRGB, 8 bits a component,
//! Flate-compressed, with `/Interpolate true`, as the raster backend draws
//! an image with bilinear filtering (`raster::draw_image`). The item's
//! RGBA is unpremultiplied, so its colour is the image and its alpha a
//! soft mask (`/SMask`, DeviceGray, 8 bits, Flate), written only when some
//! pixel is not opaque. The image is placed in its destination rectangle
//! by `[w 0 0 −h x y+h] cm`: the image's first row at the rectangle's top
//! edge, in the list's y-down space.
//!
//! An image is written once however many items show it: items with the
//! same pixels (their [`ImagePixels::cache_identity`]) and size share one
//! XObject. An item whose pixels do not form an image (an empty image, or
//! fewer bytes than its size needs) or whose destination is empty draws
//! nothing, as in the raster backend.
//!
//! A pattern's tile (#875) is an image XObject too, written the same way
//! but with `/Interpolate false`, as Skia samples a pattern's image
//! nearest (`raster::set_paint`); tiles with the same pixels (the same
//! shared buffer) and size share one.
//!
//! [`ImagePixels::cache_identity`]: carto_core::display_list::ImagePixels::cache_identity

use carto_core::display_list::{ImageData, ImageItem};
use pdf_writer::{Content, Filter, Finish, Name, Ref};

use super::{Res, Writer, composite::MaskColor};

/// What an image XObject is shared by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ImageKey {
    /// An image item's: its pixels' identity, size and luminance mode.
    Item(u64, u32, u32, MaskColor),
    /// A pattern tile's (#875): its shared pixel buffer's address and its
    /// size and luminance mode, not interpolated. The display list holds
    /// the buffer while it is written, so the address names it.
    Tile(usize, u32, u32, MaskColor),
}

impl Writer<'_> {
    pub(super) fn write_image(&mut self, item: &ImageItem, content: &mut Content, res: &mut Res) {
        let [x, y, w, h] = item.dest;
        if !(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0)
        {
            return;
        }
        let Some(image) = self.image(item) else {
            return;
        };
        let name = res.image(image);
        content.save_state();
        content.transform([w, 0.0, 0.0, -h, x, y + h]);
        content.x_object(Name(name.as_bytes()));
        content.restore_state();
    }

    /// The image XObject of `item`, written the first time it is met.
    fn image(&mut self, item: &ImageItem) -> Option<Ref> {
        let id = item.rgba.cache_identity();
        if let Some(slot) = self.plate_slots.get(&id).copied() {
            if let Some(image) = slot {
                return Some(image);
            }
            let image = self.alloc();
            self.plate_slots.insert(id, Some(image));
            return Some(image);
        }
        let key = ImageKey::Item(id, item.width, item.height, self.mask_colors);
        self.image_xobject(key, item.width, item.height, &item.rgba)
    }

    /// The image XObject of a pattern's tile (#875), not interpolated,
    /// written the first time it is met; `None` when its pixels do not form
    /// an image.
    pub(super) fn tile_image(&mut self, image: &ImageData) -> Option<Ref> {
        let key = ImageKey::Tile(
            std::sync::Arc::as_ptr(&image.rgba) as usize,
            image.width,
            image.height,
            self.mask_colors,
        );
        self.image_xobject(key, image.width, image.height, &image.rgba)
    }

    /// The image XObject of `key`: unpremultiplied RGBA `rgba` of
    /// `width × height`, interpolated unless it is a tile.
    fn image_xobject(
        &mut self,
        key: ImageKey,
        width_px: u32,
        height_px: u32,
        rgba: &[u8],
    ) -> Option<Ref> {
        if let Some(r) = self.images.get(&key) {
            return Some(*r);
        }
        let interpolate = matches!(key, ImageKey::Item(..));
        let width = i32::try_from(width_px).ok().filter(|v| *v > 0)?;
        let height = i32::try_from(height_px).ok().filter(|v| *v > 0)?;
        let count = (width_px as usize).checked_mul(height_px as usize)?;
        let pixels = rgba.get(..count.checked_mul(4)?)?;
        let mut rgb = Vec::with_capacity(count * 3);
        let mut alpha = Vec::with_capacity(count);
        for p in pixels.chunks_exact(4) {
            rgb.extend_from_slice(&self.mask_colors.rgb([p[0], p[1], p[2]]));
            alpha.push(p[3]);
        }
        let image = self.alloc();
        let mask = alpha.iter().any(|a| *a < 255).then(|| self.alloc());
        let data = deflate(&rgb);
        drop(rgb);
        let interpolate = self.write_rgb(image, [width, height], &data, mask, interpolate);
        drop(data);
        if let Some(mask) = mask {
            let data = deflate(&alpha);
            self.write_alpha(mask, [width, height], &data, interpolate);
        }
        self.images.insert(key, image);
        Some(image)
    }

    pub(super) fn write_rgb(
        &mut self,
        image: Ref,
        [width, height]: [i32; 2],
        data: &[u8],
        mask: Option<Ref>,
        interpolate: bool,
    ) -> bool {
        // PDF/X (#899): the pixels are sRGB, ICCBased, and not
        // interpolated.
        let srgb = self.srgb_stream();
        let interpolate = interpolate && srgb.is_none();
        let mut xobject = self.pdf.image_xobject(image, data);
        xobject
            .width(width)
            .height(height)
            .bits_per_component(8)
            .interpolate(interpolate);
        xobject.filter(Filter::FlateDecode);
        match srgb {
            Some(stream) => xobject.color_space().icc_based(stream),
            None => xobject.color_space().device_rgb(),
        }
        if let Some(mask) = mask {
            xobject.s_mask(mask);
        }
        xobject.finish();
        interpolate
    }

    pub(super) fn write_alpha(
        &mut self,
        mask: Ref,
        [width, height]: [i32; 2],
        data: &[u8],
        interpolate: bool,
    ) {
        let mut smask = self.pdf.image_xobject(mask, data);
        smask
            .width(width)
            .height(height)
            .bits_per_component(8)
            .interpolate(interpolate);
        smask.filter(Filter::FlateDecode);
        smask.color_space().device_gray();
        smask.finish();
    }
}

/// Image samples always compress: an image is far larger than the content
/// streams that `PdfOptions::compress` keeps readable.
fn deflate(bytes: &[u8]) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec_zlib(bytes, 6)
}

#[cfg(test)]
mod tests;
