//! Frozen comparison tolerances for M5 illustration, layout and print
//! results (#839, #365 task 5).
//!
//! #365 asks that the numeric tolerances and comparison methods be fixed
//! before any implementation result is evaluated, and that no test loosens
//! them afterwards to make a result pass. They are fixed here:
//!
//! | [`Tolerance`] | Bound | Method |
//! |---|---|---|
//! | [`GeometryAnalytic`](Tolerance::GeometryAnalytic) | 0.01 pt | Euclidean distance from the analytic value (points, bounds edges, lengths) |
//! | [`GeometryDerived`](Tolerance::GeometryDerived) | 0.05 pt | the same, for geometry computed by a boolean or an offset |
//! | [`ColorDeltaE2000`](Tolerance::ColorDeltaE2000) | ΔE00 1.0 | CIEDE2000 (kL = kC = kH = 1) between CIELAB values, the actual against the reference transform's |
//! | [`RasterDssim`](Tolerance::RasterDssim) | 0.02 | [`golden::dssim`], the golden-image score, unchanged ([`golden::THRESHOLD`]) |
//! | [`HardEdgeAlpha`](Tolerance::HardEdgeAlpha) | 2/255 | largest alpha difference on the reference's hard pixels ([`hard_edge_mask`]) |
//! | [`TextPosition`](Tolerance::TextPosition) | 0.1 pt | Euclidean distance between glyph origins |
//! | [`EffectExtent`](Tolerance::EffectExtent) | ±0.5 px at 300 dpi | the difference of an effect's measured extent from the expected physical extent, in 300 dpi pixels (0.12 pt) at every resolution |
//!
//! A [`Tolerance`] is an enum, not a number: a test names which bound
//! applies and cannot pass a wider one. The values change only by editing
//! [`Tolerance::bound`] together with the test that pins them
//! (`frozen_values`), in review.
//!
//! Every comparison returns a [`Report`] of one [`Measurement`] per bound it
//! checks, each with the measured value, the bound, the unit and where the
//! worst value was. [`Report::assert`] panics with all of them, so a failure
//! says which threshold failed and by how much:
//!
//! ```
//! use carto_testkit::tolerance::{self, Geometry};
//! let analytic = [[56.69291338582677, 56.69291338582677]]; // 20 mm, 20 mm
//! let actual = [[56.6929, 56.6929]];
//! tolerance::points(&analytic, &actual, Geometry::Analytic).assert("rectangle origin");
//! ```
//!
//! A comparison of nothing (no points, an empty mask, images of different
//! sizes, a non-finite value) fails: it never passes vacuously.

use std::fmt;

use crate::golden::{self, Image};

/// One frozen bound. See the module documentation for the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tolerance {
    /// Analytic geometry: 0.01 pt.
    GeometryAnalytic,
    /// Geometry after a boolean or an offset: 0.05 pt.
    GeometryDerived,
    /// Colour: CIEDE2000 1.0 against the reference transform.
    ColorDeltaE2000,
    /// Raster: the golden DSSIM threshold, 0.02.
    RasterDssim,
    /// Raster alpha on hard edges: 2/255.
    HardEdgeAlpha,
    /// Text: glyph origins within 0.1 pt.
    TextPosition,
    /// Effect extent (blur, shadow, glow): ±0.5 px at 300 dpi.
    EffectExtent,
}

impl Tolerance {
    /// Every bound, in the order of the module table.
    pub const ALL: [Tolerance; 7] = [
        Tolerance::GeometryAnalytic,
        Tolerance::GeometryDerived,
        Tolerance::ColorDeltaE2000,
        Tolerance::RasterDssim,
        Tolerance::HardEdgeAlpha,
        Tolerance::TextPosition,
        Tolerance::EffectExtent,
    ];

    /// The largest measured value that passes, in [`unit`](Self::unit).
    pub const fn bound(self) -> f64 {
        match self {
            Tolerance::GeometryAnalytic => 0.01,
            Tolerance::GeometryDerived => 0.05,
            Tolerance::ColorDeltaE2000 => 1.0,
            Tolerance::RasterDssim => golden::THRESHOLD,
            Tolerance::HardEdgeAlpha => 2.0,
            Tolerance::TextPosition => 0.1,
            Tolerance::EffectExtent => 0.5,
        }
    }

    pub const fn unit(self) -> &'static str {
        match self {
            Tolerance::GeometryAnalytic | Tolerance::GeometryDerived | Tolerance::TextPosition => {
                "pt"
            }
            Tolerance::ColorDeltaE2000 => "ΔE00",
            Tolerance::RasterDssim => "DSSIM",
            Tolerance::HardEdgeAlpha => "/255",
            Tolerance::EffectExtent => "px at 300 dpi",
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Tolerance::GeometryAnalytic => "geometry (analytic)",
            Tolerance::GeometryDerived => "geometry (after a boolean or offset)",
            Tolerance::ColorDeltaE2000 => "colour",
            Tolerance::RasterDssim => "raster DSSIM",
            Tolerance::HardEdgeAlpha => "raster alpha on hard edges",
            Tolerance::TextPosition => "text position",
            Tolerance::EffectExtent => "effect extent",
        }
    }
}

