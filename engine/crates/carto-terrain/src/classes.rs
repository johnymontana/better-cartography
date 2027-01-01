//! HornClassPolygonsV1 classification: physical f64 Horn angles are classified
//! before any f32 degree-field rounding. Nine original finite samples are
//! required; missing support and flat/undefined aspect are distinct outcomes.
use carto_core::derived_terrain::{ClassKind, ClassSettings, validate_class_aoi};
use carto_core::terrain::{GridWindow, ProcessingGrid, TerrainTile, TerrainValues};

use crate::shading::horn_derivatives_v1;
use crate::{TerrainReadControl, TerrainReadError};

type Result<T> = std::result::Result<T, TerrainReadError>;
fn invalid(message: impl Into<String>) -> TerrainReadError {
    TerrainReadError::InvalidConfiguration(message.into())
}

/// A validated view, reused for all samples without per-cell settings allocation.
pub struct Classifier<'a> {
    settings: &'a ClassSettings,
}
impl<'a> Classifier<'a> {
    pub fn new(settings: &'a ClassSettings) -> Result<Self> {
        settings.validate().map_err(invalid)?;
        Ok(Self { settings })
    }
    pub fn classify(&self, samples: [f32; 9], resolution_m: f64) -> Result<u16> {
        let derivatives = horn_derivatives_v1(samples, resolution_m)?;
        self.degrees(match self.settings.kind {
            ClassKind::Slope => Some(derivatives.slope_degrees()),
            ClassKind::Aspect => derivatives.aspect_degrees(),
        })
    }
    /// The f64 physical-degree boundary policy, also usable by literal oracles.
    /// None is legal only for the separate flat/undefined aspect class.
    pub fn degrees(&self, value: Option<f64>) -> Result<u16> {
        let Some(value) = value else {
            return self
                .settings
                .flat_code()
                .ok_or_else(|| invalid("slope cannot be undefined"));
        };
        let valid = value.is_finite()
            && match self.settings.kind {
                ClassKind::Slope => (0.0..=90.0).contains(&value),
                ClassKind::Aspect => (0.0..360.0).contains(&value),
            };
        if !valid {
            return Err(invalid("class angle is outside its physical degree domain"));
        }
        let boundaries = &self.settings.boundaries_deg;
        let after = boundaries.partition_point(|b| *b <= value);
        let index = match self.settings.kind {
            ClassKind::Slope => after.saturating_sub(1).min(boundaries.len() - 2),
            ClassKind::Aspect => (after + boundaries.len() - 1) % boundaries.len(),
        };
        u16::try_from(index).map_err(|_| invalid("class code exceeds its validated limit"))
    }
}

