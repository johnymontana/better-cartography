//! Canonical CPU artwork on a fixed edit lattice. No display scale, DPI, pointer
//! event timing or tile-relative coordinate enters these equations.
use crate::provider::{buffer, filled_buffer};
use crate::{BudgetedTerrainTile, TerrainMemoryReservation, TerrainReadControl, TerrainReadError};
use carto_core::terrain::*;

type Result<T> = std::result::Result<T, TerrainReadError>;
fn invalid(message: impl Into<String>) -> TerrainReadError {
    TerrainReadError::InvalidConfiguration(message.into())
}

/// Finite total distance-test allowance across one worker request. Work limits
/// cause an explicit failure; they never change stroke density or coverage.
pub struct RetouchWork {
    limit: u64,
    used: u64,
}
impl RetouchWork {
    pub fn new(limit: u64) -> Self {
        Self { limit, used: 0 }
    }
    pub fn used(&self) -> u64 {
        self.used
    }
    fn admit(&mut self, work: u64) -> Result<()> {
        let next = self
            .used
            .checked_add(work)
            .ok_or_else(|| invalid("retouch work overflow"))?;
        if next > self.limit {
            return Err(TerrainReadError::UnsupportedFootprint(format!(
                "retouch distance work exceeds {} tests; reduce the requested region or stroke complexity",
                self.limit
            )));
        }
        self.used = next;
        Ok(())
    }
}

/// Validated, normalized stroke with its complete allocation retained on the
/// job ledger. File decoders must additionally reserve their input buffer.
pub struct PreparedStroke {
    stroke: TerrainStrokeV1,
    bounds: TerrainStrokeBounds,
    resolution_m: f64,
    radius_cells: f64,
    _memory: TerrainMemoryReservation,
}
impl PreparedStroke {
    pub fn new(
        stroke: &TerrainStrokeV1,
        grid: &ProcessingGrid,
        control: &TerrainReadControl,
    ) -> Result<Self> {
        control.check_cancelled()?;
        grid.validate().map_err(|e| invalid(e.to_string()))?;
        stroke.validate().map_err(invalid)?;
        let radius = stroke.brush.radius_m / grid.resolution_m;
        if !radius.is_finite()
            || radius <= 0.
            || radius > (RETOUCH_MAX_COORDINATE / RETOUCH_SUBPIXELS) as f64
        {
            return Err(invalid(
                "brush radius is unrepresentable on the fixed edit grid",
            ));
        }
        let bytes = (stroke.points.len() as u64)
            .checked_mul(16)
            .and_then(|n| n.checked_add(256))
            .ok_or_else(|| invalid("stroke allocation overflow"))?;
        let memory = control.reserve_bytes(bytes)?;
        let mut points: Vec<TerrainEditPoint> = buffer(stroke.points.len())?;
        if points.capacity() as u64 * 16 + 256 > bytes {
            return Err(invalid("stroke allocator exceeded admitted capacity"));
        }
        for (i, &point) in stroke.points.iter().enumerate() {
            if i.is_multiple_of(256) {
                control.check_cancelled()?;
            }
            if points.last() == Some(&point) {
                continue;
            }
            while points.len() >= 2
                && between(points[points.len() - 2], points[points.len() - 1], point)
            {
                points.pop();
            }
            points.push(point);
        }
        let mut min = [f64::INFINITY; 2];
        let mut max = [f64::NEG_INFINITY; 2];
        for point in &points {
            let p = point.pixel_corner();
            for axis in 0..2 {
                min[axis] = min[axis].min(p[axis]);
                max[axis] = max[axis].max(p[axis]);
            }
        }
        let bounds = TerrainStrokeBounds {
            min: [
                (min[0] - radius).floor() as i64,
                (min[1] - radius).floor() as i64,
            ],
            max: [
                (max[0] + radius).ceil() as i64,
                (max[1] + radius).ceil() as i64,
            ],
        };
        Ok(Self {
            stroke: TerrainStrokeV1 {
                version: RETOUCH_VERSION,
                mode: stroke.mode,
                brush: stroke.brush,
                points,
            },
            bounds,
            resolution_m: grid.resolution_m,
            radius_cells: radius,
            _memory: memory,
        })
    }
    pub fn stroke(&self) -> &TerrainStrokeV1 {
        &self.stroke
    }
    pub fn bounds(&self) -> TerrainStrokeBounds {
        self.bounds
    }
}

