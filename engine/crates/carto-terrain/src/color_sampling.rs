//! Color sampling V1 in absolute processing-grid pixel-corner coordinates.
//!
//! Area sampling treats source cells as constant premultiplied linear RGBA and
//! integrates their overlap with a convex quad. Bilinear reconstruction places
//! source samples at (column + 0.5, row + 0.5). Both use nonnegative weights and
//! include missing/outside support as transparent coverage, never renormalizing
//! to just the valid donors. Transform selection/subdivision belongs to callers.
use crate::{TerrainMemoryReservation, TerrainReadControl, TerrainReadError};
use carto_core::terrain::GridWindow;

type Result<T> = std::result::Result<T, TerrainReadError>;
type Point = [f64; 2];
// Includes the two clipping buffers, canonical quad, accumulators and bounded
// temporaries. There are no per-footprint heap allocations in this module.
const SCRATCH_BYTES: u64 = 2048;
// Keep cell edges and half-cell centres representable, including a neighbouring
// cell. Coordinates beyond this are refused rather than cast/saturated to i64.
const MAX_COORDINATE: f64 = (1u64 << 50) as f64;
const ROUND_OFF: f64 = 64.0 * f64::EPSILON;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorSamplingLimits {
    pub max_cells_per_footprint: u64,
    pub max_total_contributions: u64,
}
impl Default for ColorSamplingLimits {
    fn default() -> Self {
        Self {
            max_cells_per_footprint: 65_536,
            max_total_contributions: 64_000_000,
        }
    }
}

pub struct ColorSamplerV1 {
    limits: ColorSamplingLimits,
    control: TerrainReadControl,
    contributions: u64,
    _scratch: TerrainMemoryReservation,
}
impl ColorSamplerV1 {
    pub fn new(limits: ColorSamplingLimits, control: &TerrainReadControl) -> Result<Self> {
        if limits.max_cells_per_footprint == 0 || limits.max_total_contributions == 0 {
            return Err(TerrainReadError::InvalidConfiguration(
                "color sampling work limits must be nonzero".into(),
            ));
        }
        let scratch = control.reserve_bytes(SCRATCH_BYTES)?;
        Ok(Self {
            limits,
            control: control.clone(),
            contributions: 0,
            _scratch: scratch,
        })
    }

    /// Admitted area bounding-box cell tests plus nonzero bilinear donors.
    /// Missing/zero-overlap area candidates also count, bounding clipping work.
    /// Work that encounters a source error/cancellation remains charged.
    pub fn contributions(&self) -> u64 {
        self.contributions
    }

    /// Integrate a strictly convex, nondegenerate quad, in either winding.
    /// The conservative bounding-box cap can reject a very thin rotated quad.
    /// Coordinates must be finite and within ±2^50 source pixels.
    pub fn sample_area(
        &mut self,
        footprint: [[f64; 2]; 4],
        read: impl FnMut(i64, i64) -> Result<Option<[f32; 4]>>,
    ) -> Result<[f64; 4]> {
        self.area(footprint, None, read)
    }

    /// Integrate only the known rectangular source support. Cells outside these
    /// bounds are exactly transparent and require no callback/work. Weights keep
    /// the whole original footprint denominator, including outside coverage.
    pub fn sample_area_in_bounds(
        &mut self,
        footprint: [[f64; 2]; 4],
        bounds: GridWindow,
        read: impl FnMut(i64, i64) -> Result<Option<[f32; 4]>>,
    ) -> Result<[f64; 4]> {
        let right = bounds
            .x
            .checked_add(i64::from(bounds.width))
            .ok_or_else(|| unsupported("source support bounds overflow"))?;
        let bottom = bounds
            .y
            .checked_add(i64::from(bounds.height))
            .ok_or_else(|| unsupported("source support bounds overflow"))?;
        check_point([bounds.x as f64, bounds.y as f64])?;
        check_point([right as f64, bottom as f64])?;
        self.area(
            footprint,
            Some(([bounds.x, bounds.y], [right, bottom])),
            read,
        )
    }

