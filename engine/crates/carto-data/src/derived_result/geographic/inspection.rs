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
    Record {
        feature: Option<GeographicFeature>,
    },
}

fn page(
    db: &Database,
    sql: &str,
    after: Option<&str>,
    source_key: Option<&str>,
) -> Result<GeographicPage, DataError> {
    let mut stmt = db.conn().prepare(sql)?;
    let mut ids = stmt
        .query_map(duckdb::params![after, source_key], |row| {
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
    let version = match &query {
        GeographicQuery::Features { version, .. } | GeographicQuery::Feature { version, .. } => {
            *version
        }
        GeographicQuery::Conflicts { after } => {
            let compare =
                refresh::comparison_sql(fork, &base.qualified, &current, &incoming()?, fields);
            let sql = format!(
                "SELECT k FROM ({compare}) d WHERE resolution='conflict' AND (?1::VARCHAR IS NULL OR k>?1) AND ?2::VARCHAR IS NULL ORDER BY k LIMIT 51"
            );
            return page(db, &sql, after.as_deref(), None);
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
    let mut rows = stmt.query([&id])?;
    let feature = if let Some(row) = rows.next()? {
        let parents: String = row.get(0)?;
        let origins: String = row.get(1)?;
        Some(GeographicFeature {
            id: id.clone(),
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
    check(control)?;
    Ok(GeographicPage::Record { feature })
}
