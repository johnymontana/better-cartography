//! Horizontal ground measurements. Numerical results are evaluated through one
//! fixed, local, traditional-XY PROJ operation. The geometry stays in its source CRS.
mod routes;
mod topology;
use crate::terrain::projection::{self, Projection};
use carto_core::{
    Bbox, Crs,
    measurement::{
        CoordinateOperation, Measurement, MeasurementDimensions, MeasurementMethod,
        MeasurementPolicy, ProcessingCrsInspection,
    },
};
use carto_terrain::TerrainReadControl;
use gdal::spatial_ref::{AxisMappingStrategy, SpatialRef};
use gdal::vector::{
    Geometry, OGRwkbGeometryType as Ty, geometry_type_flatten, geometry_type_has_m,
    geometry_type_has_z,
};
use geographiclib_rs::{Geodesic, InverseGeodesic, PolygonArea, Winding};
pub use routes::{RouteSource, route_segments_m};

#[derive(Debug, thiserror::Error)]
#[error("{code}: {message}")]
pub struct MeasurementError {
    pub code: &'static str,
    pub message: String,
}
type Result<T> = std::result::Result<T, MeasurementError>;
fn error(code: &'static str, message: impl ToString) -> MeasurementError {
    MeasurementError {
        code,
        message: message.to_string(),
    }
}

/// Display the validated map axis unit without running a measurement or
/// assuming every geographic CRS uses degrees or every projection metres.
pub fn horizontal_unit(crs: &str) -> Option<String> {
    let sr = spatial_ref(crs).ok()?;
    if sr.is_geographic() {
        sr.angular_units_name()
    } else {
        sr.linear_units_name()
    }
}

fn spatial_ref(crs: &str) -> Result<SpatialRef> {
    let invalid = |m| error("invalid_crs", m);
    if crs.len() > 16384 {
        return Err(invalid("CRS definition exceeds 16384 bytes".into()));
    }
    crate::vector::validate_crs(crs).map_err(|e| invalid(e.to_string()))?;
    let mut sr =
        crate::vector::quiet_spatial_ref(crs).ok_or_else(|| invalid("unrecognised CRS".into()))?;
    let (name, factor) = if sr.is_geographic() {
        (sr.angular_units_name(), sr.angular_units())
    } else {
        (sr.linear_units_name(), sr.linear_units())
    };
    if name.is_none_or(|unit| unit.is_empty() || unit.eq_ignore_ascii_case("unknown"))
        || !factor.is_finite()
        || factor <= 0.
    {
        return Err(error(
            "unknown_horizontal_units",
            "assign a geographic or projected CRS with known horizontal units before measuring",
        ));
    }
    sr.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
    Ok(sr)
}

fn valid_aoi(area: Bbox) -> bool {
    area.has_finite_bounds()
        && area.min_x >= -180.
        && area.max_x <= 180.
        && area.min_y >= -90.
        && area.max_y <= 90.
}
fn contains(bounds: Bbox, aoi: Bbox) -> bool {
    let longitude = if bounds.min_x <= bounds.max_x {
        bounds.min_x <= aoi.min_x && aoi.max_x <= bounds.max_x
    } else {
        bounds.min_x <= aoi.min_x || aoi.max_x <= bounds.max_x
    };
    longitude && bounds.min_y <= aoi.min_y && aoi.max_y <= bounds.max_y
}
fn nondegenerate(mut aoi: Bbox) -> Bbox {
    // PROJ AOIs require a positive area, including when a point or a due-N/E
    // line is measured. This padding only selects the operation.
    if aoi.min_x == aoi.max_x {
        aoi.min_x = (aoi.min_x - 1e-9).max(-180.);
        aoi.max_x = (aoi.max_x + 1e-9).min(180.);
    }
    if aoi.min_y == aoi.max_y {
        aoi.min_y = (aoi.min_y - 1e-9).max(-90.);
        aoi.max_y = (aoi.max_y + 1e-9).min(90.);
    }
    aoi
}

