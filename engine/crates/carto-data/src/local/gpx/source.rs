//! Only project-owned physical tables, with selected physical scalar fields.
//! Size-check the whole selection before materializing WKB or large text.
use super::*;
use gdal::vector::{
    Geometry, OGRwkbGeometryType as Ty, geometry_type_flatten, geometry_type_has_m,
    geometry_type_has_z,
};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Feature {
    pub geometry: Geometry,
    pub name: Option<String>,
    pub elevation: Option<f64>,
    pub time: Option<String>,
    pub metadata: Option<Vec<Vec<Vertex>>>,
}

pub(super) struct Selection {
    pub features: Vec<Feature>,
    pub unmapped: Vec<String>,
    pub dropped_z: bool,
    pub dropped_m: bool,
    pub bounds: carto_core::Bbox,
}

fn attributes(db: &Database, qualified: &str, geometry: &str) -> Result<BTreeMap<String, String>> {
    let mut stmt = db
        .conn()
        .prepare("SELECT name, type, dflt_value FROM system.main.pragma_table_info(?) LIMIT 258")?;
    let mut rows = stmt.query([qualified])?;
    let mut fields = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let ty: String = row.get(1)?;
        if row.get::<_, Option<String>>(2)?.is_some()
            || name.len() > 256
            || name.chars().any(char::is_control)
        {
            return Err(invalid(
                "GPX supports named, physical fields without defaults",
            ));
        }
        if name.eq_ignore_ascii_case("rowid") {
            if ty != "BIGINT" {
                return Err(invalid("Expected a stable integer row ID"));
            }
        } else {
            fields.insert(name, ty);
        }
    }
    if !fields
        .remove(geometry)
        .is_some_and(|ty| ty.starts_with("GEOMETRY"))
        || fields.len() > 256
    {
        return Err(invalid(
            "Choose a local geometry table with at most 256 attributes",
        ));
    }
    Ok(fields)
}

fn mapped(fields: &mut BTreeMap<String, String>, name: Option<&str>, kind: &str) -> Result<String> {
    let Some(name) = name else {
        return Ok(format!("NULL::{kind}"));
    };
    let ty = fields
        .remove(name)
        .ok_or_else(|| invalid(format!("Missing or repeated GPX field: {name}")))?;
    let integer = matches!(
        ty.as_str(),
        "BIGINT" | "INTEGER" | "SMALLINT" | "TINYINT" | "UINTEGER" | "USMALLINT" | "UTINYINT"
    );
    if !(ty == kind
        || kind == "DOUBLE" && (integer || ty == "FLOAT")
        || kind == "BIGINT" && integer)
    {
        return Err(invalid(format!(
            "GPX mapping needs {kind} for {name}, found {ty}"
        )));
    }
    Ok(format!("CAST({} AS {kind})", quote_ident(name)))
}

