//! GML 3.2 pages of a WFS 2.0.0 GetFeature as GeoJSON features (#349).
//!
//! The packaged preview GDAL (deps/build-preview-native.sh) builds only the
//! GeoJSON, Shape, SQLite, GPKG and CSV drivers, so GML is never opened
//! through the `gdal` crate or [`crate::vector_info`]. DuckDB's spatial
//! extension links its own GDAL, which on this build has the GML driver
//! (with expat): [`gml_supported`] probes `ST_Drivers()` for it, and a
//! build without it reports that rather than claiming GML support.
//!
//! Only a local file in a job's staging directory is read: never a URL,
//! and never through GDAL's WFS or OAPIF drivers (they would bypass the
//! job's cancel, limits and credential rules). `DOWNLOAD_SCHEMA=NO` and
//! `GML_SKIP_RESOLVE_ELEMS=ALL` keep the driver from fetching the
//! `xsi:schemaLocation` or resolving `xlink:href`s; `WRITE_GFS=NO` keeps it
//! from writing a `.gfs` beside the page. GDAL inverts a lat/lon CRS urn's
//! axes on read (`INVERT_AXIS_ORDER_IF_LAT_LONG` defaults to YES), so the
//! coordinates come out longitude first.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::{DataError, Database, quote_ident, quote_literal};

/// The `ST_Read` options every GML page is opened with.
const OPEN_OPTIONS: &str = "['DOWNLOAD_SCHEMA=NO', 'GML_SKIP_RESOLVE_ELEMS=ALL', 'WRITE_GFS=NO']";

/// Whether DuckDB spatial's GDAL in this build has the GML driver.
pub fn gml_supported() -> Result<bool, DataError> {
    let db = Database::open_in_memory()?;
    let mut stmt = db
        .conn()
        .prepare("SELECT count(*) FROM ST_Drivers() WHERE short_name = 'GML'")?;
    let n: i64 = stmt.query_row([], |r| r.get(0))?;
    Ok(n > 0)
}

/// The features of the GML page at `path`, as GeoJSON `Feature` objects in
/// file order: `id` and the property `id_column` hold the feature's
/// `gml:id`; every other property is kept with the type the driver read;
/// the geometry is lon/lat. A page without features gives none. Cancel
/// interrupts the read.
pub fn gml_to_geojson_features(
    path: &Path,
    id_column: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<Vec<serde_json::Value>, DataError> {
    if !path.is_file() {
        return Err(DataError::Other(format!(
            "{} is not a local GML file",
            path.display()
        )));
    }
    if cancel.load(Ordering::Acquire) {
        return Err(DataError::Other("cancelled".into()));
    }
    if !gml_supported()? {
        return Err(DataError::Other(
            "this build cannot read GML (DuckDB spatial has no GML driver)".into(),
        ));
    }
    // GDAL's GML driver in DuckDB spatial crashes on a FeatureCollection
    // without members (the last page of some servers), so count them first.
    if member_count(path)? == 0 {
        return Ok(Vec::new());
    }
    let text = path
        .to_str()
        .ok_or_else(|| DataError::Other("the GML path is not UTF-8".into()))?;
    let db = Database::open_in_memory()?;
    let _guard =
        crate::interrupt_guard::InterruptGuard::new(db.conn(), cancel.clone(), "carto-gml")
            .map_err(|e| DataError::Other(format!("starting the GML read: {e}")))?;
    let source = format!(
        "ST_Read({}, open_options := {OPEN_OPTIONS})",
        quote_literal(text)
    );
    let columns: Vec<(String, String)> = {
        let mut stmt = db
            .conn()
            .prepare(&format!("DESCRIBE SELECT * FROM {source}"))
            .map_err(|e| interrupted(cancel, e.into()))?;
        stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .collect::<Result<_, _>>()
            .map_err(|e| interrupted(cancel, e.into()))?
    };
    let geometry = columns
        .iter()
        .find(|(_, ty)| ty.starts_with("GEOMETRY"))
        .map(|(name, _)| name.clone());
    let mut select = Vec::new();
    for (name, ty) in &columns {
        if name == "OGC_FID" {
            continue;
        }
        if Some(name) == geometry.as_ref() {
            select.push(format!(
                "ST_AsGeoJSON({}) AS \"__carto_geometry\"",
                quote_ident(name)
            ));
        } else if ty.starts_with("GEOMETRY") {
            select.push(format!("ST_AsText({0}) AS {0}", quote_ident(name)));
        } else {
            select.push(quote_ident(name));
        }
    }
    if select.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!(
        "SELECT to_json(q) FROM (SELECT {} FROM {source}) q",
        select.join(", ")
    );
    let mut stmt = db
        .conn()
        .prepare(&sql)
        .map_err(|e| interrupted(cancel, e.into()))?;
    let rows: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| interrupted(cancel, e.into()))?
        .collect::<Result<_, _>>()
        .map_err(|e| interrupted(cancel, e.into()))?;
    let mut features = Vec::with_capacity(rows.len());
    for row in rows {
        let serde_json::Value::Object(mut properties) = serde_json::from_str(&row)
            .map_err(|e| DataError::Other(format!("a GML feature as JSON: {e}")))?
        else {
            continue;
        };
        let geometry = properties
            .remove("__carto_geometry")
            .unwrap_or(serde_json::Value::Null);
        let id = properties
            .remove("gml_id")
            .filter(|v| !v.is_null())
            .unwrap_or(serde_json::Value::Null);
        if !id.is_null() {
            properties.insert(id_column.to_string(), id.clone());
        }
        let mut feature = serde_json::Map::new();
        feature.insert("type".into(), "Feature".into());
        if !id.is_null() {
            feature.insert("id".into(), id);
        }
        feature.insert("geometry".into(), geometry);
        feature.insert("properties".into(), serde_json::Value::Object(properties));
        features.push(serde_json::Value::Object(feature));
    }
    Ok(features)
}

