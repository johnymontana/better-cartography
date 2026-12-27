use super::*;
use gdal::{
    DriverManager,
    vector::{
        Feature, Geometry, LayerAccess, LayerOptions, OGRFieldType as Field,
        OGRwkbGeometryType as Ty,
    },
};
use serde_json::{Value, json};
use std::{
    fs::File,
    io::{BufWriter, Write},
};

impl PreparedData {
    /// Write only into the caller's empty, private publication directory.
    pub fn write_candidate(&self, path: &Path) -> Result<()> {
        check(&self.stop)?;
        if path.try_exists().map_err(invalid)? {
            return Err(invalid("A fresh data export candidate is required"));
        }
        let file = match self.report.format {
            DataFormat::Geopackage => {
                self.gpkg(path)?;
                File::options().write(true).open(path).map_err(invalid)?
            }
            format => {
                let mut out = BufWriter::new(File::create_new(path).map_err(invalid)?);
                if format == DataFormat::Geojson {
                    self.geojson(&mut out)?;
                } else {
                    self.csv(&mut out)?;
                }
                out.into_inner().map_err(invalid)?
            }
        };
        check(&self.stop)?;
        if file.metadata().map_err(invalid)?.len() > 256 << 20 {
            return Err(invalid("Data file exceeds 256 MiB"));
        }
        file.sync_all().map_err(invalid)
    }
    fn gpkg(&self, path: &Path) -> Result<()> {
        let mut ds = DriverManager::get_driver_by_name("GPKG")?.create_vector_only(path)?;
        let mut write = ds.start_transaction()?;
        for (layer, rows) in self.report.layers.iter().zip(&self.tables) {
            let srs = layer
                .target_crs
                .as_deref()
                .map(|s| {
                    crate::vector::quiet_spatial_ref(s).ok_or_else(|| invalid("Invalid output CRS"))
                })
                .transpose()?;
            let ty = if layer.families.len() == 1 {
                Geometry::from_wkb(
                    rows.iter()
                        .find_map(|r| r.geometry.as_deref())
                        .ok_or_else(|| invalid("Missing geometry"))?,
                )?
                .geometry_type()
            } else if layer.families.is_empty() {
                Ty::wkbNone
            } else {
                Ty::wkbUnknown
            };
            let dest = write.create_layer(LayerOptions {
                name: &layer.name,
                srs: srs.as_ref(),
                ty,
                options: Some(&["SPATIAL_INDEX=NO"]),
            })?;
            let fields = layer
                .fields
                .iter()
                .map(|f| {
                    (
                        f.name.as_str(),
                        match f.output_type.as_str() {
                            "integer" => Field::OFTInteger64,
                            "real" => Field::OFTReal,
                            _ => Field::OFTString,
                        },
                    )
                })
                .collect::<Vec<_>>();
            dest.create_defn_fields(&fields)?;
            if dest.name() != layer.name
                || !dest
                    .defn()
                    .fields()
                    .map(|f| f.name())
                    .eq(layer.fields.iter().map(|f| f.name.clone()))
            {
                return Err(invalid(
                    "GeoPackage changed a table or field name. Choose another name.",
                ));
            }
            for row in rows {
                check(&self.stop)?;
                let mut f = Feature::new(dest.defn())?;
                for (idx, value) in row.fields.iter().enumerate() {
                    match value {
                        Value::Null => f.set_field_null(idx)?,
                        Value::String(s) => f.set_field_string(idx, s)?,
                        Value::Number(n) => {
                            if let Some(v) = n.as_i64() {
                                f.set_field_integer64(idx, v)?
                            } else {
                                f.set_field_double(
                                    idx,
                                    n.as_f64().ok_or_else(|| invalid("Invalid number"))?,
                                )?
                            }
                        }
                        _ => return Err(invalid("Unsupported GeoPackage value")),
                    }
                }
                if let Some(bytes) = &row.geometry {
                    f.set_geometry(Geometry::from_wkb(bytes)?)?;
                }
                f.create(&dest)?;
            }
        }
        write.commit()?;
        ds.flush_cache()?;
        ds.close()?;
        Ok(())
    }

    fn geojson(&self, out: &mut impl Write) -> Result<()> {
        out.write_all(br#"{"type":"FeatureCollection","features":["#)
            .map_err(invalid)?;
        let layer = &self.report.layers[0];
        for (i, row) in self.tables[0].iter().enumerate() {
            check(&self.stop)?;
            if i != 0 {
                out.write_all(b",").map_err(invalid)?;
            }
            let props = layer
                .fields
                .iter()
                .zip(&row.fields)
                .map(|(f, v)| (f.name.clone(), v.clone()))
                .collect::<serde_json::Map<_, _>>();
            let geom = row
                .geometry
                .as_deref()
                .map(Geometry::from_wkb)
                .transpose()?;
            let shape = geom.as_ref().map(shape::geojson).transpose()?;
            serde_json::to_writer(
                &mut *out,
                &json!({"type":"Feature","geometry":shape,"properties":props}),
            )
            .map_err(invalid)?;
        }
        out.write_all(b"]}\n").map_err(invalid)
    }

    fn csv(&self, out: &mut impl Write) -> Result<()> {
        fn record(out: &mut impl Write, values: &[Value]) -> Result<()> {
            for (i, value) in values.iter().enumerate() {
                if i != 0 {
                    out.write_all(b",").map_err(invalid)?;
                }
                match value {
                    Value::String(s) => write!(out, "\"{}\"", s.replace('"', "\"\"")),
                    Value::Null => out.write_all(b"\\N"),
                    _ => write!(out, "{value}"),
                }
                .map_err(invalid)?;
            }
            out.write_all(b"\r\n").map_err(invalid)
        }
        let mode = self.report.csv.ok_or_else(|| invalid("Missing CSV mode"))?;
        let mut header = self.report.layers[0]
            .fields
            .iter()
            .map(|f| Value::from(f.name.clone()))
            .collect::<Vec<_>>();
        match mode {
            CsvGeometry::Xy => header.extend([json!("x"), json!("y")]),
            CsvGeometry::Wkt => header.push(json!("wkt")),
            _ => {}
        }
        record(out, &header)?;
        for row in &self.tables[0] {
            check(&self.stop)?;
            let mut values = row.fields.clone();
            if mode != CsvGeometry::Attributes {
                let geom = row
                    .geometry
                    .as_deref()
                    .map(Geometry::from_wkb)
                    .transpose()?;
                if mode == CsvGeometry::Xy {
                    let pair = geom.as_ref().map(|g| g.get_point(0));
                    values.extend([json!(pair.map(|p| p.0)), json!(pair.map(|p| p.1))]);
                } else {
                    values.push(json!(geom.as_ref().map(Geometry::wkt).transpose()?));
                }
            }
            record(out, &values)?;
        }
        Ok(())
    }
}
