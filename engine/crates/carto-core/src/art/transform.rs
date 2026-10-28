//! Affine transforms of artwork (#846), in the order ADR 0015 fixes.
//!
//! A transform is `[a, b, c, d, e, f]`, child to parent:
//! `x' = a·x + c·y + e`, `y' = b·x + d·y + f` ([`apply_transform`]). Page
//! points have y down, so a positive angle turns clockwise on the page.
//!
//! - [`compose`]`(m, n)` is `m · n`: `n` applies first, then `m`.
//! - From parts, `M = T · R · S` ([`from_parts`]): scale first, then rotation,
//!   then translation; `a = sx·cos θ`, `b = sx·sin θ`, `c = −sy·sin θ`,
//!   `d = sy·cos θ`.
//! - An edit `X` (a rotation, a scale, a reflection) about a parent-space
//!   point `p` gives `T(p) · X · T(−p) · M` ([`about`], [`rotate_about`],
//!   [`scale_about`], [`reflect_about`]); a move is `T(dx, dy) · M`.
//! - [`decompose`] reads back `θ = atan2(b, a)`, `sx = hypot(a, b)`,
//!   `sy = det / sx` and the residual shear, so `from_parts` of the parts
//!   (with the shear) gives the matrix again.
//!
//! [`apply_transform`]: super::apply_transform

use serde::{Deserialize, Serialize};

/// A 2×3 affine transform, `[a, b, c, d, e, f]` (see the module
/// documentation).
pub type Affine = [f64; 6];

/// `m · n`: the transform that applies `n`, then `m`.
pub fn compose(m: &Affine, n: &Affine) -> Affine {
    let [ma, mb, mc, md, me, mf] = *m;
    let [na, nb, nc, nd, ne, nf] = *n;
    [
        ma * na + mc * nb,
        mb * na + md * nb,
        ma * nc + mc * nd,
        mb * nc + md * nd,
        ma * ne + mc * nf + me,
        mb * ne + md * nf + mf,
    ]
}

/// The inverse of `t`, or `None` when its determinant is zero or not finite
/// (a singular transform has no inverse).
pub fn invert(t: &Affine) -> Option<Affine> {
    let [a, b, c, d, e, f] = *t;
    let det = a * d - b * c;
    if det == 0.0 || !det.is_finite() {
        return None;
    }
    let inverse = [
        d / det,
        -b / det,
        -c / det,
        a / det,
        (c * f - d * e) / det,
        (b * e - a * f) / det,
    ];
    inverse.iter().all(|v| v.is_finite()).then_some(inverse)
}

/// The translation by `(dx, dy)`.
pub const fn translation(dx: f64, dy: f64) -> Affine {
    [1.0, 0.0, 0.0, 1.0, dx, dy]
}

/// `(sin θ, cos θ)` of `deg` degrees, exact at multiples of 90° so that a
/// quarter turn leaves no `6e-17` residue in the matrix.
fn sin_cos_deg(deg: f64) -> (f64, f64) {
    let turned = deg.rem_euclid(360.0);
    if turned == 0.0 {
        (0.0, 1.0)
    } else if turned == 90.0 {
        (1.0, 0.0)
    } else if turned == 180.0 {
        (0.0, -1.0)
    } else if turned == 270.0 {
        (-1.0, 0.0)
    } else {
        deg.to_radians().sin_cos()
    }
}

/// The rotation by `deg` degrees about the origin, positive clockwise on a
/// y-down page.
pub fn rotation(deg: f64) -> Affine {
    let (sin, cos) = sin_cos_deg(deg);
    [cos, sin, -sin, cos, 0.0, 0.0]
}

/// The scale by `sx` across and `sy` down about the origin; a negative
/// factor reflects.
pub const fn scaling(sx: f64, sy: f64) -> Affine {
    [sx, 0.0, 0.0, sy, 0.0, 0.0]
}

/// Which line a reflection mirrors across.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReflectAxis {
    /// Across the horizontal line through the origin: top and bottom swap
    /// (`y → −y`).
    Horizontal,
    /// Across the vertical line through the origin: left and right swap
    /// (`x → −x`).
    Vertical,
}

