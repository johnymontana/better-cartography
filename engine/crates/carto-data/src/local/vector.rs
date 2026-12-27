//! GDAL is opened with one explicit driver on an isolated snapshot. Stream
//! features through a DuckDB appender. Do not interpolate source values.
use super::*;
use duckdb::types::Value;
use gdal::{
    Dataset, DatasetOptions, GdalOpenFlags,
    vector::{FieldValue, LayerAccess, field_type_to_name, geometry_type_to_name},
};

/// A GeoJSON driver can return a valid-looking prefix of a malformed file,
/// or turn bad geometry into a missing shape. Check the original envelope
/// separately, without allocating a JSON tree for every coordinate.
fn geojson_counts(path: &Path) -> Result<(u64, u64)> {
    use serde_json::value::RawValue;
    #[derive(Deserialize)]
    struct Document<'a> {
        #[serde(rename = "type")]
        kind: String,
        #[serde(borrow)]
        features: Option<Vec<Feature<'a>>>,
        #[serde(borrow)]
        geometry: Option<&'a RawValue>,
    }
    #[derive(Deserialize)]
    struct Feature<'a> {
        #[serde(rename = "type")]
        kind: String,
        #[serde(borrow)]
        geometry: &'a RawValue,
    }
    let bytes = std::fs::read(path).map_err(|e| invalid(e.to_string()))?;
    let doc: Document =
        serde_json::from_slice(&bytes).map_err(|e| invalid(format!("Malformed GeoJSON: {e}")))?;
    match doc.kind.as_str() {
        "FeatureCollection" => {
            let features = doc
                .features
                .ok_or_else(|| invalid("Missing GeoJSON features"))?;
            if features.iter().any(|f| f.kind != "Feature") {
                return Err(invalid("Expected GeoJSON features"));
            }
            Ok((
                features.len() as u64,
                features
                    .iter()
                    .filter(|f| f.geometry.get() == "null")
                    .count() as u64,
            ))
        }
        "Feature" => Ok((1, u64::from(doc.geometry.is_none()))),
        _ => Err(invalid("Choose a GeoJSON Feature or FeatureCollection")),
    }
}

fn open(path: &Path) -> Result<Dataset> {
    let (driver, options): (&str, &[&str]) = match extension(path).as_str() {
        "gdb" => {
            gdal::DriverManager::get_driver_by_name("OpenFileGDB")
                .map_err(|_|invalid("OpenFileGDB is unavailable in this build. Use a build with the packaged vector driver."))?;
            ("OpenFileGDB", &["LIST_ALL_TABLES=NO"])
        }
        "gpkg" => ("GPKG", &["LIST_ALL_TABLES=NO"]),
        "shp" => ("ESRI Shapefile", &["ADJUST_GEOM_TYPE=ALL_SHAPES"]),
        "csv" => (
            "CSV",
            &[
                "HEADERS=YES",
                "AUTODETECT_TYPE=NO",
                "SEPARATOR=COMMA",
                "EMPTY_STRING_AS_NULL=YES",
            ],
        ),
        "tsv" => (
            "CSV",
            &[
                "HEADERS=YES",
                "AUTODETECT_TYPE=NO",
                "SEPARATOR=TAB",
                "EMPTY_STRING_AS_NULL=YES",
            ],
        ),
        "geojson" | "json" => (
            "GeoJSON",
            &["DATE_AS_STRING=YES", "FLATTEN_NESTED_ATTRIBUTES=NO"],
        ),
        _ => return Err(invalid("Unsupported local vector file")),
    };
    let result = Dataset::open_ex(
        path,
        DatasetOptions {
            open_flags: GdalOpenFlags::GDAL_OF_VECTOR,
            allowed_drivers: Some(&[driver]),
            open_options: Some(options),
            ..Default::default()
        },
    );
    if driver == "OpenFileGDB" {
        return result.map_err(|e| {
            invalid(format!(
                "OpenFileGDB could not open this copy. Check the catalog and file version. {e}"
            ))
        });
    }
    Ok(result?)
}

