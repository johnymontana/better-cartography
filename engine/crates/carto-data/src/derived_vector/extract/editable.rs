//! Local revisions are private indexed generations of the imported table.
//! A transaction owns the candidate until the shared history publication.
//! Values are bound data or quoted literals, never expressions supplied by
//! the editor. Only XY goes through GEOS. No ordinate is dropped.
use super::{
    ExtractInput, ExtractSnapshot, InterruptGuard, PreparedDerivedVector, invalid, quote_ident,
    quote_literal,
};
use crate::{DataError, Database};
use carto_core::{
    derived::{DerivedColumn, GENERATION_PREFIX},
    editable::*,
};
use carto_terrain::TerrainReadControl;
use gdal::vector::Geometry as Ogr;
use sha2::{Digest, Sha256};
use std::sync::Arc;

type Result<T> = std::result::Result<T, DataError>;

pub(super) fn decode(bytes: &[u8]) -> Result<Geometry> {
    let g = Ogr::from_wkb(bytes).map_err(|e| invalid(e.to_string()))?;
    let point = |p: &Ogr, i| {
        let (x, y, _) = p.get_point(i);
        [x, y]
    };
    let line = |p: &Ogr| {
        (0..p.point_count())
            .map(|i| point(p, i as i32))
            .collect::<Vec<_>>()
    };
    let polygon = |p: &Ogr| {
        (0..p.geometry_count())
            .map(|i| line(&p.get_geometry(i)))
            .collect::<Vec<_>>()
    };
    let parts = 0..g.geometry_count();
    let value = match g.geometry_name().as_str() {
        "POINT" => Geometry::Point(point(&g, 0)),
        "LINESTRING" => Geometry::LineString(line(&g)),
        "POLYGON" => Geometry::Polygon(polygon(&g)),
        "MULTIPOINT" => Geometry::MultiPoint(parts.map(|i| point(&g.get_geometry(i), 0)).collect()),
        "MULTILINESTRING" => {
            Geometry::MultiLineString(parts.map(|i| line(&g.get_geometry(i))).collect())
        }
        "MULTIPOLYGON" => {
            Geometry::MultiPolygon(parts.map(|i| polygon(&g.get_geometry(i))).collect())
        }
        _ => {
            return Err(invalid(
                "Choose simple or multipart points, lines or polygons.",
            ));
        }
    };
    value.validate().map_err(invalid)?;
    Ok(value)
}

fn encode(value: &Geometry) -> Result<Vec<u8>> {
    let json = serde_json::to_string(value).map_err(|e| invalid(e.to_string()))?;
    let bytes = Ogr::from_geojson(&json)
        .and_then(|g| g.wkb())
        .map_err(|e| invalid(e.to_string()))?;
    if decode(&bytes)? != *value {
        return Err(invalid("Coordinate conversion would lose precision."));
    }
    Ok(bytes)
}

fn reserved(name: &str) -> bool {
    [FEATURE, PARENTS, SOURCES]
        .iter()
        .any(|field| field.eq_ignore_ascii_case(name))
}
fn fresh(seed: &str, role: &str) -> String {
    let digest = format!("{:x}", Sha256::digest(format!("{seed}:{role}")));
    format!(
        "{}-{}-{}-{}-{}",
        &digest[..8],
        &digest[8..12],
        &digest[12..16],
        &digest[16..20],
        &digest[20..32]
    )
}

#[derive(Clone)]
pub struct LocalSnapshot {
    pub snapshot: ExtractSnapshot,
    pub features: Vec<Feature>,
}

/// Input is the per-table authority string from the document, never an
/// arbitrary user-supplied GDAL path.
pub fn units(crs: &str) -> (String, Option<f64>) {
    if let Some(sr) = crs
        .strip_prefix("EPSG:")
        .and_then(|s| s.parse().ok())
        .and_then(|code| gdal::spatial_ref::SpatialRef::from_epsg(code).ok())
    {
        if sr.is_projected() {
            let factor = sr.linear_units();
            if factor.is_finite()
                && factor > 0.
                && let Some(name) = sr.linear_units_name()
            {
                return (name, Some(factor));
            }
        } else if sr.is_geographic() {
            return (
                sr.angular_units_name()
                    .unwrap_or_else(|| "angular units".into()),
                None,
            );
        }
    }
    ("source units".into(), None)
}

