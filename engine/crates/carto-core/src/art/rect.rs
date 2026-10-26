//! The rectangle kind: `(0, 0)–(w, h)` in the node's own space.

use super::{ArtError, ArtField, MAX_ART_EXTENT_PT};

/// Width, height and corner radius finite, 0 to [`MAX_ART_EXTENT_PT`]. A
/// zero-sized rectangle is allowed (it draws nothing).
pub(super) fn validate(w: f64, h: f64, corner: f64) -> Result<(), ArtError> {
    let in_range = |v: f64| v.is_finite() && (0.0..=MAX_ART_EXTENT_PT).contains(&v);
    if !(in_range(w) && in_range(h)) {
        return Err(ArtError::new(
            ArtField::SizePt,
            format!("rectangle width and height must be 0 to {MAX_ART_EXTENT_PT} pt, not {w}×{h}"),
        ));
    }
    if !in_range(corner) {
        return Err(ArtError::new(
            ArtField::CornerPt,
            format!("rectangle corner radius must be 0 to {MAX_ART_EXTENT_PT} pt, not {corner}"),
        ));
    }
    Ok(())
}

pub(super) fn bounds(w: f64, h: f64) -> [f64; 4] {
    [0.0, 0.0, w, h]
}
