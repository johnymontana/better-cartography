//! Immutable generations for authoritative geographic edits. The original source table is
//! only read, including when a saved local layer is opened without its provider.
pub mod cohort;
mod inspection;
mod lookout;
pub use lookout::*;
mod refresh;
use super::*;
use crate::geographic_edit::{GeographicEdit, create_geometry, edit_geometry, merge_polygons};
use carto_core::derived::ResultId as Uuid;
use carto_core::{
    Crs, LayerId,
    geographic_fork::{GeographicFork, LOCAL_ID, PARENTS, SOURCE_KEYS},
};
pub use inspection::*;
pub use refresh::*;
use std::collections::BTreeMap;

pub type Attributes = BTreeMap<String, Option<String>>;
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum FeatureEdit {
    Create {
        wkt: String,
        attributes: Attributes,
    },
    Delete {
        feature: String,
    },
    Geometry {
        feature: String,
        edit: GeographicEdit,
    },
    Attributes {
        feature: String,
        values: Attributes,
    },
    MergePolygons {
        first: String,
        second: String,
        resolutions: Attributes,
    },
}
pub struct ForkStage {
    db: Database,
    created: Vec<String>,
    pub fork: GeographicFork,
    pub changed_features: Vec<String>,
    committed: bool,
    retained: bool,
}
impl ForkStage {
    fn begin(db: Database, fork: GeographicFork) -> Result<Self, DataError> {
        db.conn().execute_batch("BEGIN TRANSACTION")?;
        Ok(Self {
            db,
            created: vec![],
            fork,
            changed_features: vec![],
            committed: false,
            retained: false,
        })
    }
    pub fn commit(&mut self) -> Result<(), DataError> {
        self.db.conn().execute_batch("COMMIT")?;
        self.committed = true;
        Ok(())
    }
    pub fn retain(&mut self) {
        self.retained = true;
    }
    fn retain_names(&mut self, names: &[&str]) {
        self.created.extend(names.iter().map(|s| s.to_string()));
    }
    fn index(&self) -> Result<(), DataError> {
        let name = self.fork.current_table();
        let name = quote_ident(&name);
        let tag = self.fork.generation.simple();
        self.db.conn().execute_batch(&format!(
            "CREATE UNIQUE INDEX __carto_geo_row_{tag} ON {name}(rowid);
           CREATE UNIQUE INDEX __carto_geo_id_{tag} ON {name}({LOCAL_ID});
           CREATE INDEX __carto_geo_rtree_{tag} ON {name} USING RTREE({})",
            quote_ident(&self.fork.geometry_column)
        ))?;
        Ok(())
    }
    fn finish(
        &mut self,
        fields: &[DerivedField],
        control: &TerrainReadControl,
    ) -> Result<(), DataError> {
        let name = quote_ident(&self.fork.current_table());
        self.index()?;
        self.fork.local_sha256 = local_digest(&self.db, &name, &self.fork, fields, control)?;
        check(control)
    }
}
fn local_digest(
    db: &Database,
    table: &str,
    fork: &GeographicFork,
    fields: &[DerivedField],
    control: &TerrainReadControl,
) -> Result<String, DataError> {
    // rowid participates in labels and representation overrides as well as rendering.
    let mut schema = fields.to_vec();
    schema.push(DerivedField {
        name: "rowid".into(),
        data_type: "BIGINT".into(),
    });
    schema.extend([LOCAL_ID, PARENTS, SOURCE_KEYS].map(|name| DerivedField {
        name: name.into(),
        data_type: "VARCHAR".into(),
    }));
    let rows = format!(
        "(SELECT {LOCAL_ID} AS k, {} AS sig FROM {table}) AS fork_rows",
        row_digest(&schema, &fork.geometry_column)
    );
    hash_ledger(db, &rows, &schema, &fork.crs.to_auth_string(), control)
}