fn between(a: TerrainEditPoint, b: TerrainEditPoint, c: TerrainEditPoint) -> bool {
    let ab = [
        i128::from(b.x) - i128::from(a.x),
        i128::from(b.y) - i128::from(a.y),
    ];
    let ac = [
        i128::from(c.x) - i128::from(a.x),
        i128::from(c.y) - i128::from(a.y),
    ];
    ab[0] * ac[1] == ab[1] * ac[0]
        && b.x >= a.x.min(c.x)
        && b.x <= a.x.max(c.x)
        && b.y >= a.y.min(c.y)
        && b.y <= a.y.max(c.y)
}

/// D,B define `(1-D)*shade+B`. Mask artwork uses D as coverage, B=0.
/// An error during apply requires discarding the private field; callers never
/// publish a partly evaluated tile.
pub struct RetouchField {
    window: GridWindow,
    width: u64,
    height: u64,
    resolution_m: f64,
    kind: TerrainRetouchKind,
    coefficients: Vec<[f64; 2]>,
    _memory: TerrainMemoryReservation,
}
impl RetouchField {
    pub fn new(
        grid: &ProcessingGrid,
        kind: TerrainRetouchKind,
        window: GridWindow,
        control: &TerrainReadControl,
    ) -> Result<Self> {
        control.check_cancelled()?;
        grid.validate().map_err(|e| invalid(e.to_string()))?;
        let n = window
            .checked_cells()
            .ok_or_else(|| invalid("invalid retouch window"))?;
        window
            .x
            .checked_add(i64::from(window.width))
            .ok_or_else(|| invalid("retouch x address overflow"))?;
        window
            .y
            .checked_add(i64::from(window.height))
            .ok_or_else(|| invalid("retouch y address overflow"))?;
        let bytes = (n as u64)
            .checked_mul(16)
            .and_then(|n| n.checked_add(256))
            .ok_or_else(|| invalid("retouch field allocation overflow"))?;
        let memory = control.reserve_bytes(bytes)?;
        let coefficients = filled_buffer(n, [0.; 2])?;
        if coefficients.capacity() as u64 * 16 + 256 > bytes {
            return Err(invalid("retouch allocator exceeded admitted capacity"));
        }
        Ok(Self {
            window,
            width: grid.width,
            height: grid.height,
            resolution_m: grid.resolution_m,
            kind,
            coefficients,
            _memory: memory,
        })
    }
    pub fn coefficients(&self) -> &[[f64; 2]] {
        &self.coefficients
    }
    pub fn window(&self) -> GridWindow {
        self.window
    }
    pub fn kind(&self) -> TerrainRetouchKind {
        self.kind
    }
    pub fn apply(
        &mut self,
        stroke: &PreparedStroke,
        work: &mut RetouchWork,
        control: &TerrainReadControl,
    ) -> Result<()> {
        control.check_cancelled()?;
        if stroke.stroke.mode.kind() != self.kind || stroke.resolution_m != self.resolution_m {
            return Err(invalid(
                "stroke kind or resolution differs from its fixed edit field",
            ));
        }
        let bounds = stroke.bounds;
        let left = self.window.x.max(bounds.min[0]).max(0);
        let top = self.window.y.max(bounds.min[1]).max(0);
        let right = (self.window.x + i64::from(self.window.width))
            .min(bounds.max[0])
            .min(self.width as i64);
        let bottom = (self.window.y + i64::from(self.window.height))
            .min(bounds.max[1])
            .min(self.height as i64);
        if left >= right || top >= bottom || stroke.stroke.brush.strength == 0. {
            return Ok(());
        }
        let segments = stroke.stroke.points.len().saturating_sub(1).max(1) as u64;
        let tests = ((right - left) as u64)
            .checked_mul((bottom - top) as u64)
            .and_then(|n| n.checked_mul(16))
            .and_then(|n| n.checked_mul(segments))
            .ok_or_else(|| invalid("retouch work overflow"))?;
        work.admit(tests)?;
        for y in top..bottom {
            control.check_cancelled()?;
            for x in left..right {
                let weight = coverage(stroke, x, y, control)? * stroke.stroke.brush.strength;
                let i = ((y - self.window.y) as usize) * self.window.width as usize
                    + (x - self.window.x) as usize;
                let [d, b] = &mut self.coefficients[i];
                match stroke.stroke.mode {
                    TerrainBrushMode::Lighten => {
                        *d += weight * (1. - *d);
                        *b += weight * (1. - *b);
                    }
                    TerrainBrushMode::Darken => {
                        *d += weight * (1. - *d);
                        *b *= 1. - weight;
                    }
                    TerrainBrushMode::EraseShade => {
                        *d *= 1. - weight;
                        *b *= 1. - weight;
                    }
                    TerrainBrushMode::PaintMask => {
                        *d += weight * (1. - *d);
                    }
                    TerrainBrushMode::EraseMask => {
                        *d *= 1. - weight;
                    }
                }
                if !d.is_finite() || !b.is_finite() || !(0. ..=1.).contains(d) || *b < 0. || *b > *d
                {
                    return Err(invalid("retouch affine invariant failed"));
                }
            }
        }
        control.check_cancelled()
    }
    pub fn apply_shade(
        &self,
        input: &TerrainTile,
        control: &TerrainReadControl,
    ) -> Result<BudgetedTerrainTile> {
        control.check_cancelled()?;
        input.validate().map_err(|e| invalid(e.to_string()))?;
        let TerrainValues::ScalarShade(source) = &input.values else {
            return Err(invalid("retouch needs scalar shade input"));
        };
        if self.kind != TerrainRetouchKind::Shade || !contains(input.window, self.window) {
            return Err(invalid("retouch shade support was not supplied"));
        }
        self.output(control, |x, y, i| {
            let j = (y - input.window.y) as usize * input.window.width as usize
                + (x - input.window.x) as usize;
            let [d, b] = self.coefficients[i];
            let value = if d == 0. {
                source[j]
            } else {
                ((1. - d) * f64::from(source[j]) + b) as f32
            };
            (
                if input.valid[j] { value } else { 0. },
                input.valid[j],
                input.filled[j],
            )
        })
    }
    pub fn into_mask(self, control: &TerrainReadControl) -> Result<BudgetedTerrainTile> {
        if self.kind != TerrainRetouchKind::Mask {
            return Err(invalid("painted mask needs mask artwork"));
        }
        self.output(control, |x, y, i| {
            (
                self.coefficients[i][0] as f32,
                x >= 0 && y >= 0 && (x as u64) < self.width && (y as u64) < self.height,
                false,
            )
        })
    }
    fn output(
        &self,
        control: &TerrainReadControl,
        mut sample: impl FnMut(i64, i64, usize) -> (f32, bool, bool),
    ) -> Result<BudgetedTerrainTile> {
        control.check_cancelled()?;
        let n = self.coefficients.len();
        let memory = control.reserve_bytes(n as u64 * 6)?;
        let mut values = filled_buffer(n, 0.)?;
        let mut valid = filled_buffer(n, false)?;
        let mut filled = filled_buffer(n, false)?;
        for row in 0..self.window.height {
            control.check_cancelled()?;
            for col in 0..self.window.width {
                if col.is_multiple_of(1024) {
                    control.check_cancelled()?;
                }
                let i = row as usize * self.window.width as usize + col as usize;
                (values[i], valid[i], filled[i]) = sample(
                    self.window.x + i64::from(col),
                    self.window.y + i64::from(row),
                    i,
                );
            }
        }
        let values = match self.kind {
            TerrainRetouchKind::Shade => TerrainValues::ScalarShade(values),
            TerrainRetouchKind::Mask => TerrainValues::Mask(values),
        };
        BudgetedTerrainTile::new(
            TerrainTile {
                window: self.window,
                values,
                valid,
                filled,
            },
            memory,
        )
    }
}
fn contains(a: GridWindow, b: GridWindow) -> bool {
    b.x >= a.x
        && b.y >= a.y
        && b.x
            .checked_add(i64::from(b.width))
            .zip(a.x.checked_add(i64::from(a.width)))
            .is_some_and(|(b, a)| b <= a)
        && b.y
            .checked_add(i64::from(b.height))
            .zip(a.y.checked_add(i64::from(a.height)))
            .is_some_and(|(b, a)| b <= a)
}
fn coverage(stroke: &PreparedStroke, x: i64, y: i64, control: &TerrainReadControl) -> Result<f64> {
    let mut sum = 0.;
    for sy in 0..4 {
        for sx in 0..4 {
            let q = [
                x as f64 + (2 * sx + 1) as f64 / 8.,
                y as f64 + (2 * sy + 1) as f64 / 8.,
            ];
            let mut distance = f64::INFINITY;
            if stroke.stroke.points.len() == 1 {
                let p = stroke.stroke.points[0].pixel_corner();
                distance = (q[0] - p[0]).hypot(q[1] - p[1]);
            } else {
                for (i, pair) in stroke.stroke.points.windows(2).enumerate() {
                    if i.is_multiple_of(256) {
                        control.check_cancelled()?;
                    }
                    let mut a = pair[0];
                    let mut b = pair[1];
                    if (a.x, a.y) > (b.x, b.y) {
                        std::mem::swap(&mut a, &mut b);
                    }
                    let a = a.pixel_corner();
                    let b = b.pixel_corner();
                    let v = [b[0] - a[0], b[1] - a[1]];
                    let t = (((q[0] - a[0]) * v[0] + (q[1] - a[1]) * v[1])
                        / (v[0] * v[0] + v[1] * v[1]))
                        .clamp(0., 1.);
                    distance = distance.min((q[0] - a[0] - t * v[0]).hypot(q[1] - a[1] - t * v[1]));
                }
            }
            let r = stroke.radius_cells;
            let inner = r * stroke.stroke.brush.hardness;
            sum += if distance >= r {
                0.
            } else if distance <= inner {
                1.
            } else {
                let t = (distance - inner) / (r - inner);
                1. - t * t * (3. - 2. * t)
            };
        }
    }
    Ok(sum / 16.)
}

/// A prepared immutable source retains artwork assets; per-read decoded chunks
/// and fields are charged to the caller's execution control.
pub trait TerrainRetouchProvider {
    fn validate_grid(&self, grid: &ProcessingGrid) -> Result<()>;
    fn revision(&self, id: TerrainRetouchId) -> Option<[u8; 32]>;
    fn read(
        &mut self,
        id: TerrainRetouchId,
        window: GridWindow,
        control: &TerrainReadControl,
    ) -> Result<RetouchField>;
}
pub struct NoTerrainRetouch;
impl TerrainRetouchProvider for NoTerrainRetouch {
    fn validate_grid(&self, _: &ProcessingGrid) -> Result<()> {
        Ok(())
    }
    fn revision(&self, _: TerrainRetouchId) -> Option<[u8; 32]> {
        None
    }
    fn read(
        &mut self,
        _: TerrainRetouchId,
        _: GridWindow,
        _: &TerrainReadControl,
    ) -> Result<RetouchField> {
        Err(invalid(
            "retouch resources must be prepared before execution",
        ))
    }
}
