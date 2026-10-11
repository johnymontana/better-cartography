//! Independent DEM fixtures and numerical/geometric assertions for M2.
//!
//! These are test records, not the production terrain source/grid types. Feature
//! tests adapt them to their public API. Heights, pixel-corner affine transforms
//! and separate validity masks remain explicit at that boundary.

mod compare;
mod contours;
mod encoded;
mod fixtures;
pub mod http;

pub use compare::*;
pub use contours::*;
pub use encoded::*;
pub use fixtures::*;

/// Row-major values with explicit validity. Invalid cells may contain any value,
/// including NaN; valid cells must be finite. Zero and negative values are valid.
#[derive(Clone, Debug, PartialEq)]
pub struct Samples {
    pub width: usize,
    pub height: usize,
    pub values: Vec<f32>,
    pub valid: Vec<bool>,
}

impl Samples {
    pub fn validate(&self) -> Result<(), String> {
        let count = self
            .width
            .checked_mul(self.height)
            .ok_or("grid size overflow")?;
        if count == 0 || self.values.len() != count || self.valid.len() != count {
            return Err("nonempty dimensions must match values and validity".into());
        }
        if let Some(i) = self
            .valid
            .iter()
            .enumerate()
            .find_map(|(i, valid)| (*valid && !self.values[i].is_finite()).then_some(i))
        {
            return Err(format!("valid cell {i} is not finite"));
        }
        Ok(())
    }
}

/// A requested window, including possible halo cells outside the source grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub x: i64,
    pub y: i64,
    pub width: usize,
    pub height: usize,
}

/// Extract exact source cells. Outside cells are invalid; edge padding policy is
/// deliberately left to the algorithm under test, not silently clamped here.
pub fn window(source: &Samples, region: Window) -> Result<Samples, String> {
    source.validate()?;
    let count = region
        .width
        .checked_mul(region.height)
        .ok_or("window size overflow")?;
    if count == 0 || count > 16 * 1024 * 1024 {
        return Err("test window must contain 1..=16777216 cells".into());
    }
    let mut result = Samples {
        width: region.width,
        height: region.height,
        values: vec![f32::NAN; count],
        valid: vec![false; count],
    };
    for y in 0..region.height {
        for x in 0..region.width {
            let sx = region
                .x
                .checked_add(x as i64)
                .ok_or("window origin overflow")?;
            let sy = region
                .y
                .checked_add(y as i64)
                .ok_or("window origin overflow")?;
            if sx < 0 || sy < 0 || sx as usize >= source.width || sy as usize >= source.height {
                continue;
            }
            let from = sy as usize * source.width + sx as usize;
            let to = y * region.width + x;
            result.values[to] = source.values[from];
            result.valid[to] = source.valid[from];
        }
    }
    Ok(result)
}
