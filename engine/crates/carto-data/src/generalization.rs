//! Scale-dependent generalization (#11): at small scales a layer is read
//! from a copy of its geometry simplified for the scale, so a world map of
//! 1 : 10 m coastlines does not carry millions of vertices that draw a few
//! pixels each.
//!
//! The tolerance follows the scale: [`TOLERANCE_PT`] on paper, which is
//! ground distance `scale_denominator × 25.4 / 72 / 1000 × TOLERANCE_PT`
//! metres. Tolerances are rounded down to a power of two metres, the
//! [`bucket`], so a small zoom keeps the same simplified copy, and a copy
//! is never coarser than the scale asks for.
//! [`Database::generalized_source`](crate::Database::generalized_source)
//! makes each copy once, as a table of its own beside the layer's.

use std::cell::RefCell;
use std::collections::HashMap;

use crate::db::geographic_info;

/// How far a simplified line may stray from the original, in points on
/// paper: 0.3 pt is under a pixel on a 144-dpi (Retina) canvas.
pub const TOLERANCE_PT: f64 = 0.3;

/// Metres on the ground per point (1/72 in) on paper at 1 : 1.
const METRES_PER_POINT: f64 = 25.4 / 72.0 / 1000.0;

/// Metres per degree along the equator, as the map scale counts them.
const METRES_PER_DEGREE: f64 = 111_320.0;

/// The coarsest bucket: 2^24 m, about 16 777 km.
pub const MAX_BUCKET: u8 = 24;

/// The finest bucket a layer is generalized at: 2^1 = 2 m, a tolerance
/// reached at about 1 : 19 000. Larger scales read the raw table: a
/// simplified copy would save little there, and every zoom level past it
/// would add a table. (A 1 m bucket would start at 1 : 9 449, so
/// 1 : 10 000 would already read a copy.)
pub const MIN_BUCKET: u8 = 1;

/// The ground tolerance at 1 : `scale_denominator`, in metres.
pub fn tolerance_metres(scale_denominator: f64) -> f64 {
    scale_denominator * METRES_PER_POINT * TOLERANCE_PT
}

/// The generalization bucket for a map drawn at 1 : `scale_denominator`:
/// `floor(log2(tolerance in metres))`, clamped to [`MAX_BUCKET`], so the
/// bucket's tolerance (2^bucket metres) is at most what the scale allows.
/// `None` below [`MIN_BUCKET`] (zoomed in: the raw table is read) and for a
/// scale that is not a positive number.
pub fn bucket(scale_denominator: f64) -> Option<u8> {
    let tolerance = tolerance_metres(scale_denominator);
    if !tolerance.is_finite() || tolerance <= 0.0 {
        return None;
    }
    let b = tolerance.log2().floor();
    if b < MIN_BUCKET as f64 {
        return None;
    }
    Some(b.min(MAX_BUCKET as f64) as u8)
}

/// The tolerance of `bucket`, 2^bucket metres, in the units of
/// `source_crs`, the CRS of the layer's geometry column: for a geographic
/// CRS, degrees at the equator scaled to its angular unit (grads, #132);
/// for a projected one, its linear unit ([`linear_metres_per_unit`]).
/// `None` when the unit is unknown, and the layer is not generalized.
///
/// In a geographic layer a degree of longitude is shorter away from the
/// equator, so the tolerance there is finer than the scale allows, never
/// coarser.
pub fn bucket_tolerance(bucket: u8, source_crs: &str) -> Option<f64> {
    let metres = 2f64.powi(bucket as i32);
    let info = geographic_info(source_crs);
    let tolerance = if info.geographic {
        metres / (METRES_PER_DEGREE * info.degrees_per_unit)
    } else {
        metres / linear_metres_per_unit(source_crs)?
    };
    (tolerance.is_finite() && tolerance > 0.0).then_some(tolerance)
}

/// The size of a projected CRS's linear unit in metres (1 for metres,
/// 0.3048 for international feet), from GDAL's `OSRGetLinearUnits`. `None`
/// for a CRS that is not projected or that GDAL cannot read. Answers are
/// kept per thread and CRS string, as the scene builder asks for every
/// layer it builds.
pub fn linear_metres_per_unit(crs: &str) -> Option<f64> {
    thread_local! {
        static KEPT: RefCell<HashMap<String, Option<f64>>> = RefCell::new(HashMap::new());
    }
    const MAX_KEPT: usize = 64;
    KEPT.with(|kept| {
        if let Some(&answer) = kept.borrow().get(crs) {
            return answer;
        }
        let answer = crate::vector::quiet_spatial_ref(crs)
            .filter(|srs| srs.is_projected())
            .map(|srs| srs.linear_units())
            .filter(|m| m.is_finite() && *m > 0.0);
        let mut kept = kept.borrow_mut();
        if kept.len() >= MAX_KEPT {
            kept.clear();
        }
        kept.insert(crs.to_string(), answer);
        answer
    })
}