pub(crate) fn operation(
    from: &str,
    to: &str,
    aoi: Bbox,
    max_accuracy: Option<f64>,
) -> Result<(Projection, CoordinateOperation)> {
    if let Some(area) = spatial_ref(from)?.area_of_use() {
        let bounds = Bbox::new(
            area.west_lon_degree,
            area.south_lat_degree,
            area.east_lon_degree,
            area.north_lat_degree,
        );
        if !contains(bounds, aoi) {
            return Err(error(
                "source_area_of_use",
                format!(
                    "the declared source CRS {from} does not cover the whole extent ({})",
                    area.name
                ),
            ));
        }
    }
    let failed = |e| error("operation_unavailable", e);
    let control = TerrainReadControl::new(256 * 1024 * 1024).map_err(failed)?;
    let to_horizontal = projection::horizontal(&Crs::parse_auth_string(to)).map_err(failed)?;
    let (record, accuracy_m, area_of_use_wgs84) = projection::resolve_in_area(
        &Crs::parse_auth_string(from),
        &to_horizontal,
        &control,
        nondegenerate(aoi),
        projection::Selection::WholeExtent,
    )
    .map_err(failed)?;
    if area_of_use_wgs84.is_some_and(|b| !contains(b, aoi)) {
        return Err(error(
            "operation_area",
            "the operation's published area of use does not cover the whole extent",
        ));
    }
    if max_accuracy.is_some_and(|limit| accuracy_m.is_none_or(|actual| actual > limit)) {
        return Err(error(
            "operation_accuracy",
            format!(
                "published operation accuracy {accuracy_m:?} m does not meet the required maximum; choose a different processing CRS or accuracy limit"
            ),
        ));
    }
    let projection =
        Projection::open(&record, [0., 1., 0., 0., 0., 1.], &control).map_err(failed)?;
    Ok((
        projection,
        CoordinateOperation {
            source_crs: from.into(),
            target_crs: to.into(),
            pipeline: record.pipeline,
            accuracy_m,
            area_of_interest_wgs84: record.area_of_interest_wgs84,
            area_of_use_wgs84,
            proj_version: record.proj_version,
            proj_db_sha256: record.proj_db_sha256,
            grids: record.grids,
        },
    ))
}

pub fn validate_processing_crs(crs: &str) -> Result<()> {
    let sr = spatial_ref(crs)?;
    if !sr.is_projected() {
        return Err(error(
            "projected_units_required",
            "choose a projected CRS with declared physical horizontal units",
        ));
    }
    Ok(())
}