/// How many `member` (WFS 2.0) or `featureMember(s)` (GML) elements with
/// content are children of the page's root, read without resolving
/// anything (an empty `<wfs:member/>` holds no feature).
fn member_count(path: &Path) -> Result<u64, DataError> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_file(path)
        .map_err(|e| DataError::Other(format!("reading {}: {e}", path.display())))?;
    let mut buffer = Vec::new();
    let (mut depth, mut members) = (0u32, 0u64);
    loop {
        match reader.read_event_into(&mut buffer) {
            Ok(Event::Start(e)) => {
                depth += 1;
                if depth == 2
                    && matches!(
                        e.local_name().as_ref(),
                        b"member" | b"featureMember" | b"featureMembers"
                    )
                {
                    members += 1;
                }
            }
            Ok(Event::End(_)) => depth = depth.saturating_sub(1),
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => {
                return Err(DataError::Other(format!(
                    "{} is not well-formed XML: {e}",
                    path.display()
                )));
            }
        }
        buffer.clear();
    }
    Ok(members)
}

fn interrupted(cancel: &AtomicBool, error: DataError) -> DataError {
    if cancel.load(Ordering::Acquire) {
        DataError::Other("cancelled".into())
    } else {
        error
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<wfs:FeatureCollection xmlns:wfs="http://www.opengis.net/wfs/2.0" xmlns:gml="http://www.opengis.net/gml/3.2" xmlns:usa="http://example.org/usa" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:schemaLocation="http://example.org/usa http://127.0.0.1:9/wfs?REQUEST=DescribeFeatureType" numberMatched="2" numberReturned="2">
<wfs:member><usa:states gml:id="states.1"><usa:geom><gml:Point gml:id="p1" srsName="urn:ogc:def:crs:EPSG::4326"><gml:pos>50.01 10.01</gml:pos></gml:Point></usa:geom><usa:STATE_NAME>Alpha</usa:STATE_NAME><usa:PERSONS>12</usa:PERSONS></usa:states></wfs:member>
<wfs:member><usa:states gml:id="states.2"><usa:geom><gml:Point gml:id="p2" srsName="urn:ogc:def:crs:EPSG::4326"><gml:pos>50.05 10.02</gml:pos></gml:Point></usa:geom><usa:STATE_NAME>Beta</usa:STATE_NAME><usa:PERSONS>7</usa:PERSONS></usa:states></wfs:member>
</wfs:FeatureCollection>
"#;

    /// `None` (and a note) when this build has no GML driver; a failure
    /// instead with `CARTO_REQUIRE_GML=1`.
    fn supported() -> bool {
        let ok = gml_supported().unwrap_or(false);
        if !ok {
            assert!(
                std::env::var("CARTO_REQUIRE_GML").as_deref() != Ok("1"),
                "CARTO_REQUIRE_GML=1 but DuckDB spatial has no GML driver"
            );
            eprintln!("skipped: DuckDB spatial has no GML driver in this build");
        }
        ok
    }

    #[test]
    fn gml_pages_become_lon_lat_features_with_their_ids() {
        if !supported() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("page-1.gml");
        std::fs::write(&path, PAGE).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let features = gml_to_geojson_features(&path, "feature_id", &cancel).unwrap();
        assert_eq!(features.len(), 2);
        let f = &features[0];
        assert_eq!(f["id"], "states.1");
        assert_eq!(f["properties"]["feature_id"], "states.1");
        assert_eq!(f["properties"]["STATE_NAME"], "Alpha");
        assert_eq!(f["properties"]["PERSONS"], 12);
        assert!(f["properties"].get("OGC_FID").is_none());
        // The urn is lat/lon on the wire; the feature is lon/lat.
        assert_eq!(
            f["geometry"]["coordinates"],
            serde_json::json!([10.01, 50.01])
        );
        // Nothing is written beside the page.
        let names: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(names.len(), 1);
        // An empty page has no features; a URL is never read.
        let empty = dir.path().join("page-2.gml");
        std::fs::write(
            &empty,
            r#"<?xml version="1.0"?><wfs:FeatureCollection xmlns:wfs="http://www.opengis.net/wfs/2.0" numberMatched="2" numberReturned="0"/>"#,
        )
        .unwrap();
        assert!(
            gml_to_geojson_features(&empty, "feature_id", &cancel)
                .unwrap()
                .is_empty()
        );
        assert!(
            gml_to_geojson_features(
                Path::new("https://example.org/p.gml"),
                "feature_id",
                &cancel
            )
            .is_err()
        );
    }
}
