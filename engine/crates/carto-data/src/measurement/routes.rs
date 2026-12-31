//! Match the projected line to its verified original before attributing
//! fractions of displayed segments to horizontal ground lengths.
use super::{
    Geometry, MeasurementPolicy, Result, TerrainReadControl, Ty, decode_wkb, error,
    geometry_type_flatten, metric_for_geometry,
};
use crate::{Database, db::transform_sql, quote_ident, style_query::editable_geometry_hash};
use carto_core::feature_override::SourcePath;

/// Row identity is transient. The caller resolves a unique scene key on
/// this same connection and supplies its bound geometry digest.
pub struct RouteSource<'a> {
    pub table: &'a str,
    pub column: &'a str,
    pub crs: &'a str,
    pub row_id: i64,
    pub geometry_hash: &'a str,
    pub grid_crs: &'a str,
    pub displayed: &'a SourcePath,
}

// Clipping to the projection domain may unwrap a single-part multi-line.
// Preserve every part boundary and require exactly the original vertex order.
fn same_route(a: &SourcePath, b: &SourcePath) -> bool {
    fn parts(path: &SourcePath) -> Option<&[Vec<[f64; 2]>]> {
        match path {
            SourcePath::LineString(line) => Some(std::slice::from_ref(line)),
            SourcePath::MultiLineString(lines) => Some(lines),
            _ => None,
        }
    }
    matches!((parts(a), parts(b)), (Some(x), Some(y)) if x == y)
}

/// One length per consecutive pair in original part/vertex order. Do not
/// measure screen coordinates, exaggerated heights or simplified geometry.
pub fn route_segments_m(
    db: &Database,
    source: RouteSource<'_>,
    policy: &MeasurementPolicy,
    control: &TerrainReadControl,
) -> Result<Vec<f64>> {
    let check = || control.check_cancelled().map_err(|e| error("cancelled", e));
    check()?;
    let column = quote_ident(source.column);
    let projected = transform_sql(&column, source.crs, source.grid_crs);
    let sql = format!(
        "SELECT ST_AsWKB({column}), ST_AsGeoJSON({projected})::VARCHAR FROM {} WHERE rowid=? AND {}=?",
        quote_ident(source.table),
        editable_geometry_hash(&column)
    );
    let (wkb, json): (Vec<u8>, String) = db
        .run(|conn| {
            conn.query_row(
                &sql,
                duckdb::params![source.row_id, source.geometry_hash],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
        })
        .map_err(|e| error("route_source", e))?;
    check()?;
    let projected: SourcePath =
        serde_json::from_str(&json).map_err(|e| error("route_projection", e))?;
    if !same_route(&projected, source.displayed) {
        return Err(error(
            "route_projection",
            "The displayed path differs from the original route. Review geometry edits and the projection domain before measuring.",
        ));
    }
    let geom = decode_wkb(&wkb)?;
    let (_, batch) = metric_for_geometry(&geom, source.crs, policy)?;
    let metric = batch.metric();
    let mut lengths = Vec::new();
    let mut line = |part: &Geometry| {
        let mut previous = None;
        for i in 0..part.point_count() {
            if i % 128 == 0 {
                check()?;
            }
            let (x, y, _) = part.get_point(i as i32);
            let next = metric.point([x, y])?;
            if let Some(before) = previous {
                let length = metric.distance(before, next);
                if !length.is_finite() {
                    return Err(error("nonfinite_result", "Route length is not finite."));
                }
                lengths.push(length);
            }
            previous = Some(next);
        }
        Ok(())
    };
    match geometry_type_flatten(geom.geometry_type()) {
        Ty::wkbLineString => line(&geom)?,
        Ty::wkbMultiLineString => {
            for i in 0..geom.geometry_count() {
                line(&geom.get_geometry(i))?;
            }
        }
        _ => {
            return Err(error(
                "unsupported_geometry",
                "Choose a ground line or multiline.",
            ));
        }
    }
    check()?;
    Ok(lengths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn domain_clip_may_unwrap_but_never_reorder_or_join_a_route() {
        let line = vec![[1., 2.], [4., 3.], [2., 1.]];
        let source = SourcePath::MultiLineString(vec![line.clone()]);
        let displayed = SourcePath::LineString(line.clone());
        assert!(same_route(&source, &displayed));
        assert!(same_route(&displayed, &source));
        let mut changed = line.clone();
        changed[1][0] += 1e-9;
        assert!(!same_route(&source, &SourcePath::LineString(changed)));
        assert!(!same_route(
            &displayed,
            &SourcePath::MultiLineString(vec![line[..1].to_vec(), line[1..].to_vec()])
        ));
        assert!(!same_route(
            &source,
            &SourcePath::LineString(line.into_iter().rev().collect())
        ));
    }

    #[test]
    fn multipart_lengths_use_original_pairs_without_connecting_parts() {
        let db = Database::open_in_memory().unwrap();
        let line = "MULTILINESTRING ((-110 42,-110 42,-110 43),(-109 44,-109 45))";
        db.execute_batch(&format!("CREATE TABLE trails(geom GEOMETRY('EPSG:4326')); INSERT INTO trails VALUES(ST_GeomFromText('{line}'));")).unwrap();
        let wkb = db
            .measurement_feature("trails", "geom", 0)
            .unwrap()
            .unwrap();
        let digest = format!("{:x}", Sha256::digest(&wkb));
        let mut displayed = SourcePath::MultiLineString(vec![
            vec![[-110., 42.], [-110., 42.], [-110., 43.]],
            vec![[-109., 44.], [-109., 45.]],
        ]);
        let control = TerrainReadControl::new(16 * 1024 * 1024).unwrap();
        let policy = MeasurementPolicy::default();
        let inspect = |displayed: &SourcePath| {
            route_segments_m(
                &db,
                RouteSource {
                    table: "trails",
                    column: "geom",
                    row_id: 0,
                    geometry_hash: &digest,
                    crs: "EPSG:4326",
                    grid_crs: "EPSG:4326",
                    displayed,
                },
                &policy,
                &control,
            )
        };
        let lengths = inspect(&displayed).unwrap();
        assert_eq!(lengths.len(), 3);
        assert_eq!(lengths[0], 0.);
        let total = super::super::measure(line, "EPSG:4326", policy.clone())
            .unwrap()
            .length_m;
        assert!((lengths.iter().sum::<f64>() - total).abs() < 1e-6);
        if let SourcePath::MultiLineString(parts) = &mut displayed {
            parts[0][0][0] -= 0.001;
        }
        assert_eq!(inspect(&displayed).unwrap_err().code, "route_projection");
        control.cancel();
        assert_eq!(inspect(&displayed).unwrap_err().code, "cancelled");
    }
}