impl std::str::FromStr for ReflectAxis {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "horizontal" => Ok(ReflectAxis::Horizontal),
            "vertical" => Ok(ReflectAxis::Vertical),
            other => Err(format!(
                "unknown axis {other:?}; one of horizontal, vertical"
            )),
        }
    }
}

/// The reflection across `axis` through the origin.
pub const fn reflection(axis: ReflectAxis) -> Affine {
    match axis {
        ReflectAxis::Horizontal => scaling(1.0, -1.0),
        ReflectAxis::Vertical => scaling(-1.0, 1.0),
    }
}

/// `T(p) · x · T(−p)`: the edit `x` about the parent-space point `p`.
pub fn about(p: [f64; 2], x: &Affine) -> Affine {
    compose(
        &compose(&translation(p[0], p[1]), x),
        &translation(-p[0], -p[1]),
    )
}

/// `t` rotated by `deg` degrees (clockwise on the page) about the
/// parent-space point `p`: `T(p) · R · T(−p) · t`.
pub fn rotate_about(t: &Affine, p: [f64; 2], deg: f64) -> Affine {
    compose(&about(p, &rotation(deg)), t)
}

/// `t` scaled by `sx`, `sy` in parent axes about `p`:
/// `T(p) · S · T(−p) · t`.
pub fn scale_about(t: &Affine, p: [f64; 2], sx: f64, sy: f64) -> Affine {
    compose(&about(p, &scaling(sx, sy)), t)
}

/// `t` reflected across `axis` through `p`.
pub fn reflect_about(t: &Affine, p: [f64; 2], axis: ReflectAxis) -> Affine {
    compose(&about(p, &reflection(axis)), t)
}

/// `t` moved by `(dx, dy)` in the parent's space.
pub fn translate(t: &Affine, dx: f64, dy: f64) -> Affine {
    compose(&translation(dx, dy), t)
}

/// A transform read back as parts (ADR 0015): `M = T · R · S · K`, with
/// `K = [1, 0, shear, 1, 0, 0]` the residual shear (zero for any matrix
/// built from a translation, rotation and scale).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Decomposed {
    /// `[e, f]`.
    pub translate_pt: [f64; 2],
    /// `atan2(b, a)` in degrees, −180 to 180, positive clockwise.
    pub rotation_deg: f64,
    /// `[sx, sy]`: `sx = hypot(a, b)`, `sy = det / sx`; `sy` is negative for
    /// a reflection.
    pub scale: [f64; 2],
    /// The x shear left after rotation and scale, `(a·c + b·d) / sx²`.
    pub shear: f64,
}

/// `t` read back as parts; `None` when its first column is zero (the
/// matrix is singular, and validation refuses it anyway).
pub fn decompose(t: &Affine) -> Option<Decomposed> {
    let [a, b, c, d, e, f] = *t;
    let sx = a.hypot(b);
    if sx == 0.0 || !sx.is_finite() {
        return None;
    }
    let det = a * d - b * c;
    let sy = det / sx;
    let shear = (a * c + b * d) / (sx * sx);
    Some(Decomposed {
        translate_pt: [e, f],
        rotation_deg: b.atan2(a).to_degrees(),
        scale: [sx, sy],
        shear,
    })
}

/// `T · R · S`: the transform of a translation, a rotation by `deg` degrees
/// (clockwise on the page) and a scale, scale first.
pub fn from_parts(translate_pt: [f64; 2], deg: f64, sx: f64, sy: f64) -> Affine {
    compose(
        &compose(
            &translation(translate_pt[0], translate_pt[1]),
            &rotation(deg),
        ),
        &scaling(sx, sy),
    )
}

