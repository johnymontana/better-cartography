//! Format 1.0 frame registration (PM-11 to PM-13). The publishing host selects
//! one operation and measures the accepted cells. The Reader needs only bytes.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const MAX_AXIS: u32 = 1_025;
pub const MAX_NODES: u32 = 262_144;

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FrameGeoref {
    None { reason: Reason },
    Lattice(Box<Georef>),
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    NoCrs,
    NoOperation,
    OperationArea,
    AuthorDisabled,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Tie {
    Exact,
    Approximate,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Georef {
    pub tie: Tie,
    pub crs: Crs,
    pub crs_to_sheet: [f64; 6],
    pub operation: Operation,
    pub forward: LatticeRef,
    pub inverse: LatticeRef,
    pub accuracy: Accuracy,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Crs {
    pub id: String,
    pub name: String,
    pub wkt2: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Operation {
    pub pipeline: String,
    pub proj_version: String,
    pub proj_db_sha256: String,
    pub grids: Vec<String>,
    pub area_of_use_wgs84: [f64; 4],
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct Accuracy {
    pub tolerance_m: f64,
    /// Already includes the independently measured drawing offset.
    pub registration_m: f64,
    pub drawn_data_offset_m: f64,
    pub datum_m: Option<f64>,
    pub datum_operation: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema)]
pub struct LatticeRef {
    pub lattice: u32,
    pub cols: u32,
    pub rows: u32,
    pub encoding: Encoding,
    #[serde(flatten)]
    pub domain: Domain,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Encoding {
    #[serde(rename = "f64le")]
    F64,
    #[serde(rename = "f32le_offset")]
    Offset,
}

/// Inputs are geographic for forward transforms and frame CRS for inverse.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Domain {
    Geographic {
        lon0: f64,
        lat0: f64,
        dlon: f64,
        dlat: f64,
        lon_wrap: bool,
    },
    Projected {
        x0: f64,
        y0: f64,
        dx: f64,
        dy: f64,
    },
}

#[derive(Debug, Error)]
pub enum LatticeError {
    #[error("invalid georeference, affine or accuracy")]
    Georef,
    #[error("invalid or oversized lattice")]
    Dimensions,
    #[error("lattice byte length or mask disagrees with the reference")]
    Layout,
    #[error("lattice nodes must be finite pairs or paired NaNs outside accepted cells")]
    Node,
    #[error("lattice offset quantisation needs a measured error below 1/64 of tolerance")]
    Quantisation,
}

type Result<T> = std::result::Result<T, LatticeError>;

impl Georef {
    pub fn validate(&self) -> Result<()> {
        let [a, b, _, d, e, _] = self.crs_to_sheet;
        let area = self.operation.area_of_use_wgs84;
        let op = &self.operation;
        let acc = &self.accuracy;
        let det = a * e - d * b;
        if !self.crs_to_sheet.iter().all(|v| v.is_finite())
            || !det.is_finite()
            || det == 0.
            || !area.iter().all(|v| v.is_finite())
            || area[0].abs() > 180.
            || area[2].abs() > 180.
            || area[1] < -90.
            || area[3] > 90.
            || area[1] >= area[3]
            || self.crs.id.trim().is_empty()
            || self.crs.name.trim().is_empty()
            || self.crs.wkt2.trim().is_empty()
            || op.pipeline.trim().is_empty()
            || op.proj_version.trim().is_empty()
            || op.proj_db_sha256.len() != 64
            || !op.proj_db_sha256.bytes().all(|b| b.is_ascii_hexdigit())
            || !acc.tolerance_m.is_finite()
            || acc.tolerance_m < 0.05
            || !acc.drawn_data_offset_m.is_finite()
            || acc.drawn_data_offset_m < 0.
            || !acc.registration_m.is_finite()
            || acc.registration_m < acc.drawn_data_offset_m
            || acc
                .datum_m
                .is_some_and(|v| !v.is_finite() || v < 0. || self.tie == Tie::Approximate)
            || !matches!(self.forward.domain, Domain::Geographic { .. })
            || !matches!(self.inverse.domain, Domain::Projected { .. })
            || self.forward.lattice == self.inverse.lattice
        {
            return Err(LatticeError::Georef);
        }
        self.forward.validate()?;
        self.inverse.validate()
    }

    /// The affine is row-major. Refuse a mixed-up inverse/forward payload.
    pub fn sheet_point(&self, forward: &Lattice, lon_lat: [f64; 2]) -> Option<[f64; 2]> {
        if forward.reference.lattice != self.forward.lattice {
            return None;
        }
        let [x, y] = forward.evaluate(lon_lat)?;
        let [a, b, c, d, e, f] = self.crs_to_sheet;
        let point = [a * x + b * y + c, d * x + e * y + f];
        point.iter().all(|n| n.is_finite()).then_some(point)
    }

    /// Invert the sheet placement before interpolating. A wrapped lattice
    /// keeps unwrapped longitudes internally, including for the inverse.
    pub fn lon_lat(&self, inverse: &Lattice, point: [f64; 2]) -> Option<[f64; 2]> {
        if inverse.reference.lattice != self.inverse.lattice {
            return None;
        }
        let [a, b, c, d, e, f] = self.crs_to_sheet;
        let det = a * e - b * d;
        let [x, y] = [point[0] - c, point[1] - f];
        let [lon, lat] = inverse.evaluate([(e * x - b * y) / det, (a * y - d * x) / det])?;
        Some([
            if lon > 180. {
                lon - 360.
            } else if lon < -180. {
                lon + 360.
            } else {
                lon
            },
            lat,
        ])
    }
}

impl Domain {
    fn axes(self) -> ([f64; 2], [f64; 2]) {
        match self {
            Self::Geographic {
                lon0,
                lat0,
                dlon,
                dlat,
                ..
            } => ([lon0, lat0], [dlon, dlat]),
            Self::Projected { x0, y0, dx, dy } => ([x0, y0], [dx, dy]),
        }
    }
}

impl LatticeRef {
    fn validate(&self) -> Result<()> {
        if self.lattice == 0
            || !(2..=MAX_AXIS).contains(&self.cols)
            || !(2..=MAX_AXIS).contains(&self.rows)
            || self.cols * self.rows > MAX_NODES
        {
            return Err(LatticeError::Dimensions);
        }
        let ([x, y], [dx, dy]) = self.domain.axes();
        let w = dx * f64::from(self.cols - 1);
        let h = dy * f64::from(self.rows - 1);
        if ![x, y, dx, dy, x + w, y + h].iter().all(|v| v.is_finite())
            || dx <= 0.
            || dy <= 0.
            || x + dx == x
            || y + dy == y
        {
            return Err(LatticeError::Dimensions);
        }
        if let Domain::Geographic { lon_wrap, .. } = self.domain
            && (x.abs() > 180.
                || w > 360.
                || (!lon_wrap && x + w > 180.)
                || y < -90.
                || y + h > 90.)
        {
            return Err(LatticeError::Dimensions);
        }
        Ok(())
    }
    fn nodes(&self) -> usize {
        (self.cols * self.rows) as usize
    }
    fn cells(&self) -> usize {
        ((self.cols - 1) * (self.rows - 1)) as usize
    }
    fn bytes(&self) -> usize {
        let body = match self.encoding {
            Encoding::F64 => self.nodes() * 16,
            Encoding::Offset => 16 + self.nodes() * 8,
        };
        body + self.cells().div_ceil(8)
    }
}

#[derive(Debug)]
pub struct Lattice {
    reference: LatticeRef,
    nodes: Vec<[f64; 2]>,
    valid: Vec<bool>,
}

impl Lattice {
    /// Encode a lossless node grid. Each bit certifies a cell centre, so
    /// interruptions can be excluded even where all four corners are finite.
    pub fn encode(reference: &LatticeRef, nodes: &[[f64; 2]], valid: &[bool]) -> Result<Vec<u8>> {
        if reference.encoding != Encoding::F64 {
            return Err(LatticeError::Quantisation);
        }
        Self::pack(reference, nodes, valid, [0.; 2])
    }

    /// The publishing host supplies its output-space distance in metres.
    /// Forward outputs need the frame's units, inverse outputs are degrees.
    pub fn encode_offset(
        reference: &LatticeRef,
        nodes: &[[f64; 2]],
        valid: &[bool],
        tolerance_m: f64,
        distance_m: impl Fn([f64; 2], [f64; 2]) -> f64,
    ) -> Result<Vec<u8>> {
        reference.validate()?;
        if reference.encoding != Encoding::Offset || !tolerance_m.is_finite() || tolerance_m <= 0. {
            return Err(LatticeError::Quantisation);
        }
        if nodes.len() != reference.nodes() {
            return Err(LatticeError::Layout);
        }
        let origin = std::array::from_fn(|k| {
            let values = || nodes.iter().map(|p| p[k]).filter(|n| n.is_finite());
            let lo = values().fold(f64::INFINITY, f64::min);
            let hi = values().fold(f64::NEG_INFINITY, f64::max);
            if lo.is_finite() { lo.midpoint(hi) } else { 0. }
        });
        let bytes = Self::pack(reference, nodes, valid, origin)?;
        let decoded = Self::decode(reference, &bytes)?;
        for (&source, rounded) in nodes.iter().zip(decoded.nodes) {
            if source[0].is_finite() {
                let error = distance_m(source, rounded);
                if !error.is_finite() || error < 0. || error >= tolerance_m / 64. {
                    return Err(LatticeError::Quantisation);
                }
            }
        }
        Ok(bytes)
    }

    fn pack(
        reference: &LatticeRef,
        nodes: &[[f64; 2]],
        valid: &[bool],
        origin: [f64; 2],
    ) -> Result<Vec<u8>> {
        reference.validate()?;
        if nodes.len() != reference.nodes() || valid.len() != reference.cells() {
            return Err(LatticeError::Layout);
        }
        check_nodes(reference, nodes, valid)?;
        let mut bytes = Vec::with_capacity(reference.bytes());
        if reference.encoding == Encoding::Offset {
            for n in origin {
                bytes.extend(n.to_le_bytes());
            }
        }
        for node in nodes {
            for k in 0..2 {
                match reference.encoding {
                    Encoding::F64 => bytes
                        .extend(if node[k].is_nan() { f64::NAN } else { node[k] }.to_le_bytes()),
                    Encoding::Offset => bytes.extend(
                        if node[k].is_nan() {
                            f32::NAN
                        } else {
                            (node[k] - origin[k]) as f32
                        }
                        .to_le_bytes(),
                    ),
                }
            }
        }
        for bits in valid.chunks(8) {
            bytes.push(
                bits.iter()
                    .enumerate()
                    .fold(0, |mask, (i, enabled)| mask | (u8::from(*enabled) << i)),
            );
        }
        Ok(bytes)
    }

    pub fn decode(reference: &LatticeRef, bytes: &[u8]) -> Result<Self> {
        reference.validate()?;
        if bytes.len() != reference.bytes() {
            return Err(LatticeError::Layout);
        }
        let (data, mask) = bytes.split_at(bytes.len() - reference.cells().div_ceil(8));
        let valid: Vec<bool> = (0..reference.cells())
            .map(|i| (mask[i / 8] >> (i % 8)) & 1 != 0)
            .collect();
        let used = valid.len() % 8;
        if used != 0 && mask[mask.len() - 1] >> used != 0 {
            return Err(LatticeError::Layout);
        }
        let mut nodes = Vec::with_capacity(reference.nodes());
        match reference.encoding {
            Encoding::F64 => {
                for pair in data.as_chunks::<16>().0 {
                    let (x, y) = pair.split_at(8);
                    nodes.push([read_f64(x), read_f64(y)]);
                }
            }
            Encoding::Offset => {
                let origin = [read_f64(&data[..8]), read_f64(&data[8..16])];
                if !origin.iter().all(|v| v.is_finite()) {
                    return Err(LatticeError::Node);
                }
                for pair in data[16..].as_chunks::<8>().0 {
                    let (x, y) = pair.split_at(4);
                    nodes.push([origin[0] + read_delta(x), origin[1] + read_delta(y)]);
                }
            }
        }
        check_nodes(reference, &nodes, &valid)?;
        Ok(Self {
            reference: *reference,
            nodes,
            valid,
        })
    }

    pub fn evaluate(&self, mut point: [f64; 2]) -> Option<[f64; 2]> {
        let ([x, y], [dx, dy]) = self.reference.domain.axes();
        if let Domain::Geographic { lon_wrap: true, .. } = self.reference.domain
            && point[0] < x
        {
            point[0] += 360.;
        }
        let (col, tx) = cell(point[0], x, dx, self.reference.cols)?;
        let (row, ty) = cell(point[1], y, dy, self.reference.rows)?;
        let stride = self.reference.cols as usize;
        if !self.valid[row * (stride - 1) + col] {
            return None;
        }
        let along = |r: usize| {
            let p = r * stride + col;
            lerp(self.nodes[p], self.nodes[p + 1], tx)
        };
        let out = lerp(along(row), along(row + 1), ty);
        out.iter().all(|v| v.is_finite()).then_some(out)
    }
}

fn read_f64(bytes: &[u8]) -> f64 {
    f64::from_le_bytes(bytes.try_into().expect("eight-byte component"))
}
fn read_delta(bytes: &[u8]) -> f64 {
    f32::from_le_bytes(bytes.try_into().expect("four-byte component")) as f64
}

fn cell(value: f64, start: f64, step: f64, n: u32) -> Option<(usize, f64)> {
    let max = f64::from(n - 1);
    if !value.is_finite() || value < start || value > start + max * step {
        return None;
    }
    let pos = ((value - start) / step).clamp(0., max);
    let index = (pos.floor() as usize).min(n as usize - 2);
    Some((index, pos - index as f64))
}

fn check_nodes(reference: &LatticeRef, nodes: &[[f64; 2]], valid: &[bool]) -> Result<()> {
    let inverse = matches!(reference.domain, Domain::Projected { .. });
    for &[x, y] in nodes {
        if x.is_nan() && y.is_nan() {
            continue;
        }
        if !x.is_finite()
            || !y.is_finite()
            || (inverse && (y.abs() > 90. || !(-180.0..=540.0).contains(&x)))
        {
            return Err(LatticeError::Node);
        }
    }
    let stride = reference.cols as usize;
    for (i, &active) in valid.iter().enumerate() {
        if active {
            let first = i + i / (stride - 1);
            if [first, first + 1, first + stride, first + stride + 1]
                .iter()
                .any(|&j| nodes[j][0].is_nan())
            {
                return Err(LatticeError::Node);
            }
        }
    }
    Ok(())
}

fn lerp(a: [f64; 2], b: [f64; 2], t: f64) -> [f64; 2] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// Even-odd polygon test with a closed boundary, in sheet units.
pub fn contains(outline: &[[f64; 2]], [x, y]: [f64; 2]) -> bool {
    let Some(mut previous) = outline.last().copied() else {
        return false;
    };
    let mut inside = false;
    for &[x1, y1] in outline {
        let [x0, y0] = previous;
        let cross = (x1 - x0) * (y - y0) - (y1 - y0) * (x - x0);
        if cross == 0. && x >= x0.min(x1) && x <= x0.max(x1) && y >= y0.min(y1) && y <= y0.max(y1) {
            return true;
        }
        if (y1 > y) != (y0 > y) && (cross > 0.) == (y1 > y0) {
            inside = !inside;
        }
        previous = [x1, y1];
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;
    const GRID: LatticeRef = LatticeRef {
        lattice: 1,
        cols: 3,
        rows: 2,
        encoding: Encoding::F64,
        domain: Domain::Geographic {
            lon0: 169.,
            lat0: -1.,
            dlon: 11.,
            dlat: 2.,
            lon_wrap: true,
        },
    };
    const NODES: [[f64; 2]; 6] = [[0., 1.], [2., 1.], [6., 1.], [0., 5.], [4., 5.], [6., 5.]];

    #[test]
    fn antimeridian_edges_and_mask() {
        let bytes = Lattice::encode(&GRID, &NODES, &[false, true]).unwrap();
        assert_eq!(bytes.len(), 6 * 16 + 1);
        assert_eq!(&bytes[8..16], &1f64.to_le_bytes());
        assert_eq!(&bytes[16..24], &2f64.to_le_bytes());
        assert_eq!(bytes[96], 0b10);
        let grid = Lattice::decode(&GRID, &bytes).unwrap();
        assert_eq!(grid.evaluate([175., 0.]), None);
        assert_eq!(grid.evaluate([-174.5, 0.]), Some([4.5, 3.]));
        assert_eq!(grid.evaluate([180., 0.]), Some([3., 3.]));
        assert_eq!(grid.evaluate([-169., 1.]), Some([6., 5.]));
        assert_eq!(grid.evaluate([-168.9, 0.]), None);
        assert_eq!(grid.evaluate([180., 1.001]), None);
        assert_eq!(grid.evaluate([f64::NAN, 0.]), None);
    }

    #[test]
    fn invalid_nodes_cannot_be_enabled_by_the_mask() {
        let mut nodes = NODES;
        nodes[0] = [f64::NAN; 2];
        let mut bytes = Lattice::encode(&GRID, &nodes, &[false, true]).unwrap();
        assert_eq!(
            Lattice::decode(&GRID, &bytes).unwrap().evaluate([169., 0.]),
            None
        );
        bytes[96] = 3;
        assert!(matches!(
            Lattice::decode(&GRID, &bytes),
            Err(LatticeError::Node)
        ));
        bytes[96] = 4;
        assert!(matches!(
            Lattice::decode(&GRID, &bytes),
            Err(LatticeError::Layout)
        ));
        nodes[0] = [f64::NAN, 0.];
        assert!(Lattice::encode(&GRID, &nodes, &[false, true]).is_err());
        nodes[0] = [f64::INFINITY; 2];
        assert!(Lattice::encode(&GRID, &nodes, &[false, true]).is_err());
    }

    #[test]
    fn payload_size_and_shape_are_checked_before_decoding() {
        let mut bytes = Lattice::encode(&GRID, &NODES, &[true, true]).unwrap();
        assert!(Lattice::decode(&GRID, &bytes[..96]).is_err());
        bytes.push(0);
        assert!(Lattice::decode(&GRID, &bytes).is_err());
        for (cols, rows) in [(1, 2), (u32::MAX, 2), (MAX_AXIS + 1, 2), (513, 512)] {
            assert!(matches!(
                Lattice::decode(&LatticeRef { cols, rows, ..GRID }, &[]),
                Err(LatticeError::Dimensions)
            ));
        }
    }

    #[test]
    fn offset_origin_and_strict_quantisation_threshold() {
        let compact = LatticeRef {
            encoding: Encoding::Offset,
            ..GRID
        };
        let mask = [true, true];
        let bytes = Lattice::encode_offset(&compact, &NODES, &mask, 0.05, |a, b| {
            (a[0] - b[0]).hypot(a[1] - b[1])
        })
        .unwrap();
        assert_eq!(bytes.len(), 16 + 6 * 8 + 1);
        assert_eq!(&bytes[..8], &3f64.to_le_bytes());
        assert_eq!(&bytes[16..20], &(-3f32).to_le_bytes());
        let lattice = Lattice::decode(&compact, &bytes).unwrap();
        assert_eq!(lattice.evaluate([174.5, 0.]), Some([1.5, 3.]));
        assert!(Lattice::encode_offset(&compact, &NODES, &mask, 0.05, |_, _| 0.05 / 64.).is_err());
        assert!(Lattice::encode_offset(&compact, &NODES, &mask, 0.05, |_, _| f64::NAN).is_err());
    }

    #[test]
    fn outline_includes_edges_but_excludes_cutouts() {
        let frame = [[0., 0.], [2., 0.], [2., 2.], [1., 1.], [0., 2.]];
        assert!(contains(&frame, [0., 1.]));
        assert!(contains(&frame, [1., 1.]));
        assert!(contains(&frame, [1., 0.5]));
        assert!(!contains(&frame, [1., 1.5]));
        assert!(!contains(&frame, [3., 1.]));
    }
}