fn units(s: &gdal::spatial_ref::SpatialRef) -> Option<String> {
    if s.is_geographic() {
        s.angular_units_name()
    } else {
        s.linear_units_name()
    }
}

pub(super) fn raster(file: &Path) -> Result<(LocalLayer, Source)> {
    let ds = Dataset::open_ex(
        file,
        DatasetOptions {
            open_flags: GdalOpenFlags::GDAL_OF_RASTER,
            allowed_drivers: Some(&["GTiff"]),
            ..Default::default()
        },
    )?;
    let info = crate::raster::info_of(&ds)?;
    if ds.raster_count() > 256 {
        return Err(invalid("TIFF has more than 256 bands"));
    }
    let mut bands = vec![];
    for i in 1..=ds.raster_count() {
        let band = ds.rasterband(i)?;
        bands.push(format!(
            "Band {i} · {} · {:?}",
            band.band_type().name(),
            band.color_interpretation()
        ));
    }
    let blocked = if info.bands == 0 || info.geo_transform.is_none() {
        Some("Missing bands or georeferencing. Use Place Image for page artwork.".to_string())
    } else if info
        .crs_wkt
        .as_deref()
        .is_none_or(|crs| crate::validate_crs(crs).is_err())
    {
        Some(
            "A transform alone does not supply a CRS. Declare it on the TIFF before linking."
                .into(),
        )
    } else {
        None
    };
    let layer=LocalLayer{index:0,name:file.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
        driver:"GTiff".into(),rows:info.height as u64, geometry:Some(format!("{} × {} raster",info.width,info.height)),
        crs:info.crs_wkt.clone(),units:ds.spatial_ref().ok().and_then(|s|units(&s)),
        fields:vec![],bands,blocked,warnings:vec!["The raster remains linked. Keep the original file and georeferencing sidecars together.".into()]};
    Ok((layer, Source::Raster(Box::new(info))))
}

fn check_package(ds: &Dataset) -> Result<()> {
    use gdal::vector::sql::Dialect;
    fn any(ds: &Dataset, query: &str) -> Result<bool> {
        let mut result = ds
            .execute_sql(query, None, Dialect::DEFAULT)?
            .ok_or_else(|| invalid("Cannot inspect GeoPackage metadata"))?;
        Ok(result.features().next().is_some())
    }
    if any(
        ds,
        "SELECT name FROM sqlite_master WHERE name='gpkg_extensions'",
    )? && any(
        ds,
        "SELECT extension_name FROM gpkg_extensions WHERE extension_name NOT IN ('gpkg_rtree_index','gpkg_crs_wkt','gpkg_metadata','gpkg_schema') LIMIT 1",
    )? {
        return Err(invalid(
            "GeoPackage uses unqualified extensions. Export plain features or attributes.",
        ));
    }
    if any(
        ds,
        "SELECT table_name FROM gpkg_contents WHERE data_type NOT IN ('attributes','features') LIMIT 1",
    )? {
        return Err(invalid(
            "Only vector and attribute GeoPackage tables are supported",
        ));
    }
    Ok(())
}