/// Which geometry bound applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Geometry {
    /// Geometry with an exact analytic value: 0.01 pt.
    Analytic,
    /// Geometry computed by a boolean or an offset: 0.05 pt.
    Derived,
}

impl Geometry {
    pub const fn tolerance(self) -> Tolerance {
        match self {
            Geometry::Analytic => Tolerance::GeometryAnalytic,
            Geometry::Derived => Tolerance::GeometryDerived,
        }
    }
}

/// One measured value against one bound.
#[derive(Clone, Debug, PartialEq)]
pub struct Measurement {
    pub tolerance: Tolerance,
    /// The worst value found, in the tolerance's unit. NaN or infinite when
    /// the inputs could not be compared; both fail.
    pub measured: f64,
    /// Where the worst value was, or why nothing could be compared.
    pub detail: String,
}

impl Measurement {
    /// Whether the measured value is within the bound (NaN is not).
    pub fn within(&self) -> bool {
        self.measured <= self.tolerance.bound()
    }

    fn unmeasurable(tolerance: Tolerance, detail: impl Into<String>) -> Self {
        Measurement {
            tolerance,
            measured: f64::INFINITY,
            detail: detail.into(),
        }
    }
}

impl fmt::Display for Measurement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let t = self.tolerance;
        write!(
            f,
            "{} {}: measured {} {}, bound {} {}",
            if self.within() { "PASS" } else { "FAIL" },
            t.name(),
            self.measured,
            t.unit(),
            t.bound(),
            t.unit()
        )?;
        if !self.detail.is_empty() {
            write!(f, " ({})", self.detail)?;
        }
        Ok(())
    }
}

/// What one comparison measured: one [`Measurement`] per bound it checks.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub measurements: Vec<Measurement>,
}

impl Report {
    fn one(measurement: Measurement) -> Self {
        Report {
            measurements: vec![measurement],
        }
    }

    /// Whether every measurement is within its bound.
    pub fn passed(&self) -> bool {
        !self.measurements.is_empty() && self.measurements.iter().all(Measurement::within)
    }

    /// The measurements that exceed their bound.
    pub fn failures(&self) -> impl Iterator<Item = &Measurement> {
        self.measurements.iter().filter(|m| !m.within())
    }

    /// The measurement against `tolerance`, if this comparison checked it.
    pub fn get(&self, tolerance: Tolerance) -> Option<&Measurement> {
        self.measurements.iter().find(|m| m.tolerance == tolerance)
    }

    /// Panic unless every measurement passes, printing each one with its
    /// measured value and bound. `what` names the compared thing.
    #[track_caller]
    pub fn assert(&self, what: &str) {
        if !self.passed() {
            panic!("{what}: outside the frozen M5 tolerance\n{self}");
        }
    }
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, m) in self.measurements.iter().enumerate() {
            if i > 0 {
                writeln!(f)?;
            }
            write!(f, "  {m}")?;
        }
        Ok(())
    }
}

/// The worst of `(value, detail)` pairs; NaN counts as worst of all.
fn worst(values: impl IntoIterator<Item = (f64, String)>) -> Option<(f64, String)> {
    let mut found: Option<(f64, String)> = None;
    for (value, detail) in values {
        let replace = match &found {
            None => true,
            Some((current, _)) => !current.is_nan() && (value.is_nan() || value > *current),
        };
        if replace {
            found = Some((value, detail));
        }
    }
    found
}

fn measure(
    tolerance: Tolerance,
    values: impl IntoIterator<Item = (f64, String)>,
    empty: &str,
) -> Report {
    Report::one(match worst(values) {
        Some((measured, detail)) => Measurement {
            tolerance,
            measured,
            detail,
        },
        None => Measurement::unmeasurable(tolerance, empty),
    })
}

fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn point_distances(tolerance: Tolerance, expected: &[[f64; 2]], actual: &[[f64; 2]]) -> Report {
    if expected.len() != actual.len() {
        return Report::one(Measurement::unmeasurable(
            tolerance,
            format!(
                "{} expected points, {} actual",
                expected.len(),
                actual.len()
            ),
        ));
    }
    measure(
        tolerance,
        expected.iter().zip(actual).enumerate().map(|(i, (e, a))| {
            (
                distance(*e, *a),
                format!("point {i}: expected {e:?}, actual {a:?}"),
            )
        }),
        "no points to compare",
    )
}

/// Points in page points against their analytic positions: the largest
/// Euclidean distance.
pub fn points(expected: &[[f64; 2]], actual: &[[f64; 2]], geometry: Geometry) -> Report {
    point_distances(geometry.tolerance(), expected, actual)
}

/// Bounds `[min_x, min_y, max_x, max_y]` in points: the largest difference
/// of one edge.
pub fn bounds(expected: [f64; 4], actual: [f64; 4], geometry: Geometry) -> Report {
    const EDGES: [&str; 4] = ["min_x", "min_y", "max_x", "max_y"];
    measure(
        geometry.tolerance(),
        EDGES.iter().enumerate().map(|(i, edge)| {
            (
                (expected[i] - actual[i]).abs(),
                format!("{edge}: expected {}, actual {}", expected[i], actual[i]),
            )
        }),
        "no edges",
    )
}

