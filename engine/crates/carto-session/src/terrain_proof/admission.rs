//! Charge page artwork before the compiler can decode individual images.
//! The normal page renderer has a separate, evictable decode cache. Its
//! eviction cannot release pixels still retained by this page display list.
use super::*;
use carto_core::{ArtKind, Page, art::group};
use std::io::{self, Write};

struct Cost(u64);
impl Write for Cost {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 = self.0.saturating_add(buf.len() as u64);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn image_bytes([w, h]: [u32; 2]) -> Result<u64, SessionError> {
    // Four bytes of retained RGBA, the concurrent decoder band and
    // allowance for conversion and upload by the raster backend.
    (u64::from(w) * u64::from(h))
        .checked_mul(12)
        .filter(|n| *n > 0)
        .ok_or_else(|| fail("Check the placed image dimensions before proofing."))
}

pub(super) fn admit(
    s: &Session,
    page: &Page,
    control: &TerrainReadControl,
) -> Result<Vec<TerrainMemoryReservation>, SessionError> {
    let mut cost = Cost(0);
    serde_json::to_writer(&mut cost, page)?;
    let mut charges = vec![control.reserve_bytes(cost.0.saturating_mul(32))?];
    for node in group::visible_nodes(&page.items) {
        control.check_cancelled()?;
        match &node.kind {
            ArtKind::Image { px, .. } => {
                let asset = s
                    .assets
                    .image_asset(&node.kind)
                    .ok_or_else(|| fail("Restore the missing image before proofing."))?;
                let _metadata =
                    control.reserve_bytes((asset.bytes.len() as u64).saturating_add(1 << 20))?;
                let actual = carto_data::placed_image::probe_placed_image(&asset.bytes)
                    .map_err(|e| fail(e.to_string()))?;
                if [actual.width, actual.height] != *px {
                    return Err(fail(
                        "A placed image changed dimensions. Refresh it and prepare a new proof.",
                    ));
                }
                charges.push(control.reserve_bytes(image_bytes(*px)?)?);
            }
            // Live map sources and expanded symbol definitions can draw
            // arbitrarily more data than their small page references. Do
            // not admit an unbounded mixed sheet or hide drawn elements.
            ArtKind::Frame { .. } if !s.project.layers.is_empty() => {
                return Err(fail(
                    "A live plan inset needs a separate proof. Keep it on another sheet or place a rendered inset for this terrain draft.",
                ));
            }
            ArtKind::SymbolInstance { .. } => {
                return Err(fail(
                    "Expand the symbol on a draft copy before preparing this terrain proof.",
                ));
            }
            _ => {}
        }
    }
    Ok(charges)
}

pub(super) fn surface_bytes(group: &carto_core::display_list::Group, pixels: u64) -> u64 {
    // The CPU renderer replays one crop in paint order. Sibling isolation
    // layers are retired before the next sibling, nested layers coexist.
    use carto_core::display_list::Item;
    let deepest = group
        .items
        .iter()
        .chain(group.mask.iter().flat_map(|m| m.items.iter()))
        .filter_map(|item| match item {
            Item::Group(child) => Some(surface_bytes(child, pixels)),
            _ => None,
        })
        .max()
        .unwrap_or_default();
    let layers = u64::from(group.isolates() || group.knockout)
        + u64::from(group.mask.is_some())
        + u64::from(!group.effects.is_empty()) * 2;
    deepest.saturating_add(pixels.saturating_mul(4 * layers))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retained_placed_pixels_compete_with_the_encoder_and_other_placed_images() {
        let control = TerrainReadControl::new(PROOF_MEMORY_BYTES).unwrap();
        let first = control
            .reserve_bytes(image_bytes([8000, 8000]).unwrap())
            .unwrap();
        assert!(
            control
                .reserve_bytes(image_bytes([8000, 8000]).unwrap())
                .is_err()
        );
        assert!(image_bytes([u32::MAX, u32::MAX]).is_err());
        drop(first);
        assert_eq!(control.used_bytes(), 0);
    }
}
