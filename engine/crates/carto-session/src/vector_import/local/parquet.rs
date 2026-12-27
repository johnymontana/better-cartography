//! Refresh is a comparison and a new independent layer. Old styling, artwork,
//! data and manual edits remain available under the original layer identity.
use super::*;
use carto_data::local::parquet::ParquetReview;

fn error(message: impl std::fmt::Display) -> SessionError {
    SessionError::Other(message.to_string())
}

impl Session {
    pub fn parquet_revision(
        &self,
        id: &str,
        path: &Path,
        stop: &LocalStop,
    ) -> Result<ParquetReview, SessionError> {
        let _lease = self
            .active_agent_run()
            .map(|a| a.track_read_cancellation(&stop.token))
            .transpose()?;
        stop.check()?;
        let layer = self
            .project()
            .layer(Self::parse_id(id)?)
            .ok_or_else(|| error("Select the previous Parquet layer"))?;
        let Some(LayerSource::LocalFileV1 {
            driver,
            selection: source,
            ..
        }) = &layer.source
        else {
            return Err(error("Select a local Parquet import"));
        };
        if driver != "DuckDB Parquet" || source.get("choice").is_none() {
            return Err(error("This layer has no Parquet mapping"));
        }
        let previous: Option<String> =
            serde_json::from_value(source["column"].clone()).map_err(error)?;
        let mut choice: LocalChoice =
            serde_json::from_value(source["choice"].clone()).map_err(error)?;
        let key = choice
            .parquet
            .as_ref()
            .ok_or_else(|| error("The original import needs a stable key"))?
            .stable_key
            .clone();
        let file = LocalFile::inspect(path, &stop.token)?;
        let target = file
            .report
            .layers
            .iter()
            .find(|l| {
                file.parquet_source(l.index)
                    .is_some_and(|(c, _)| c == previous.as_deref())
            })
            .ok_or_else(|| error("The previously selected geometry column is missing"))?;
        if source["crs"] != serde_json::json!(target.crs) {
            return Err(error(
                "The declared CRS changed. Inspect and import separately.",
            ));
        }
        choice.index = target.index;
        let (table, _, _) = self.layer_table(id)?;
        let stage = self.stage_publication(true)?;
        let candidate = &stage.database;
        let temp = format!("revision_{}", uuid::Uuid::new_v4().simple());
        file.materialize_interruptible(candidate, &temp, &choice, &stop.token)?;
        let rows = candidate.row_count(&temp)?;
        let retained = candidate.compare_parquet_keys(table, &temp, &key)?;
        let removed = candidate.row_count(table)? - retained;
        let mut warnings = target.warnings.clone();
        warnings.push("Review the new snapshot before importing. This adds a separate layer and retains the previous layer, its edits and all references.".into());
        stop.check()?;
        Ok(ParquetReview {
            key,
            column: previous,
            rows,
            retained,
            removed,
            added: rows - retained,
            warnings,
            selection: LocalSelection {
                refresh: None,
                version: file.report.version,
                digest: file.report.digest,
                layers: vec![choice],
            },
        })
    }
}