pub struct LocalContext<'a> {
    pub seed: &'a str,
    pub metres_per_unit: Option<f64>,
    pub resolution: Option<&'a Difference>,
}

#[derive(Clone)]
pub struct LocalGeneration {
    pub adjustment: Option<AdjustmentResult>,
    pub input_digest: String,
    pub output: ExtractSnapshot,
    pub family: String,
    pub affected_rows: Vec<i64>,
    pub before: Vec<Feature>,
    pub after: Vec<Feature>,
}

impl ExtractInput {
    pub fn local_snapshot(
        &self,
        db: &Database,
        local: bool,
        control: &TerrainReadControl,
    ) -> Result<LocalSnapshot> {
        let snapshot = self.read(db, control, local)?;
        if snapshot.features.len() > MAX_FEATURES
            || snapshot.bytes > MAX_BYTES as u64
            || snapshot.columns.len() > 64
        {
            return Err(invalid(
                "A local edit supports at most 2,048 features, 64 columns and 4 MiB of feature data.",
            ));
        }
        let source = self.plan(db, local)?.qualified;
        let geom = quote_ident(&self.geometry);
        let check = format!(
            "SELECT system.main.count(*) FROM {source} WHERE {geom} IS NULL OR system.main.ST_HasZ({geom}) OR system.main.ST_HasM({geom}) OR system.main.ST_IsEmpty({geom}) OR NOT system.main.ST_IsValid({geom}) OR NOT system.main.ST_IsSimple({geom})"
        );
        let invalid_count: i64 = db.conn().query_row(&check, [], |r| r.get(0))?;
        if invalid_count > 0 {
            return Err(invalid(
                "Editing requires valid, simple, nonempty XY geometry. Review Z/M conversion or repair separately.",
            ));
        }
        let mut select = vec![self.key_expr(), format!("system.main.ST_AsWKB({geom})")];
        if local {
            select.extend([PARENTS.into(), SOURCES.into()]);
        }
        let mut names = vec![];
        for column in &snapshot.columns {
            if reserved(&column.name) {
                if !local {
                    return Err(invalid("The source uses a reserved local identity field."));
                }
                continue;
            }
            if column.name == self.geometry {
                continue;
            }
            if column.data_type == "BLOB" {
                return Err(invalid("Binary attributes cannot be edited."));
            }
            select.push(format!("CAST({} AS VARCHAR)", quote_ident(&column.name)));
            names.push(&column.name);
        }
        let sql = format!("SELECT {} FROM {source} ORDER BY 1", select.join(","));
        let mut query = db.conn().prepare(&sql)?;
        let mut rows = query.query([])?;
        let mut features = vec![];
        while let Some(row) = rows.next()? {
            control
                .check_cancelled()
                .map_err(|_| invalid("cancelled"))?;
            let id: String = row.get(0)?;
            let geometry = decode(&row.get::<_, Vec<u8>>(1)?)?;
            let (parents, sources, start) = if local {
                let parse = |i: usize| -> Result<std::collections::BTreeSet<String>> {
                    serde_json::from_str(&row.get::<_, String>(i)?)
                        .map_err(|e| invalid(e.to_string()))
                };
                (parse(2)?, parse(3)?, 4)
            } else {
                (Default::default(), [id.clone()].into(), 2)
            };
            let mut attributes = Attributes::new();
            for (i, &name) in names.iter().enumerate() {
                attributes.insert(name.clone(), row.get(start + i)?);
            }
            features.push(Feature {
                id,
                geometry,
                attributes,
                parents,
                sources,
            });
        }
        Ok(LocalSnapshot { snapshot, features })
    }

    pub fn local_incoming(
        &self,
        db: &Database,
        columns: &[DerivedColumn],
        control: &TerrainReadControl,
    ) -> Result<Vec<Incoming>> {
        let current = self.local_snapshot(db, false, control)?;
        if columns
            .iter()
            .filter(|c| !reserved(&c.name))
            .ne(current.snapshot.columns.iter())
        {
            return Err(invalid(
                "The source schema changed. Keep this fork and review a new source.",
            ));
        }
        Ok(current
            .features
            .into_iter()
            .map(|f| Incoming {
                key: f.id,
                geometry: f.geometry,
                attributes: f.attributes,
            })
            .collect())
    }