/// A length in points (a width, a radius, an offset distance).
pub fn length(expected: f64, actual: f64, geometry: Geometry) -> Report {
    measure(
        geometry.tolerance(),
        [(
            (expected - actual).abs(),
            format!("expected {expected}, actual {actual}"),
        )],
        "no length",
    )
}

/// An area in square points, bounded by the outline moving by at most the
/// geometry bound: the area difference divided by the outline's
/// `perimeter_pt` is the mean displacement of the outline, compared with the
/// bound in points.
pub fn area(expected_pt2: f64, actual_pt2: f64, perimeter_pt: f64, geometry: Geometry) -> Report {
    let tolerance = geometry.tolerance();
    if !(perimeter_pt.is_finite() && perimeter_pt > 0.0) {
        return Report::one(Measurement::unmeasurable(
            tolerance,
            format!("perimeter {perimeter_pt} pt is not positive"),
        ));
    }
    let difference = (expected_pt2 - actual_pt2).abs();
    measure(
        tolerance,
        [(
            difference / perimeter_pt,
            format!(
                "expected {expected_pt2} pt², actual {actual_pt2} pt², \
                 difference {difference} pt² over a {perimeter_pt} pt outline"
            ),
        )],
        "no area",
    )
}

/// Points sampled from a computed curve against an analytic one given by
/// its distance function (`|p − c| − r` for a circle of radius `r`): the
/// largest absolute distance.
pub fn distance_to(
    samples: &[[f64; 2]],
    distance: impl Fn([f64; 2]) -> f64,
    geometry: Geometry,
) -> Report {
    measure(
        geometry.tolerance(),
        samples
            .iter()
            .enumerate()
            .map(|(i, p)| (distance(*p).abs(), format!("sample {i} at {p:?}"))),
        "no samples to compare",
    )
}

/// Glyph origins in page points against the expected ones.
pub fn text_positions(expected: &[[f64; 2]], actual: &[[f64; 2]]) -> Report {
    point_distances(Tolerance::TextPosition, expected, actual)
}

/// A CIELAB colour (L\* 0–100, a\*, b\*).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lab {
    pub l: f64,
    pub a: f64,
    pub b: f64,
}

impl Lab {
    pub const fn new(l: f64, a: f64, b: f64) -> Self {
        Lab { l, a, b }
    }

    /// The reference transform for sRGB colours: the sRGB curve, the
    /// Bradford-adapted sRGB→XYZ(D50) matrix and CIELAB on the D50 white,
    /// which is the ICC profile connection space. A colour managed through
    /// another profile is compared with that profile's reference transform
    /// instead (the test supplies its Lab values).
    pub fn from_srgb8([r, g, b]: [u8; 3]) -> Self {
        let linear = |c: u8| {
            let c = c as f64 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        let (r, g, b) = (linear(r), linear(g), linear(b));
        let x = 0.436_074_7 * r + 0.385_064_9 * g + 0.143_080_4 * b;
        let y = 0.222_504_5 * r + 0.716_878_6 * g + 0.060_616_9 * b;
        let z = 0.013_932_2 * r + 0.097_104_5 * g + 0.714_173_3 * b;
        let f = |t: f64| {
            if t > 216.0 / 24389.0 {
                t.cbrt()
            } else {
                (24389.0 / 27.0 * t + 16.0) / 116.0
            }
        };
        let (fx, fy, fz) = (f(x / 0.964_22), f(y), f(z / 0.825_21));
        Lab::new(116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz))
    }
}

/// CIEDE2000 colour difference (Sharma, Wu and Dalal 2005), with the
/// parametric factors kL = kC = kH = 1.
pub fn delta_e2000(reference: Lab, actual: Lab) -> f64 {
    use std::f64::consts::PI;
    let deg = |r: f64| r * 180.0 / PI;
    let rad = |d: f64| d * PI / 180.0;
    let (l1, a1, b1) = (reference.l, reference.a, reference.b);
    let (l2, a2, b2) = (actual.l, actual.a, actual.b);
    let c_mean = (a1.hypot(b1) + a2.hypot(b2)) / 2.0;
    let pow7 = |c: f64| c.powi(7);
    let g = 0.5 * (1.0 - (pow7(c_mean) / (pow7(c_mean) + pow7(25.0))).sqrt());
    let (a1p, a2p) = ((1.0 + g) * a1, (1.0 + g) * a2);
    let (c1p, c2p) = (a1p.hypot(b1), a2p.hypot(b2));
    let hue = |b: f64, a: f64| {
        if a == 0.0 && b == 0.0 {
            0.0
        } else {
            deg(b.atan2(a)).rem_euclid(360.0)
        }
    };
    let (h1p, h2p) = (hue(b1, a1p), hue(b2, a2p));
    let delta_l = l2 - l1;
    let delta_c = c2p - c1p;
    let chroma_product = c1p * c2p;
    let delta_h_angle = if chroma_product == 0.0 {
        0.0
    } else if (h2p - h1p).abs() <= 180.0 {
        h2p - h1p
    } else if h2p - h1p > 180.0 {
        h2p - h1p - 360.0
    } else {
        h2p - h1p + 360.0
    };
    let delta_h = 2.0 * chroma_product.sqrt() * rad(delta_h_angle / 2.0).sin();
    let l_mean = (l1 + l2) / 2.0;
    let cp_mean = (c1p + c2p) / 2.0;
    let hp_mean = if chroma_product == 0.0 {
        h1p + h2p
    } else if (h1p - h2p).abs() <= 180.0 {
        (h1p + h2p) / 2.0
    } else if h1p + h2p < 360.0 {
        (h1p + h2p + 360.0) / 2.0
    } else {
        (h1p + h2p - 360.0) / 2.0
    };
    let t = 1.0 - 0.17 * rad(hp_mean - 30.0).cos()
        + 0.24 * rad(2.0 * hp_mean).cos()
        + 0.32 * rad(3.0 * hp_mean + 6.0).cos()
        - 0.20 * rad(4.0 * hp_mean - 63.0).cos();
    let delta_theta = 30.0 * (-((hp_mean - 275.0) / 25.0).powi(2)).exp();
    let r_c = 2.0 * (pow7(cp_mean) / (pow7(cp_mean) + pow7(25.0))).sqrt();
    let l50 = (l_mean - 50.0).powi(2);
    let s_l = 1.0 + 0.015 * l50 / (20.0 + l50).sqrt();
    let s_c = 1.0 + 0.045 * cp_mean;
    let s_h = 1.0 + 0.015 * cp_mean * t;
    let r_t = -rad(2.0 * delta_theta).sin() * r_c;
    let (dl, dc, dh) = (delta_l / s_l, delta_c / s_c, delta_h / s_h);
    (dl * dl + dc * dc + dh * dh + r_t * dc * dh).sqrt()
}

