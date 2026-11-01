//! Query windows: the part of a layer's table a render reads (#10).
//!
//! A style query only needs the features that can reach into the view. The
//! scene builder passes a rectangle around the view, in the map CRS, to
//! [`layer_window`], which maps it into the layer's CRS; `compile` then adds
//! `ST_Intersects(geom, ST_MakeEnvelope(…))` with that rectangle as literals,
//! so DuckDB answers it from the R-tree index every import builds instead of
//! scanning the table.
//!
//! The mapping follows the `view_bbox` render parameter
//! (`style_query::view_bbox_sql`), but runs in Rust with GDAL's PROJ: the
//! index scan needs a constant rectangle, not one DuckDB computes inside the
//! query. A 17 × 17 grid over the rectangle is mapped into the layer's CRS and
//! back, and every sample must land where it started; outside a projection's
//! valid area PROJ returns plausible but wrong coordinates rather than an
//! error, and a rectangle that reaches there reads the whole table (`None`).
//! The samples' bounding box is padded by 1/32 of its size for the
//! curvature between samples; for a geographic layer (as GDAL reads its CRS,
//! [`is_geographic`](crate::is_geographic), whatever the spelling) it is
//! clamped to the world, and reaches a pole and every longitude when that
//! pole is in the rectangle; on another prime meridian than Greenwich the
//! world's longitudes are widened by the meridian's offset (#136). GDAL's
//! PROJ and the one inside DuckDB may differ in the last digits; callers
//! pad the rectangle by far more than that.

use std::cell::RefCell;
use std::collections::HashMap;

use carto_core::Bbox;
use gdal::spatial_ref::{AxisMappingStrategy, CoordTransform, SpatialRef};

use crate::db::geographic_info;
use crate::vector::quiet_spatial_ref;

/// Grid segments per side, as for `view_bbox`.
const GRID: usize = 16;

/// The rectangle `rect` (in `target_crs`, the map CRS) covers in
/// `source_crs`, the layer's CRS, or `None` when it reaches beyond the map
/// projection's valid area (or either CRS cannot be used), in which case the
/// whole table is read. See the [module docs](self).
///
/// A geographic layer on another prime meridian than Greenwich (NTF (Paris)
/// in degrees) is mapped in its own degrees, since GDAL's transform applies
/// the meridian (#121). Its data may lie past its own ±180°: PROJ writes
/// Greenwich's −180..180 as −182.34..177.66 east of Paris. So the clamp to
/// the world, and the longitudes a pole in the rectangle reaches, are
/// widened by the meridian's offset on both sides (−182.34..182.34 for
/// Paris; `world_lon_reach`, #136), which covers the data however it was
/// written. A Greenwich-based layer is clamped to ±180° as before. A layer
/// in grads (NTF (Paris) as EPSG:4807) is clamped to the same world in its
/// own unit, ±202.6 by ±100 grads, and a pole in the rectangle is ±100
/// grads (#132).
pub fn layer_window(rect: Bbox, source_crs: &str, target_crs: &str) -> Option<Bbox> {
    let finite = [rect.min_x, rect.min_y, rect.max_x, rect.max_y]
        .iter()
        .all(|v| v.is_finite());
    if !finite || rect.width() <= 0.0 || rect.height() <= 0.0 {
        return None;
    }
    if source_crs == target_crs {
        return Some(rect);
    }
    with_transforms(source_crs, target_crs, |to_source, to_target| {
        let source = geographic_info(source_crs);
        let world = source.geographic.then(|| source.world());
        map_rect(rect, to_source, to_target, world)
    })
    .flatten()
}

/// Map points from `from_crs` to `to_crs` (x as easting or longitude in
/// both, whatever the authorities say), one by one: `None` for a point that
/// does not map (outside the target projection's valid area, say) or when
/// either CRS cannot be used. Points in one CRS come back as they are.
pub fn transform_points(
    points: &[[f64; 2]],
    from_crs: &str,
    to_crs: &str,
) -> Vec<Option<[f64; 2]>> {
    if from_crs == to_crs {
        return points
            .iter()
            .map(|p| p.iter().all(|v| v.is_finite()).then_some(*p))
            .collect();
    }
    with_transforms(from_crs, to_crs, |_, to_target| {
        points
            .iter()
            .map(|p| {
                let (mut x, mut y) = ([p[0]], [p[1]]);
                transform(to_target, &mut x, &mut y).map(|()| [x[0], y[0]])
            })
            .collect()
    })
    .unwrap_or_else(|| vec![None; points.len()])
}