const SCALE_ERROR_LIMIT: f64 = 0.01;
fn inspect_processing(
    source: &str,
    aoi: Bbox,
    choice: Option<&str>,
    accuracy: Option<f64>,
) -> Result<(Projection, ProcessingCrsInspection)> {
    spatial_ref(source)?;
    if !valid_aoi(aoi) || aoi.width() >= 180. {
        return Err(error(
            "unsuitable_extent",
            "split antimeridian-spanning or global extents before planar processing",
        ));
    }
    let target = match choice {
        Some(crs) => crs.to_owned(),
        None => {
            let zone = |lon: f64| (((lon + 180.) / 6.).floor() as u32 + 1).min(60);
            if aoi.min_y < -80.
                || aoi.max_y > 84.
                || (aoi.min_y < 0. && aoi.max_y > 0.)
                || zone(aoi.min_x) != zone(aoi.max_x)
            {
                return Err(error(
                    "explicit_crs_required",
                    "no single local UTM zone covers this extent; select an appropriate projected CRS",
                ));
            }
            let base = if aoi.min_y < 0. { 32700 } else { 32600 };
            format!("EPSG:{}", base + zone(aoi.min_x))
        }
    };
    validate_processing_crs(&target)?;
    let sr = spatial_ref(&target)?;
    let area = sr.area_of_use().ok_or_else(|| {
        error(
            "unknown_area_of_use",
            "choose a projected CRS with a documented area of use",
        )
    })?;
    let bounds = Bbox::new(
        area.west_lon_degree,
        area.south_lat_degree,
        area.east_lon_degree,
        area.north_lat_degree,
    );
    if !contains(bounds, aoi) {
        return Err(error(
            "outside_area_of_use",
            format!("{target} does not cover the whole extent ({})", area.name),
        ));
    }
    let (geographic, diagnostics) = operation(
        "EPSG:4326",
        &target,
        aoi,
        if Crs::parse_auth_string(source) == Crs::WGS84 {
            accuracy
        } else {
            None
        },
    )?;
    let units = sr.linear_units();
    let geoid = Geodesic::wgs84();
    let mut maximum: f64 = 0.;
    // Compare short parallel and meridian chords at the corners, edge midpoints
    // and centre. This is a sampled local scale diagnostic, not a global bound.
    for i in 0..3 {
        for j in 0..3 {
            let lon = aoi.min_x + (i as f64) * 0.5 * aoi.width();
            let lat = aoi.min_y + (j as f64) * 0.5 * aoi.height();
            let project = |xy| {
                geographic
                    .processing_to_source(xy)
                    .map_err(|e| error("operation_domain", e))
            };
            let [x, y] = project([lon, lat])?;
            let dx = if lon > 0. { -1e-5 } else { 1e-5 };
            let dy = if lat > 0. { -1e-5 } else { 1e-5 };
            let mut basis = [[0.; 2]; 2];
            for (axis, [end_lon, end_lat]) in
                [[lon + dx, lat], [lon, lat + dy]].into_iter().enumerate()
            {
                let ground: f64 = geoid.inverse(lat, lon, end_lat, end_lon);
                if ground <= 1e-9 {
                    return Err(error(
                        "unsuitable_extent",
                        "longitude is singular at a pole",
                    ));
                }
                let [ex, ey] = project([end_lon, end_lat])?;
                basis[axis] = [(ex - x) * units / ground, (ey - y) * units / ground];
            }
            // Singular values of the normalized east/north Jacobian give the
            // largest and smallest local length scale, including shear.
            let [[a, b], [c, d]] = basis;
            let p = a * a + b * b;
            let q = c * c + d * d;
            let spread = (p - q).hypot(2. * (a * c + b * d));
            for value in [(p + q - spread) * 0.5, (p + q + spread) * 0.5] {
                if !value.is_finite() || value <= 0. {
                    return Err(error("scale_distortion", "singular local projection scale"));
                }
                maximum = maximum.max((value.sqrt() - 1.).abs());
            }
        }
    }
    if maximum > SCALE_ERROR_LIMIT {
        return Err(error(
            "scale_distortion",
            format!(
                "{target} sampled local scale error {:.2}% exceeds the 1% processing limit",
                maximum * 100.
            ),
        ));
    }
    let (actual, operation) = if Crs::parse_auth_string(source) == Crs::WGS84 {
        (geographic, diagnostics)
    } else {
        operation(source, &target, aoi, accuracy)?
    };
    Ok((
        actual,
        ProcessingCrsInspection {
            source_crs: source.into(),
            target_crs: target,
            suggested: choice.is_none(),
            extent_wgs84: aoi,
            area_of_use_wgs84: bounds,
            metres_per_unit: units,
            max_sampled_scale_error: maximum,
            scale_error_limit: SCALE_ERROR_LIMIT,
            operation,
        },
    ))
}

pub fn inspect_processing_crs(
    source: &str,
    aoi: Bbox,
    target: Option<&str>,
) -> Result<ProcessingCrsInspection> {
    inspect_processing(source, aoi, target, None).map(|(_, v)| v)
}

fn geographic_extent(geometry: &Geometry, horizontal: &Crs) -> Result<Bbox> {
    let e = geometry.envelope();
    locate_extent(horizontal, Bbox::new(e.MinX, e.MinY, e.MaxX, e.MaxY))
}

pub(crate) fn locate_extent(horizontal: &Crs, bounds: Bbox) -> Result<Bbox> {
    let mut aoi =
        projection::locate_bounds(horizontal, bounds).map_err(|e| error("extent_transform", e))?;
    // A wrapped extent cannot select one planar operation. Ellipsoidal paths
    // still follow the short geodesic across the antimeridian.
    if aoi.max_x < aoi.min_x {
        aoi.min_x = -180.;
        aoi.max_x = 180.;
    }
    if !valid_aoi(aoi) {
        return Err(error(
            "coordinate_domain",
            "source coordinates do not yield finite valid WGS84 bounds",
        ));
    }
    Ok(aoi)
}