/// One colour against its reference-transform value.
pub fn color(reference: Lab, actual: Lab) -> Report {
    colors(&[reference], &[actual])
}

/// Colours against their reference-transform values: the largest ΔE00.
pub fn colors(reference: &[Lab], actual: &[Lab]) -> Report {
    let tolerance = Tolerance::ColorDeltaE2000;
    if reference.len() != actual.len() {
        return Report::one(Measurement::unmeasurable(
            tolerance,
            format!(
                "{} reference colours, {} actual",
                reference.len(),
                actual.len()
            ),
        ));
    }
    measure(
        tolerance,
        reference.iter().zip(actual).enumerate().map(|(i, (r, a))| {
            (
                delta_e2000(*r, *a),
                format!("colour {i}: reference {r:?}, actual {a:?}"),
            )
        }),
        "no colours to compare",
    )
}

fn image_problem(image: &Image) -> Option<String> {
    let expected = image.width as usize * image.height as usize * 4;
    if image.width == 0 || image.height == 0 {
        Some(format!("an empty {}×{} image", image.width, image.height))
    } else if image.rgba.len() != expected {
        Some(format!(
            "{} bytes is not a {}×{} RGBA image",
            image.rgba.len(),
            image.width,
            image.height
        ))
    } else {
        None
    }
}

fn comparable(reference: &Image, actual: &Image) -> Result<(), String> {
    if let Some(problem) = image_problem(reference) {
        return Err(format!("reference: {problem}"));
    }
    if let Some(problem) = image_problem(actual) {
        return Err(format!("actual: {problem}"));
    }
    if (reference.width, reference.height) != (actual.width, actual.height) {
        return Err(format!(
            "the reference is {}×{} but the actual image is {}×{}",
            reference.width, reference.height, actual.width, actual.height
        ));
    }
    Ok(())
}

/// The reference's hard pixels: the pixel and its eight neighbours are all
/// fully clear or fully opaque. That covers both sides of every hard
/// (un-anti-aliased, pixel-aligned) edge, such as a knockout band, and the
/// flat areas between edges, and leaves out anti-aliased edges, whose
/// alpha may move with a sub-pixel shift.
pub fn hard_edge_mask(reference: &Image) -> Vec<bool> {
    let (w, h) = (reference.width as usize, reference.height as usize);
    if image_problem(reference).is_some() {
        return Vec::new();
    }
    let alpha = |x: usize, y: usize| reference.rgba[(y * w + x) * 4 + 3];
    let mut mask = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut hard = true;
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    hard &= matches!(alpha(nx, ny), 0 | 255);
                }
            }
            mask[y * w + x] = hard;
        }
    }
    mask
}

fn alpha_measurement(reference: &Image, actual: &Image, mask: &[bool]) -> Measurement {
    let tolerance = Tolerance::HardEdgeAlpha;
    if let Err(problem) = comparable(reference, actual) {
        return Measurement::unmeasurable(tolerance, problem);
    }
    let w = reference.width as usize;
    if mask.len() != w * reference.height as usize {
        return Measurement::unmeasurable(
            tolerance,
            format!(
                "the mask has {} entries for {} pixels",
                mask.len(),
                w * reference.height as usize
            ),
        );
    }
    let found = worst(mask.iter().enumerate().filter(|(_, m)| **m).map(|(i, _)| {
        let (r, a) = (reference.rgba[i * 4 + 3], actual.rgba[i * 4 + 3]);
        (
            r.abs_diff(a) as f64,
            format!(
                "pixel ({}, {}): reference alpha {r}, actual {a}",
                i % w,
                i / w
            ),
        )
    }));
    match found {
        Some((measured, detail)) => Measurement {
            tolerance,
            measured,
            detail,
        },
        None => Measurement::unmeasurable(tolerance, "the mask selects no pixels"),
    }
}