/// The latitudes, south to north, a map in `crs` shows when it stops short
/// of a pole the projection puts at infinity: Web Mercator's ±85.0511°, a
/// conformal conic's far side (the projection domains the layers are
/// clipped to, `crate::domain`). `None` when it shows both poles, for a cap
/// (azimuthal) or a geographic CRS, a method without a known domain and a
/// CRS GDAL cannot read. A domain's hair's-breadth margin at a pole a conic
/// draws as an arc is not a limit. Map frame grids (#872) stop their
/// meridians there and report the parallels beyond it.
pub fn latitude_limits(crs: &str) -> Option<(f64, f64)> {
    let (south, north) =
        crate::domain::ProjectionDomain::for_crs(crs, 0.0, 1.0, 0.0)?.latitude_limits()?;
    let pole = |limit: f64, pole: f64| {
        if (pole - limit).abs() < 0.01 {
            pole
        } else {
            limit
        }
    };
    let (south, north) = (pole(south, -90.0), pole(north, 90.0));
    (south > -90.0 || north < 90.0).then_some((south, north))
}

#[cfg(test)]
mod latitude_limit_tests {
    #[test]
    fn mercator_and_conformal_conics_stop_short_of_a_pole() {
        assert_eq!(
            super::latitude_limits("EPSG:3857"),
            Some((-85.0511, 85.0511))
        );
        for shows_both in [
            "EPSG:8857",
            "EPSG:4326",
            "EPSG:32632",
            "ESRI:102003",
            "not a CRS",
        ] {
            assert_eq!(super::latitude_limits(shows_both), None, "{shows_both}");
        }
        let (south, north) = super::latitude_limits("EPSG:3034").expect("a conformal conic");
        assert_eq!(north, 90.0);
        assert!(south > -90.0 && south < 0.0, "{south}");
    }
}

/// `world` is set for a geographic layer, in its own units: the longitudes
/// its world spans east and west of its prime meridian (`world_lon_reach`)
/// and the latitude of its poles (`GeographicInfo::world`).
fn map_rect(
    rect: Bbox,
    to_source: &CoordTransform,
    to_target: &CoordTransform,
    world: Option<(f64, f64)>,
) -> Option<Bbox> {
    let n = GRID + 1;
    let (dx, dy) = (rect.width() / GRID as f64, rect.height() / GRID as f64);
    let mut mx = Vec::with_capacity(n * n);
    let mut my = Vec::with_capacity(n * n);
    for i in 0..n {
        for j in 0..n {
            mx.push(rect.min_x + i as f64 * dx);
            my.push(rect.min_y + j as f64 * dy);
        }
    }
    let (mut sx, mut sy) = (mx.clone(), my.clone());
    transform(to_source, &mut sx, &mut sy)?;
    let (mut bx, mut by) = (sx.clone(), sy.clone());
    transform(to_target, &mut bx, &mut by)?;
    // How far a sample may move on the way back, in map units: the error of
    // iterative inverses (Equal Earth, Robinson), not a different place.
    let tolerance = rect.width().max(rect.height()) * 1e-3;
    for k in 0..mx.len() {
        let ok = sx[k].is_finite()
            && sy[k].is_finite()
            && (bx[k] - mx[k]).abs() <= tolerance
            && (by[k] - my[k]).abs() <= tolerance;
        if !ok {
            return None;
        }
    }
    let fold = |v: &[f64]| {
        v.iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| {
                (lo.min(*x), hi.max(*x))
            })
    };
    let (mut x0, mut x1) = fold(&sx);
    let (mut y0, mut y1) = fold(&sy);
    let (pad_x, pad_y) = ((x1 - x0) / 32.0, (y1 - y0) / 32.0);
    (x0, x1, y0, y1) = (x0 - pad_x, x1 + pad_x, y0 - pad_y, y1 + pad_y);
    if let Some((reach, pole)) = world {
        (x0, x1) = (x0.max(-reach), x1.min(reach));
        (y0, y1) = (y0.max(-pole), y1.min(pole));
        // A pole in the rectangle: every longitude, up to the pole. Mapping
        // it fails where the projection cannot show it (Mercator).
        for lat in [pole, -pole] {
            let (mut px, mut py) = ([0.0], [lat]);
            let shows_pole = transform(to_target, &mut px, &mut py).is_some()
                && px[0] >= rect.min_x
                && px[0] <= rect.max_x
                && py[0] >= rect.min_y
                && py[0] <= rect.max_y;
            if shows_pole {
                (x0, x1) = (-reach, reach);
                (y0, y1) = (y0.min(lat), y1.max(lat));
            }
        }
    }
    Some(Bbox::new(x0, y0, x1, y1))
}