struct Metric<'a> {
    transform: &'a Projection,
    geoid: Option<Geodesic>,
    units: f64,
}
impl Metric<'_> {
    fn point(&self, position: [f64; 2]) -> Result<[f64; 2]> {
        let [x, y] = self
            .transform
            .processing_to_source(position)
            .map_err(|e| error("coordinate_domain", e))?;
        if self.geoid.is_some() && (x.abs() > 180. || y.abs() > 90.) {
            return Err(error(
                "coordinate_domain",
                "longitude or latitude outside its angular domain",
            ));
        }
        Ok([x, y])
    }

    fn distance(&self, [px, py]: [f64; 2], [x, y]: [f64; 2]) -> f64 {
        match &self.geoid {
            None => (x - px).hypot(y - py) * self.units,
            Some(g) => g.inverse(py, px, y, x),
        }
    }

    fn path(&self, geometry: &Geometry, ring: bool) -> Result<(f64, f64)> {
        let mut length = 0.;
        let mut twice_area = 0.;
        let mut polygon = self
            .geoid
            .as_ref()
            .filter(|_| ring)
            .map(|g| PolygonArea::new(g, Winding::CounterClockwise));
        let mut first = None;
        let mut previous: Option<[f64; 2]> = None;
        for i in 0..geometry.point_count() {
            let (x, y, _) = geometry.get_point(i as i32);
            let xy = self.point([x, y])?;
            let [x, y] = xy;
            let [ox, oy] = *first.get_or_insert(xy);
            if let Some(poly) = &mut polygon {
                poly.add_point(y, x);
            }
            if let Some([px, py]) = previous {
                length += self.distance([px, py], xy);
                // Shift the origin before taking cross products so small parts
                // retain their area at large projected eastings/northings.
                if ring && self.geoid.is_none() {
                    twice_area += (px - ox) * (y - oy) - (py - oy) * (x - ox);
                }
            }
            previous = Some(xy);
        }
        if ring && (geometry.point_count() < 4 || first != previous) {
            return Err(error(
                "invalid_ring",
                "polygon rings require at least four positions and must close",
            ));
        }
        let area = match polygon {
            Some(poly) => poly.compute(true).1.abs(),
            None => 0.5 * twice_area.abs() * self.units * self.units,
        };
        Ok((length, area))
    }

    fn measure(&self, geometry: &Geometry) -> Result<(f64, f64)> {
        match geometry_type_flatten(geometry.geometry_type()) {
            Ty::wkbPoint | Ty::wkbLineString => self.path(geometry, false),
            Ty::wkbPolygon => {
                let (mut perimeter, mut area) = (0., 0.);
                for i in 0..geometry.geometry_count() {
                    let (p, a) = self.path(&geometry.get_geometry(i), true)?;
                    perimeter += p;
                    area += if i == 0 { a } else { -a };
                }
                if area < 0. {
                    return Err(error("invalid_ring", "hole area exceeds its exterior"));
                }
                Ok((perimeter, area))
            }
            Ty::wkbMultiLineString | Ty::wkbMultiPolygon | Ty::wkbMultiPoint => {
                let (mut length, mut area) = (0., 0.);
                for i in 0..geometry.geometry_count() {
                    let (p, a) = self.measure(&geometry.get_geometry(i))?;
                    length += p;
                    area += a;
                }
                Ok((length, area))
            }
            _ => Err(error(
                "unsupported_geometry",
                "choose a point, line, polygon or homogeneous multipart geometry",
            )),
        }
    }
}

pub fn measure(wkt: &str, source: &str, policy: MeasurementPolicy) -> Result<Measurement> {
    if wkt.len() > 4 * 1024 * 1024 {
        return Err(error(
            "geometry_limit",
            "inspection accepts one geometry of up to 4 MiB",
        ));
    }
    let geom = Geometry::from_wkt(wkt).map_err(|e| error("invalid_geometry", e))?;
    measure_geometry(geom, source, policy)
}
pub fn measure_wkb(wkb: &[u8], source: &str, policy: MeasurementPolicy) -> Result<Measurement> {
    measure_geometry(decode_wkb(wkb)?, source, policy)
}

