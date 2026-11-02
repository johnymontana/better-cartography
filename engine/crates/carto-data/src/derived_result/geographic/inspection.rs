//! Read a finite page of identities first. Fetch one exact feature's ordinates and attributes
//! only after selection, including any descendants of a source record involved in a conflict.
use super::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GeographicVersion {
    Base,
    Local,
    Incoming,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum GeographicQuery {
    Features {
        version: GeographicVersion,
        after: Option<String>,
        source_key: Option<String>,
    },
    Feature {
        version: GeographicVersion,
        id: String,
    },
    LookoutQueue {
        filter: LookoutFilter,
        after: Option<String>,
    },
    Lookout {
        id: String,
    },
    LookoutAtRow {
        row_id: i64,
    },
    LookoutOriginal {
        id: String,
        source_key: String,
        generation: Uuid,
    },
    Conflicts {
        after: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct GeographicFeature {
    pub id: String,
    pub source_keys: Vec<String>,
    pub parents: Vec<String>,
    pub geometry_wkt: Option<String>,
    pub attributes: Attributes,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GeographicPage {
    Ids {
        ids: Vec<String>,
        next: Option<String>,
    },
    LookoutDetail {
        feature: Option<GeographicFeature>,
        evidence: Option<Box<carto_core::lookout_evidence::CuratedLookout>>,
        flags: Vec<LookoutFilter>,
    },
    Record {
        feature: Option<GeographicFeature>,
    },
}

fn page(
    db: &Database,
    sql: &str,
    first_param: Option<&str>,
    second_param: Option<&str>,
) -> Result<GeographicPage, DataError> {
    let mut stmt = db.conn().prepare(sql)?;
    let mut ids = stmt
        .query_map(duckdb::params![first_param, second_param], |row| {
            row.get::<_, String>(0)
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let next = if ids.len() > 50 {
        ids.pop();
        ids.last().cloned()
    } else {
        None
    };
    Ok(GeographicPage::Ids { ids, next })
}
pub fn inspect_geographic(
    db: &Database,
    fork: &GeographicFork,
    query: GeographicQuery,
    control: &TerrainReadControl,
) -> Result<GeographicPage, DataError> {
    let (base, current) = verified_tables(db, fork, control)?;
    let fields = &base.estimate.fields;
    let incoming = || -> Result<String, DataError> {
        let expected = fork
            .incoming
            .as_ref()
            .ok_or_else(|| invalid("Compare the incoming source before inspecting it."))?;
        let incoming = inspect(
            db,
            &carto_core::geographic_fork::table(fork.layer_id, expected.generation, true),
            &fork.geometry_column,
            &fork.key_column,
        )?;
        if incoming.estimate.fields != *fields
            || copy_digest(db, &incoming.qualified, fields, fork, control)? != expected.sha256
        {
            return Err(invalid(
                "The incoming snapshot no longer matches its receipt.",
            ));
        }
        Ok(incoming.qualified)
    };
    let query = if let GeographicQuery::LookoutAtRow { row_id } = query {
        let id: String = db.conn().query_row(
            &format!("SELECT {LOCAL_ID} FROM {current} WHERE rowid=?"),
            [row_id],
            |r| r.get(0),
        )?;
        GeographicQuery::Lookout { id }
    } else {
        query
    };
    let version = match &query {
        GeographicQuery::LookoutAtRow { .. } => unreachable!(),
        GeographicQuery::Features { version, .. } | GeographicQuery::Feature { version, .. } => {
            *version
        }
        GeographicQuery::LookoutQueue { filter, after } => {
            return lookout_queue(
                db,
                fork,
                &base,
                &current,
                *filter,
                after.as_deref(),
                control,
            );
        }
        GeographicQuery::Lookout { id } => {
            let feature = feature_detail(db, fork, &current, fields, true, id)?;
            let evidence = fork.lookout_records.get(id);
            let mut flags = evidence_flags(evidence);
            if let Some(e) = evidence
                && match &feature {
                    Some(feature) => {
                        !lookout_binding_matches(db, fork, &base, e, &feature.source_keys)?
                    }
                    None => true,
                }
            {
                flags.push(LookoutFilter::SourceChanged);
            }
            return Ok(GeographicPage::LookoutDetail {
                feature,
                evidence: evidence.cloned().map(Box::new),
                flags,
            });
        }
        GeographicQuery::LookoutOriginal {
            id,
            source_key,
            generation,
        } => {
            let e = fork
                .lookout_records
                .get(id)
                .ok_or_else(|| invalid("Select a curated site."))?;
            let expected = e.hash_for(*generation, source_key).ok_or_else(|| {
                invalid("This source row and generation are not cited by the selected site.")
            })?;
            let original = inspect(
                db,
                &carto_core::geographic_fork::table(fork.layer_id, *generation, true),
                &fork.geometry_column,
                &fork.key_column,
            )?;
            if original.estimate.fields != *fields
                || source_row_hash(db, fork, &original, source_key)?.as_deref() != Some(expected)
            {
                return Err(invalid(
                    "The original source row no longer matches its saved evidence.",
                ));
            }
            return Ok(GeographicPage::Record {
                feature: feature_detail(db, fork, &original.qualified, fields, false, source_key)?,
            });
        }
        GeographicQuery::Conflicts { after } => {
            let compare =
                refresh::comparison_sql(fork, &base.qualified, &current, &incoming()?, fields);
            let sql = format!(
                "SELECT k FROM ({compare}) d WHERE resolution='conflict' AND (?2::VARCHAR IS NULL OR k>?2) ORDER BY k LIMIT 51"
            );
            return page(
                db,
                &sql,
                Some(&refresh::evidence_keys(fork)?),
                after.as_deref(),
            );
        }
    };
    let local = matches!(version, GeographicVersion::Local);
    let table = match version {
        GeographicVersion::Base => base.qualified.clone(),
        GeographicVersion::Incoming => incoming()?,
        GeographicVersion::Local => current,
    };
    let id_col = if local {
        LOCAL_ID.to_string()
    } else {
        quote_ident(&fork.key_column)
    };
    if let GeographicQuery::Features {
        after, source_key, ..
    } = query
    {
        let filter = if local {
            format!("system.main.list_contains({SOURCE_KEYS}::JSON::VARCHAR[],?2)")
        } else {
            format!("{id_col}::VARCHAR=?2")
        };
        let sql = format!(
            "SELECT {id_col}::VARCHAR k FROM {table} WHERE (?1::VARCHAR IS NULL OR {id_col}::VARCHAR>?1) AND (?2::VARCHAR IS NULL OR {filter}) ORDER BY {id_col}::VARCHAR LIMIT 51"
        );
        return page(db, &sql, after.as_deref(), source_key.as_deref());
    }
    let GeographicQuery::Feature { id, .. } = query else {
        unreachable!()
    };
    let feature = feature_detail(db, fork, &table, fields, local, &id)?;
    check(control)?;
    Ok(GeographicPage::Record { feature })
}

fn feature_detail(
    db: &Database,
    fork: &GeographicFork,
    table: &str,
    fields: &[DerivedField],
    local: bool,
    id: &str,
) -> Result<Option<GeographicFeature>, DataError> {
    let id_col = if local {
        LOCAL_ID.to_owned()
    } else {
        quote_ident(&fork.key_column)
    };
    let parents = if local { PARENTS } else { "'[]'" };
    let origins = if local {
        SOURCE_KEYS.to_owned()
    } else {
        format!("system.main.to_json([{id_col}::VARCHAR])::VARCHAR")
    };
    let attrs = fields
        .iter()
        .filter(|f| f.name != fork.geometry_column)
        .collect::<Vec<_>>();
    let cols = attrs
        .iter()
        .map(|f| format!(", {}::VARCHAR", quote_ident(&f.name)))
        .collect::<String>();
    let sql = format!(
        "SELECT {parents}, {origins}, system.main.ST_AsText({}) {cols} FROM {table} WHERE {id_col}::VARCHAR=?",
        quote_ident(&fork.geometry_column)
    );
    let mut stmt = db.conn().prepare(&sql)?;
    let mut rows = stmt.query([id])?;
    let feature = if let Some(row) = rows.next()? {
        let parents: String = row.get(0)?;
        let origins: String = row.get(1)?;
        Some(GeographicFeature {
            id: id.to_owned(),
            parents: serde_json::from_str(&parents).map_err(invalid)?,
            source_keys: serde_json::from_str(&origins).map_err(invalid)?,
            geometry_wkt: row.get(2)?,
            attributes: attrs
                .iter()
                .enumerate()
                .map(|(i, f)| Ok((f.name.clone(), row.get(i + 3)?)))
                .collect::<Result<_, duckdb::Error>>()?,
        })
    } else {
        None
    };
    Ok(feature)
}