    fn area(
        &mut self,
        footprint: [[f64; 2]; 4],
        bounds: Option<([i64; 2], [i64; 2])>,
        mut read: impl FnMut(i64, i64) -> Result<Option<[f32; 4]>>,
    ) -> Result<[f64; 4]> {
        self.control.check_cancelled()?;
        let footprint = canonical_quad(footprint)?;
        let min = std::array::from_fn::<_, 2, _>(|axis| {
            footprint
                .iter()
                .map(|p| p[axis])
                .fold(f64::INFINITY, f64::min)
        });
        let max = std::array::from_fn::<_, 2, _>(|axis| {
            footprint
                .iter()
                .map(|p| p[axis])
                .fold(f64::NEG_INFINITY, f64::max)
        });
        let anchor = [min[0].floor() as i64, min[1].floor() as i64];
        let mut first = anchor;
        let mut end = [max[0].ceil() as i64, max[1].ceil() as i64];
        if let Some((lower, upper)) = bounds {
            for axis in 0..2 {
                first[axis] = first[axis].max(lower[axis]);
                end[axis] = end[axis].min(upper[axis]);
            }
        }
        // Translate before polygon arithmetic: large world/grid origins must
        // not cancel the small area in a global-coordinate shoelace sum.
        let points = footprint.map(|p| [p[0] - anchor[0] as f64, p[1] - anchor[1] as f64]);
        let polygon = Polygon::quad(points);
        let full_area = polygon.area();
        if !full_area.is_finite() || full_area <= 0.0 {
            return Err(unsupported("color footprint area is not representable"));
        }
        if first[0] >= end[0] || first[1] >= end[1] {
            self.control.check_cancelled()?;
            return Ok([0.0; 4]);
        }
        let (supported_polygon, expected_coverage) = if bounds.is_some() {
            let clipped = polygon
                .clip(0, (first[0] - anchor[0]) as f64, true)?
                .clip(0, (end[0] - anchor[0]) as f64, false)?
                .clip(1, (first[1] - anchor[1]) as f64, true)?
                .clip(1, (end[1] - anchor[1]) as f64, false)?;
            let area = clipped.area();
            let ratio = area / full_area;
            if !ratio.is_finite()
                || !(0.0..=1.0 + ROUND_OFF).contains(&ratio)
                || (area > 0.0 && ratio == 0.0)
            {
                return Err(unsupported("clipped source coverage is not representable"));
            }
            (clipped, ratio)
        } else {
            (polygon, 1.0)
        };
        // Along a raster edge, the supported part can be a tiny triangle. Split
        // that same polygon about a nearby vertex: interpolating its cell cuts
        // at the original pixel origin can round away a significant fraction
        // of its height. The denominator still includes the entire footprint.
        let local_origin = if expected_coverage < 1.0 {
            supported_polygon.points[0]
        } else {
            [0.0; 2]
        };
        let mut supported_polygon = supported_polygon;
        if local_origin != [0.0; 2] {
            for point in &mut supported_polygon.points[..supported_polygon.length] {
                *point = subtract(*point, local_origin);
            }
        }
        let count = ((end[0] - first[0]) as u64)
            .checked_mul((end[1] - first[1]) as u64)
            .ok_or_else(|| unsupported("color footprint bounding-box work overflows"))?;
        self.admit(count)?;
        let mut sums = [Sum::default(); 4];
        let mut reference = None;
        let mut coverage = Sum::default();
        for row in first[1]..end[1] {
            for column in first[0]..end[0] {
                self.control.check_cancelled()?;
                let x = (column - anchor[0]) as f64;
                let y = (row - anchor[1]) as f64;
                let clipped = supported_polygon
                    .clip(0, x - local_origin[0], true)?
                    .clip(0, (x + 1.0) - local_origin[0], false)?
                    .clip(1, y - local_origin[1], true)?
                    .clip(1, (y + 1.0) - local_origin[1], false)?;
                let area = clipped.area();
                if area == 0.0 {
                    continue;
                }
                let weight = area / full_area;
                if !weight.is_finite() || !(0.0..=1.0 + ROUND_OFF).contains(&weight) {
                    return Err(unsupported("color footprint overlap is not representable"));
                }
                coverage.add(weight);
                let color = read(column, row)?.unwrap_or([0.0; 4]).map(f64::from);
                validate_color(color)?;
                let base = *reference.get_or_insert(color);
                for axis in 0..4 {
                    sums[axis].add(weight * (color[axis] - base[axis]));
                }
            }
        }
        self.control.check_cancelled()?;
        // The complete polygon is partitioned by these cells, independent of
        // which donors are valid. Thin/ill-conditioned intersections must not
        // turn arithmetic loss into fabricated transparency. Do not repair this
        // by renormalizing either valid donors or the computed overlap weights.
        if (coverage.value() - expected_coverage).abs() > ROUND_OFF * expected_coverage {
            return Err(unsupported(
                "color footprint intersections do not conserve area within roundoff bounds",
            ));
        }
        // Use geometric coverage, including missing donors as zero, for the
        // reference component. Difference accumulation preserves constant color
        // and half-alpha exactly without dividing by valid coverage. The
        // independent area-conservation guard above remains mandatory.
        let base = reference.unwrap_or([0.0; 4]);
        finish_color(std::array::from_fn(|axis| {
            base[axis] * expected_coverage + sums[axis].value()
        }))
    }

