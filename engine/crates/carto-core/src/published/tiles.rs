//! Provisional 1.0 tile coordinates and level choice (PM-08 and PM-09).
use super::manifest::{LevelChoice, LevelKind, Sheet};

pub const TILE_PX: u32 = 512;
pub const MAX_TILE_BYTES: usize = 4 * 1024 * 1024;

/// Zero-based tile coordinates. The right and bottom edge tiles are cropped.
pub fn tile_size([width, height]: [u32; 2], col: u32, row: u32) -> Option<[u32; 2]> {
    let x = col.checked_mul(TILE_PX)?;
    let y = row.checked_mul(TILE_PX)?;
    if x >= width || y >= height {
        return None;
    }
    Some([(width - x).min(TILE_PX), (height - y).min(TILE_PX)])
}

/// `density` is physical pixels per sheet unit. `scale` is the display's
/// scale denominator. Only the quantity named by the sheet's rule is used.
/// Beyond the finest level the camera clamps magnification, keeping the
/// same level. File order and numbering do not imply resolution.
pub fn level_for(sheet: &Sheet, density: f64, scale: f64) -> Option<u32> {
    match sheet.level_choice {
        LevelChoice::Density => at_least(
            density,
            sheet.levels.iter().map(|l| (l.px_per_unit, l.level)),
        ),
        LevelChoice::DesignFloor => at_least(
            scale,
            sheet
                .levels
                .iter()
                .filter(|l| l.kind == LevelKind::Built)
                .filter_map(|l| Some((l.design_scale?, l.level))),
        ),
    }
}

/// Native-detail and hard-stop zoom factors for a fixed sheet, in screen
/// points per sheet unit (RD-07). The device scale is pixels per screen point.
pub fn zoom_limits(sheet: &Sheet, device_scale: f64) -> Option<[f64; 2]> {
    if sheet.level_choice != LevelChoice::Density || !positive(device_scale) {
        return None;
    }
    let finest = sheet
        .levels
        .iter()
        .map(|l| l.px_per_unit)
        .max_by(f64::total_cmp)?;
    let sharp = finest / device_scale;
    let stop = sharp * sheet.max_upsample;
    (positive(sharp) && positive(stop) && stop >= sharp).then_some([sharp, stop])
}

fn positive(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

// Prefer the smallest sufficient value. Outside the declared range
// choose the closest endpoint. Break ties by id for a deterministic port.
fn at_least(demand: f64, levels: impl Iterator<Item = (f64, u32)>) -> Option<u32> {
    if !positive(demand) {
        return None;
    }
    let mut enough: Option<(f64, u32)> = None;
    let mut largest: Option<(f64, u32)> = None;
    for (value, id) in levels {
        if !positive(value) {
            return None;
        }
        if value >= demand && enough.is_none_or(|best| (value, id) < best) {
            enough = Some((value, id));
        }
        if largest.is_none_or(|(v, i)| value > v || value == v && id < i) {
            largest = Some((value, id));
        }
    }
    enough.or(largest).map(|(_, id)| id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_edges_and_out_of_range_tiles() {
        assert_eq!(tile_size([513, 1024], 1, 1), Some([1, 512]));
        assert_eq!(tile_size([512, 512], 0, 0), Some([512, 512]));
        assert_eq!(tile_size([512, 512], 1, 0), None);
        assert_eq!(tile_size([512, 512], 0, 1), None);
        assert_eq!(tile_size([512, 512], u32::MAX, 0), None);
        assert_eq!(tile_size([512, 0], 0, 0), None);
    }

    #[test]
    fn boundary_values_and_file_order() {
        let choose = |demand| at_least(demand, [(6., 3), (12., 0), (3., 9), (6., 1)].into_iter());
        assert_eq!(choose(1.), Some(9));
        assert_eq!(choose(6.), Some(1));
        assert_eq!(choose(6.0_f64.next_up()), Some(0));
        assert_eq!(choose(24.), Some(0));
        assert_eq!(choose(f64::NAN), None);
        assert_eq!(choose(0.), None);
    }

    #[test]
    fn ladder_uses_the_denominator_not_the_requested_density() {
        let sheet: Sheet = serde_json::from_value(serde_json::json!({
            "id":1,"kind":"view","name":"Ladder","unit":"pt","size":[32,32],
            "reference_scale":1000,"background":"#fff","level_choice":"design_floor",
            "max_upsample":2,"planes":[],"compose":[],"frames":[],"pick":[],
            "levels":[
                {"level":7,"kind":"built","design_scale":1000,"px_per_unit":4.25,"size_px":[136,136]},
                {"level":4,"kind":"built","design_scale":1414,"px_per_unit":3.0,"size_px":[96,96]},
                {"level":9,"kind":"overview","px_per_unit":1.5,"size_px":[48,48]}
            ]
        })).unwrap();
        assert_eq!(level_for(&sheet, 0.1, 1000.), Some(7));
        assert_eq!(level_for(&sheet, 12., 1000.01), Some(4));
        assert_eq!(level_for(&sheet, 0.1, 1415.), Some(4));
        assert_eq!(level_for(&sheet, 12., f64::NAN), None);
        assert_eq!(zoom_limits(&sheet, 3.), None);
    }
}
