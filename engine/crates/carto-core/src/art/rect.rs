//! The rectangle kind: `(0, 0)–(w, h)` in the node's own space.

/// Width and height not negative, the corner radius not negative, all
/// finite. A zero-sized rectangle is allowed (it draws nothing).
pub(super) fn validate(w: f64, h: f64, corner: f64) -> Result<(), String> {
    if !(w.is_finite() && w >= 0.0) || !(h.is_finite() && h >= 0.0) {
        return Err(format!(
            "rectangle width and height must be finite and not negative, not {w}×{h}"
        ));
    }
    if !(corner.is_finite() && corner >= 0.0) {
        return Err(format!(
            "rectangle corner radius must be finite and not negative, not {corner}"
        ));
    }
    Ok(())
}

pub(super) fn bounds(w: f64, h: f64) -> [f64; 4] {
    [0.0, 0.0, w, h]
}