    /// Reconstruct at an absolute pixel-corner coordinate. Exactly zero weights
    /// do not read a donor; an exact cell centre therefore reads exactly once.
    pub fn sample_bilinear(
        &mut self,
        centre: [f64; 2],
        mut read: impl FnMut(i64, i64) -> Result<Option<[f32; 4]>>,
    ) -> Result<[f64; 4]> {
        self.control.check_cancelled()?;
        check_point(centre)?;
        let shifted = [centre[0] - 0.5, centre[1] - 0.5];
        let first = [shifted[0].floor() as i64, shifted[1].floor() as i64];
        let fractions = [shifted[0] - first[0] as f64, shifted[1] - first[1] as f64];
        let wx = [1.0 - fractions[0], fractions[0]];
        let wy = [1.0 - fractions[1], fractions[1]];
        let count =
            wx.iter().filter(|&&w| w > 0.0).count() * wy.iter().filter(|&&w| w > 0.0).count();
        self.admit(count as u64)?;
        // Difference-form separable interpolation preserves constant components
        // exactly. Summing four rounded x*y products can put constant alpha 0.5
        // below its RGBA8 half tie, creating one-code seams in an otherwise
        // uniform surface. Missing donors remain literal transparent zero; this
        // does not renormalize valid coverage or read zero-weight support.
        let mut donors = [[[0.0; 4]; 2]; 2];
        for (row, y) in wy.into_iter().enumerate() {
            for (column, x) in wx.into_iter().enumerate() {
                if x == 0.0 || y == 0.0 {
                    continue;
                }
                self.control.check_cancelled()?;
                if let Some(color) = read(first[0] + column as i64, first[1] + row as i64)? {
                    let color = color.map(f64::from);
                    validate_color(color)?;
                    donors[row][column] = color;
                }
            }
        }
        let rows: [[f64; 4]; 2] = donors.map(|row| {
            std::array::from_fn(|axis| row[0][axis] + fractions[0] * (row[1][axis] - row[0][axis]))
        });
        let color = std::array::from_fn(|axis| {
            rows[0][axis] + fractions[1] * (rows[1][axis] - rows[0][axis])
        });
        self.control.check_cancelled()?;
        finish_color(color)
    }

    fn admit(&mut self, count: u64) -> Result<()> {
        self.control.check_cancelled()?;
        if count > self.limits.max_cells_per_footprint {
            return Err(unsupported(
                "color footprint exceeds its candidate-cell limit",
            ));
        }
        let total = self
            .contributions
            .checked_add(count)
            .filter(|&n| n <= self.limits.max_total_contributions)
            .ok_or_else(|| unsupported("color sampling exceeds its total contribution limit"))?;
        self.contributions = total;
        Ok(())
    }
}

/// Convert canonical premultiplied linear RGBA to unpremultiplied sRGB RGBA8.
/// Quantization is nearest integer (positive half ties round up). An alpha that
/// quantizes to zero has canonical zero RGB, avoiding hidden transparent color.
pub fn linear_premultiplied_to_rgba8(color: [f64; 4]) -> Result<[u8; 4]> {
    validate_color(color)?;
    let alpha = (color[3] * 255.0).round() as u8;
    if alpha == 0 {
        return Ok([0; 4]);
    }
    let mut out = [0, 0, 0, alpha];
    for axis in 0..3 {
        let linear = color[axis] / color[3];
        let srgb = if linear <= 0.0031308 {
            12.92 * linear
        } else {
            1.055 * linear.powf(1.0 / 2.4) - 0.055
        };
        out[axis] = (srgb.clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    Ok(out)
}

fn unsupported(message: &str) -> TerrainReadError {
    TerrainReadError::UnsupportedFootprint(message.into())
}
fn check_point(point: Point) -> Result<()> {
    if point
        .iter()
        .any(|v| !v.is_finite() || v.abs() > MAX_COORDINATE)
    {
        return Err(unsupported(
            "color coordinates must be finite and within ±2^50 pixels",
        ));
    }
    Ok(())
}
fn cross(a: Point, b: Point) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
fn subtract(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1]]
}
fn canonical_quad(mut points: [Point; 4]) -> Result<[Point; 4]> {
    for point in &mut points {
        check_point(*point)?;
        for v in point {
            if *v == 0.0 {
                *v = 0.0;
            }
        }
    }
    let mut orientation = 0.0_f64;
    for i in 0..4 {
        let turn = cross(
            subtract(points[(i + 1) % 4], points[i]),
            subtract(points[(i + 2) % 4], points[(i + 1) % 4]),
        );
        if !turn.is_finite() || turn == 0.0 || (orientation != 0.0 && turn.signum() != orientation)
        {
            return Err(unsupported(
                "color area sampling requires a strictly convex nonfolded quad",
            ));
        }
        orientation = turn.signum();
    }
    if orientation < 0.0 {
        points.reverse();
    }
    let start = (0..4)
        .min_by(|&a, &b| {
            points[a][0]
                .total_cmp(&points[b][0])
                .then(points[a][1].total_cmp(&points[b][1]))
        })
        .expect("four vertices");
    points.rotate_left(start);
    Ok(points)
}