fn decode_wkb(wkb: &[u8]) -> Result<Geometry> {
    if wkb.len() > 4 * 1024 * 1024 {
        return Err(error(
            "geometry_limit",
            "inspection accepts one geometry of up to 4 MiB",
        ));
    }
    Geometry::from_wkb(wkb).map_err(|e| error("invalid_geometry", e))
}
/// Resolve and pin a single horizontal operation for the complete extent.
/// A materialization worker reuses this operation across all selected rows.
pub(crate) struct MeasurementBatch {
    transform: Projection,
    source_projected: bool,
    operation: CoordinateOperation,
    pub(crate) planar: Option<ProcessingCrsInspection>,
}

impl MeasurementBatch {
    pub(crate) fn new(source: &str, aoi: Bbox, policy: &MeasurementPolicy) -> Result<Self> {
        policy.validate().map_err(|m| error("invalid_policy", m))?;
        if !valid_aoi(aoi) {
            return Err(error("coordinate_domain", "invalid measurement extent"));
        }
        let source_projected = spatial_ref(source)?.is_projected();
        let (transform, operation, planar) = match policy.method {
            MeasurementMethod::Ellipsoidal => {
                let (t, op) = operation(source, "EPSG:4326", aoi, policy.max_accuracy_m)?;
                (t, op, None)
            }
            MeasurementMethod::Planar => {
                let (t, info) = inspect_processing(
                    source,
                    aoi,
                    policy.processing_crs.as_deref(),
                    policy.max_accuracy_m,
                )?;
                (t, info.operation.clone(), Some(info))
            }
        };

        Ok(Self {
            source_projected,
            transform,
            operation,
            planar,
        })
    }

    fn metric(&self) -> Metric<'_> {
        Metric {
            transform: &self.transform,
            geoid: self.planar.is_none().then(Geodesic::wgs84),
            units: self.planar.as_ref().map_or(1., |p| p.metres_per_unit),
        }
    }

    fn values(&self, geom: &Geometry) -> Result<(f64, f64)> {
        let metric = self.metric();
        topology::measured_polygons(geom, &metric)?;
        let (length_m, area_m2) = metric.measure(geom)?;
        if !length_m.is_finite() || !area_m2.is_finite() {
            return Err(error("nonfinite_result", "measured value is not finite"));
        }

        Ok((length_m, area_m2))
    }

    pub(crate) fn measure_wkb(&self, wkb: &[u8]) -> Result<(f64, f64)> {
        let geom = decode_wkb(wkb)?;
        validate_geometry(&geom, self.source_projected)?;
        self.values(&geom)
    }
}

fn validate_geometry(geom: &Geometry, projected: bool) -> Result<()> {
    topology::positions(geom)?;
    if projected
        && matches!(
            geometry_type_flatten(geom.geometry_type()),
            Ty::wkbPolygon | Ty::wkbMultiPolygon
        )
    {
        topology::valid_polygon(geom)?;
    }
    Ok(())
}

fn metric_for_geometry(
    geom: &Geometry,
    source: &str,
    policy: &MeasurementPolicy,
) -> Result<(SpatialRef, MeasurementBatch)> {
    policy.validate().map_err(|m| error("invalid_policy", m))?;
    let sr = spatial_ref(source)?;
    validate_geometry(geom, sr.is_projected())?;
    // A geometry's Z/M values and compound vertical datum are metadata only.
    // In particular, even the preliminary AOI transform must never request a
    // vertical geoid grid that horizontal measurement does not use.
    let horizontal = projection::horizontal(&Crs::parse_auth_string(source))
        .map_err(|e| error("invalid_horizontal_crs", e))?;
    let aoi = geographic_extent(geom, &horizontal)?;
    Ok((sr, MeasurementBatch::new(source, aoi, policy)?))
}