/// Alpha on the pixels `mask` selects (row-major, one entry per pixel): the
/// largest difference in 8-bit levels. An empty selection fails.
pub fn alpha_in(reference: &Image, actual: &Image, mask: &[bool]) -> Report {
    Report::one(alpha_measurement(reference, actual, mask))
}

/// Alpha on the reference's [`hard_edge_mask`]. A reference without hard
/// pixels fails; use [`raster`] for images that may have none.
pub fn hard_edge_alpha(reference: &Image, actual: &Image) -> Report {
    alpha_in(reference, actual, &hard_edge_mask(reference))
}

/// A rendering against its reference: [`golden::dssim`] under the golden
/// threshold, and alpha within 2/255 on the reference's hard pixels. A
/// reference with no hard pixel (everything anti-aliased or translucent)
/// reports the alpha check as not applicable and passes it.
pub fn raster(reference: &Image, actual: &Image) -> Report {
    if let Err(problem) = comparable(reference, actual) {
        return Report {
            measurements: vec![
                Measurement::unmeasurable(Tolerance::RasterDssim, problem.clone()),
                Measurement::unmeasurable(Tolerance::HardEdgeAlpha, problem),
            ],
        };
    }
    let score = golden::dssim(
        &reference.rgba,
        &actual.rgba,
        reference.width,
        reference.height,
    );
    let dssim = Measurement {
        tolerance: Tolerance::RasterDssim,
        measured: score,
        detail: "worst 64×64 tile".into(),
    };
    let mask = hard_edge_mask(reference);
    let alpha = if mask.iter().any(|m| *m) {
        alpha_measurement(reference, actual, &mask)
    } else {
        Measurement {
            tolerance: Tolerance::HardEdgeAlpha,
            measured: 0.0,
            detail: "not applicable: the reference has no hard pixels".into(),
        }
    };
    Report {
        measurements: vec![dssim, alpha],
    }
}

/// The reference resolution of [`Tolerance::EffectExtent`].
pub const EFFECT_REFERENCE_DPI: f64 = 300.0;