#[derive(Clone, Copy)]
struct Polygon {
    points: [Point; 8],
    length: usize,
}
impl Polygon {
    fn empty() -> Self {
        Self {
            points: [[0.0; 2]; 8],
            length: 0,
        }
    }
    fn quad(points: [Point; 4]) -> Self {
        let mut result = Self::empty();
        result.points[..4].copy_from_slice(&points);
        result.length = 4;
        result
    }
    fn push(&mut self, point: Point) -> Result<()> {
        if self.length > 0 && (self.points[self.length - 1] == point || self.points[0] == point) {
            return Ok(());
        }
        if self.length == self.points.len() {
            return Err(unsupported(
                "color clipping exceeded its fixed vertex bound",
            ));
        }
        self.points[self.length] = point;
        self.length += 1;
        Ok(())
    }
    fn clip(&self, axis: usize, bound: f64, keep_greater: bool) -> Result<Self> {
        let mut result = Self::empty();
        if self.length == 0 {
            return Ok(result);
        }
        let inside = |p: Point| {
            if keep_greater {
                p[axis] >= bound
            } else {
                p[axis] <= bound
            }
        };
        let mut previous = self.points[self.length - 1];
        for &point in &self.points[..self.length] {
            if inside(previous) != inside(point) {
                let t = (bound - previous[axis]) / (point[axis] - previous[axis]);
                let mut intersection = if t == 0.0 {
                    previous
                } else if t == 1.0 {
                    point
                } else {
                    std::array::from_fn(|i| previous[i] + t * (point[i] - previous[i]))
                };
                intersection[axis] = bound;
                result.push(intersection)?;
            }
            if inside(point) {
                result.push(point)?;
            }
            previous = point;
        }
        if result.length > 1 && result.points[0] == result.points[result.length - 1] {
            result.length -= 1;
        }
        Ok(result)
    }
    fn area(&self) -> f64 {
        if self.length < 3 {
            return 0.0;
        }
        let origin = self.points[0];
        let mut sum = Sum::default();
        for i in 1..self.length - 1 {
            sum.add(cross(
                subtract(self.points[i], origin),
                subtract(self.points[i + 1], origin),
            ));
        }
        0.5 * sum.value().abs()
    }
}
#[derive(Clone, Copy, Default)]
struct Sum {
    sum: f64,
    correction: f64,
}
impl Sum {
    fn add(&mut self, value: f64) {
        let next = self.sum + value;
        self.correction += if self.sum.abs() >= value.abs() {
            (self.sum - next) + value
        } else {
            (value - next) + self.sum
        };
        self.sum = next;
    }
    fn value(self) -> f64 {
        self.sum + self.correction
    }
}
fn validate_color(color: [f64; 4]) -> Result<()> {
    if color
        .iter()
        .any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
        || color[..3].iter().any(|&v| v > color[3])
    {
        return Err(TerrainReadError::InvalidSource(
            "color samples must be finite canonical premultiplied linear RGBA".into(),
        ));
    }
    Ok(())
}
fn finish_color(color: [f64; 4]) -> Result<[f64; 4]> {
    if color
        .iter()
        .any(|v| !v.is_finite() || !(-ROUND_OFF..=1.0 + ROUND_OFF).contains(v))
        || color[..3].iter().any(|&v| v > color[3] + ROUND_OFF)
    {
        return Err(unsupported(
            "color overlap accumulation exceeds roundoff bounds",
        ));
    }
    let alpha = color[3].clamp(0.0, 1.0);
    Ok([
        color[0].clamp(0.0, alpha),
        color[1].clamp(0.0, alpha),
        color[2].clamp(0.0, alpha),
        alpha,
    ])
}
