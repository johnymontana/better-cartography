//! Produce the complete bounded GPX before a destination is touched. The
//! review binds the mapping, selection, operation, warnings and exact bytes.
use super::*;
use crate::{
    measurement,
    terrain::projection::{self, Projection},
};
use carto_core::{Crs, LayerId, measurement::CoordinateOperation};
use gdal::vector::{Geometry, OGRwkbGeometryType as Ty, geometry_type_flatten};
use sha2::{Digest, Sha256};
use std::fmt::Write;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GpxKind {
    Waypoint,
    Route,
    Track,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GpxPolicy {
    Omit,
    Reject,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GpxMapping {
    pub kind: GpxKind,
    /// Absent exports the entire selected layer, otherwise exactly these physical row IDs.
    pub row_ids: Option<Vec<i64>>,
    /// Integer order column. Absent uses ascending row ID.
    pub order: Option<String>,
    pub name: Option<String>,
    /// Waypoint numeric field, explicitly in metres.
    pub elevation: Option<String>,
    /// Waypoint RFC 3339 text field.
    pub time: Option<String>,
    /// The optional gpx_vertices text field on paths. Verified against actual XY.
    pub vertices: Option<String>,
    /// Use the untransformed geometry Z as metres instead of a field.
    pub z_metres: bool,
    /// Omit extension blocks or refuse a source known to have them.
    pub extensions: GpxPolicy,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct GpxReport {
    pub review: String,
    pub layer_id: LayerId,
    pub revision: u64,
    pub kind: GpxKind,
    pub operation: CoordinateOperation,
    pub features: usize,
    pub segments: usize,
    pub positions: usize,
    pub elevations: usize,
    pub timestamps: usize,
    pub bytes: usize,
    pub unmapped: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
struct GpxSchemas {
    mapping: GpxMapping,
    report: GpxReport,
}
pub fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<GpxSchemas>();
    let mut s = serde_json::to_string_pretty(&schema).expect("a schema serializes");
    s.push('\n');
    s
}

pub struct GpxExport {
    pub layer_id: LayerId,
    pub revision: u64,
    pub table: String,
    pub geometry: String,
    pub crs: String,
    pub extension_count: u64,
    pub mapping: GpxMapping,
}

struct Writer<'a> {
    xml: String,
    report: GpxReport,
    mapping: &'a GpxMapping,
    transform: Projection,
    stop: &'a AtomicBool,
}

fn name(xml: &mut String, name: Option<&str>) -> Result<()> {
    if let Some(name) = name {
        if name.len() > MAX_NAME
            || name.chars().any(|c| {
                matches!(c, '\u{fffe}' | '\u{ffff}') || c < ' ' && !matches!(c, '\t' | '\n' | '\r')
            })
        {
            return Err(invalid("GPX names must be XML text of at most 4096 bytes"));
        }
        xml.push_str("<name>");
        xml.push_str(&quick_xml::escape::escape(name).replace('\r', "&#13;"));
        xml.push_str("</name>");
    }
    Ok(())
}

impl Writer<'_> {
    fn feature(&mut self, f: &source::Feature) -> Result<()> {
        let (wrapper, point) = match self.mapping.kind {
            GpxKind::Waypoint => (None, "wpt"),
            GpxKind::Route => (Some("rte"), "rtept"),
            GpxKind::Track => (Some("trk"), "trkpt"),
        };
        if let Some(tag) = wrapper {
            write!(self.xml, "<{tag}>").unwrap();
            name(&mut self.xml, f.name.as_deref())?;
        }
        if geometry_type_flatten(f.geometry.geometry_type()) == Ty::wkbMultiLineString {
            for i in 0..f.geometry.geometry_count() {
                self.part(f, &f.geometry.get_geometry(i), i, point)?;
            }
        } else {
            self.part(f, &f.geometry, 0, point)?;
        }
        if let Some(tag) = wrapper {
            write!(self.xml, "</{tag}>").unwrap();
        }
        Ok(())
    }

    fn part(&mut self, f: &source::Feature, g: &Geometry, part: usize, tag: &str) -> Result<()> {
        let track = self.mapping.kind == GpxKind::Track;
        let waypoint = self.mapping.kind == GpxKind::Waypoint;
        if !waypoint {
            self.report.segments += 1;
        }
        if track {
            self.xml.push_str("<trkseg>");
        }
        let metadata = f.metadata.as_ref().map(|v| &v[part]);
        if metadata.is_some_and(|m| m.len() != g.point_count()) {
            return Err(invalid("GPX metadata no longer matches the segment length"));
        }
        for i in 0..g.point_count() {
            check(self.stop)?;
            let (x, y, z) = g.get_point(i as i32);
            let [lon, lat] = self
                .transform
                .processing_to_source([x, y])
                .map_err(|e| invalid(e.to_string()))?;
            if !valid_xy([lon, lat]) {
                return Err(invalid(
                    "Coordinate outside GPX longitude or latitude limits",
                ));
            }
            let vertex = metadata.map(|m| &m[i]);
            if vertex.is_some_and(|v| v.xy != [x, y]) {
                return Err(invalid(
                    "Geometry changed. Omit the vertex field or restore the original GPX positions.",
                ));
            }
            let (title, mut height, time) = if waypoint {
                (f.name.as_deref(), f.elevation, f.time.as_deref())
            } else if let Some(p) = vertex {
                (p.name.as_deref(), p.ele_m, p.time.as_deref())
            } else {
                (None, None, None)
            };
            if self.mapping.z_metres {
                height = Some(z);
            }
            write!(self.xml, "<{tag} lat=\"{lat}\" lon=\"{lon}\">").unwrap();
            if let Some(v) = height {
                if !v.is_finite() {
                    return Err(invalid("Elevation must be finite or missing"));
                }
                write!(self.xml, "<ele>{v}</ele>").unwrap();
                self.report.elevations += 1;
            }
            if let Some(stamp) = time {
                if !valid_time(stamp) {
                    return Err(invalid(
                        "Map RFC 3339 text with an explicit UTC or numeric offset",
                    ));
                }
                write!(self.xml, "<time>{stamp}</time>").unwrap();
                self.report.timestamps += 1;
            }
            name(&mut self.xml, title)?;
            write!(self.xml, "</{tag}>").unwrap();
            if self.xml.len() > MAX_BYTES {
                return Err(invalid("GPX exceeds 8 MiB"));
            }
            self.report.positions += 1;
        }
        if track {
            self.xml.push_str("</trkseg>");
        }
        Ok(())
    }
}

impl GpxExport {
    pub fn generate(&self, db: &Database, stop: Arc<AtomicBool>) -> Result<(GpxReport, Vec<u8>)> {
        check(&stop)?;
        if self.mapping.extensions == GpxPolicy::Reject && self.extension_count > 0 {
            return Err(invalid(
                "The GPX source has unsupported extensions. Review the loss and choose Omit to continue.",
            ));
        }
        let _guard =
            crate::interrupt_guard::InterruptGuard::new(db.conn(), stop.clone(), "gpx-read")
                .map_err(|e| invalid(e.to_string()))?;
        // Counts, payload bounds and actual WKB belong to one MVCC snapshot.
        // The session supplies a dedicated connection for this worker.
        let transaction = db.conn().unchecked_transaction()?;
        let selection = self.read(db, &stop)?;
        transaction.commit()?;
        check(&stop)?;
        let horizontal = projection::horizontal(&Crs::parse_auth_string(&self.crs))
            .map_err(|e| invalid(e.to_string()))?;
        let aoi = measurement::locate_extent(&horizontal, selection.bounds)
            .map_err(|e| invalid(e.to_string()))?;
        let (transform, operation) = measurement::operation(&self.crs, "EPSG:4326", aoi, None)
            .map_err(|e| invalid(e.to_string()))?;
        let mut warnings = vec![
            "GPX 1.1 uses WGS84 longitude/latitude. Elevations are metres with unknown vertical datum. No vertical transform or missing values are inferred.".into(),
            format!("Only mapped fields are written. Map styling and representation overrides are omitted. GPX extensions are never written ({} recorded source blocks).",self.extension_count)
        ];
        if selection.dropped_z {
            warnings.push("Geometry Z is omitted.".into());
        }
        if selection.dropped_m {
            warnings.push("Geometry M is omitted.".into());
        }
        let report = GpxReport {
            review: String::new(),
            layer_id: self.layer_id,
            revision: self.revision,
            kind: self.mapping.kind,
            operation,
            features: selection.features.len(),
            segments: 0,
            positions: 0,
            elevations: 0,
            timestamps: 0,
            bytes: 0,
            unmapped: selection.unmapped,
            warnings,
        };
        let mut writer=Writer{xml:"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<gpx xmlns=\"http://www.topografix.com/GPX/1/1\" version=\"1.1\" creator=\"Better Cartography\">".into(),
            report,mapping:&self.mapping,transform,stop:&stop};
        for f in &selection.features {
            writer.feature(f)?;
        }
        writer.xml.push_str("</gpx>\n");
        writer.report.bytes = writer.xml.len();
        if writer.report.bytes > MAX_BYTES {
            return Err(invalid("GPX exceeds 8 MiB"));
        }
        let mut hash = Sha256::new();
        hash.update(
            serde_json::to_vec(&(&self.mapping, &writer.report))
                .map_err(|e| invalid(e.to_string()))?,
        );
        hash.update(writer.xml.as_bytes());
        writer.report.review = format!("{:x}", hash.finalize());
        check(&stop)?;
        Ok((writer.report, writer.xml.into_bytes()))
    }
}