    /// Rebuild only by immutable copy-on-write. The retained base and earlier
    /// undo generations are never altered, even while a preview is pending.
    pub fn prepare_local(
        &self,
        db: Database,
        table: String,
        edit: &Edit,
        context: LocalContext<'_>,
        control: &TerrainReadControl,
    ) -> Result<PreparedDerivedVector<LocalGeneration>> {
        if !table.strip_prefix(GENERATION_PREFIX).is_some_and(|suffix| {
            suffix.len() == 32 && suffix.bytes().all(|b| b.is_ascii_hexdigit())
        }) {
            return Err(invalid("Invalid generation table."));
        }
        let guard = InterruptGuard::new(
            db.conn(),
            Arc::clone(control.cancellation_token()),
            "local-edit",
        )
        .map_err(|e| invalid(e.to_string()))?;
        db.conn().execute_batch("BEGIN")?;
        let fork = matches!(edit, Edit::Fork { .. });
        let input = self.local_snapshot(&db, !fork, control)?;
        let source = self.plan(&db, !fork)?.qualified;
        let target = quote_ident(&table);
        let geom = quote_ident(&self.geometry);
        let seed = context.seed;
        let mut adjustment = None;
        let mut before = vec![];
        let mut changed = vec![];
        if fork {
            if input.features.is_empty() || input.snapshot.columns.len() + 3 > 64 {
                return Err(invalid(
                    "Choose a nonempty keyed layer with at most 61 fields.",
                ));
            }
            let hash = format!(
                "system.main.sha256({} || {})",
                quote_literal(seed),
                self.key_expr()
            );
            let id = format!("CAST(CAST(system.main.left({hash},32) AS UUID) AS VARCHAR)");
            let key = self.key_expr();
            db.conn().execute_batch(&format!(
                "CREATE TABLE {target} AS SELECT CAST('0x' || system.main.left(system.main.sha256({id}),13) AS BIGINT) AS rowid, {id} AS {FEATURE}, '[]'::VARCHAR AS {PARENTS}, CAST(system.main.to_json([{key}]) AS VARCHAR) AS {SOURCES}, * FROM {source} ORDER BY {key}"))?;
        } else {
            let union = |a: &str, b: &str| {
                let union = format!("system.main.ST_Union(a.{geom},b.{geom})");
                let sql = format!(
                    "SELECT system.main.ST_AsWKB(CASE WHEN system.main.ST_Dimension(a.{geom})=1 THEN system.main.ST_LineMerge({union}) ELSE {union} END) FROM {source} a, {source} b WHERE a.{FEATURE}=? AND b.{FEATURE}=?"
                );
                let bytes = db
                    .conn()
                    .query_row(&sql, [a, b], |r| r.get::<_, Vec<u8>>(0))
                    .map_err(|e| e.to_string())?;
                decode(&bytes).map_err(|e| e.to_string())
            };
            let delta = match edit {
                Edit::Adjust { change } => {
                    let (delta, report) = change
                        .plan(&input.features, context.metres_per_unit)
                        .map_err(invalid)?;
                    adjustment = Some(report);
                    delta
                }
                Edit::Resolve { key, choice } => context
                    .resolution
                    .filter(|d| d.key == *key)
                    .ok_or_else(|| invalid("Choose a current source difference."))?
                    .resolve(choice, &input.features, fresh(seed, "incoming"))
                    .map_err(invalid)?,
                _ => edit
                    .plan(&input.features, |i| fresh(seed, &i.to_string()), union)
                    .map_err(invalid)?,
            };
            before = delta.before;
            db.conn()
                .execute_batch(&format!("CREATE TABLE {target} AS SELECT * FROM {source}"))?;
            for old in &before {
                db.conn().execute(
                    &format!("DELETE FROM {target} WHERE {FEATURE}=?"),
                    [&old.id],
                )?;
            }
            for feature in &delta.after {
                if let Some(sample) = input.features.first()
                    && feature.geometry.family() != sample.geometry.family()
                    && matches!(edit, Edit::Create { .. } | Edit::Resolve { .. })
                {
                    return Err(invalid(
                        "Create a feature of the same geometry family as the layer.",
                    ));
                }
                if feature.attributes.iter().any(|(k, v)| {
                    reserved(k)
                        || v.as_ref().is_some_and(|value| value.contains('\0'))
                        || !input
                            .snapshot
                            .columns
                            .iter()
                            .any(|c| c.name == *k && c.name != self.geometry)
                }) {
                    return Err(invalid(
                        "Only existing scalar attributes may be set. Identifiers and geometry are protected.",
                    ));
                }
                let mut names = vec![
                    "rowid".into(),
                    FEATURE.into(),
                    PARENTS.into(),
                    SOURCES.into(),
                    geom.clone(),
                ];
                let id = quote_literal(&feature.id);
                let mut values = vec![
                    format!(
                        "CAST('0x' || system.main.left(system.main.sha256({id}),13) AS BIGINT)"
                    ),
                    id,
                    quote_literal(
                        &serde_json::to_string(&feature.parents)
                            .map_err(|e| invalid(e.to_string()))?,
                    ),
                    quote_literal(
                        &serde_json::to_string(&feature.sources)
                            .map_err(|e| invalid(e.to_string()))?,
                    ),
                    "system.main.ST_GeomFromWKB(?)".into(),
                ];
                for (name, value) in &feature.attributes {
                    names.push(quote_ident(name));
                    values.push(
                        value
                            .as_deref()
                            .map(quote_literal)
                            .unwrap_or_else(|| "NULL".into()),
                    );
                }
                let insert = format!(
                    "INSERT INTO {target} ({}) VALUES ({})",
                    names.join(","),
                    values.join(",")
                );
                db.conn()
                    .execute(&insert, duckdb::params![encode(&feature.geometry)?])?;
            }
            changed = delta.after;
        }
        let index = quote_ident(&format!("{table}_rtree"));
        db.conn().execute_batch(&format!(
            "CREATE INDEX {index} ON {target} USING RTREE({geom})"
        ))?;
        let result = Self {
            table: table.clone(),
            geometry: self.geometry.clone(),
            key: FEATURE.into(),
        };
        let LocalSnapshot {
            snapshot: output,
            features,
        } = result.local_snapshot(&db, true, control)?;
        if !fork {
            for expected in &changed {
                let actual = features
                    .iter()
                    .find(|f| f.id == expected.id)
                    .ok_or_else(|| invalid("New feature identity missing."))?;
                if actual.geometry != expected.geometry
                    || expected
                        .attributes
                        .iter()
                        .any(|(name, value)| actual.attributes.get(name) != Some(value))
                {
                    return Err(invalid(
                        "A value would be altered on conversion. Use canonical text for the destination column type.",
                    ));
                }
            }
        }
        // Both coverage checks include all polygons. Requiring the exact
        // same union also prevents introducing gaps or changing the outside
        // perimeter. Bound the entire coverage before requesting this work.
        if matches!(edit, Edit::Adjust {change} if change.neighbor.is_some()) {
            let sql=format!("WITH original AS (SELECT system.main.list({geom}) AS geoms FROM {source}),
                changed AS (SELECT system.main.list({geom}) AS geoms FROM {target})
                SELECT system.main.ST_CoverageInvalidEdges(o.geoms,0.0) IS NULL
                    AND system.main.ST_CoverageInvalidEdges(n.geoms,0.0) IS NULL
                    AND system.main.ST_Equals(system.main.ST_CoverageUnion(o.geoms),system.main.ST_CoverageUnion(n.geoms))
                FROM original o,changed n");
            if !db.conn().query_row(&sql, [], |r| r.get::<_, bool>(0))? {
                return Err(invalid(
                    "A shared edit needs a valid, fully noded coverage before and after, with identical extent and no new gaps or overlaps.",
                ));
            }
        }
        let features_first = features.first().cloned();
        let after = features
            .into_iter()
            .filter(|f| changed.iter().any(|item| item.id == f.id))
            .collect();
        drop(guard);
        let first = input
            .features
            .first()
            .or(features_first.as_ref())
            .ok_or_else(|| invalid("Choose a geometry family."))?;
        let family = first.geometry.family().to_owned();
        if input.features.iter().any(|f| f.geometry.family() != family) {
            return Err(invalid("Fork one geometry family at a time."));
        }
        let affected_rows = before
            .iter()
            .filter_map(|f| input.snapshot.features.get(&f.id).map(|s| s.id))
            .collect();
        let descriptor = LocalGeneration {
            adjustment,
            input_digest: input.snapshot.fingerprint,
            output,
            before,
            after,
            family,
            affected_rows,
        };
        Ok(PreparedDerivedVector {
            db,
            table,
            descriptor,
            committed: false,
            published: false,
        })
    }
}