/// Transform in place; `None` when any point fails. GDAL's error handler is
/// silenced for the call: a point outside a projection's valid area is an
/// expected answer here, not something to print.
fn transform(t: &CoordTransform, x: &mut [f64], y: &mut [f64]) -> Option<()> {
    // SAFETY: CPLQuietErrorHandler is a valid handler, and the push is
    // popped on this thread right after the call (handlers are per thread).
    unsafe { gdal_sys::CPLPushErrorHandler(Some(gdal_sys::CPLQuietErrorHandler)) };
    let result = t.transform_coords(x, y, &mut []);
    unsafe { gdal_sys::CPLPopErrorHandler() };
    result.ok()?;
    (x.iter().chain(y.iter()).all(|v| v.is_finite())).then_some(())
}

/// Transforms per (source, target) pair: `None` when either CRS cannot be
/// used. Building one reads PROJ's database, so they are kept, per thread
/// (GDAL transformation objects are not shared between threads).
type Transforms = Option<(CoordTransform, CoordTransform)>;

thread_local! {
    static TRANSFORMS: RefCell<HashMap<(String, String), Transforms>> =
        RefCell::new(HashMap::new());
}

/// Most transform pairs kept per thread; a map has a CRS and its layers a
/// handful more.
const MAX_TRANSFORMS: usize = 32;

fn with_transforms<T>(
    source_crs: &str,
    target_crs: &str,
    f: impl FnOnce(&CoordTransform, &CoordTransform) -> T,
) -> Option<T> {
    TRANSFORMS.with(|cache| {
        let mut cache = cache.borrow_mut();
        let key = (source_crs.to_string(), target_crs.to_string());
        if !cache.contains_key(&key) {
            if cache.len() >= MAX_TRANSFORMS {
                cache.clear();
            }
            let pair = (|| {
                let source = srs(source_crs)?;
                let target = srs(target_crs)?;
                Some((
                    CoordTransform::new(&target, &source).ok()?,
                    CoordTransform::new(&source, &target).ok()?,
                ))
            })();
            cache.insert(key.clone(), pair);
        }
        let (to_source, to_target) = cache.get(&key)?.as_ref()?;
        Some(f(to_source, to_target))
    })
}