fn measure_geometry(
    geom: Geometry,
    source: &str,
    policy: MeasurementPolicy,
) -> Result<Measurement> {
    let (sr, batch) = metric_for_geometry(&geom, source, &policy)?;
    let (length_m, area_m2) = batch.values(&geom)?;
    let MeasurementBatch {
        operation, planar, ..
    } = batch;
    let dims = geom.geometry_type();
    let (source_horizontal_unit, metres_per_source_unit, radians_per_source_unit) =
        if sr.is_geographic() {
            (sr.angular_units_name(), None, Some(sr.angular_units()))
        } else {
            (sr.linear_units_name(), Some(sr.linear_units()), None)
        };
    Ok(Measurement {
        axis_order: if sr.is_geographic() {
            "longitude, latitude".into()
        } else {
            "projected X, Y".into()
        },
        source_crs: source.into(),
        ellipsoid: planar.is_none().then(|| "WGS 84".into()),
        dimensions: MeasurementDimensions {
            has_z: geometry_type_has_z(dims),
            has_m: geometry_type_has_m(dims),
            measured_axes: "XY".into(),
            vertical_metres_per_unit: policy.vertical_unit.metres_per_unit(),
            source_vertical_unit: sr.get_attr_value("VERT_CS|UNIT", 0).ok().flatten(),
            source_vertical_metres_per_unit: sr
                .get_attr_value("VERT_CS|UNIT", 1)
                .ok()
                .flatten()
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|v| v.is_finite() && *v > 0.),
            source_vertical_datum: sr.get_attr_value("VERT_CS|VERT_DATUM", 0).ok().flatten(),
        },
        source_horizontal_unit: source_horizontal_unit.unwrap_or_else(|| "unknown".into()),
        metres_per_source_unit,
        radians_per_source_unit,
        policy,
        length_m,
        area_m2,
        operation,
        planar,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::measurement::VerticalUnit;

    const A: f64 = 6_378_137.;
    const F: f64 = 1. / 298.257223563;

    #[test]
    fn equator_antimeridian_and_high_latitude_meridian_follow_wgs84() {
        let p = MeasurementPolicy::default();
        let line = measure("LINESTRING(179.5 0,-179.5 0)", "EPSG:4326", p.clone()).unwrap();
        assert!((line.length_m - A * 1_f64.to_radians()).abs() < 0.001);
        assert_eq!(line.ellipsoid.as_deref(), Some("WGS 84"));
        let polar = measure("LINESTRING(10 78,10 80)", "EPSG:4326", p).unwrap();
        // Independent Simpson integration of the meridional radius of curvature.
        let e2 = F * (2. - F);
        let radius = |lat: f64| A * (1. - e2) / (1. - e2 * lat.sin().powi(2)).powf(1.5);
        let start = 78_f64.to_radians();
        let h = 2_f64.to_radians() / 100.;
        let reference = (0..=100)
            .map(|i| {
                let weight = if i == 0 || i == 100 {
                    1.
                } else if i % 2 == 0 {
                    2.
                } else {
                    4.
                };
                weight * radius(start + f64::from(i) * h)
            })
            .sum::<f64>()
            * h
            / 3.;
        assert!((polar.length_m - reference).abs() < 0.001);
    }

    #[test]
    fn invalid_shells_holes_and_multipart_overlaps_refuse_acreage() {
        for polygon in [
            "POLYGON((0 0,2 2,2 0,0 2,0 0))",
            "POLYGON((0 0,5 0,5 5,0 5,0 0),(10 10,11 10,11 11,10 11,10 10))",
            // Components start on opposite sides of the seam and overlap.
            "MULTIPOLYGON(((179 0,-179 0,-179 2,179 2,179 0)),((-179.5 1,-178.5 1,-178.5 3,-179.5 3,-179.5 1)))",
        ] {
            let error = measure(polygon, "EPSG:4326", MeasurementPolicy::default()).unwrap_err();
            assert_eq!(error.code, "invalid_polygon", "{polygon}: {error}");
        }
    }

    #[test]
    fn antimeridian_hole_and_disjoint_component_match_prime_meridian_control() {
        // The hole starts on the opposite longitude branch from its shell.
        let wrapped = "MULTIPOLYGON(((179 -2,-179 -2,-179 2,179 2,179 -2),(-179.5 -1,179.5 -1,179.5 1,-179.5 1,-179.5 -1)),((-178 0,-177 0,-177 1,-178 1,-178 0)))";
        let control = "MULTIPOLYGON(((-1 -2,1 -2,1 2,-1 2,-1 -2),(0.5 -1,-0.5 -1,-0.5 1,0.5 1,0.5 -1)),((2 0,3 0,3 1,2 1,2 0)))";
        let p = MeasurementPolicy::default();
        let a = measure(wrapped, "EPSG:4326", p.clone()).unwrap();
        let b = measure(control, "EPSG:4326", p).unwrap();
        assert!((a.length_m - b.length_m).abs() < 0.001);
        assert!((a.area_m2 - b.area_m2).abs() < 0.001);
    }

    #[test]
    fn empty_parts_and_nonfinite_xy_z_or_m_refuse_a_numeric_receipt() {
        let mut lines = Geometry::empty(Ty::wkbMultiLineString).unwrap();
        lines
            .add_geometry(Geometry::from_wkt("LINESTRING(0 0,1 1)").unwrap())
            .unwrap();
        lines
            .add_geometry(Geometry::empty(Ty::wkbLineString).unwrap())
            .unwrap();
        let p = MeasurementPolicy::default();
        assert_eq!(
            measure_wkb(&lines.wkb().unwrap(), "EPSG:4326", p.clone())
                .unwrap_err()
                .code,
            "empty_geometry"
        );
        for point in [
            (f64::NAN, 0., 1., 2.),
            (0., f64::INFINITY, 1., 2.),
            (0., 0., f64::NEG_INFINITY, 2.),
            (0., 0., 1., f64::NAN),
        ] {
            let mut bad = Geometry::from_wkt("LINESTRING ZM(0 0 1 2,1 1 3 4)").unwrap();
            bad.set_point_zm(1, point);
            let mut multi = Geometry::empty(Ty::wkbMultiLineString).unwrap();
            multi
                .add_geometry(Geometry::from_wkt("LINESTRING ZM(10 1 1 2,11 2 3 4)").unwrap())
                .unwrap();
            multi.add_geometry(bad).unwrap();
            assert_eq!(
                measure_wkb(&multi.wkb().unwrap(), "EPSG:4326", p.clone())
                    .unwrap_err()
                    .code,
                "nonfinite_coordinate",
                "{point:?}"
            );
        }
    }

    #[test]
    fn angular_grads_are_converted_by_the_recorded_operation() {
        let grads = r#"GEOGCS["WGS 84 (grad)",DATUM["WGS_1984",SPHEROID["WGS 84",6378137,298.257223563,AUTHORITY["EPSG","7030"]],AUTHORITY["EPSG","6326"]],PRIMEM["Greenwich",0],UNIT["grad",0.015707963267948967],AXIS["Longitude",EAST],AXIS["Latitude",NORTH]]"#;
        let result = measure("LINESTRING(0 0,1 0)", grads, MeasurementPolicy::default()).unwrap();
        assert!((result.length_m - A * std::f64::consts::PI / 200.).abs() < 0.001);
        assert!(
            (result.radians_per_source_unit.unwrap() - std::f64::consts::PI / 200.).abs() < 1e-15
        );
        assert!(result.metres_per_source_unit.is_none());
        assert!(result.operation.pipeline.contains("grad"));
    }

    #[test]
    fn polar_geodesic_triangle_occupies_one_eighth_of_oblate_ellipsoid() {
        let reference = {
            let e = (F * (2. - F)).sqrt();
            2. * std::f64::consts::PI * A * A * (1. + (1. - e * e) * e.atanh() / e) / 8.
        };
        let triangle = measure(
            "POLYGON((0 0,90 0,0 90,0 0))",
            "EPSG:4326",
            MeasurementPolicy::default(),
        )
        .unwrap();
        // One double ULP for a 64-trillion square metre area is about 0.008 m².
        assert!((triangle.area_m2 - reference).abs() <= 0.04);
    }

    #[test]
    fn us_survey_feet_multipart_holes_and_zm_have_independent_units() {
        // NAD83 / New York Long Island (ftUS), within the published area near NYC.
        let p = MeasurementPolicy {
            method: MeasurementMethod::Planar,
            processing_crs: Some("EPSG:2263".into()),
            vertical_unit: VerticalUnit::InternationalFeet,
            vertical_datum: Some("local benchmark".into()),
            ..Default::default()
        };
        let geometry = "MULTIPOLYGON (((980000 190000,980010 190000,980010 190010,980000 190010,980000 190000), (980002 190002,980004 190002,980004 190004,980002 190004,980002 190002)), ((980100 190000,980103 190000,980103 190004,980100 190004,980100 190000)))";
        let result = measure(geometry, "EPSG:2263", p.clone()).unwrap();
        let ft = 1200. / 3937.;
        assert!((result.area_m2 - 108. * ft * ft).abs() < 1e-6);
        assert!((result.length_m - 62. * ft).abs() < 1e-6);
        let zm = measure(
            "LINESTRING ZM (980000 190000 0 3,980003 190004 900 501)",
            "EPSG:2263",
            p,
        )
        .unwrap();
        assert!(zm.dimensions.has_z && zm.dimensions.has_m);
        assert_eq!(zm.dimensions.vertical_metres_per_unit, Some(0.3048));
        assert!((zm.length_m - 5. * ft).abs() < 1e-6);
    }

    #[test]
    fn montana_state_plane_is_checked_independently_of_utm_zones() {
        let extent = Bbox::new(-115., 45., -105., 48.);
        assert_eq!(
            inspect_processing_crs("EPSG:4326", extent, None)
                .unwrap_err()
                .code,
            "explicit_crs_required"
        );
        let state = inspect_processing_crs("EPSG:4326", extent, Some("EPSG:32100")).unwrap();
        assert!(state.max_sampled_scale_error < state.scale_error_limit);
        assert!(!state.suggested);
        assert_eq!(state.operation.proj_db_sha256.len(), 64);
        assert_eq!(
            inspect_processing_crs("EPSG:4326", extent, Some("EPSG:3857"))
                .unwrap_err()
                .code,
            "scale_distortion"
        );
        assert!(inspect_processing_crs("EPSG:4326", extent, Some("EPSG:32611")).is_err());
        assert!(inspect_processing_crs("EPSG:4326", Bbox::new(179., 2., -179., 3.), None).is_err());
        assert!(inspect_processing_crs("EPSG:4326", extent, Some("EPSG:4326")).is_err());
        let local =
            inspect_processing_crs("EPSG:4326", Bbox::new(-111., 46., -110.8, 46.3), None).unwrap();
        assert_eq!(local.target_crs, "EPSG:32612");
    }

    #[test]
    fn compound_vertical_datum_and_user_declared_units_remain_distinct_from_xy() {
        let policy = MeasurementPolicy {
            vertical_unit: VerticalUnit::UsSurveyFeet,
            ..Default::default()
        };
        let result = measure(
            "LINESTRING ZM (-110 46 10 1,-109.9 46 1000 22)",
            "EPSG:4326+5703",
            policy.clone(),
        )
        .unwrap();
        let xy = measure("LINESTRING(-110 46,-109.9 46)", "EPSG:4326", policy).unwrap();
        assert!((xy.length_m - result.length_m).abs() < 0.001);
        assert_eq!(result.dimensions.source_vertical_metres_per_unit, Some(1.));
        assert_eq!(
            result.dimensions.vertical_metres_per_unit,
            Some(1200. / 3937.)
        );
        assert_eq!(
            result.dimensions.source_vertical_datum.as_deref(),
            Some("North American Vertical Datum 1988")
        );
        assert!(result.dimensions.has_z && result.dimensions.has_m);
        assert!(!result.operation.pipeline.contains("vgridshift"));
    }

    #[test]
    fn missing_grid_and_accuracy_requirement_refuse_without_ballpark_fallback() {
        let req = MeasurementPolicy {
            max_accuracy_m: Some(0.01),
            processing_crs: Some("EPSG:32100".into()),
            method: MeasurementMethod::Planar,
            ..Default::default()
        };
        assert!(measure("LINESTRING(-111 46,-110.9 46.1)", "EPSG:4326", req).is_err());
        let unavailable =
            "+proj=longlat +ellps=clrk66 +nadgrids=carto-missing-test-grid.tif +type=crs";
        assert!(
            measure(
                "LINESTRING(-111 46,-110.9 46.1)",
                unavailable,
                MeasurementPolicy::default()
            )
            .is_err()
        );
        assert!(
            measure(
                "LINESTRING(0 96,1 96)",
                "EPSG:4326",
                MeasurementPolicy::default()
            )
            .is_err()
        );
    }
}