impl GpxExport {
    pub(super) fn read(&self, db: &Database, stop: &AtomicBool) -> Result<Selection> {
        let m = &self.mapping;
        if m.vertices.is_some() && (m.kind == GpxKind::Waypoint || m.z_metres)
            || (m.elevation.is_some() || m.time.is_some()) && m.kind != GpxKind::Waypoint
            || m.elevation.is_some() && m.z_metres
        {
            return Err(invalid(
                "Choose point fields for waypoints, vertex metadata for lines, or explicit geometry Z in metres",
            ));
        }
        let qualified = db
            .constraint_base_table(&self.table, &self.geometry)?
            .ok_or_else(|| invalid("Choose a project vector table"))?;
        let mut fields = attributes(db, &qualified, &self.geometry)?;
        let name = mapped(&mut fields, m.name.as_deref(), "VARCHAR")?;
        let height = mapped(&mut fields, m.elevation.as_deref(), "DOUBLE")?;
        let time = mapped(&mut fields, m.time.as_deref(), "VARCHAR")?;
        let vertices = mapped(&mut fields, m.vertices.as_deref(), "VARCHAR")?;
        let order = if m.order.is_none() {
            "rowid".into()
        } else {
            mapped(&mut fields, m.order.as_deref(), "BIGINT")?
        };
        let mut query = format!("FROM {qualified}");
        if let Some(ids) = &m.row_ids {
            if ids.is_empty()
                || ids.len() > MAX_FEATURES
                || ids.iter().any(|id| *id < 0)
                || ids.iter().collect::<BTreeSet<_>>().len() != ids.len()
            {
                return Err(invalid(
                    "Select 1 to 10,000 distinct nonnegative feature row IDs",
                ));
            }
            let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
            query.push_str(&format!(" WHERE rowid IN ({list})"));
        }
        let geom = quote_ident(&self.geometry);
        let selection = format!(
            "SELECT rowid AS ident,{order} AS ord,{name} AS title,{height} AS altitude,{time} AS stamp,{vertices} AS metadata,{geom} AS shape {query} LIMIT {}",
            MAX_FEATURES + 1
        );
        let counts=format!("SELECT count(*), count(DISTINCT ident), count(DISTINCT ord),
            CAST(coalesce(sum(coalesce(system.main.octet_length(system.main.ST_AsWKB(shape)),0)
            + coalesce(system.main.bit_length(title),0)//8 + coalesce(system.main.bit_length(stamp),0)//8
            + coalesce(system.main.bit_length(metadata),0)//8),0) AS BIGINT)
            FROM ({selection})");
        let (count, distinct, ordered, bytes): (i64, i64, i64, i64) =
            db.conn().query_row(&counts, [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;
        if count < 1
            || count > MAX_FEATURES as i64
            || count != distinct
            || count != ordered
            || m.row_ids
                .as_ref()
                .is_some_and(|ids| ids.len() != count as usize)
            || bytes > 32 << 20
        {
            return Err(invalid(
                "Select 1 to 10,000 present rows, unique order values and at most 32 MiB of geometry and metadata",
            ));
        }
        check(stop)?;
        let sql = format!(
            "SELECT system.main.ST_AsWKB(shape)::BLOB,title,altitude,stamp,metadata FROM ({selection}) ORDER BY ord"
        );
        let mut stmt = db.conn().prepare(&sql)?;
        let mut rows = stmt.query([])?;
        let mut features = vec![];
        let (mut dropped_z, mut dropped_m) = (false, false);
        let mut bounds = None::<carto_core::Bbox>;
        let mut positions = 0;
        while let Some(row) = rows.next()? {
            check(stop)?;
            let wkb = row
                .get::<_, Option<Vec<u8>>>(0)?
                .ok_or_else(|| invalid("GPX cannot export missing locations"))?;
            let geometry = Geometry::from_wkb(&wkb)?;
            let ty = geometry.geometry_type();
            let family = geometry_type_flatten(ty);
            let parts = match (m.kind, family) {
                (GpxKind::Waypoint, Ty::wkbPoint)
                | (GpxKind::Track | GpxKind::Route, Ty::wkbLineString) => 1,
                (GpxKind::Track, Ty::wkbMultiLineString) => geometry.geometry_count(),
                (GpxKind::Route, Ty::wkbMultiLineString) if geometry.geometry_count() == 1 => 1,
                (GpxKind::Route, Ty::wkbMultiLineString) => {
                    return Err(invalid(
                        "A route cannot express separate segments. Choose Track to preserve gaps.",
                    ));
                }
                _ => {
                    return Err(invalid(
                        "GPX requires points for waypoints or lines for tracks and routes. Polygons and mixed geometry are unsupported.",
                    ));
                }
            };
            if geometry.is_empty() || parts == 0 || parts > MAX_POINTS {
                return Err(invalid("Empty or oversized GPX feature"));
            }
            for i in 0..parts {
                let n = if family == Ty::wkbMultiLineString {
                    geometry.get_geometry(i).point_count()
                } else {
                    geometry.point_count()
                };
                positions += n;
                if positions > MAX_POINTS || n == 0 || n < 2 && m.kind != GpxKind::Waypoint {
                    return Err(invalid(
                        "GPX supports at most 50,000 positions and needs two positions per segment",
                    ));
                }
            }
            if !geometry_type_has_z(ty) && m.z_metres {
                return Err(invalid(
                    "Every selected feature must have a Z to map geometry Z as metres",
                ));
            }
            dropped_z |= geometry_type_has_z(ty) && !m.z_metres;
            dropped_m |= geometry_type_has_m(ty);
            let e = geometry.envelope();
            let b = carto_core::Bbox::new(e.MinX, e.MinY, e.MaxX, e.MaxY);
            if !b.has_finite_bounds() {
                return Err(invalid("Expected finite source coordinates"));
            }
            bounds.get_or_insert(b).expand_to_include(&b);
            let metadata: Option<Vec<Vec<Vertex>>> = row
                .get::<_, Option<String>>(4)?
                .map(|v| {
                    serde_json::from_str(&v)
                        .map_err(|_| invalid("Expected the GPX per-segment vertex metadata field"))
                })
                .transpose()?;
            if metadata.as_ref().is_some_and(|a| a.len() != parts) {
                return Err(invalid("GPX metadata no longer matches the segment count"));
            }
            features.push(Feature {
                geometry,
                name: row.get(1)?,
                elevation: row.get(2)?,
                time: row.get(3)?,
                metadata,
            });
        }
        if features.len() != count as usize {
            return Err(invalid("GPX input changed during review"));
        }
        Ok(Selection {
            features,
            unmapped: fields.into_keys().collect(),
            dropped_z,
            dropped_m,
            bounds: bounds.ok_or_else(|| invalid("Missing GPX bounds"))?,
        })
    }
}
