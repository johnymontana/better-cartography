use super::*;
use crate::{
    measurement,
    terrain::projection::{self, Projection},
};
use carto_core::{Bbox, Crs};
use gdal::vector::{
    Geometry, OGRwkbGeometryType as Ty, geometry_type_flatten, geometry_type_has_m,
    geometry_type_has_z,
};
use serde_json::{Value, json};

fn name(g: &Geometry) -> Result<&'static str> {
    Ok(match geometry_type_flatten(g.geometry_type()) {
        Ty::wkbPoint => "Point",
        Ty::wkbLineString => "LineString",
        Ty::wkbPolygon => "Polygon",
        Ty::wkbMultiPoint => "MultiPoint",
        Ty::wkbMultiLineString => "MultiLineString",
        Ty::wkbMultiPolygon => "MultiPolygon",
        _ => {
            return Err(invalid(
                "Only point, line and polygon geometry and their multipart equivalents can be exported",
            ));
        }
    })
}

fn rewrite(
    g: &mut Geometry,
    op: Option<&Projection>,
    geographic: bool,
    stop: &AtomicBool,
) -> Result<()> {
    if g.is_empty() {
        return Err(invalid(
            "Empty geometry cannot be exported. Use null or repair the feature.",
        ));
    }
    for i in 0..g.geometry_count() {
        rewrite(&mut g.get_geometry(i), op, geographic, stop)?;
    }
    for i in 0..g.point_count() {
        if i % 1024 == 0 {
            check(stop)?;
        }
        let (x, y, _) = g.get_point(i as i32);
        let [x, y] = if let Some(op) = op {
            op.processing_to_source([x, y]).map_err(invalid)?
        } else {
            [x, y]
        };
        if !x.is_finite() || !y.is_finite() || geographic && (x.abs() > 180. || y.abs() > 90.) {
            return Err(invalid(
                "A coordinate falls outside the requested output domain",
            ));
        }
        g.set_point_2d(i, (x, y));
    }
    Ok(())
}

pub(super) fn process(
    request: &DataExportRequest,
    source: &ExportSource,
    report: &mut ExportLayerReport,
    rows: &mut [Row],
    stop: &AtomicBool,
) -> Result<()> {
    if source.derived {
        report.warnings.push("The chosen derived layer is exported as stored. Its inputs are not refreshed or recalculated.".into());
    }
    let mut extent: Option<Bbox> = None;
    for row in rows.iter() {
        check(stop)?;
        let Some(bytes) = &row.geometry else {
            report.null_geometry += 1;
            continue;
        };
        if bytes.len() > 4 << 20 {
            return Err(invalid("A single geometry exceeds the 4 MiB export limit"));
        }
        let g = Geometry::from_wkb(bytes)?;
        let family = name(&g)?;
        if g.is_empty() {
            return Err(invalid(
                "Empty geometry cannot be exported. Use null or repair the feature.",
            ));
        }
        if request.csv == Some(CsvGeometry::Xy) && family != "Point" {
            return Err(invalid(
                "X/Y CSV requires single points. Choose WKT for other geometry.",
            ));
        }
        report.families.insert(family.into());
        report.z_rows += u64::from(geometry_type_has_z(g.geometry_type()));
        report.m_rows += u64::from(geometry_type_has_m(g.geometry_type()));
        let e = g.envelope();
        let area = Bbox::new(e.MinX, e.MinY, e.MaxX, e.MaxY);
        extent.get_or_insert(area).expand_to_include(&area);
    }
    let Some(bounds) = extent else {
        report.warnings.push("All selected geometry is null. GeoPackage writes an attribute table without spatial metadata.".into());
        return Ok(());
    };
    report.source_crs = Some(source.crs.clone());
    if report.z_rows + report.m_rows > 0 {
        if !request.discard_zm {
            return Err(invalid(format!(
                "{} features have Z and {} have M. Explicitly allow removal of those dimensions to continue.",
                report.z_rows, report.m_rows
            )));
        }
        report.warnings.push(
            "Z and M values will be removed. Only horizontal coordinates are exported.".into(),
        );
    }
    if request.csv == Some(CsvGeometry::Attributes) {
        report
            .warnings
            .push("Attributes only. This CSV excludes all coordinates.".into());
        return Ok(());
    }
    if report.families.len() > 1 {
        report.warnings.push(
            "Multiple geometry types share this layer. GeoPackage uses the general GEOMETRY type."
                .into(),
        );
    }
    let target = if request.format == DataFormat::Geojson {
        "EPSG:4326"
    } else {
        request.target_crs.as_deref().unwrap_or(&source.crs)
    };
    crate::vector::validate_crs(&source.crs)?;
    let target_ref =
        crate::vector::quiet_spatial_ref(target).ok_or_else(|| invalid("Unknown target CRS"))?;
    if target_ref.axes_count() != 2 || target_ref.is_compound() {
        return Err(invalid(
            "Choose a two-dimensional horizontal target, for example EPSG:4326",
        ));
    }
    let operation = if target == source.crs {
        None
    } else {
        let horizontal =
            projection::horizontal(&Crs::parse_auth_string(&source.crs)).map_err(invalid)?;
        let aoi = measurement::locate_extent(&horizontal, bounds).map_err(invalid)?;
        let (transform, info) =
            measurement::operation(&source.crs, target, aoi, None).map_err(invalid)?;
        report.operation = Some(info);
        Some(transform)
    };
    report.target_crs = Some(target.into());
    for row in rows {
        check(stop)?;
        if let Some(bytes) = &mut row.geometry {
            let mut g = Geometry::from_wkb(bytes)?;
            g.flatten_to_2d();
            rewrite(&mut g, operation.as_ref(), target == "EPSG:4326", stop)?;
            if !g.is_valid() {
                return Err(invalid(format!(
                    "Invalid output geometry at feature {}. Repair the source or check the transform.",
                    row.id
                )));
            }
            *bytes = g.iso_wkb()?;
        }
    }
    Ok(())
}

// Build coordinates directly to avoid the OGR JSON formatter's default rounding.
pub(super) fn geojson(g: &Geometry) -> Result<Value> {
    fn coords(g: &Geometry) -> Value {
        if g.geometry_count() > 0 {
            return Value::Array(
                (0..g.geometry_count())
                    .map(|i| coords(&g.get_geometry(i)))
                    .collect(),
            );
        }
        let pair = |i| {
            let (x, y, _) = g.get_point(i);
            json!([x, y])
        };
        if g.geometry_type() == Ty::wkbPoint {
            pair(0)
        } else {
            Value::Array((0..g.point_count() as i32).map(pair).collect())
        }
    }
    Ok(json!({"type":name(g)?,"coordinates":coords(g)}))
}