/// Verify both immutable snapshots before materializing new generations or exposing a review.
fn verified_tables(
    db: &Database,
    fork: &GeographicFork,
    control: &TerrainReadControl,
) -> Result<(SourceFacts, String), DataError> {
    let geom = &fork.geometry_column;
    let base = inspect(db, &fork.base_table(), geom, &fork.key_column)?;
    let fields = &base.estimate.fields;
    let current = inspect(db, &fork.current_table(), geom, LOCAL_ID)?;
    let mut expected: Vec<_> = [LOCAL_ID, PARENTS, SOURCE_KEYS]
        .into_iter()
        .map(|name| DerivedField {
            name: name.into(),
            data_type: "VARCHAR".into(),
        })
        .collect();
    expected.extend_from_slice(fields);
    if current.estimate.fields != expected
        || copy_digest(db, &base.qualified, fields, fork, control)? != fork.base_sha256
        || local_digest(db, &current.qualified, fork, fields, control)? != fork.local_sha256
    {
        return Err(invalid(
            "The editable layer or its frozen base no longer matches the reviewed schema and checksum.",
        ));
    }
    Ok((base, current.qualified))
}
impl Drop for ForkStage {
    fn drop(&mut self) {
        if !self.committed {
            let _ = self.db.conn().execute_batch("ROLLBACK");
        } else if !self.retained {
            let drops = self
                .created
                .iter()
                .map(|n| format!("DROP TABLE IF EXISTS {}", quote_ident(n)))
                .collect::<Vec<_>>()
                .join("; ");
            let _ = self
                .db
                .conn()
                .execute_batch(&format!("BEGIN TRANSACTION; {drops}; COMMIT"));
        }
    }
}
#[allow(clippy::too_many_arguments)]
pub fn prepare_fork(
    db: Database,
    source: LayerId,
    source_table: &str,
    key: &str,
    geometry: &str,
    crs: Crs,
    fork: LayerId,
    run: Uuid,
    signature: String,
    control: &TerrainReadControl,
) -> Result<ForkStage, DataError> {
    let mut stage = ForkStage::begin(
        db,
        GeographicFork {
            layer_id: fork,
            source_id: source,
            key_column: key.into(),
            geometry_column: geometry.into(),
            crs,
            base_generation: run,
            generation: run,
            base_sha256: String::new(),
            local_sha256: String::new(),
            incoming: None,
            lookout_records: BTreeMap::new(),
            applied: BTreeMap::from([(run, signature)]),
        },
    )?;
    let interrupt = InterruptGuard::new(
        stage.db.conn(),
        control.cancellation_token().clone(),
        "geographic-fork",
    )
    .map_err(invalid)?;
    let source = inspect(&stage.db, source_table, geometry, key)?;
    let fields = source.estimate.fields;
    if fields.len() + 4 > MAX_COLUMNS {
        return Err(invalid(
            "The editable copy needs four additional identity and lineage fields.",
        ));
    }
    if fields.iter().any(|f| {
        [LOCAL_ID, PARENTS, SOURCE_KEYS]
            .iter()
            .any(|n| n.eq_ignore_ascii_case(&f.name))
    }) {
        return Err(invalid(
            "The source already uses a reserved local identity or lineage field.",
        ));
    }
    let columns = fields
        .iter()
        .map(|f| quote_ident(&f.name))
        .collect::<Vec<_>>()
        .join(",");
    let base = stage.fork.base_table();
    let current = stage.fork.current_table();
    stage.retain_names(&[&base, &current]);
    let base = quote_ident(&base);
    let current = quote_ident(&current);
    let key = quote_ident(key);
    let stable = format!("'site-'||system.main.sha256('{}:'||{key}::VARCHAR)", fork);
    stage.db.conn().execute_batch(&format!("CREATE TABLE {base} AS SELECT {columns} FROM {};
        CREATE TABLE {current} AS SELECT ('0x'||system.main.substr(system.main.sha256({stable}),1,13))::BIGINT AS rowid,
        {stable} AS {LOCAL_ID}, '[]'::VARCHAR AS {PARENTS}, system.main.to_json([{key}::VARCHAR])::VARCHAR AS {SOURCE_KEYS},{columns} FROM {base}",source.qualified))?;
    let rows = format!(
        "(SELECT {key}::VARCHAR AS k, {} AS sig FROM {base}) base_rows",
        row_digest(&fields, geometry)
    );
    stage.fork.base_sha256 = hash_ledger(
        &stage.db,
        &rows,
        &fields,
        &stage.fork.crs.to_auth_string(),
        control,
    )?;
    stage.finish(&fields, control)?;
    drop(interrupt);
    Ok(stage)
}
struct LocalFeature {
    geometry: Vec<u8>,
    values: Attributes,
    origins: Vec<String>,
}
/// Read only verified physical fields, using VARCHAR for exact integral, decimal and NULL values.
/// Unchanged fields are copied in SQL for geometry/attribute edits and splits.
fn read_feature(
    db: &Database,
    t: &str,
    id: &str,
    attributes: &[DerivedField],
    geom: &str,
) -> Result<LocalFeature, DataError> {
    let select = attributes
        .iter()
        .map(|f| format!(",{}::VARCHAR", quote_ident(&f.name)))
        .collect::<String>();
    let q = format!(
        "SELECT system.main.ST_AsWKB({}), {SOURCE_KEYS} {select} FROM {t} WHERE {LOCAL_ID}=?",
        quote_ident(geom)
    );
    let mut query = db.conn().prepare(&q)?;
    let mut rows = query.query([id])?;
    let row = rows
        .next()?
        .ok_or_else(|| invalid("The selected local geographic feature no longer exists."))?;
    let origins: String = row.get(1)?;
    Ok(LocalFeature {
        geometry: row
            .get::<_, Option<Vec<u8>>>(0)?
            .ok_or_else(|| invalid("The selected feature has no geometry."))?,
        origins: serde_json::from_str(&origins).map_err(invalid)?,
        values: attributes
            .iter()
            .enumerate()
            .map(|(i, f)| Ok((f.name.clone(), row.get(i + 2)?)))
            .collect::<Result<_, duckdb::Error>>()?,
    })
}
fn validate_values(attrs: &Attributes, fields: &[DerivedField]) -> Result<(), DataError> {
    if attrs.iter().any(|(k, v)| {
        !fields.iter().any(|f| &f.name == k) || v.as_ref().is_some_and(|s| s.len() > 64 * 1024)
    }) {
        return Err(invalid(
            "Choose physical attribute fields and values of at most 64 KiB.",
        ));
    }
    Ok(())
}
fn update_values(
    db: &Database,
    table: &str,
    id: &str,
    attrs: &Attributes,
    fields: &[DerivedField],
) -> Result<(), DataError> {
    validate_values(attrs, fields)?;
    for (field, value) in attrs {
        let data_type = &fields
            .iter()
            .find(|f| &f.name == field)
            .ok_or_else(|| invalid("Unknown geographic attribute."))?
            .data_type;
        if let Some(input) = value
            && data_type != "VARCHAR"
        {
            // Every type here was admitted from the physical schema by inspect().
            let sql = format!("SELECT CAST(? AS {data_type})::VARCHAR");
            let stored: String = db.conn().query_row(&sql, [input], |r| r.get(0))?;
            let numeric = integral(data_type)
                || matches!(data_type.as_str(), "DOUBLE" | "FLOAT")
                || data_type.starts_with("DECIMAL(");
            if input != &stored && !(numeric && crate::db::same_decimal_value(input, &stored)) {
                return Err(invalid(format!(
                    "The value for {field} would be stored as {stored} ({data_type}). Enter that representation or change the input."
                )));
            }
        }
        db.conn().execute(
            &format!(
                "UPDATE {table} SET {}=? WHERE {LOCAL_ID}=?",
                quote_ident(field)
            ),
            duckdb::params![value, id],
        )?;
    }
    Ok(())
}
struct Child<'a> {
    operation: Uuid,
    index: usize,
    geometry: &'a [u8],
    parents: &'a [&'a str],
    origins: &'a [String],
    inherited: Option<&'a str>,
}
fn insert_child(
    db: &Database,
    table: &str,
    geom: &str,
    fields: &[DerivedField],
    child: Child<'_>,
) -> Result<String, DataError> {
    let Child {
        operation,
        index,
        geometry,
        parents,
        origins,
        inherited,
    } = child;
    let id = format!("local-{operation}-{index}");
    let attrs = fields
        .iter()
        .map(|f| format!(",{}", quote_ident(&f.name)))
        .collect::<String>();
    let inherited_fields = if inherited.is_some() {
        attrs.clone()
    } else {
        ",NULL".repeat(fields.len())
    };
    let sql=format!("INSERT INTO {table} (rowid,{LOCAL_ID},{PARENTS},{SOURCE_KEYS},{}{attrs})
        SELECT ('0x'||system.main.substr(system.main.sha256(?1),1,13))::BIGINT,?1,?2,?3,system.main.ST_GeomFromWKB(?4){inherited_fields}{}",
        quote_ident(geom),if inherited.is_some(){format!(" FROM {table} WHERE {LOCAL_ID}=?5")}else{String::new()});
    let p = serde_json::to_string(parents).map_err(invalid)?;
    let o = serde_json::to_string(origins).map_err(invalid)?;
    let count = match inherited {
        Some(source) => db
            .conn()
            .execute(&sql, duckdb::params![id, p, o, geometry, source])?,
        None => db
            .conn()
            .execute(&sql, duckdb::params![id, p, o, geometry])?,
    };
    if count != 1 {
        return Err(invalid(
            "A geographic child requires an unambiguous parent.",
        ));
    }
    Ok(id)
}
fn remove(db: &Database, t: &str, id: &str) -> Result<(), DataError> {
    if db
        .conn()
        .execute(&format!("DELETE FROM {t} WHERE {LOCAL_ID}=?"), [id])?
        != 1
    {
        return Err(invalid(
            "The selected geographic feature is missing or ambiguous.",
        ));
    }
    Ok(())
}
pub fn prepare_edit(
    db: Database,
    fork: &GeographicFork,
    run: Uuid,
    signature: String,
    edit: &FeatureEdit,
    control: &TerrainReadControl,
) -> Result<ForkStage, DataError> {
    if fork.incoming.is_some() {
        return Err(invalid(
            "Resolve or discard the pending source comparison before editing geographic features.",
        ));
    }
    if fork.applied.len() >= 4096 || fork.applied.contains_key(&run) {
        return Err(invalid(
            "This fork cannot allocate the proposed operation identity.",
        ));
    }
    let mut next = fork.clone();
    next.generation = run;
    next.applied.insert(run, signature);
    let mut stage = ForkStage::begin(db, next)?;
    let name = stage.fork.current_table();
    stage.retain_names(&[&name]);
    let new = quote_ident(&name);
    let db = &stage.db;
    let interrupt = InterruptGuard::new(
        db.conn(),
        control.cancellation_token().clone(),
        "geographic-edit",
    )
    .map_err(invalid)?;
    let geom = &fork.geometry_column;
    let (base, current) = verified_tables(db, fork, control)?;
    let fields = base.estimate.fields;
    let attrs = fields
        .iter()
        .filter(|f| &f.name != geom)
        .cloned()
        .collect::<Vec<_>>();
    db.conn()
        .execute_batch(&format!("CREATE TABLE {new} AS FROM {current}"))?;
    let ids = match edit {
        FeatureEdit::Create { wkt, attributes } => {
            let wkb = create_geometry(wkt)?;
            let id = insert_child(
                db,
                &new,
                geom,
                &attrs,
                Child {
                    operation: run,
                    index: 0,
                    geometry: &wkb,
                    parents: &[],
                    origins: &[],
                    inherited: None,
                },
            )?;
            update_values(db, &new, &id, attributes, &attrs)?;
            vec![id]
        }
        FeatureEdit::Delete { feature } => {
            remove(db, &new, feature)?;
            vec![feature.clone()]
        }
        FeatureEdit::Attributes { feature, values } => {
            if values.is_empty() {
                return Err(invalid("Choose at least one attribute to edit."));
            }
            if !db.conn().query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM {new} WHERE {LOCAL_ID}=?)"),
                [feature],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(invalid("The geographic feature no longer exists."));
            }
            update_values(db, &new, feature, values, &attrs)?;
            vec![feature.clone()]
        }
        FeatureEdit::Geometry { feature, edit } => {
            let previous = read_feature(db, &new, feature, &attrs, geom)?;
            let result = edit_geometry(&previous.geometry, edit)?;
            if result.len() == 1 {
                db.conn().execute(
                    &format!(
                        "UPDATE {new} SET {}=system.main.ST_GeomFromWKB(?) WHERE {LOCAL_ID}=?",
                        quote_ident(geom)
                    ),
                    duckdb::params![result[0], feature],
                )?;
                vec![feature.clone()]
            } else {
                let mut ids = vec![];
                for (i, wkb) in result.iter().enumerate() {
                    ids.push(insert_child(
                        db,
                        &new,
                        geom,
                        &attrs,
                        Child {
                            operation: run,
                            index: i,
                            geometry: wkb,
                            parents: &[feature],
                            origins: &previous.origins,
                            inherited: Some(feature),
                        },
                    )?);
                }
                remove(db, &new, feature)?;
                ids
            }
        }
        FeatureEdit::MergePolygons {
            first,
            second,
            resolutions,
        } => {
            if first == second {
                return Err(invalid("Select two distinct polygon features."));
            }
            let a = read_feature(db, &new, first, &attrs, geom)?;
            let b = read_feature(db, &new, second, &attrs, geom)?;
            let conflicts = a
                .values
                .iter()
                .filter(|(k, v)| b.values.get(*k) != Some(v))
                .map(|(k, _)| k)
                .collect::<BTreeSet<_>>();
            if conflicts != resolutions.keys().collect() {
                return Err(invalid(format!(
                    "Resolve the differing attributes: {}",
                    conflicts
                        .iter()
                        .map(|s| s.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
            let merged = merge_polygons(&a.geometry, &b.geometry)?;
            let origins = a
                .origins
                .into_iter()
                .chain(b.origins)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>();
            let id = insert_child(
                db,
                &new,
                geom,
                &attrs,
                Child {
                    operation: run,
                    index: 0,
                    geometry: &merged,
                    parents: &[first, second],
                    origins: &origins,
                    inherited: Some(first),
                },
            )?;
            update_values(db, &new, &id, resolutions, &attrs)?;
            remove(db, &new, first)?;
            remove(db, &new, second)?;
            vec![id]
        }
    };
    stage.changed_features = ids;
    stage.finish(&fields, control)?;
    drop(interrupt);
    Ok(stage)
}