pub(super) fn inspect(file: &Path, stop: &AtomicBool) -> Result<Vec<(LocalLayer, Source)>> {
    let raw = if matches!(extension(file).as_str(), "geojson" | "json") {
        if file.metadata().map_err(|e| invalid(e.to_string()))?.len() > 64 << 20 {
            return Err(invalid("GeoJSON intake is limited to 64 MiB"));
        }
        let counts = geojson_counts(file)?;
        check(stop)?;
        Some(counts)
    } else {
        None
    };
    let ds = open(file)?;
    let driver = ds.driver().short_name();
    let catalog = (driver == "OpenFileGDB")
        .then(|| filegdb::Catalog::read(&ds))
        .transpose()?;
    if driver == "GPKG" {
        check_package(&ds)?
    }
    if ds.layer_count() > 64 {
        return Err(invalid("Too many sublayers"));
    }
    let mut layers = vec![];
    for i in 0..ds.layer_count() {
        check(stop)?;
        let mut layer = ds.layer(i)?;
        let mut warnings = vec![];
        match driver.as_str(){
            "ESRI Shapefile"=>{
                let cpg=std::fs::read_to_string(file.with_extension("cpg")).ok().filter(|v|v.len()<=80);
                warnings.push(format!("DBF text encoding: {}. DBF decimal values use double precision.",cpg.as_deref().map(str::trim).unwrap_or("GDAL code page detection, verify non-ASCII text")));
            }
            "CSV"=>warnings.push("The first row supplies headings. Empty cells become null. Keep identifiers as text to preserve leading zeros.".into()),
            "GeoJSON"=>warnings.push("Object properties remain JSON text. Omit list fields. Fractional numbers use double precision.".into()),
            _=>{},
        }
        let def = layer.defn();
        let geometry = def
            .geom_fields()
            .next()
            .map(|g| geometry_type_to_name(g.field_type()));
        if def.geom_fields().count() > 1 {
            return Err(invalid(
                "Multiple geometries in one OGR layer are unsupported",
            ));
        }
        let mut fields = Vec::new();
        for field in def.fields() {
            let source_type = field_type_to_name(field.field_type());
            let suggested = match source_type.as_str() {
                "Integer" | "Integer64" => Some(FieldPolicy::Integer),
                "String" => Some(FieldPolicy::Text),
                "Real" => Some(FieldPolicy::Real),
                "Date" | "DateTime" => {
                    warnings.push(format!("{} becomes ISO date/time text.", field.name()));
                    Some(FieldPolicy::Text)
                }
                _ => {
                    warnings.push(format!(
                        "Omit unsupported {source_type} field {}.",
                        field.name()
                    ));
                    None
                }
            };
            fields.push(LocalField {
                name: field.name(),
                source_type,
                suggested,
            });
        }
        let sr = layer.spatial_ref();
        let crs = sr
            .as_ref()
            .and_then(crate::vector::crs_from_srs)
            .map(|crs| crs.to_auth_string())
            .filter(|s| crate::validate_crs(s).is_ok());
        let units = sr.as_ref().and_then(units);
        if geometry.is_none() {
            warnings.push("Attribute table. Choose X and Y to map points, or leave both blank to keep unlocated rows.".into())
        }
        let mut blocked = None;
        let name = if let Some(catalog) = &catalog {
            if fields
                .iter()
                .any(|f| f.name.eq_ignore_ascii_case(filegdb::SOURCE_ID))
            {
                blocked=Some("Source field collides with gdb_objectid. Rename that attribute in a copy first.".into());
            }
            fields.push(LocalField {
                name: filegdb::SOURCE_ID.into(),
                source_type: "Source object ID".into(),
                suggested: Some(FieldPolicy::Integer),
            });
            catalog.describe(&layer.name(), def, &mut warnings)?
        } else {
            layer.name()
        };
        let mut rows = 0;
        let mut nulls = 0;
        // OGR may stop early on a read error. Check the native error after
        // iteration and compare with an independent count where available.
        let expected = layer.try_feature_count();
        reset_error();
        for feature in layer.features() {
            check(stop)?;
            rows += 1;
            if rows > 5_000_000 {
                return Err(invalid("More than five million rows"));
            }
            if geometry.is_some() && feature.geometry_by_index(0).is_err() {
                nulls += 1
            }
            if catalog.is_some() {
                if feature.fid().and_then(|v| i64::try_from(v).ok()).is_none() {
                    blocked = Some("Missing or oversized FileGDB object ID.".into());
                }
                if geometry.is_some() && feature.geometry_by_index(0).is_ok_and(filegdb::curved) {
                    blocked=Some("Curved FileGDB geometry cannot be imported. No linearization tolerance was supplied or assumed.".into());
                }
            }
            check_error()?;
        }
        check_error()?;
        if expected.is_some_and(|n| n != rows) || raw.is_some_and(|counts| counts != (rows, nulls))
        {
            return Err(invalid(
                "Incomplete dataset. Driver count differs from rows read",
            ));
        }
        if nulls > 0 {
            warnings.push(format!(
                "{nulls} rows have no geometry. They will remain unlocated."
            ))
        }
        let layer = LocalLayer {
            index: 0,
            name,
            driver: driver.clone(),
            rows,
            fields,
            geometry,
            crs,
            units,
            bands: vec![],
            warnings,
            blocked,
        };
        layers.push((layer, Source::Vector(file.to_owned(), i)));
    }
    Ok(layers)
}