/// The name of `table`'s copy generalized at `bucket`: `<table>__gen<bucket>`.
/// Imported tables are named by
/// [`sanitize_table_name`](crate::sanitize_table_name), which never writes
/// two underscores in a row, so no imported table has such a name.
pub fn derived_table_name(table: &str, bucket: u8) -> String {
    format!("{table}{DERIVED_INFIX}{bucket}")
}

/// What [`derived_table_name`] puts between a table's name and the bucket.
pub(crate) const DERIVED_INFIX: &str = "__gen";

/// Whether `name` is a generalized copy of `table` ([`derived_table_name`]).
pub(crate) fn is_derived_from(name: &str, table: &str) -> bool {
    name.strip_prefix(table)
        .and_then(|rest| rest.strip_prefix(DERIVED_INFIX))
        .is_some_and(|b| !b.is_empty() && b.bytes().all(|c| c.is_ascii_digit()))
}

/// Whether `name` is a generalized copy of some table.
pub(crate) fn is_derived(name: &str) -> bool {
    name.rfind(DERIVED_INFIX)
        .is_some_and(|i| i > 0 && is_derived_from(name, &name[..i]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() <= 1e-9 * b.abs().max(1.0)
    }

    #[test]
    fn buckets_follow_the_scale() {
        // (scale denominator, tolerance in metres, bucket)
        for (scale, metres, expected) in [
            (1e6, 105.83, Some(6)),
            (1e4, 1.058, None),
            (2e4, 2.117, Some(1)),
            (1.8e4, 1.905, None),
            (5e7, 5291.7, Some(12)),
            (1.5e8, 15875.0, Some(13)),
            (1e14, 1.0583e10, Some(MAX_BUCKET)),
            (0.0, 0.0, None),
            (-1.0, -1.0583e-4, None),
        ] {
            assert!(
                (tolerance_metres(scale) - metres).abs() <= metres.abs() * 1e-3 + 1e-6,
                "1 : {scale}: {}",
                tolerance_metres(scale)
            );
            assert_eq!(bucket(scale), expected, "1 : {scale}");
        }
        assert_eq!(bucket(f64::NAN), None);
        assert_eq!(bucket(f64::INFINITY), None);
        // A bucket's tolerance never exceeds the scale's.
        for scale in [2e4, 3.3e5, 1e6, 7.7e6, 4e7, 1.5e8] {
            let b = bucket(scale).unwrap();
            assert!(2f64.powi(b as i32) <= tolerance_metres(scale), "{scale}");
            assert!(2f64.powi(b as i32 + 1) > tolerance_metres(scale), "{scale}");
        }
    }

    #[test]
    fn tolerances_are_in_the_layers_units() {
        // 1 : 1 M is bucket 6, 64 m.
        let b = bucket(1e6).unwrap();
        for (crs, expected) in [
            // Degrees at the equator.
            ("EPSG:4326", Some(64.0 / 111_320.0)),
            ("OGC:CRS84", Some(64.0 / 111_320.0)),
            // Grads: 0.9° each.
            ("EPSG:4807", Some(64.0 / (111_320.0 * 0.9))),
            // Metres.
            ("EPSG:3857", Some(64.0)),
            ("EPSG:8857", Some(64.0)),
            ("EPSG:3035", Some(64.0)),
            // US survey feet (NAD83 / New York Long Island).
            ("EPSG:2263", Some(64.0 / (1200.0 / 3937.0))),
            // International feet.
            ("+proj=merc +units=ft", Some(64.0 / 0.3048)),
            // Unknown: no generalization.
            ("not a CRS", None),
        ] {
            match (bucket_tolerance(b, crs), expected) {
                (Some(t), Some(e)) => assert!(near(t, e), "{crs}: {t} ≠ {e}"),
                (got, e) => assert_eq!(got, e, "{crs}"),
            }
        }
        assert_eq!(linear_metres_per_unit("EPSG:4326"), None);
        assert_eq!(linear_metres_per_unit("EPSG:8857"), Some(1.0));
        assert_eq!(linear_metres_per_unit("not a CRS"), None);
    }

    #[test]
    fn derived_names() {
        assert_eq!(derived_table_name("countries", 6), "countries__gen6");
        assert!(is_derived_from("countries__gen6", "countries"));
        assert!(is_derived_from("countries__gen24", "countries"));
        assert!(!is_derived_from("countries__gen", "countries"));
        assert!(!is_derived_from("countries__genx", "countries"));
        assert!(!is_derived_from("countries_x__gen6", "countries"));
        assert!(!is_derived_from("countries", "countries"));
        assert!(is_derived("countries__gen6"));
        assert!(is_derived("a__b__gen12"));
        assert!(!is_derived("countries"));
        assert!(!is_derived("__gen6"));
    }
}