/// Classify every owned sample once, with complete one-cell halo provided in
/// `samples`. Cells outside the full processing grid are always missing, even
/// if a caller supplies a valid halo there. Every owned output, including missing,
/// is emitted so fixed-address spool writes cannot depend on tile traversal.
pub fn emit_classes(
    grid: &ProcessingGrid,
    samples: &TerrainTile,
    owned: GridWindow,
    settings: &ClassSettings,
    control: &TerrainReadControl,
    mut emit: impl FnMut(i64, i64, Option<u16>) -> Result<()>,
) -> Result<()> {
    control.check_cancelled()?;
    grid.validate().map_err(|e| invalid(e.to_string()))?;
    validate_class_aoi(grid, owned).map_err(invalid)?;
    let classifier = Classifier::new(settings)?;
    let TerrainValues::Elevation(values) = &samples.values else {
        return Err(invalid("class polygons require physical elevation"));
    };
    let count = samples
        .window
        .checked_cells()
        .ok_or_else(|| invalid("invalid class sample window"))?;
    if values.len() != count || samples.valid.len() != count || samples.filled.len() != count {
        return Err(invalid("class sample dimensions differ"));
    }
    let ox = owned
        .x
        .checked_sub(samples.window.x)
        .ok_or_else(|| invalid("class halo address overflow"))?;
    let oy = owned
        .y
        .checked_sub(samples.window.y)
        .ok_or_else(|| invalid("class halo address overflow"))?;
    if ox < 1
        || oy < 1
        || (ox as u64)
            .checked_add(u64::from(owned.width))
            .is_none_or(|v| v >= u64::from(samples.window.width))
        || (oy as u64)
            .checked_add(u64::from(owned.height))
            .is_none_or(|v| v >= u64::from(samples.window.height))
    {
        return Err(invalid("class samples need a complete one-cell halo"));
    }
    let stride = samples.window.width as usize;
    for row in 0..owned.height {
        control.check_cancelled()?;
        for column in 0..owned.width {
            if column.is_multiple_of(256) {
                control.check_cancelled()?;
            }
            let x = owned.x + i64::from(column);
            let y = owned.y + i64::from(row);
            if x == 0 || y == 0 || x as u64 + 1 >= grid.width || y as u64 + 1 >= grid.height {
                emit(x, y, None)?;
                continue;
            }
            let centre = (oy as usize + row as usize) * stride + ox as usize + column as usize;
            let indices = [
                centre - stride - 1,
                centre - stride,
                centre - stride + 1,
                centre - 1,
                centre,
                centre + 1,
                centre + stride - 1,
                centre + stride,
                centre + stride + 1,
            ];
            if indices
                .iter()
                .any(|&i| !samples.valid[i] || samples.filled[i])
            {
                emit(x, y, None)?;
                continue;
            }
            let heights = indices.map(|i| values[i]);
            emit(x, y, Some(classifier.classify(heights, grid.resolution_m)?))?;
        }
    }
    control.check_cancelled()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::Crs;

    fn plane(east: f32, north: f32) -> [f32; 9] {
        std::array::from_fn(|i| east * (i % 3) as f32 - east + north * (1. - (i / 3) as f32))
    }
    #[test]
    fn literal_degree_bins_include_exact_boundaries_and_wrap() {
        let slope = ClassSettings::slope();
        let classifier = Classifier::new(&slope).unwrap();
        for (value, expected) in [
            (0., 0),
            (4.999, 0),
            (5., 1),
            (15., 2),
            (30., 3),
            (45., 4),
            (90., 4),
        ] {
            assert_eq!(classifier.degrees(Some(value)).unwrap(), expected);
        }
        for value in [f64::NAN, f64::INFINITY, -0.001, 90.001] {
            assert!(classifier.degrees(Some(value)).is_err());
        }
        assert!(classifier.degrees(None).is_err());
        let aspect = ClassSettings::aspect();
        let classifier = Classifier::new(&aspect).unwrap();
        for (value, expected) in [
            (359., 7),
            (1., 7),
            (0., 7),
            (22.499, 7),
            (22.5, 0),
            (67.5, 1),
            (337.5, 7),
        ] {
            assert_eq!(classifier.degrees(Some(value)).unwrap(), expected);
        }
        assert_eq!(classifier.degrees(None).unwrap(), 8);
        assert!(classifier.degrees(Some(360.)).is_err());
    }
    #[test]
    fn physical_planes_keep_grid_north_and_distinguish_flat_from_tiny_slope() {
        let aspect = ClassSettings::aspect();
        let classifier = Classifier::new(&aspect).unwrap();
        for (east, north, expected) in [
            // The two 3×3 grids descend at 359° and 1° clockwise from north.
            (1_f32.to_radians().tan(), -1., 7),
            (-1_f32.to_radians().tan(), -1., 7),
            (0., -1., 7),
            (-1., 0., 1),
            (0., 1., 3),
            (1., 0., 5),
            (-1., -1., 0),
            (1., 1., 4),
        ] {
            assert_eq!(
                classifier.classify(plane(east, north), 1.).unwrap(),
                expected
            );
        }
        assert_eq!(classifier.classify([-123.; 9], 1.).unwrap(), 8);
        assert_eq!(classifier.classify([0.; 9], 1.).unwrap(), 8);
        assert_eq!(classifier.classify(plane(1e-20, 0.), 1.).unwrap(), 5);
        let slope = ClassSettings::slope();
        assert_eq!(
            Classifier::new(&slope)
                .unwrap()
                .classify([-123.; 9], 1.)
                .unwrap(),
            0
        );
    }
    #[test]
    fn classification_uses_f64_angle_before_public_degree_field_rounding() {
        let samples = plane(0.125, 0.25);
        let exact = horn_derivatives_v1(samples, 1.).unwrap().slope_degrees();
        let rounded = f64::from(exact as f32);
        assert_ne!(exact, rounded);
        let boundary = (exact + rounded) * 0.5;
        let settings = ClassSettings {
            boundaries_deg: vec![0., boundary, 90.],
            ..ClassSettings::slope()
        };
        let classifier = Classifier::new(&settings).unwrap();
        assert_ne!(
            classifier.degrees(Some(exact)).unwrap(),
            classifier.degrees(Some(rounded)).unwrap()
        );
        assert_eq!(
            classifier.classify(samples, 1.).unwrap(),
            classifier.degrees(Some(exact)).unwrap()
        );
    }
    #[test]
    fn strict_original_neighborhood_and_outer_grid_edges_are_missing() {
        let grid = ProcessingGrid {
            crs: Crs::Epsg { code: 2056 },
            origin: [2600000., 1200000.],
            resolution_m: 0.1,
            width: 3,
            height: 3,
        };
        let window = GridWindow {
            x: -1,
            y: -1,
            width: 5,
            height: 5,
        };
        let mut samples = TerrainTile {
            window,
            values: TerrainValues::Elevation(vec![-5.; 25]),
            valid: vec![true; 25],
            filled: vec![false; 25],
        };
        let owned = GridWindow {
            x: 0,
            y: 0,
            width: 3,
            height: 3,
        };
        let settings = ClassSettings::aspect();
        let control = TerrainReadControl::new(4096).unwrap();
        let classify = |samples: &TerrainTile| {
            let mut out = Vec::new();
            emit_classes(&grid, samples, owned, &settings, &control, |x, y, code| {
                out.push((x, y, code));
                Ok(())
            })
            .unwrap();
            out
        };
        let expected = classify(&samples);
        assert_eq!(expected.iter().filter(|v| v.2.is_some()).count(), 1);
        assert_eq!(expected[4], (1, 1, Some(8)));
        samples.filled[6] = true;
        assert!(classify(&samples).iter().all(|v| v.2.is_none()));
        samples.filled[6] = false;
        samples.valid[6] = false;
        assert!(classify(&samples).iter().all(|v| v.2.is_none()));
    }
}