/// An effect's extent (a blur radius, a shadow offset, a glow width)
/// measured as `measured_px` in a rendering at `dpi`, against the expected
/// physical extent `expected_pt`. The difference is compared in 300 dpi
/// pixels, so the bound is the same physical 0.12 pt at every resolution:
/// 0.25 px at 150 dpi, 0.5 px at 300 dpi, 1 px at 600 dpi.
pub fn effect_extent(expected_pt: f64, measured_px: f64, dpi: f64) -> Report {
    let tolerance = Tolerance::EffectExtent;
    if !(dpi.is_finite() && dpi > 0.0) {
        return Report::one(Measurement::unmeasurable(
            tolerance,
            format!("{dpi} dpi is not a resolution"),
        ));
    }
    let expected_px = expected_pt * dpi / 72.0;
    let difference_px = (measured_px - expected_px).abs();
    measure(
        tolerance,
        [(
            difference_px * EFFECT_REFERENCE_DPI / dpi,
            format!(
                "expected {expected_pt} pt = {expected_px} px at {dpi} dpi, \
                 measured {measured_px} px, {difference_px} px off at {dpi} dpi"
            ),
        )],
        "no extent",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The frozen values. Changing one is a reviewed decision recorded in
    /// #365, never a fix for a failing render.
    #[test]
    fn frozen_values() {
        let bounds: Vec<(Tolerance, f64, &str)> = Tolerance::ALL
            .iter()
            .map(|t| (*t, t.bound(), t.unit()))
            .collect();
        assert_eq!(
            bounds,
            [
                (Tolerance::GeometryAnalytic, 0.01, "pt"),
                (Tolerance::GeometryDerived, 0.05, "pt"),
                (Tolerance::ColorDeltaE2000, 1.0, "ΔE00"),
                (Tolerance::RasterDssim, 0.02, "DSSIM"),
                (Tolerance::HardEdgeAlpha, 2.0, "/255"),
                (Tolerance::TextPosition, 0.1, "pt"),
                (Tolerance::EffectExtent, 0.5, "px at 300 dpi"),
            ]
        );
        assert_eq!(Tolerance::RasterDssim.bound(), golden::THRESHOLD);
        assert_eq!(EFFECT_REFERENCE_DPI, 300.0);
    }

    fn pass(report: Report, tolerance: Tolerance) -> Report {
        assert!(report.passed(), "expected a pass:\n{report}");
        assert_eq!(report.get(tolerance).map(|m| m.tolerance), Some(tolerance));
        report
    }

    fn fail(report: Report, tolerance: Tolerance) -> Report {
        assert!(!report.passed(), "expected a failure:\n{report}");
        let failed: Vec<Tolerance> = report.failures().map(|m| m.tolerance).collect();
        assert_eq!(failed, [tolerance], "{report}");
        report
    }

    #[test]
    fn points_pass_and_fail_on_each_geometry_bound() {
        let e = [[10.0, 20.0], [30.0, 40.0]];
        let near = [[10.0, 20.0], [30.0054, 40.0072]]; // 0.009 pt
        pass(
            points(&e, &near, Geometry::Analytic),
            Tolerance::GeometryAnalytic,
        );
        let off = [[10.0, 20.0], [30.0, 40.011]];
        let r = fail(
            points(&e, &off, Geometry::Analytic),
            Tolerance::GeometryAnalytic,
        );
        assert!(r.to_string().contains("point 1"), "{r}");
        pass(
            points(&e, &off, Geometry::Derived),
            Tolerance::GeometryDerived,
        );
        let far = [[10.051, 20.0], [30.0, 40.0]];
        fail(
            points(&e, &far, Geometry::Derived),
            Tolerance::GeometryDerived,
        );
    }

    #[test]
    fn nothing_compared_never_passes() {
        fail(
            points(&[], &[], Geometry::Analytic),
            Tolerance::GeometryAnalytic,
        );
        let r = fail(
            points(&[[0.0, 0.0]], &[], Geometry::Analytic),
            Tolerance::GeometryAnalytic,
        );
        assert!(r.to_string().contains("1 expected points, 0 actual"), "{r}");
        let nan = fail(
            points(
                &[[0.0, 0.0], [1.0, 1.0]],
                &[[f64::NAN, 0.0], [1.0, 1.0]],
                Geometry::Derived,
            ),
            Tolerance::GeometryDerived,
        );
        assert!(nan.measurements[0].measured.is_nan(), "{nan}");
        fail(text_positions(&[], &[]), Tolerance::TextPosition);
        fail(colors(&[], &[]), Tolerance::ColorDeltaE2000);
        fail(
            distance_to(&[], |_| 0.0, Geometry::Analytic),
            Tolerance::GeometryAnalytic,
        );
        fail(
            area(1.0, 1.0, 0.0, Geometry::Analytic),
            Tolerance::GeometryAnalytic,
        );
        fail(effect_extent(1.0, 1.0, 0.0), Tolerance::EffectExtent);
    }

    #[test]
    fn bounds_and_lengths_pass_and_fail() {
        let e = [0.0, 0.0, 100.0, 50.0];
        pass(
            bounds(e, [0.004, -0.009, 100.0, 50.01], Geometry::Analytic),
            Tolerance::GeometryAnalytic,
        );
        let r = fail(
            bounds(e, [0.0, 0.0, 100.02, 50.0], Geometry::Analytic),
            Tolerance::GeometryAnalytic,
        );
        assert!(r.to_string().contains("max_x"), "{r}");
        pass(
            length(25.0, 25.049, Geometry::Derived),
            Tolerance::GeometryDerived,
        );
        fail(
            length(25.0, 25.06, Geometry::Derived),
            Tolerance::GeometryDerived,
        );
    }

    #[test]
    fn area_is_bounded_by_the_outline_moving_by_the_bound() {
        // A 100 pt square: perimeter 400 pt, so 0.01 pt is 4 pt² of area.
        pass(
            area(10_000.0, 10_003.9, 400.0, Geometry::Analytic),
            Tolerance::GeometryAnalytic,
        );
        fail(
            area(10_000.0, 10_004.1, 400.0, Geometry::Analytic),
            Tolerance::GeometryAnalytic,
        );
        // 0.05 pt after a boolean: 20 pt².
        pass(
            area(10_000.0, 9_980.5, 400.0, Geometry::Derived),
            Tolerance::GeometryDerived,
        );
        fail(
            area(10_000.0, 9_979.0, 400.0, Geometry::Derived),
            Tolerance::GeometryDerived,
        );
    }

    /// Samples of a four-cubic "circle" (k = 4(√2 − 1)/3) of radius `r` at
    /// the origin, one quarter (the others are symmetric).
    fn cubic_circle_quarter(r: f64) -> Vec<[f64; 2]> {
        let k = 4.0 * (2f64.sqrt() - 1.0) / 3.0;
        let p = [[r, 0.0], [r, k * r], [k * r, r], [0.0, r]];
        (0..=1000)
            .map(|i| {
                let t = i as f64 / 1000.0;
                let m = 1.0 - t;
                let w = [m * m * m, 3.0 * m * m * t, 3.0 * m * t * t, t * t * t];
                [0, 1].map(|c| (0..4).map(|j| w[j] * p[j][c]).sum())
            })
            .collect()
    }

    #[test]
    fn distance_to_an_analytic_circle() {
        // The four-cubic circle departs from the true circle by 2.725e-4 r:
        // 0.0136 pt at r = 50 (outside the analytic bound, inside the
        // derived one) and 0.0082 pt at r = 30.
        let circle = |r: f64| move |p: [f64; 2]| p[0].hypot(p[1]) - r;
        let r50 = cubic_circle_quarter(50.0);
        let failed = fail(
            distance_to(&r50, circle(50.0), Geometry::Analytic),
            Tolerance::GeometryAnalytic,
        );
        let measured = failed.measurements[0].measured;
        assert!((measured - 0.013_626).abs() < 1e-5, "{failed}");
        pass(
            distance_to(&r50, circle(50.0), Geometry::Derived),
            Tolerance::GeometryDerived,
        );
        let r30 = cubic_circle_quarter(30.0);
        pass(
            distance_to(&r30, circle(30.0), Geometry::Analytic),
            Tolerance::GeometryAnalytic,
        );
    }

    #[test]
    fn text_positions_pass_and_fail() {
        let e = [[72.0, 100.0], [79.5, 100.0], [86.25, 100.0]];
        pass(
            text_positions(&e, &[[72.0, 100.0], [79.59, 100.0], [86.25, 100.04]]),
            Tolerance::TextPosition,
        );
        fail(
            text_positions(&e, &[[72.0, 100.0], [79.5, 100.0], [86.36, 100.0]]),
            Tolerance::TextPosition,
        );
    }

    /// Sharma, Wu and Dalal (2005), table 1: pairs that exercise the hue
    /// wrap, the a′ rescaling and the rotation term.
    #[test]
    fn ciede2000_matches_the_published_test_data() {
        let pairs = [
            ((50.0, 2.6772, -79.7751), (50.0, 0.0, -82.7485), 2.0425),
            ((50.0, 0.0, 0.0), (50.0, -1.0, 2.0), 2.3669),
            ((50.0, 2.49, -0.001), (50.0, -2.49, 0.0009), 7.1792),
            ((50.0, 2.49, -0.001), (50.0, -2.49, 0.0011), 7.2195),
            ((50.0, -0.001, 2.49), (50.0, 0.0009, -2.49), 4.8045),
            ((50.0, 2.5, 0.0), (73.0, 25.0, -18.0), 27.1492),
            (
                (60.2574, -34.0099, 36.2677),
                (60.4626, -34.1751, 39.4387),
                1.2644,
            ),
            ((2.0776, 0.0795, -1.135), (0.9033, -0.0636, -0.5514), 0.9082),
            ((50.0, 2.5, 0.0), (50.0, 3.1736, 0.5854), 1.0),
        ];
        for ((l1, a1, b1), (l2, a2, b2), expected) in pairs {
            let (x, y) = (Lab::new(l1, a1, b1), Lab::new(l2, a2, b2));
            let forward = delta_e2000(x, y);
            assert!((forward - expected).abs() < 5e-5, "{x:?} {y:?}: {forward}");
            assert!((delta_e2000(y, x) - forward).abs() < 1e-9, "symmetric");
        }
        assert_eq!(
            delta_e2000(Lab::new(40.0, 10.0, -5.0), Lab::new(40.0, 10.0, -5.0)),
            0.0
        );
    }

    #[test]
    fn colour_passes_and_fails_at_delta_e_one() {
        pass(
            color(
                Lab::new(2.0776, 0.0795, -1.135),
                Lab::new(0.9033, -0.0636, -0.5514),
            ),
            Tolerance::ColorDeltaE2000,
        );
        let r = fail(
            colors(
                &[
                    Lab::new(50.0, 0.0, 0.0),
                    Lab::new(60.2574, -34.0099, 36.2677),
                ],
                &[
                    Lab::new(50.0, 0.0, 0.0),
                    Lab::new(60.4626, -34.1751, 39.4387),
                ],
            ),
            Tolerance::ColorDeltaE2000,
        );
        assert!(r.to_string().contains("colour 1"), "{r}");
    }

    #[test]
    fn srgb_reference_transform_is_icc_d50() {
        let white = Lab::from_srgb8([255, 255, 255]);
        assert!(
            white.l > 99.9999 && white.a.abs() < 1e-3 && white.b.abs() < 1e-3,
            "{white:?}"
        );
        let black = Lab::from_srgb8([0, 0, 0]);
        assert_eq!((black.l, black.a, black.b), (0.0, 0.0, 0.0));
        // sRGB red in D50 CIELAB, as ICC colour management reports it.
        let red = Lab::from_srgb8([255, 0, 0]);
        assert!(
            delta_e2000(red, Lab::new(54.29, 80.80, 69.89)) < 0.01,
            "{red:?}"
        );
        // #cc3333 against #cd3333: one level of red is far inside ΔE 1.
        pass(
            color(
                Lab::from_srgb8([0xcc, 0x33, 0x33]),
                Lab::from_srgb8([0xcd, 0x33, 0x33]),
            ),
            Tolerance::ColorDeltaE2000,
        );
        fail(
            color(
                Lab::from_srgb8([0xcc, 0x33, 0x33]),
                Lab::from_srgb8([0xd4, 0x33, 0x33]),
            ),
            Tolerance::ColorDeltaE2000,
        );
    }

    const W: u32 = 64;
    const H: u32 = 64;

    /// Clear paper with an opaque, pixel-aligned dark square (a hard edge on
    /// every side) and an anti-aliased column at x = 50.
    fn hard_square(size: u32) -> Image {
        let mut rgba = vec![0u8; (W * H * 4) as usize];
        for y in 0..H {
            for x in 0..W {
                let i = ((y * W + x) * 4) as usize;
                if (16..16 + size).contains(&x) && (16..16 + size).contains(&y) {
                    rgba[i..i + 4].copy_from_slice(&[30, 40, 50, 255]);
                } else if x == 50 {
                    rgba[i..i + 4].copy_from_slice(&[30, 40, 50, 128]);
                }
            }
        }
        Image {
            width: W,
            height: H,
            rgba,
        }
    }

    fn set_alpha(image: &mut Image, x: u32, y: u32, alpha: u8) {
        image.rgba[((y * W + x) * 4 + 3) as usize] = alpha;
    }

    #[test]
    fn hard_edge_mask_leaves_out_anti_aliased_pixels() {
        let mask = hard_edge_mask(&hard_square(20));
        let at = |x: u32, y: u32| mask[(y * W + x) as usize];
        assert!(
            at(16, 16) && at(15, 16) && at(35, 35) && at(36, 30),
            "both sides of the edge"
        );
        assert!(
            !at(50, 10) && !at(49, 10) && !at(51, 10),
            "the anti-aliased column"
        );
        assert!(at(48, 10) && at(52, 10));
    }

    #[test]
    fn raster_passes_identical_images_and_reports_which_bound_failed() {
        let reference = hard_square(20);
        let report = pass(
            raster(&reference, &reference.clone()),
            Tolerance::RasterDssim,
        );
        assert_eq!(report.measurements.len(), 2);
        assert_eq!(report.get(Tolerance::HardEdgeAlpha).unwrap().measured, 0.0);

        // Alpha 3/255 at the edge of the knockout: invisible to DSSIM,
        // outside the hard-edge bound.
        let mut faint = reference.clone();
        set_alpha(&mut faint, 15, 20, 3);
        let r = fail(raster(&reference, &faint), Tolerance::HardEdgeAlpha);
        assert!(r.get(Tolerance::RasterDssim).unwrap().within(), "{r}");
        assert!(r.to_string().contains("pixel (15, 20)"), "{r}");
        let mut within = reference.clone();
        set_alpha(&mut within, 15, 20, 2);
        pass(raster(&reference, &within), Tolerance::HardEdgeAlpha);

        // An opaque partial-alpha change on an anti-aliased pixel is not a
        // hard edge; a much larger square fails DSSIM.
        let mut soft = reference.clone();
        set_alpha(&mut soft, 50, 10, 140);
        pass(raster(&reference, &soft), Tolerance::HardEdgeAlpha);
        let larger = hard_square(24);
        let r = raster(&reference, &larger);
        assert!(!r.get(Tolerance::RasterDssim).unwrap().within(), "{r}");
    }

    #[test]
    fn raster_size_mismatch_fails_both_bounds() {
        let reference = hard_square(20);
        let small = Image {
            width: 2,
            height: 2,
            rgba: vec![0; 16],
        };
        let r = raster(&reference, &small);
        assert_eq!(r.failures().count(), 2, "{r}");
        assert!(
            r.to_string().contains("64×64") && r.to_string().contains("2×2"),
            "{r}"
        );
        let broken = Image {
            width: W,
            height: H,
            rgba: vec![0; 7],
        };
        assert_eq!(raster(&reference, &broken).failures().count(), 2);
    }

    #[test]
    fn alpha_in_a_mask_and_hard_edges() {
        let reference = hard_square(20);
        let mut band = reference.clone();
        set_alpha(&mut band, 20, 20, 252);
        pass(
            hard_edge_alpha(&reference, &reference),
            Tolerance::HardEdgeAlpha,
        );
        fail(hard_edge_alpha(&reference, &band), Tolerance::HardEdgeAlpha);
        let mut mask = vec![false; (W * H) as usize];
        fail(alpha_in(&reference, &band, &mask), Tolerance::HardEdgeAlpha);
        mask[(20 * W + 21) as usize] = true;
        pass(alpha_in(&reference, &band, &mask), Tolerance::HardEdgeAlpha);
        // A reference without any hard pixel cannot be checked by itself.
        let translucent = Image {
            width: 4,
            height: 4,
            rgba: vec![128; 64],
        };
        fail(
            hard_edge_alpha(&translucent, &translucent),
            Tolerance::HardEdgeAlpha,
        );
        let r = pass(raster(&translucent, &translucent), Tolerance::RasterDssim);
        assert!(r.to_string().contains("not applicable"), "{r}");
    }

    #[test]
    fn effect_extent_is_physical_at_every_resolution() {
        // 10 pt is 41.667 px at 300 dpi; 0.5 px either side passes.
        pass(effect_extent(10.0, 42.1, 300.0), Tolerance::EffectExtent);
        pass(effect_extent(10.0, 41.2, 300.0), Tolerance::EffectExtent);
        fail(effect_extent(10.0, 42.2, 300.0), Tolerance::EffectExtent);
        // At 150 dpi the same 0.12 pt is 0.25 px (20.833 px expected).
        pass(effect_extent(10.0, 21.05, 150.0), Tolerance::EffectExtent);
        fail(effect_extent(10.0, 21.1, 150.0), Tolerance::EffectExtent);
        // At 600 dpi it is 1 px (83.333 px expected).
        pass(effect_extent(10.0, 84.3, 600.0), Tolerance::EffectExtent);
        let r = fail(effect_extent(10.0, 84.4, 600.0), Tolerance::EffectExtent);
        assert!(r.to_string().contains("at 600 dpi"), "{r}");
    }

    #[test]
    fn assert_prints_the_measured_value_and_the_bound() {
        let report = points(&[[0.0, 0.0]], &[[0.0, 0.25]], Geometry::Analytic);
        let message = std::panic::catch_unwind(|| report.assert("title baseline"))
            .unwrap_err()
            .downcast::<String>()
            .unwrap();
        assert!(message.contains("title baseline"), "{message}");
        assert!(
            message.contains("FAIL geometry (analytic): measured 0.25 pt, bound 0.01 pt"),
            "{message}"
        );
        points(&[[0.0, 0.0]], &[[0.0, 0.005]], Geometry::Analytic).assert("passes");
    }
}