/// A CRS with x as easting or longitude, whatever its authority says.
fn srs(definition: &str) -> Option<SpatialRef> {
    // An unknown CRS is an answer here, not a message.
    let mut srs = quiet_spatial_ref(definition)?;
    srs.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    Some(srs)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Web Mercator coordinates of a longitude and latitude.
    fn mercator(lon: f64, lat: f64) -> [f64; 2] {
        const R: f64 = 6_378_137.0;
        let y = (std::f64::consts::FRAC_PI_4 + lat.to_radians() / 2.0)
            .tan()
            .ln();
        [lon.to_radians() * R, y * R]
    }

    fn close(a: Bbox, b: [f64; 4], tolerance: f64) -> bool {
        [a.min_x, a.min_y, a.max_x, a.max_y]
            .iter()
            .zip(b)
            .all(|(x, y)| (x - y).abs() <= tolerance)
    }

    #[test]
    fn one_crs_is_the_rectangle_itself() {
        let r = Bbox::new(1.0, 2.0, 3.0, 4.0);
        assert_eq!(layer_window(r, "EPSG:3857", "EPSG:3857"), Some(r));
        assert_eq!(
            layer_window(Bbox::new(0.0, 0.0, f64::NAN, 1.0), "EPSG:3857", "EPSG:3857"),
            None
        );
        assert_eq!(
            layer_window(Bbox::new(0.0, 0.0, 0.0, 1.0), "EPSG:3857", "EPSG:3857"),
            None,
            "an empty rectangle"
        );
    }

    /// WGS 84 as WKT, without an authority code.
    const WGS84_WKT: &str = r#"GEOGCS["WGS 84",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563]],PRIMEM["Greenwich",0],UNIT["degree",0.0174532925199433]]"#;

    /// Geographic CRSs by other names than the common ones: GDA94, and WGS
    /// 84 as WKT. They take the geographic rules too.
    const OTHER_GEOGRAPHIC: [&str; 2] = ["EPSG:4283", WGS84_WKT];

    /// 0..30 E, 0..30 N in Web Mercator is that rectangle in degrees, padded
    /// by 1/32 for the curvature between samples.
    #[test]
    fn a_view_maps_into_the_layers_crs() {
        let [x0, y0] = mercator(0.0, 0.0);
        let [x1, y1] = mercator(30.0, 30.0);
        let view = Bbox::new(x0, y0, x1, y1);
        let w = layer_window(view, "EPSG:4326", "EPSG:3857").unwrap();
        let pad = 30.0 / 32.0;
        let expected = [-pad, -pad, 30.0 + pad, 30.0 + pad];
        assert!(close(w, expected, 1e-6), "{w:?}");
        for crs in OTHER_GEOGRAPHIC {
            let w = layer_window(view, crs, "EPSG:3857").unwrap();
            // GDA94 is a metre or so from WGS 84.
            assert!(close(w, expected, 1e-4), "{crs}: {w:?}");
        }
    }

    /// The whole Web Mercator world reaches 85° N and S: padded, it is
    /// clamped to the world in degrees, whatever the geographic CRS is
    /// called.
    #[test]
    fn geographic_windows_are_clamped_to_the_world() {
        let edge = 20_037_508.342_789_244;
        let world = Bbox::new(-edge, -edge, edge, edge);
        for crs in ["EPSG:4326"].into_iter().chain(OTHER_GEOGRAPHIC) {
            let w = layer_window(world, crs, "EPSG:3857").unwrap();
            assert_eq!(w, Bbox::new(-180.0, -90.0, 180.0, 90.0), "{crs}");
        }
    }

    /// The whole world in Equal Earth reaches beyond the projection's edge:
    /// read everything. Europe does not.
    #[test]
    fn beyond_the_projection_edge_reads_everything() {
        let world = Bbox::new(-2e7, -1e7, 2e7, 1e7);
        assert_eq!(layer_window(world, "EPSG:4326", "EPSG:8857"), None);
        let europe = Bbox::new(-1e6, 4e6, 3e6, 7e6);
        let w = layer_window(europe, "EPSG:4326", "EPSG:8857").unwrap();
        assert!(w.min_x > -30.0 && w.max_x < 50.0, "{w:?}");
        assert!(w.min_y > 30.0 && w.max_y < 80.0, "{w:?}");
    }

    /// A polar stereographic view around the north pole covers every
    /// longitude up to 90° N, though no sample lands on the pole.
    #[test]
    fn a_pole_in_view_takes_every_longitude() {
        let polar = Bbox::new(-2.9e6, -3.1e6, 3.3e6, 2.7e6);
        for crs in ["EPSG:4326"].into_iter().chain(OTHER_GEOGRAPHIC) {
            let w = layer_window(polar, crs, "EPSG:3413").unwrap();
            assert_eq!(
                (w.min_x, w.max_x, w.max_y),
                (-180.0, 180.0, 90.0),
                "{crs}: {w:?}"
            );
            assert!(w.min_y > 40.0 && w.min_y < 60.0, "{crs}: {w:?}");
        }
    }

    /// A point maps as `layer_window` maps a rectangle: the Bay of Biscay
    /// in Web Mercator and back, a latitude past the pole is `None`, and
    /// unusable CRSs give `None` for every point.
    #[test]
    fn points_map_between_crss() {
        let biscay = [-5.0, 45.5];
        let [x, y] = mercator(biscay[0], biscay[1]);
        let mapped = transform_points(&[biscay, [0.0, 91.0]], "EPSG:4326", "EPSG:3857");
        let p = mapped[0].expect("Biscay maps");
        assert!((p[0] - x).abs() < 1e-6 && (p[1] - y).abs() < 1e-6, "{p:?}");
        assert_eq!(mapped[1], None, "no latitude past the pole");
        // The same point as the centre of a tiny window.
        let w = layer_window(
            Bbox::new(x - 1.0, y - 1.0, x + 1.0, y + 1.0),
            "EPSG:4326",
            "EPSG:3857",
        )
        .unwrap();
        let back = transform_points(&[[x, y]], "EPSG:3857", "EPSG:4326")[0].unwrap();
        assert!(w.min_x < back[0] && back[0] < w.max_x, "{w:?} {back:?}");
        assert!(w.min_y < back[1] && back[1] < w.max_y, "{w:?} {back:?}");
        assert!((back[0] - biscay[0]).abs() < 1e-9 && (back[1] - biscay[1]).abs() < 1e-9);

        assert_eq!(
            transform_points(&[[1.0, 2.0], [f64::NAN, 0.0]], "EPSG:3857", "EPSG:3857"),
            [Some([1.0, 2.0]), None]
        );
        assert_eq!(
            transform_points(&[[1.0, 2.0]], "EPSG:4326", "not a crs"),
            [None]
        );
    }

    #[test]
    fn unusable_crss_read_everything() {
        let r = Bbox::new(0.0, 0.0, 1.0, 1.0);
        assert_eq!(layer_window(r, "EPSG:4326", "not a crs"), None);
        assert_eq!(layer_window(r, "EPSG:999999", "EPSG:3857"), None);
    }
}