fn reset_error() {
    // SAFETY: resets only the calling thread's GDAL error state.
    unsafe { gdal_sys::CPLErrorReset() };
}

fn check_error() -> Result<()> {
    // SAFETY: reads only the calling thread's GDAL error state.
    if unsafe { gdal_sys::CPLGetLastErrorType() } >= gdal_sys::CPLErr::CE_Failure {
        return Err(invalid(
            "The local driver reported a read error. No partial layer was imported",
        ));
    }
    Ok(())
}

fn text(value: Option<FieldValue>) -> Result<Value> {
    let text = match value {
        None => return Ok(Value::Null),
        Some(FieldValue::IntegerValue(v)) => v.to_string(),
        Some(FieldValue::Integer64Value(v)) => v.to_string(),
        Some(FieldValue::RealValue(v)) if v.is_finite() => v.to_string(),
        Some(FieldValue::DateValue(v)) => v.to_string(),
        Some(FieldValue::DateTimeValue(v)) => v.to_rfc3339(),
        Some(FieldValue::StringValue(v)) if !v.contains('\u{fffd}') => v,
        _ => {
            return Err(invalid(
                "Unsupported value, non-finite number or undecodable text",
            ));
        }
    };
    Ok(Value::Text(text))
}

pub(super) fn load(
    db: &Database,
    table: &str,
    path: &Path,
    index: usize,
    layer: &LocalLayer,
    choice: &LocalChoice,
    stop: &AtomicBool,
) -> Result<()> {
    let ds = open(path)?;
    let mut source = ds.layer(index)?;
    let columns = choice.columns(layer)?;
    let stage = format!("{table}_carto_stage");
    let sql = columns
        .iter()
        .enumerate()
        .map(|(i, _)| format!(", c{i} VARCHAR"))
        .collect::<String>();
    db.execute_batch(&format!(
        "CREATE TABLE {} (wkb BLOB{sql})",
        crate::quote_ident(&stage)
    ))?;
    {
        let mut writer = db.conn().appender(&stage)?;
        reset_error();
        for feature in source.features() {
            check(stop)?;
            let mut values = Vec::with_capacity(columns.len() + 1);
            let geometry = if layer.geometry.is_some() {
                match feature.geometry_by_index(0) {
                    Ok(g) => Value::Blob(g.iso_wkb()?),
                    Err(_) => Value::Null,
                }
            } else {
                Value::Null
            };
            values.push(geometry);
            for (i, _) in &columns {
                if layer.driver == "OpenFileGDB" && *i + 1 == layer.fields.len() {
                    values.push(Value::Text(
                        feature
                            .fid()
                            .ok_or_else(|| invalid("Missing FileGDB object ID"))?
                            .to_string(),
                    ))
                } else {
                    values.push(text(feature.field(*i)?)?)
                }
            }
            check_error()?;
            writer.append_row(duckdb::appender_params_from_iter(values))?;
        }
        check_error()?;
        writer.flush()?;
    }
    let columns = (0..columns.len())
        .map(|i| format!("c{i}"))
        .collect::<Vec<_>>();
    db.local_project(
        table,
        choice,
        &columns,
        &crate::quote_ident(&stage),
        "ST_GeomFromWKB(wkb)",
    )?;
    db.execute_batch(&format!("DROP TABLE {}", crate::quote_ident(&stage)))?;
    Ok(())
}
