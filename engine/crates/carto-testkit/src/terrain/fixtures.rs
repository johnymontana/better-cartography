use super::Samples;

/// Stable IDs also used in `testdata/terrain/README.md`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FixtureId {
    Flat,
    InclinedNorthWest,
    InclinedSouthEast,
    Cone,
    Ridge,
    Bowl,
    Saddle,
    Coastline,
    NodataHole,
    SharpStep,
    NodataStripe,
    AllNodata,
    NonSquarePixels,
    RotatedPixels,
    Feet,
    ScaleOffset,
}

pub const FIXTURE_IDS: &[FixtureId] = &[
    FixtureId::Flat,
    FixtureId::InclinedNorthWest,
    FixtureId::InclinedSouthEast,
    FixtureId::Cone,
    FixtureId::Ridge,
    FixtureId::Bowl,
    FixtureId::Saddle,
    FixtureId::Coastline,
    FixtureId::NodataHole,
    FixtureId::SharpStep,
    FixtureId::NodataStripe,
    FixtureId::AllNodata,
    FixtureId::NonSquarePixels,
    FixtureId::RotatedPixels,
    FixtureId::Feet,
    FixtureId::ScaleOffset,
];

impl FixtureId {
    pub fn name(self) -> &'static str {
        match self {
            Self::Flat => "flat",
            Self::InclinedNorthWest => "inclined-nw",
            Self::InclinedSouthEast => "inclined-se",
            Self::Cone => "cone",
            Self::Ridge => "ridge",
            Self::Bowl => "bowl",
            Self::Saddle => "saddle",
            Self::Coastline => "coastline",
            Self::NodataHole => "nodata-hole",
            Self::SharpStep => "sharp-step",
            Self::NodataStripe => "nodata-stripe",
            Self::AllNodata => "all-nodata",
            Self::NonSquarePixels => "non-square-pixels",
            Self::RotatedPixels => "rotated-pixels",
            Self::Feet => "feet",
            Self::ScaleOffset => "scale-offset",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerticalUnit {
    Metres,
    InternationalFeet,
}

impl VerticalUnit {
    pub fn metres_per_unit(self) -> f64 {
        match self {
            Self::Metres => 1.0,
            Self::InternationalFeet => 0.3048,
        }
    }
}

/// Source metadata is deliberately independent from production schema versions.
/// `affine` uses GDAL pixel-corner order: x0, dx/column, dx/row, y0,
/// dy/column, dy/row. Sample centres have a half-cell offset in both axes.
#[derive(Clone, Debug, PartialEq)]
pub struct FixtureMetadata {
    pub id: &'static str,
    pub crs: &'static str,
    pub affine: [f64; 6],
    pub vertical_unit: VerticalUnit,
    pub vertical_reference: &'static str,
    pub band_scale: f64,
    pub band_offset: f64,
    pub raw_nodata: f32,
    pub provenance: &'static str,
}

impl FixtureMetadata {
    pub fn centre(&self, column: usize, row: usize) -> [f64; 2] {
        let [x0, xx, xy, y0, yx, yy] = self.affine;
        let (x, y) = (column as f64 + 0.5, row as f64 + 0.5);
        [x0 + xx * x + xy * y, y0 + yx * x + yy * y]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DemFixture {
    pub metadata: FixtureMetadata,
    pub raw: Samples,
    /// Independent physical surface values, before raw unit/band encoding.
    pub metres: Samples,
}

const ORIGIN: [f64; 2] = [2_600_000.0, 1_200_000.0];
const PROVENANCE: &str = "Synthetic mathematical surface; Better Cartography contributors; Apache-2.0; fixture version 1";

/// Closed-form surface heights in metres; x/y are east/north offsets in metres.
/// This definition is independent of resampling and terrain kernels.
pub fn analytical_height(id: FixtureId, x: f64, y: f64) -> f64 {
    match id {
        FixtureId::Flat => 100.0,
        FixtureId::InclinedNorthWest => 100.0 + 0.5 * x - 0.5 * y,
        FixtureId::InclinedSouthEast => 100.0 - 0.5 * x + 0.5 * y,
        FixtureId::Cone => 100.0 + (80.0 - x.hypot(y)).max(0.0),
        FixtureId::Ridge => 100.0 + (60.0 - x.abs()).max(0.0),
        FixtureId::Bowl => 0.01 * (x * x + y * y),
        FixtureId::Saddle => 0.01 * (x * x - y * y),
        FixtureId::Coastline => 0.25 * x,
        FixtureId::SharpStep | FixtureId::NodataStripe => {
            if x < 0.0 {
                -100.0
            } else {
                900.0
            }
        }
        _ => 100.0 + 0.5 * x - 0.25 * y,
    }
}

/// Generate a small 17×13 source, including irregular dimensions at tile edges.
/// No file, network or random-number generator is used; numerical comparisons
/// across platforms should use an explicit tolerance.
pub fn fixture(id: FixtureId) -> DemFixture {
    let (width, height) = (17, 13);
    let affine = match id {
        FixtureId::NonSquarePixels => [ORIGIN[0] - 85.0, 10.0, 0.0, ORIGIN[1] + 130.0, 0.0, -20.0],
        FixtureId::RotatedPixels => [ORIGIN[0] - 85.0, 8.0, 6.0, ORIGIN[1] + 65.0, 6.0, -8.0],
        _ => [ORIGIN[0] - 85.0, 10.0, 0.0, ORIGIN[1] + 65.0, 0.0, -10.0],
    };
    let metadata = FixtureMetadata {
        id: id.name(),
        crs: "EPSG:2056",
        affine,
        vertical_unit: if id == FixtureId::Feet {
            VerticalUnit::InternationalFeet
        } else {
            VerticalUnit::Metres
        },
        vertical_reference: "synthetic local zero; no geodetic datum transformation implied",
        band_scale: if id == FixtureId::ScaleOffset {
            0.5
        } else {
            1.0
        },
        band_offset: if id == FixtureId::ScaleOffset {
            -20.0
        } else {
            0.0
        },
        raw_nodata: -9999.0,
        provenance: PROVENANCE,
    };
    from_surface(
        metadata,
        width,
        height,
        |x, y| analytical_height(id, x - ORIGIN[0], y - ORIGIN[1]),
        |column, row| {
            id != FixtureId::AllNodata
                && !(id == FixtureId::NodataStripe && column == 8)
                && !(id == FixtureId::NodataHole
                    && (6..=9).contains(&column)
                    && (4..=7).contains(&row))
        },
    )
}

fn from_surface(
    metadata: FixtureMetadata,
    width: usize,
    height: usize,
    height_at: impl Fn(f64, f64) -> f64,
    valid_at: impl Fn(usize, usize) -> bool,
) -> DemFixture {
    let mut raw = Samples {
        width,
        height,
        values: Vec::new(),
        valid: Vec::new(),
    };
    let mut metres = raw.clone();
    for row in 0..height {
        for column in 0..width {
            let valid = valid_at(column, row);
            let [x, y] = metadata.centre(column, row);
            let z = height_at(x, y);
            // Encoding only: expected metres were defined directly by the surface.
            let encoded = (z / metadata.vertical_unit.metres_per_unit() - metadata.band_offset)
                / metadata.band_scale;
            raw.values.push(if valid {
                encoded as f32
            } else {
                metadata.raw_nodata
            });
            raw.valid.push(valid);
            metres.values.push(if valid { z as f32 } else { f32::NAN });
            metres.valid.push(valid);
        }
    }
    DemFixture {
        metadata,
        raw,
        metres,
    }
}

/// Two exactly adjacent 8×7 tiles of one inclined plane. The returned full grid
/// is the oracle for stitching/contours, including the shared x=80 boundary.
pub fn adjacent_mosaic() -> (DemFixture, DemFixture, DemFixture) {
    let mut metadata = fixture(FixtureId::Flat).metadata;
    metadata.affine = [ORIGIN[0], 10.0, 0.0, ORIGIN[1], 0.0, -10.0];
    metadata.id = "mosaic-full";
    let surface = |x: f64, y: f64| 20.0 + (x - ORIGIN[0]) * 0.5 + (y - ORIGIN[1]) * 0.25;
    let full = from_surface(metadata.clone(), 16, 7, surface, |_, _| true);
    metadata.id = "mosaic-left";
    let left = from_surface(metadata.clone(), 8, 7, surface, |_, _| true);
    metadata.id = "mosaic-right";
    metadata.affine[0] += 80.0;
    let right = from_surface(metadata, 8, 7, surface, |_, _| true);
    (left, right, full)
}

/// Independent Lambertian oracle for an infinite plane z=a*x+b*y+c. x points
/// east, y north; light azimuth is clockwise from grid north. Boundary handling
/// is excluded: compare a kernel's interior, not its padded outermost cells.
pub fn plane_shade(
    east_gradient: f64,
    north_gradient: f64,
    azimuth_deg: f64,
    altitude_deg: f64,
) -> f64 {
    let (az, alt) = (azimuth_deg.to_radians(), altitude_deg.to_radians());
    let light = [az.sin() * alt.cos(), az.cos() * alt.cos(), alt.sin()];
    let norm = (east_gradient * east_gradient + north_gradient * north_gradient + 1.0).sqrt();
    ((-east_gradient * light[0] - north_gradient * light[1] + light[2]) / norm).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_fixtures_are_deterministic_and_have_explicit_metadata() {
        for &id in FIXTURE_IDS {
            let a = fixture(id);
            let b = fixture(id);
            assert_eq!(a.metadata, b.metadata);
            assert_eq!(a.raw.valid, b.raw.valid);
            assert!(
                a.raw
                    .values
                    .iter()
                    .zip(&b.raw.values)
                    .all(|(x, y)| x.to_bits() == y.to_bits())
            );
            assert!(
                a.metres
                    .values
                    .iter()
                    .zip(&b.metres.values)
                    .all(|(x, y)| x.to_bits() == y.to_bits())
            );
            a.raw.validate().unwrap();
            a.metres.validate().unwrap();
            assert!(!a.metadata.provenance.is_empty());
        }
    }

    #[test]
    fn fixed_samples_pin_units_offset_negative_heights_and_pixel_centres() {
        let feet = fixture(FixtureId::Feet);
        let centre = 6 * 17 + 8;
        assert!((f64::from(feet.raw.values[centre]) - 100.0 / 0.3048).abs() < 0.0001);
        assert_eq!(feet.metres.values[centre], 100.0);
        let scaled = fixture(FixtureId::ScaleOffset);
        assert_eq!(scaled.raw.values[centre], 240.0);
        assert_eq!(scaled.metres.values[centre], 100.0);
        let coast = fixture(FixtureId::Coastline);
        assert_eq!(
            [
                coast.metres.values[0],
                coast.metres.values[8],
                coast.metres.values[16]
            ],
            [-20.0, 0.0, 20.0]
        );
        assert!(coast.metres.valid.iter().all(|v| *v));
        assert_eq!(coast.metadata.centre(0, 0), [2_599_920.0, 1_200_060.0]);
        let rotated = fixture(FixtureId::RotatedPixels);
        assert_eq!(rotated.metadata.centre(0, 0), [2_599_922.0, 1_200_064.0]);
    }

    #[test]
    fn analytical_planes_have_known_illumination() {
        assert!((plane_shade(0.0, 0.0, 315.0, 45.0) - 0.5_f64.sqrt()).abs() < 1e-12);
        assert!((plane_shade(0.5, -0.5, 315.0, 45.0) - 0.9855985596534887).abs() < 1e-12);
        assert!((plane_shade(-0.5, 0.5, 315.0, 45.0) - 0.1691019787257627).abs() < 1e-12);
    }

    #[test]
    fn discontinuities_keep_negative_heights_and_explicit_nodata() {
        let step = fixture(FixtureId::SharpStep);
        let stripe = fixture(FixtureId::NodataStripe);
        for row in 0..13 {
            assert_eq!(
                &step.metres.values[row * 17 + 7..row * 17 + 10],
                &[-100.0, 900.0, 900.0]
            );
            assert!(step.metres.valid[row * 17 + 8]);
            assert!(!stripe.metres.valid[row * 17 + 8]);
            assert!(stripe.metres.values[row * 17 + 8].is_nan());
            assert_eq!(stripe.raw.values[row * 17 + 8], -9999.0);
            assert!(stripe.metres.valid[row * 17 + 7] && stripe.metres.valid[row * 17 + 9]);
        }
    }

    #[test]
    fn adjacent_tiles_share_a_continuous_analytical_surface() {
        let (left, right, full) = adjacent_mosaic();
        for row in 0..7 {
            assert_eq!(
                &left.raw.values[row * 8..row * 8 + 8],
                &full.raw.values[row * 16..row * 16 + 8]
            );
            assert_eq!(
                &right.raw.values[row * 8..row * 8 + 8],
                &full.raw.values[row * 16 + 8..row * 16 + 16]
            );
        }
        assert_eq!(left.metadata.affine[0] + 80.0, right.metadata.affine[0]);
    }
}
