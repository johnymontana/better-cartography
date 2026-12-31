//! Bind a tightly guarded window to the original image slot, leaving all
//! transforms, masks, paint order and solved overlays in the page IR.
use super::*;
use carto_core::{
    art::transformed_box,
    display_list::{DisplayList, Item},
};

impl PagePlates {
    /// The input rectangle is on the native page lattice, relative to the
    /// trim origin. Scale is display pixels per native pixel on each axis.
    /// A writer at 1:1 always reads native samples, never a fit-page cache.
    pub(crate) fn with_crop<T>(
        &self,
        list: &mut DisplayList,
        page_px: [u32; 4],
        scale: [f64; 2],
        control: &TerrainReadControl,
        draw: impl FnOnce(&DisplayList) -> Result<T, SessionError>,
    ) -> Result<T, SessionError> {
        control.check_cancelled()?;
        let [x, y, w, h] = page_px;
        if w == 0 || h == 0 || scale.iter().any(|z| !z.is_finite() || *z <= 0.) {
            return Err(invalid(
                "Choose a nonempty crop and positive display scale.",
            ));
        }
        let page = [
            x,
            y,
            x.checked_add(w).ok_or_else(stale)?,
            y.checked_add(h).ok_or_else(stale)?,
        ]
        .map(|v| f64::from(v) * 72. / self.ppi);
        let mut replacement = BTreeMap::new();
        let mut restore = BTreeMap::new();
        for placement in self.placements.values() {
            let (plate, art) = placement.result.as_ref().ok_or_else(stale)?;
            if let Some(image) = placement.window(plate, page, scale, control)? {
                restore.insert(image.rgba.cache_identity(), art.image.clone());
                replacement.insert(art.image.rgba.cache_identity(), image);
            }
        }
        let changes = swap(&mut list.root.items, &replacement);
        let result = if changes == replacement.len() {
            draw(list)
        } else {
            Err(stale())
        };
        // Release all crop bytes on success, writer error and Stop. Any
        // retained renderer clone still owns its own allocation guard.
        swap(&mut list.root.items, &restore);
        control.check_cancelled()?;
        result
    }
}

impl Placement {
    fn window(
        &self,
        plate: &Plate,
        page: [f64; 4],
        scale: [f64; 2],
        control: &TerrainReadControl,
    ) -> Result<Option<ImageItem>, SessionError> {
        // Rotate the four page corners back, never just two diagonal ones.
        // Shell pixels protect the renderer's bilinear taps at crop edges.
        let bounds = transformed_box(&self.inverse, page);
        let shrink = scale[0].max(scale[1]).min(1.);
        let lattice = plate
            .film
            .map(|n| (f64::from(n) * shrink).ceil().max(1.) as u32);
        let mut rect = [0; 4];
        let mut dest = [0.; 4];
        for axis in 0..2 {
            let count = f64::from(lattice[axis]);
            let step = self.frame.size_pt[axis] / count;
            let start = ((bounds[axis] / step).floor() - 3.).clamp(0., count);
            let end = ((bounds[axis + 2] / step).ceil() + 3.).clamp(0., count);
            if end <= start {
                return Ok(None);
            }
            rect[axis] = start as u32;
            rect[axis + 2] = (end - start) as u32;
            dest[axis] = (start * step) as f32;
            dest[axis + 2] = ((end - start) * step) as f32;
        }
        let rgba = plate.read(rect, lattice, control)?;
        Ok(Some(ImageItem {
            width: rect[2],
            height: rect[3],
            dest,
            rgba,
        }))
    }
}

fn swap(items: &mut [Item], images: &BTreeMap<u64, ImageItem>) -> usize {
    let mut n = 0;
    for item in items {
        match item {
            Item::Group(group) => {
                n += swap(&mut group.items, images);
                if let Some(mask) = &mut group.mask {
                    n += swap(&mut mask.items, images);
                }
            }
            Item::Image(image) => {
                if let Some(replacement) = images.get(&image.rgba.cache_identity()) {
                    *image = replacement.clone();
                    n += 1;
                }
            }
            _ => {}
        }
    }
    n
}