/// The parts of `parts`, including their shear, as a matrix again.
pub fn recompose(parts: &Decomposed) -> Affine {
    let [sx, sy] = parts.scale;
    compose(
        &from_parts(parts.translate_pt, parts.rotation_deg, sx, sy),
        &[1.0, 0.0, parts.shear, 1.0, 0.0, 0.0],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{IDENTITY, apply_transform};

    fn close(a: &Affine, b: &Affine, eps: f64) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() <= eps)
    }

    #[test]
    fn adr0015_e7_parts_compose_in_t_r_s_order() {
        // ADR0015-E7: T(56.693, 56.693) · R(30°) · S(2, 1).
        let t = from_parts([56.692913, 56.692913], 30.0, 2.0, 1.0);
        let expected = [1.732051, 1.0, -0.5, 0.866025, 56.692913, 56.692913];
        assert!(close(&t, &expected, 1e-6), "{t:?}");
        let [x, y] = apply_transform(&t, [10.0, 0.0]);
        assert!(
            (x - 74.013).abs() < 1e-3 && (y - 66.693).abs() < 1e-3,
            "{x}, {y}"
        );
        // Reading it back gives the parts, without shear.
        let parts = decompose(&t).unwrap();
        assert!((parts.rotation_deg - 30.0).abs() < 1e-12, "{parts:?}");
        assert!((parts.scale[0] - 2.0).abs() < 1e-12 && (parts.scale[1] - 1.0).abs() < 1e-12);
        assert!(parts.shear.abs() < 1e-12);
        assert_eq!(parts.translate_pt, [56.692913, 56.692913]);
        assert!(close(&recompose(&parts), &t, 1e-12));
    }

    #[test]
    fn edits_about_a_point_keep_that_point_and_invert_exactly() {
        let m = from_parts([100.0, 50.0], 10.0, 1.5, 0.75);
        let p = [120.0, 80.0];
        // The pivot's preimage under m maps to the pivot after the edit.
        let local = apply_transform(&invert(&m).unwrap(), p);
        for edited in [
            rotate_about(&m, p, 37.0),
            scale_about(&m, p, 2.0, -3.0),
            reflect_about(&m, p, ReflectAxis::Vertical),
            reflect_about(&m, p, ReflectAxis::Horizontal),
        ] {
            let back = apply_transform(&edited, local);
            assert!((back[0] - p[0]).abs() < 1e-9 && (back[1] - p[1]).abs() < 1e-9);
        }
        assert!(close(&compose(&m, &invert(&m).unwrap()), &IDENTITY, 1e-12));
        assert!(close(&compose(&invert(&m).unwrap(), &m), &IDENTITY, 1e-12));
        assert_eq!(invert(&[0.0, 0.0, 0.0, 0.0, 1.0, 1.0]), None);
        assert_eq!(invert(&[1.0, 2.0, 2.0, 4.0, 0.0, 0.0]), None);
        assert_eq!(translate(&m, 5.0, -5.0)[4..], [105.0, 45.0]);
    }

    #[test]
    fn rotation_is_clockwise_and_exact_at_quarter_turns() {
        // +x turns towards +y (down the page).
        let [x, y] = apply_transform(&rotation(90.0), [1.0, 0.0]);
        assert_eq!([x, y], [0.0, 1.0]);
        assert_eq!(rotation(180.0), [-1.0, 0.0, -0.0, -1.0, 0.0, 0.0]);
        assert_eq!(rotation(-90.0), rotation(270.0));
        assert_eq!(rotation(450.0), rotation(90.0));
        // Reflections are their own inverse; a reflected matrix reads back
        // with a negative sy.
        let r = reflect_about(&IDENTITY, [10.0, 0.0], ReflectAxis::Vertical);
        assert_eq!(r, [-1.0, 0.0, 0.0, 1.0, 20.0, 0.0]);
        assert_eq!(compose(&r, &r), IDENTITY);
        let parts = decompose(&r).unwrap();
        assert_eq!((parts.rotation_deg, parts.scale), (180.0, [1.0, -1.0]));
        assert_eq!("Vertical".parse(), Ok(ReflectAxis::Vertical));
        assert!("diagonal".parse::<ReflectAxis>().is_err());
        // A sheared matrix keeps its shear through decompose/recompose.
        let sheared = [1.0, 0.2, 0.7, 1.1, 3.0, 4.0];
        assert!(close(
            &recompose(&decompose(&sheared).unwrap()),
            &sheared,
            1e-12
        ));
    }
}
