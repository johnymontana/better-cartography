//! PM-20 planning estimates for a fixed sheet and all its overviews.
//!
//! R03 (#1595, Tetons fixed) measured 143,749,381 pixels in six levels. Payloads
//! were 9,125,595 bytes plus 56,807 for the 40 dB fallback, or 23,130,448
//! lossless. Rounded rates are 64 and 161 bytes per thousand pixels. The
//! measured SQLite overhead was 393,509 bytes for 584 tiles. Budget 768 bytes
//! per tile and 64 KiB for the small tables, rounded up to a 4 KiB page.
//!
//! Compression depends on the artwork. These estimates cannot predict feature
//! text, registration data or which levels will need lossless fallback. A fit
//! means the dimensions and minimum required planes fit the format. Available
//! disk space needs a separate check.
use super::SheetEstimate;
use carto_core::published::{manifest::SheetKind, profile::PublishQuality, tiles::TILE_PX};

pub(super) fn estimates(
    sheet: u32,
    size_pt: [f64; 2],
    group_count: usize,
    pick_count: usize,
    kind: SheetKind,
) -> Vec<SheetEstimate> {
    let mut rows = Vec::with_capacity(8);
    for density in [6, 9, 12, 18] {
        let budget = budget(size_pt, density, group_count, pick_count, kind);
        for (quality, rate) in [(PublishQuality::High, 64), (PublishQuality::Lossless, 161)] {
            let bytes = budget.and_then(|(pixels, extras)| {
                let total = extras.checked_add((pixels * rate).div_ceil(1000))?;
                total.div_ceil(4096).checked_mul(4096)
            });
            rows.push(SheetEstimate {
                sheet,
                density,
                quality,
                bytes: bytes.unwrap_or(0),
                fits: bytes.is_some(),
            });
        }
    }
    rows
}

/// Pixel count across the pyramid and quality-independent bytes.
fn budget(
    size_pt: [f64; 2],
    density: u8,
    groups: usize,
    picks: usize,
    kind: SheetKind,
) -> Option<(u64, u64)> {
    let side = match kind {
        SheetKind::View => 65_536.,
        SheetKind::Page => f64::from(crate::MAX_PAGE_EXPORT_SIDE_PX),
    };
    let mut scale = f64::from(density);
    let native = size_pt.map(|pt| (pt * scale).round());
    if groups > 8 || !native.iter().all(|px| (1.0..=side).contains(px)) {
        return None;
    }
    let [width, height] = native.map(|n| n as u64);
    if kind == SheetKind::View && width * height > 1_000_000_000 {
        return None;
    }
    // Only the built level gets id grids. Reserve a full u32 per 2×2 cell
    // before run-length compression, including clipped edge cells.
    let grid = width.div_ceil(2) * height.div_ceil(2) * 4;
    let grids = grid.checked_mul(u64::try_from(picks).ok()?)?;
    let mut pixels = 0_u64;
    let mut tiles = 0_u64;
    let tile = u64::from(TILE_PX);
    // Halve density rather than already rounded dimensions. Even the largest
    // supported side reaches one tile in eight levels, below the limit of 24.
    loop {
        let [w, h] = size_pt.map(|pt| ((pt * scale).round() as u64).max(1));
        pixels += w * h;
        tiles += w.div_ceil(tile) * h.div_ceil(tile);
        if w.max(h) <= tile {
            break;
        }
        scale *= 0.5;
    }
    // Allow a toggle plane and intervening always-on ink for each group, up
    // to eight alpha planes. Reserve 1/4 byte per pixel per plane, above the
    // lossless RGB rate scaled to four channels. Actual sparsity is unknown.
    let alpha = (groups as u64 * 2).min(8);
    let overhead = 65_536 + tiles * 768 * (1 + alpha) + (pixels * alpha).div_ceil(4);
    Some((pixels, grids.checked_add(overhead)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_profile_estimates_cover_each_density_and_the_whole_pyramid() {
        let size = [750.5, 997.8];
        let rows = estimates(3, size, 0, 0, SheetKind::View);
        assert_eq!(rows.len(), 8);
        for (pair, density) in rows.chunks_exact(2).zip([6, 9, 12, 18]) {
            assert!(
                pair.iter()
                    .all(|e| e.sheet == 3 && e.density == density && e.fits)
            );
            assert_eq!(pair[0].quality, PublishQuality::High);
            assert_eq!(pair[1].quality, PublishQuality::Lossless);
            assert!(pair[0].bytes < pair[1].bytes);
        }
        // The fixed Tetons result should stay near the measured opaque size.
        assert!((9_500_000..10_000_000).contains(&rows[4].bytes));
        assert!((23_000_000..24_000_000).contains(&rows[5].bytes));
        let (pixels, _) = budget([100., 60.], 6, 0, 0, SheetKind::View).unwrap();
        assert_eq!(pixels, 600 * 360 + 300 * 180);
        let extra = estimates(3, size, 1, 1, SheetKind::View);
        assert!(extra[4].bytes > rows[4].bytes);
    }

    #[test]
    fn publish_profile_estimates_reject_oversize_levels_without_allocating_tiles() {
        let size = [65_536. / 6., 100.];
        let view = estimates(1, size, 0, 0, SheetKind::View);
        assert!(view[0].fits);
        assert!(!view[2].fits);
        assert!(!estimates(1, size, 0, 0, SheetKind::Page)[0].fits);
        // The view area limit is independent of its per-axis limit.
        let large = estimates(1, [3000., 3000.], 0, 0, SheetKind::View);
        assert!(large[2].fits);
        assert!(!large[4].fits);
        for width in [f64::INFINITY, f64::NAN, f64::MAX, -1., 0.] {
            assert!(
                estimates(1, [width, 10.], 0, 0, SheetKind::View)
                    .iter()
                    .all(|e| !e.fits && e.bytes == 0)
            );
        }
        assert!(budget(size, 6, 9, 0, SheetKind::View).is_none());
        #[cfg(target_pointer_width = "64")]
        assert!(budget(size, 6, 0, usize::MAX, SheetKind::View).is_none());
    }
}
