//! `data.*`, `table.*` and `asset.*` (#505): imports, table inspection,
//! joins and the field calculator, each one `Session` call.
//!
//! Imports run as inline import jobs keyed by the caller's idempotency key
//! (ADR 0012 #535): a retried key returns the job that already ran and adds
//! no layer. Every SQL argument reaches DuckDB only through the session
//! calls behind `carto_data::db::one_select`; a refusal of the caller's SQL
//! is a `validation_error` (`format`) at its argument, in the guard's
//! words. Computed columns and joins serve the SQL edits of #505.
//! The separate finite extract lifecycle lives in `derived` (#432).

use std::path::Path;

use serde_json::{Value, json};

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::invoke::Outcome;
use crate::jobs::{JobRecord, JobRequest, JobState, Started};
use crate::{
    FileKind, LayerSummary, MAX_PAGE_ROWS, Session, SessionError, SortSpec, TableQuery, file_kind,
    prepare_raster_import, raster_info,
};

#[cfg(test)]
mod diagnostic_tests;

/// What `table.page.query` returns without a `limit`.
const DEFAULT_PAGE_ROWS: u32 = 20;

/// The job request of an import: the caller's retry key, the default label.
pub(super) fn job_request(args: &Arguments) -> JobRequest {
    JobRequest {
        idempotency_key: args.idempotency_key().map(String::from),
        label: None,
    }
}

/// An import's reply: the new layer's row of `layer.tree.list`, or, for a
/// retried key, the layer the recorded job added, at the current revision.
pub(super) fn imported(
    s: &mut Session,
    started: Started<LayerSummary>,
) -> Result<Reply, SessionError> {
    match started {
        Started::New(layer) => {
            let summary = format!("Added “{}”", layer.name);
            Ok(Reply::value(result_json(&layer)?, summary))
        }
        Started::Existing(record) => Ok(Reply::Outcome(existing(s, &record))),
    }
}

fn imported_diagnosed(
    session: &Session,
    started: Started<crate::LayerImportSummary>,
) -> Result<Reply, SessionError> {
    match started {
        Started::New(imported) => {
            let warnings = imported
                .import_diagnostics
                .as_ref()
                .map_or(0, |diagnostics| diagnostics.warnings.len());
            let summary = if warnings == 0 {
                format!("Added “{}”", imported.layer.name)
            } else {
                format!(
                    "Added “{}”; {} import warning(s)",
                    imported.layer.name, warnings
                )
            };
            Ok(Reply::value(result_json(&imported)?, summary))
        }
        Started::Existing(record) => Ok(Reply::Outcome(existing(session, &record))),
    }
}

/// The outcome of a retried import key: `success` with the recorded
/// layer id when the job completed, else `failed` naming its state.
pub(super) fn existing(s: &Session, record: &JobRecord) -> Outcome {
    let layer_id = record.result.as_ref().and_then(|r| r.get("layer_id"));
    match (record.state, layer_id) {
        (JobState::Completed, Some(layer_id)) => Outcome::Success {
            revision: s.revision(),
            result: json!({
                "layer_id": layer_id,
                "job_id": record.id.as_str(),
                "existing": true,
                "import_diagnostics": record.result.as_ref().and_then(|result| result.get("import_diagnostics")),
            }),
            summary: format!(
                "Job {} already completed; nothing was imported again",
                record.id.as_str()
            ),
        },
        (JobState::Completed, None) => Outcome::Success {
            revision: s.revision(),
            result: json!({"value":record.result,"job_id":record.id.as_str(),"existing":true,"rollback_scope":"document-only"}),
            summary: format!(
                "Job {} already completed; the external effect was not repeated",
                record.id.as_str()
            ),
        },
        (JobState::Cancelled, _) => Outcome::Cancelled {
            job_id: Some(record.id.as_str().into()),
        },
        (state, _) => Outcome::Failed {
            message: format!(
                "job {} with this idempotency key is already {}{}",
                record.id.as_str(),
                state.as_str(),
                record
                    .diagnostic
                    .as_deref()
                    .map(|d| format!(": {d}"))
                    .unwrap_or_default()
            ),
        },
    }
}

/// A success at the current revision, for a row whose effect is outside
/// the project (a written asset or database file), which `invoke` would
/// otherwise report `unchanged`.
fn done(s: &Session, result: Value, summary: String) -> Reply {
    Reply::Outcome(Outcome::Success {
        revision: s.revision(),
        result,
        summary,
    })
}

fn objection(found: Option<String>) -> Value {
    found.map_or(Value::Null, Value::from)
}

fn parquet_preview(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let path = args.local_path("path")?;
    let report = s.parquet_revision(&id, Path::new(&path), &Default::default())?;
    Ok(Reply::value(
        result_json(&report)?,
        format!(
            "{} keys retained, {} added and {} removed",
            report.retained, report.added, report.removed
        ),
    ))
}

fn kml_imports(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let batches = s.kml_imports();
    Ok(Reply::value(
        result_json(&batches)?,
        format!("{} KML import groups", batches.len()),
    ))
}

fn inspect_local(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let path = args.local_path("path")?;
    let sheet = args.opt("sheet")?;
    let report = s.inspect_sheet(Path::new(&path), sheet.as_ref())?;
    Ok(Reply::value(
        result_json(&report)?,
        format!("{} layers, {} bytes", report.layers.len(), report.bytes),
    ))
}

fn import_local(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let path = args.local_path("path")?;
    let selection = args.get("selection")?;
    let result = s.import_local_job(Path::new(&path), selection, job_request(args))?;
    imported(s, result)
}

fn file_import(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let path = args.local_path("path")?;
    let name = args.opt_str("name")?;
    let started =
        s.import_file_diagnosed_job(Path::new(&path), name.as_deref(), job_request(args))?;
    imported_diagnosed(s, started)
}

fn vector_import(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let path = args.local_path("path")?;
    let name = args.opt_str("name")?;
    let started =
        s.import_vector_diagnosed_job(Path::new(&path), name.as_deref(), job_request(args))?;
    imported_diagnosed(s, started)
}

/// `data.raster.import` and `data.raster_url.import`: the metadata is read
/// first, then the layer is added as one import job.
fn raster(s: &mut Session, args: &mut Arguments, source: &str) -> Result<Reply, SessionError> {
    // A URL row's `url` is http(s) by its schema; a path row's is local.
    let location = if source == "path" {
        args.local_path(source)?
    } else {
        args.str(source)?
    };
    let name = args.opt_str("name")?;
    let request = job_request(args);
    if let Some(reply) = retried(s, &request) {
        return Ok(reply);
    }
    let prepared = prepare_raster_import(Path::new(&location))?;
    let started = s.import_prepared_raster_job(prepared, name.as_deref(), request)?;
    imported(s, started)
}

/// The reply to a retried key whose job is recorded, before an import
/// row reads its source: a retry reads nothing again, so a source that has
/// since gone (a server down, a file moved) still answers with the
/// recorded layer (ADR 0012 #535).
pub(super) fn retried(s: &Session, request: &JobRequest) -> Option<Reply> {
    s.existing_job(request)
        .map(|record| Reply::Outcome(existing(s, &record)))
}

fn raster_import(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    raster(s, args, "path")
}

fn raster_url_import(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    raster(s, args, "url")
}

fn file_describe(_: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let path = args.local_path("path")?;
    let path = Path::new(&path);
    let (kind, raster, vector) = match file_kind(path) {
        FileKind::Raster => ("raster", result_json(&raster_info(path)?)?, Value::Null),
        FileKind::Vector => (
            "vector",
            Value::Null,
            result_json(&carto_data::vector_info(path)?)?,
        ),
        FileKind::Unknown => ("unknown", Value::Null, Value::Null),
    };
    let result = json!({"kind": kind, "raster": raster, "vector": vector});
    Ok(Reply::value(result, format!("A {kind} file")))
}

fn layer_describe(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let schema = s.describe_layer(&id)?;
    let summary = format!(
        "{} column(s), {} row(s)",
        schema.columns.len(),
        schema.row_count
    );
    Ok(Reply::value(result_json(&schema)?, summary))
}

fn raster_layer_describe(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let info = s.layer_raster_info(&id)?;
    let summary = format!("{} × {}, {} band(s)", info.width, info.height, info.bands);
    Ok(Reply::value(result_json(&info)?, summary))
}

/// Refuse a locked layer (or one in a locked group) before its SQL is
/// looked at, as the direct call refuses it.
fn unlocked(s: &Session, id: &str) -> Result<(), SessionError> {
    s.check_unlocked(s.existing_layer(id)?)
}

/// The field calculator's guard, before the direct call: an expression
/// DuckDB or `one_select` refuses is a `validation_error` at
/// `/expression` in its words.
fn checked_expression(
    s: &Session,
    args: &mut Arguments,
    id: &str,
    expression: &str,
) -> Result<(), SessionError> {
    unlocked(s, id)?;
    match s.check_column_expr(id, expression)? {
        Some(objection) => Err(args.refuse("expression", "format", objection)),
        None => Ok(()),
    }
}

fn column_add(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let name = args.str("name")?;
    let data_type = args.opt_str("data_type")?;
    let expression = args.str("expression")?;
    checked_expression(s, args, &id, &expression)?;
    s.add_column(&id, &name, data_type.as_deref(), &expression)?;
    Ok(Reply::value(
        json!({}),
        format!("Added column “{}”", name.trim()),
    ))
}

fn column_set(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let name = args.str("name")?;
    let expression = args.str("expression")?;
    checked_expression(s, args, &id, &expression)?;
    s.set_column(&id, &name, &expression)?;
    Ok(Reply::value(
        json!({}),
        format!("Recomputed column “{}”", name.trim()),
    ))
}

fn column_remove(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let name = args.str("name")?;
    s.drop_column(&id, &name)?;
    Ok(Reply::value(
        json!({}),
        format!("Deleted column “{}”", name.trim()),
    ))
}

fn column_check(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let expression = args.str("expression")?;
    let found = s.check_column_expr(&id, &expression)?;
    let summary = match &found {
        None => "The expression is accepted".to_string(),
        Some(objection) => objection.clone(),
    };
    Ok(Reply::value(objection(found), summary))
}

fn join_file_describe(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let path = args.local_path("path")?;
    let columns = s.table_columns(Path::new(&path))?;
    let summary = format!("{} column(s)", columns.len());
    Ok(Reply::value(result_json(&columns)?, summary))
}

fn sheet_review(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let path = args.local_path("path")?;
    let mapping = args.opt("mapping")?;
    let report = s.review_sheet_join(&id, Path::new(&path), mapping, &Default::default())?;
    Ok(Reply::value(
        result_json(&report)?,
        format!(
            "{} matching rows and {} duplicate file keys",
            report.diagnostics.matched, report.diagnostics.duplicate_sheet
        ),
    ))
}

fn sheet_detach(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    s.check_revision(Some(args.get("expected_revision")?))?;
    let id = args.layer_id("layer_id")?;
    let link = s.workbook_link(&id)?.ok_or_else(|| {
        SessionError::Other("This layer has no saved spreadsheet mapping.".into())
    })?;
    s.detach_workbook(&link)?;
    Ok(Reply::value(
        Value::Bool(true),
        "Detached the spreadsheet and kept the copied values".to_owned(),
    ))
}

fn sheet_apply(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let path = args.local_path("path")?;
    let report = args.get("report")?;
    s.apply_sheet_join(&id, Path::new(&path), &report)?;
    Ok(Reply::value(
        Value::Bool(true),
        "Joined sheet columns".to_owned(),
    ))
}

fn join_apply(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let path = args.local_path("path")?;
    let key = args.str("key")?;
    let other_key = args.str("other_key")?;
    let columns: Option<Vec<String>> = args.opt("columns")?;
    let prefix = args.opt_str("prefix")?;
    let started = s.join_table_job(
        &id,
        Path::new(&path),
        &key,
        &other_key,
        columns.as_deref(),
        prefix.as_deref(),
        job_request(args),
    )?;
    let summary = match started {
        Started::New(summary) => summary,
        Started::Existing(record) => return Ok(Reply::Outcome(existing(s, &record))),
    };
    let text = format!(
        "{} row(s) matched, {} not",
        summary.matched, summary.unmatched_layer_rows
    );
    Ok(Reply::value(result_json(&summary)?, text))
}

/// `carto import`: a vector file into a standalone DuckDB database.
fn database_import(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let path = args.local_path("path")?;
    let database = args.local_path("database")?;
    let table = args.opt_str("table")?;
    let imported = s.import_into_database_job(
        Path::new(&path),
        Path::new(&database),
        table.as_deref(),
        job_request(args),
    )?;
    match imported {
        Started::Existing(record) => Ok(Reply::Outcome(existing(s, &record))),
        Started::New(imported) => {
            let result = json!({"table":imported.table,"rows":imported.rows,"geometry_column":imported.geometry_column,"import_diagnostics":imported.diagnostics,"rollback_scope":"document-only"});
            let summary = format!(
                "Imported {} row(s) into {}; document Undo does not undo this file",
                imported.rows, imported.table
            );
            Ok(done(s, result, summary))
        }
    }
}

/// `carto sql`: one guarded `SELECT` (`Database::query_json`), its rows as
/// JSON objects. A database file that does not exist is not made.
fn database_query(session: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let query = crate::database_read::prepare(session, args)?;
    let completed = query.run();
    Ok(Reply::Transport(session.finish_database_query(completed)))
}

/// `carto table`'s `--sort`: `COL`, `COL:desc` or `COL:asc`.
fn parse_sort(s: &str) -> Result<SortSpec, String> {
    let (column, descending) = match s.rsplit_once(':') {
        Some((column, direction)) if direction.eq_ignore_ascii_case("desc") => (column, true),
        Some((column, direction)) if direction.eq_ignore_ascii_case("asc") => (column, false),
        _ => (s, false),
    };
    if column.is_empty() {
        return Err("expected a column name, e.g. POP_EST or POP_EST:desc".into());
    }
    Ok(SortSpec {
        column: column.to_string(),
        descending,
    })
}

/// The bounded read handed off from #43: `limit` 1 to 1000 (20 by
/// default), `offset` 0 by default; anything else is refused at its
/// argument before a query runs.
fn page_query(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let limit: Option<u32> = args.opt("limit")?;
    let offset = args.opt_u64("offset")?;
    let sort = args.opt_str("sort")?;
    let filter = args.opt_str("filter")?;
    let limit = limit.unwrap_or(DEFAULT_PAGE_ROWS);
    if !(1..=MAX_PAGE_ROWS).contains(&limit) {
        return Err(args.refuse(
            "limit",
            "range",
            format!("a page holds 1 to {MAX_PAGE_ROWS} rows, not {limit}"),
        ));
    }
    let sort = match sort.as_deref().map(parse_sort) {
        None => None,
        Some(Err(message)) => return Err(args.refuse("sort", "format", message)),
        Some(Ok(sort)) => {
            let schema = s.describe_layer(&id)?;
            let known = schema
                .columns
                .iter()
                .any(|c| c.name == sort.column && c.name != schema.geometry_column);
            if !known {
                return Err(args.refuse(
                    "sort",
                    "enum",
                    format!(
                        "the layer has no column “{}” to sort by; data.layer.describe lists them",
                        sort.column
                    ),
                ));
            }
            Some(sort)
        }
    };
    if let Some(filter) = filter.as_deref().filter(|f| !f.trim().is_empty())
        && let Some(objection) = s.check_table_filter(&id, filter)?
    {
        return Err(args.refuse("filter", "format", objection));
    }
    let query = TableQuery {
        offset: offset.unwrap_or(0),
        limit,
        sort,
        filter,
    };
    let page = s.query_table(&id, &query)?;
    let summary = format!("{} of {} row(s)", page.rows.len(), page.total);
    Ok(Reply::value(result_json(&page)?, summary))
}

fn filter_check(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let filter = args.str("filter")?;
    let found = s.check_table_filter(&id, &filter)?;
    let summary = match &found {
        None => "The filter is accepted".to_string(),
        Some(objection) => objection.clone(),
    };
    Ok(Reply::value(objection(found), summary))
}

fn asset_import(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let path = args.local_path("path")?;
    match s.import_asset_job(Path::new(&path), job_request(args))? {
        Started::New(name) => Ok(done(
            s,
            json!(name),
            format!("Added asset “{name}”; document Undo does not remove an issued asset file"),
        )),
        Started::Existing(record) => Ok(Reply::Outcome(existing(s, &record))),
    }
}

fn asset_list(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let assets = s.list_assets();
    let summary = format!("{} asset(s)", assets.len());
    Ok(Reply::value(result_json(&assets)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("asset.file.import", asset_import),
    ("asset.file.list", asset_list),
    ("asset.link.list", |session, _| {
        Ok(Reply::value(
            result_json(&session.image_links())?,
            "Linked images and their users",
        ))
    }),
    ("data.column.add", column_add),
    ("data.column.check", column_check),
    ("data.column.remove", column_remove),
    ("data.column.set", column_set),
    ("data.database.import", database_import),
    ("data.database.query", database_query),
    ("data.file.describe", file_describe),
    ("data.file.import", file_import),
    ("data.kml.list", kml_imports),
    ("data.local.describe", inspect_local),
    ("data.parquet.preview", parquet_preview),
    ("data.local.import", import_local),
    ("data.sheet.preview", sheet_review),
    ("data.sheet.apply", sheet_apply),
    ("data.sheet.remove_binding", sheet_detach),
    ("data.join.apply", join_apply),
    ("data.join_file.describe", join_file_describe),
    ("data.layer.describe", layer_describe),
    ("data.raster.import", raster_import),
    ("data.raster_layer.describe", raster_layer_describe),
    ("data.raster_url.import", raster_url_import),
    ("data.vector.import", vector_import),
    ("table.filter.check", filter_check),
    ("table.page.query", page_query),
];

#[cfg(test)]
pub(super) mod tests {
    use std::path::{Path, PathBuf};

    use carto_core::command::ChangeFacet;
    use serde_json::{Value, json};

    use crate::capabilities::conformance::{
        assert_inspect_matches, assert_reads_every_argument, invoke_approved,
    };
    use crate::capabilities::registry::result_json;
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::jobs::JobState;
    use crate::{Session, TableQuery, file_kind, raster_info};

    /// Three points with an integer key, a name and a population (one
    /// NULL), small enough to write inline.
    const PLACES: &str = r#"{"type":"FeatureCollection","features":[
        {"type":"Feature","properties":{"key":1,"name":"A","pop":10},"geometry":{"type":"Point","coordinates":[1,1]}},
        {"type":"Feature","properties":{"key":2,"name":"B","pop":20},"geometry":{"type":"Point","coordinates":[2,2]}},
        {"type":"Feature","properties":{"key":3,"name":"C","pop":null},"geometry":{"type":"Point","coordinates":[3,3]}}]}"#;

    pub(crate) fn places(dir: &Path) -> PathBuf {
        let path = dir.join("places.geojson");
        std::fs::write(&path, PLACES).expect("the places are written");
        path
    }

    /// A session with the places imported (revision 1), its directory and
    /// the layer's id.
    pub(crate) fn places_session() -> (Session, tempfile::TempDir, String) {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let path = places(dir.path());
        let mut s = Session::new("Places");
        let id = s.import_vector(&path, None).expect("the places import").id;
        s.take_change_events();
        (s, dir, id)
    }

    fn csv(dir: &Path) -> PathBuf {
        let path = dir.join("stats.csv");
        std::fs::write(&path, "code,hdi,rank\n1,0.9,2\n3,0.5,1\n").unwrap();
        path
    }

    /// A Natural Earth file of `make fixtures`, when fetched.
    fn natural_earth(name: &str) -> Option<PathBuf> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/natural-earth")
            .join(name);
        path.exists().then_some(path)
    }

    pub(crate) fn call(s: &mut Session, id: &str, args: Value) -> Outcome {
        invoke_approved(s, InvokeRequest::new(id, args))
    }

    pub(crate) fn keyed(s: &mut Session, id: &str, args: Value, key: &str) -> Outcome {
        invoke_approved(
            s,
            InvokeRequest::new(id, args).with_idempotency_key(Some(key.into())),
        )
    }

    pub(crate) fn success(outcome: Outcome) -> (u64, Value) {
        match outcome {
            Outcome::Success {
                revision, result, ..
            } => (revision, result),
            other => panic!("not a success: {}", other.to_json()),
        }
    }

    /// The one problem of a `validation_error` at `path` with `code`: its
    /// message.
    pub(crate) fn refused(outcome: &Outcome, path: &str, code: &str) -> String {
        match outcome {
            Outcome::ValidationError { errors } => {
                assert_eq!(errors.len(), 1, "{}", outcome.to_json());
                assert_eq!(errors[0].path, path, "{}", outcome.to_json());
                assert_eq!(errors[0].code, code, "{}", outcome.to_json());
                errors[0].message.clone()
            }
            other => panic!("not a validation error: {}", other.to_json()),
        }
    }

    pub(crate) fn denied(outcome: &Outcome, reason: &str) {
        match outcome {
            Outcome::Denied { reason_code, .. } => assert_eq!(reason_code, reason),
            other => panic!("not denied: {}", other.to_json()),
        }
    }

    pub(crate) fn without_id(mut v: Value) -> Value {
        v.as_object_mut().expect("an object").remove("id");
        v
    }

    fn column_names(s: &Session, id: &str) -> Vec<String> {
        s.describe_layer(id)
            .unwrap()
            .columns
            .into_iter()
            .map(|c| c.name)
            .collect()
    }

    /// The import job `operation` recorded for `layer`: completed with the
    /// layer id, and no longer cancellable.
    pub(crate) fn assert_completed_job(s: &mut Session, operation: &str, layer: &str) {
        let job = s
            .job_list()
            .into_iter()
            .find(|j| {
                j.operation_id.as_deref() == Some(operation)
                    && j.result.as_ref().and_then(|result| result.get("layer_id"))
                        == Some(&json!(layer))
            })
            .unwrap_or_else(|| panic!("no {operation} job of {layer}"));
        assert_eq!(job.state, JobState::Completed);
        assert!(!s.cancel_job(job.id.as_str()).unwrap(), "a done job");
        assert_eq!(
            s.job_record(job.id.as_str()).unwrap().state,
            JobState::Completed
        );
    }

    /// An import through `invoke` adds what the direct call adds, as one
    /// undo step and one change event; a retried key returns the recorded
    /// layer and adds nothing.
    pub(crate) fn assert_import_matches(
        operation: &str,
        args: Value,
        direct: impl FnOnce(&mut Session) -> crate::LayerSummary,
    ) -> (Session, String) {
        let mut d = Session::new("Direct");
        let expected = direct(&mut d);
        let mut s = Session::new("Invoke");
        let (revision, result) = success(keyed(&mut s, operation, args.clone(), "k1"));
        assert_eq!(revision, 1, "{operation}: one commit");
        let mut compared = result.clone();
        if let Some(object) = compared.as_object_mut() {
            object.remove("import_diagnostics");
        }
        assert_eq!(
            without_id(compared),
            without_id(result_json(&expected).unwrap()),
            "{operation}: the layer differs"
        );
        let id = result["id"].as_str().unwrap().to_string();
        let events = s.take_change_events();
        assert_eq!(events.len(), 1, "{operation}: one change event");
        assert_eq!(events[0].revision, 1);
        assert!(
            events[0]
                .layers
                .iter()
                .any(|l| l.facets.contains(&ChangeFacet::Tree)),
            "{operation}: {events:?}"
        );
        assert_eq!(s.project().view, d.project().view, "{operation}: view");
        assert_completed_job(&mut s, operation, &id);
        // The same key again: the recorded layer, nothing new.
        let (again, existing) = success(keyed(&mut s, operation, args, "k1"));
        assert_eq!(again, 1, "{operation}: the retry committed");
        assert_eq!(existing["layer_id"], json!(id));
        assert_eq!(existing["existing"], json!(true));
        assert!(existing["job_id"].is_string());
        assert_eq!(
            s.project().layers.len(),
            1,
            "{operation}: a duplicate root layer"
        );
        assert_eq!(
            s.list_layers().len(),
            d.list_layers().len(),
            "{operation}: different group size after retry"
        );
        assert!(s.take_change_events().is_empty());
        (s, id)
    }

    #[test]
    fn data_vector_import_matches_session_and_retries_by_key() {
        let dir = tempfile::tempdir().unwrap();
        let file = places(dir.path());
        let args = json!({"path": file, "name": "Places"});
        let (mut s, id) = assert_import_matches("data.vector.import", args.clone(), |d| {
            d.import_vector(&file, Some("Places")).unwrap()
        });
        let mut d = Session::new("Direct");
        let direct = d.import_vector(&file, Some("Places")).unwrap();
        assert_eq!(
            s.describe_layer(&id).unwrap(),
            d.describe_layer(&direct.id).unwrap()
        );
        let page = TableQuery::default();
        assert_eq!(
            s.query_table(&id, &page).unwrap(),
            d.query_table(&direct.id, &page).unwrap()
        );
        assert_eq!(s.undo_label(), Some("Import “Places”"));
        // Without a key a second call is a second import.
        assert_eq!(success(call(&mut s, "data.vector.import", args)).0, 2);
        assert_eq!(s.list_layers().len(), 2);
        s.undo().unwrap();
        s.undo().unwrap();
        assert!(s.list_layers().is_empty(), "one undo step each");
        assert_reads_every_argument(
            &mut s,
            "data.vector.import",
            json!({"path": file, "name": "Again"}),
        );
    }

    #[test]
    fn parquet_preview_through_registry() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/intake/ordinary.parquet");
        let mut s = Session::new("Parquet");
        let initial = s.inspect_local(&path).unwrap();
        assert!(initial.layers[0].geometry.is_none());
        let selection =
            serde_json::from_value(json!({"version":1,"digest":initial.digest,"layers":[{
              "index":0,"fields":[{"name":"code","policy":"text"}],"accept_warnings":true,
              "parquet":{"stable_key":"code"}
            }]}))
            .unwrap();
        let staged = s
            .capture_local(&path, selection)
            .unwrap()
            .prepare(Default::default())
            .unwrap();
        let id = s.publish_local(staged).unwrap().id;
        assert_eq!(s.take_change_events().len(), 1, "one fixture import");
        let report = s.parquet_revision(&id, &path, &Default::default()).unwrap();
        assert_eq!(report.retained, 1);
        let args = json!({"layer_id":id,"path":path});
        assert_inspect_matches(&mut s, "data.parquet.preview", args.clone(), json!(report));
        assert_reads_every_argument(&mut s, "data.parquet.preview", args);
    }

    #[test]
    fn kml_layers_through_registry() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/intake/trails.kmz");
        let mut s = Session::new("KML");
        let report = s.inspect_local(&path).unwrap();
        assert_inspect_matches(
            &mut s,
            "data.local.describe",
            json!({"path":path}),
            json!(report),
        );
        let selection:crate::local::LocalSelection=serde_json::from_value(json!({
            "version":1,"digest":report.digest,"layers":[{"index":0,"accept_warnings":true,
            "fields":[{"name":"kml_id","policy":"text"},{"name":"kml_key","policy":"text"},{"name":"name","policy":"text"}]}]
        })).unwrap();
        let args = json!({"path":path,"selection":selection});
        let (mut called, _) = assert_import_matches("data.local.import", args, |direct| {
            let plan = direct
                .capture_local(&path, selection)
                .unwrap()
                .prepare(Default::default())
                .unwrap();
            direct.publish_local(plan).unwrap()
        });
        let saved = called.kml_imports();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].target.digest, report.digest);
        assert_inspect_matches(&mut called, "data.kml.list", json!({}), json!(saved));
    }

    #[test]
    fn local_selection_through_registry() {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/intake/places.geojson");
        let mut s = Session::new("Intake");
        let report = s.inspect_local(&path).unwrap();
        let input = json!({"path":path});
        assert_inspect_matches(&mut s, "data.local.describe", input.clone(), json!(report));
        let csv = path.with_file_name("names.csv");
        let full = json!({"path":csv,"sheet":{"header_row":1,"delimiter":",","encoding":"utf8"}});
        assert_reads_every_argument(&mut s, "data.local.describe", full);
        let selection: crate::local::LocalSelection = serde_json::from_value(json!({
            "version":1,"digest":report.digest,
            "layers":[{"index":0,"fields":[{"name":"code","policy":"text"}],
            "x":null,"y":null,"missing_crs":null,"accept_warnings":true}]
        }))
        .unwrap();
        let args = json!({"path":path,"selection":selection});
        let (mut called, _) = assert_import_matches("data.local.import", args.clone(), |direct| {
            let plan = direct
                .capture_local(&path, selection)
                .unwrap()
                .prepare(Default::default())
                .unwrap();
            direct.publish_local(plan).unwrap()
        });
        assert_reads_every_argument(&mut called, "data.local.import", args);
    }

    #[test]
    fn data_file_import_matches_session_and_retries_by_key() {
        let dir = tempfile::tempdir().unwrap();
        let file = places(dir.path());
        let (s, id) = assert_import_matches("data.file.import", json!({"path": file}), |d| {
            d.import_file(&file, None).unwrap()
        });
        assert_eq!(s.layer(&id).unwrap().kind, "vector");
        // A raster routes to a raster layer.
        let raster = dir.path().join("rgb.tif");
        carto_data::raster::test_rasters::write_rgb(&raster);
        let (mut s, id) = assert_import_matches("data.file.import", json!({"path": raster}), |d| {
            d.import_file(&raster, None).unwrap()
        });
        assert_eq!(s.layer(&id).unwrap().kind, "raster");
        assert_reads_every_argument(
            &mut s,
            "data.file.import",
            json!({"path": file, "name": "Again"}),
        );
    }

    #[test]
    fn data_raster_import_matches_session_and_retries_by_key() {
        let dir = tempfile::tempdir().unwrap();
        let raster = dir.path().join("rgb.tif");
        carto_data::raster::test_rasters::write_rgb(&raster);
        let (mut s, id) = assert_import_matches(
            "data.raster.import",
            json!({"path": raster, "name": "RGB"}),
            |d| d.import_raster(&raster, Some("RGB")).unwrap(),
        );
        assert_eq!(s.undo_label(), Some("Import “RGB”"));
        assert!(s.layer_raster_info(&id).is_ok());
        // The retry reads nothing: a file moved since is no failure.
        let moved = dir.path().join("moved.tif");
        std::fs::rename(&raster, &moved).unwrap();
        let (_, again) = success(keyed(
            &mut s,
            "data.raster.import",
            json!({"path": raster, "name": "RGB"}),
            "k1",
        ));
        assert_eq!(again["existing"], json!(true));
        std::fs::rename(&moved, &raster).unwrap();
        s.undo().unwrap();
        assert!(s.list_layers().is_empty(), "one undo step");
        // A file GDAL cannot open fails and adds nothing.
        let text = dir.path().join("notes.txt");
        std::fs::write(&text, "not a raster").unwrap();
        let outcome = call(&mut s, "data.raster.import", json!({"path": text}));
        assert_eq!(outcome.name(), "failed", "{}", outcome.to_json());
        assert!(s.list_layers().is_empty());
        assert_reads_every_argument(
            &mut s,
            "data.raster.import",
            json!({"path": raster, "name": "RGB"}),
        );
    }

    /// The URL import is a staged download (#322) and reads a GeoTIFF that a
    /// loopback server serves: nothing reaches the internet.
    #[test]
    fn data_raster_url_import_is_a_staged_download_read_over_loopback() {
        if std::net::TcpListener::bind("127.0.0.1:0").is_err() {
            eprintln!(
                "skipped data_raster_url_import_is_a_staged_download_read_over_loopback: \
                 no loopback socket"
            );
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("rgb.tif");
        carto_data::raster::test_rasters::write_rgb(&file);
        let bytes = std::fs::read(&file).unwrap();
        let server = carto_testkit::tiles::TileServer::start(move |path| {
            (path == "/cog?token=example").then(|| ("image/tiff", bytes.clone()))
        });
        let url = server.url("/cog?token=example");
        let mut s = Session::new("Remote");
        let args = json!({"url": url, "name": "COG"});
        let staged = s.invoke(InvokeRequest::new("data.raster_url.import", args.clone()));
        assert_eq!(staged.name(), "needs_approval", "{}", staged.to_json());
        assert!(s.list_layers().is_empty(), "nothing before approval");
        let (revision, result) =
            success(keyed(&mut s, "data.raster_url.import", args.clone(), "u1"));
        assert_eq!(revision, 1);
        assert_eq!(result["kind"], "raster");
        assert_eq!(result["name"], "COG");
        let id = result["id"].as_str().unwrap().to_string();
        assert_completed_job(&mut s, "data.raster_url.import", &id);
        // The retry reads nothing: it answers with the recorded layer after
        // the server has gone.
        drop(server);
        let (_, again) = success(keyed(&mut s, "data.raster_url.import", args.clone(), "u1"));
        assert_eq!(again["layer_id"], json!(id));
        assert_eq!(again["existing"], json!(true));
        assert_eq!(s.list_layers().len(), 1);
        assert_reads_every_argument(&mut s, "data.raster_url.import", args);
    }

    #[test]
    fn data_file_describe_matches_session() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Session::new("Files");
        let raster = dir.path().join("rgb.tif");
        carto_data::raster::test_rasters::write_rgb(&raster);
        let vector = places(dir.path());
        let text = dir.path().join("notes.txt");
        std::fs::write(&text, "neither").unwrap();
        assert_eq!(file_kind(&raster), crate::FileKind::Raster);
        let direct = json!({
            "kind": "raster",
            "raster": result_json(&raster_info(&raster).unwrap()).unwrap(),
            "vector": null,
        });
        assert_inspect_matches(
            &mut s,
            "data.file.describe",
            json!({"path": raster}),
            direct,
        );
        let info = carto_data::vector_info(&vector).unwrap();
        let direct =
            json!({"kind": "vector", "raster": null, "vector": result_json(&info).unwrap()});
        assert_eq!(direct["vector"]["layers"][0]["feature_count"], 3);
        assert_eq!(direct["vector"]["layers"][0]["crs"], "EPSG:4326");
        assert_inspect_matches(
            &mut s,
            "data.file.describe",
            json!({"path": vector}),
            direct,
        );
        assert_inspect_matches(
            &mut s,
            "data.file.describe",
            json!({"path": text}),
            json!({"kind": "unknown", "raster": null, "vector": null}),
        );
        assert_reads_every_argument(&mut s, "data.file.describe", json!({"path": vector}));
    }

    #[test]
    fn data_layer_describe_matches_session() {
        let (mut s, _dir, id) = places_session();
        let direct = result_json(&s.describe_layer(&id).unwrap()).unwrap();
        // The CRS comes from the GEOMETRY('EPSG:4326') column type.
        assert_eq!(direct["crs"], "EPSG:4326");
        assert_eq!(direct["row_count"], 3);
        assert_eq!(direct["table"], "places");
        assert!(direct["columns"][0]["data_type"].is_string());
        assert_inspect_matches(
            &mut s,
            "data.layer.describe",
            json!({"layer_id": id}),
            direct,
        );
        assert_reads_every_argument(&mut s, "data.layer.describe", json!({"layer_id": id}));
        let missing = "00000000-0000-4000-8000-000000000000";
        let outcome = call(&mut s, "data.layer.describe", json!({"layer_id": missing}));
        refused(&outcome, "/layer_id", "missing_target");
    }

    #[test]
    fn natural_earth_layers_describe_and_page_through_invoke_as_directly() {
        let Some(countries) = natural_earth("ne_110m_admin_0_countries.geojson") else {
            eprintln!(
                "skipped natural_earth_layers_describe_and_page_through_invoke_as_directly: \
                 run make fixtures"
            );
            return;
        };
        let mut s = Session::new("Natural Earth");
        let (_, layer) = success(call(
            &mut s,
            "data.vector.import",
            json!({"path": countries}),
        ));
        let id = layer["id"].as_str().unwrap().to_string();
        assert_eq!(s.take_change_events().len(), 1);
        let schema = s.describe_layer(&id).unwrap();
        assert_eq!(schema.crs, "EPSG:4326");
        assert_eq!(schema.row_count, 177);
        assert_inspect_matches(
            &mut s,
            "data.layer.describe",
            json!({"layer_id": id}),
            result_json(&schema).unwrap(),
        );
        let query = TableQuery {
            offset: 2,
            limit: 5,
            sort: Some(crate::SortSpec {
                column: "POP_EST".into(),
                descending: true,
            }),
            filter: Some("CONTINENT = 'Asia'".into()),
        };
        let direct = result_json(&s.query_table(&id, &query).unwrap()).unwrap();
        assert_eq!(direct["rows"].as_array().unwrap().len(), 5);
        assert_inspect_matches(
            &mut s,
            "table.page.query",
            json!({"layer_id": id, "limit": 5, "offset": 2, "sort": "POP_EST:desc",
                   "filter": "CONTINENT = 'Asia'"}),
            direct,
        );
        if let Some(places) = natural_earth("ne_110m_populated_places.geojson") {
            let (_, layer) = success(call(&mut s, "data.vector.import", json!({"path": places})));
            let id = layer["id"].as_str().unwrap();
            assert_eq!(s.describe_layer(id).unwrap().crs, "EPSG:4326");
            assert_eq!(s.list_layers().len(), 2);
        }
    }

    #[test]
    fn data_raster_layer_describe_matches_session() {
        let dir = tempfile::tempdir().unwrap();
        let raster = dir.path().join("rgb.tif");
        carto_data::raster::test_rasters::write_rgb(&raster);
        let mut s = Session::new("Raster");
        let id = s.import_raster(&raster, None).unwrap().id;
        s.take_change_events();
        let direct = result_json(&s.layer_raster_info(&id).unwrap()).unwrap();
        assert_eq!(direct["bands"], 3);
        assert_inspect_matches(
            &mut s,
            "data.raster_layer.describe",
            json!({"layer_id": id}),
            direct,
        );
        assert_reads_every_argument(
            &mut s,
            "data.raster_layer.describe",
            json!({"layer_id": id}),
        );
        // A vector layer is refused as a prerequisite, not a failure.
        let vector = s.import_vector(&places(dir.path()), None).unwrap().id;
        let outcome = call(
            &mut s,
            "data.raster_layer.describe",
            json!({"layer_id": vector}),
        );
        denied(&outcome, "prerequisite.raster_layer");
        let outcome = call(&mut s, "data.layer.describe", json!({"layer_id": id}));
        denied(&outcome, "prerequisite.vector_layer");
    }

    /// The field calculator through `invoke` is the direct call: the same
    /// column and values, one undo step, one `data` change event.
    #[test]
    fn data_column_add_matches_session_and_undoes() {
        let (mut s, _dir, id) = places_session();
        let (mut d, _ddir, did) = places_session();
        d.add_column(&did, "double pop", Some("DOUBLE"), "pop * 2")
            .unwrap();
        let args = json!({"layer_id": id, "name": "double pop", "data_type": "DOUBLE",
                          "expression": "pop * 2"});
        let (revision, result) = success(call(&mut s, "data.column.add", args.clone()));
        assert_eq!((revision, result), (2, json!({})));
        assert_eq!(
            s.describe_layer(&id).unwrap(),
            d.describe_layer(&did).unwrap()
        );
        let page = TableQuery::default();
        assert_eq!(
            s.query_table(&id, &page).unwrap(),
            d.query_table(&did, &page).unwrap()
        );
        let events = s.take_change_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].layers[0].facets, vec![ChangeFacet::Data]);
        assert_eq!(s.undo_label(), Some("Add column “double pop”"));
        s.undo().unwrap();
        assert!(!column_names(&s, &id).contains(&"double pop".to_string()));
        // An existing name fails and records nothing.
        let outcome = call(
            &mut s,
            "data.column.add",
            json!({"layer_id": id, "name": "pop", "expression": "1"}),
        );
        assert_eq!(outcome.name(), "failed", "{}", outcome.to_json());
        assert_reads_every_argument(&mut s, "data.column.add", args);
    }

    #[test]
    fn data_column_set_matches_session_and_undoes() {
        let (mut s, _dir, id) = places_session();
        let (mut d, _ddir, did) = places_session();
        d.set_column(&did, "pop", "coalesce(pop, 0) + key").unwrap();
        let args = json!({"layer_id": id, "name": "pop", "expression": "coalesce(pop, 0) + key"});
        let before = s.query_table(&id, &TableQuery::default()).unwrap();
        assert_eq!(success(call(&mut s, "data.column.set", args.clone())).0, 2);
        let after = s.query_table(&id, &TableQuery::default()).unwrap();
        assert_eq!(after, d.query_table(&did, &TableQuery::default()).unwrap());
        assert_ne!(after, before);
        assert_eq!(
            s.take_change_events()[0].layers[0].facets,
            vec![ChangeFacet::Data]
        );
        s.undo().unwrap();
        assert_eq!(s.query_table(&id, &TableQuery::default()).unwrap(), before);
        assert_reads_every_argument(&mut s, "data.column.set", args);
    }

    /// Dropping a column is a staged destructive edit (#322): nothing runs
    /// before the user approves; then it is the direct call, and undoes.
    #[test]
    fn data_column_remove_is_staged_and_matches_session() {
        let (mut s, _dir, id) = places_session();
        let (mut d, _ddir, did) = places_session();
        d.drop_column(&did, "pop").unwrap();
        let args = json!({"layer_id": id, "name": "pop"});
        let request = InvokeRequest::new("data.column.remove", args.clone());
        let Ok(crate::policy::Decision::NeedsApproval { reason_code, .. }) =
            s.policy_check(&request)
        else {
            panic!("not staged");
        };
        assert_eq!(reason_code, "policy.staged_destructive_edit");
        let staged = s.invoke(request);
        assert_eq!(staged.name(), "needs_approval", "{}", staged.to_json());
        assert!(column_names(&s, &id).contains(&"pop".to_string()));
        assert_eq!(
            success(call(&mut s, "data.column.remove", args.clone())).0,
            2
        );
        assert_eq!(
            s.describe_layer(&id).unwrap(),
            d.describe_layer(&did).unwrap()
        );
        assert_eq!(s.take_change_events().len(), 1);
        s.undo().unwrap();
        assert!(column_names(&s, &id).contains(&"pop".to_string()));
        assert_reads_every_argument(&mut s, "data.column.remove", args);
    }

    /// SQL that would run a second statement or read anything but the
    /// layer's table is refused by `one_select` (#322) before anything
    /// runs, as a `validation_error` at the SQL argument in its words.
    #[test]
    fn sql_escapes_are_refused_by_the_shared_guard() {
        let (mut s, _dir, id) = places_session();
        const MULTIPLE: &str = "Multiple statements provided";
        const READS: &str = "SQL can only read the layer's own tables: it reads";
        let expressions = [
            ("1); DROP TABLE places; SELECT (1", MULTIPLE),
            ("(SELECT count(*) FROM read_csv('/etc/passwd'))", READS),
            (
                "(SELECT count(*) FROM 'https://example.invalid/x.csv')",
                READS,
            ),
        ];
        let filters = [
            ("true); DROP TABLE places; SELECT (1", MULTIPLE),
            ("key IN (SELECT 1 FROM read_csv('/etc/passwd'))", READS),
            (
                "key IN (SELECT 1 FROM 'https://example.invalid/x.csv')",
                READS,
            ),
        ];
        let table = s.query_table(&id, &TableQuery::default()).unwrap();
        let revision = s.revision();
        for (sql, words) in expressions {
            for (operation, args) in [
                (
                    "data.column.add",
                    json!({"layer_id": id, "name": "x", "expression": sql}),
                ),
                (
                    "data.column.set",
                    json!({"layer_id": id, "name": "pop", "expression": sql}),
                ),
            ] {
                let outcome = call(&mut s, operation, args);
                let message = refused(&outcome, "/expression", "format");
                assert!(message.contains(words), "{operation} {sql}: {message}");
            }
            let (_, objection) = success(call(
                &mut s,
                "data.column.check",
                json!({"layer_id": id, "expression": sql}),
            ));
            assert!(
                objection.as_str().is_some_and(|o| o.contains(words)),
                "{sql}: {objection}"
            );
        }
        // A plain `1; DROP TABLE x` never gets as far as running either.
        let outcome = call(
            &mut s,
            "data.column.add",
            json!({"layer_id": id, "name": "x", "expression": "1; DROP TABLE x"}),
        );
        refused(&outcome, "/expression", "format");
        for (sql, words) in filters {
            let outcome = call(
                &mut s,
                "table.page.query",
                json!({"layer_id": id, "filter": sql}),
            );
            let message = refused(&outcome, "/filter", "format");
            assert!(message.contains(words), "{sql}: {message}");
            let (_, objection) = success(call(
                &mut s,
                "table.filter.check",
                json!({"layer_id": id, "filter": sql}),
            ));
            assert!(
                objection.as_str().is_some_and(|o| o.contains(words)),
                "{sql}: {objection}"
            );
        }
        assert_eq!(s.revision(), revision, "nothing was committed");
        assert!(s.take_change_events().is_empty());
        assert_eq!(s.query_table(&id, &TableQuery::default()).unwrap(), table);
    }

    #[test]
    fn data_column_check_matches_session() {
        let (mut s, _dir, id) = places_session();
        assert_inspect_matches(
            &mut s,
            "data.column.check",
            json!({"layer_id": id, "expression": "pop / 2"}),
            json!(null),
        );
        let direct = s.check_column_expr(&id, "nope + 1").unwrap().unwrap();
        assert_inspect_matches(
            &mut s,
            "data.column.check",
            json!({"layer_id": id, "expression": "nope + 1"}),
            json!(direct),
        );
        assert_reads_every_argument(
            &mut s,
            "data.column.check",
            json!({"layer_id": id, "expression": "pop"}),
        );
    }

    #[test]
    fn table_filter_check_matches_session() {
        let (mut s, _dir, id) = places_session();
        assert_inspect_matches(
            &mut s,
            "table.filter.check",
            json!({"layer_id": id, "filter": "pop > 10"}),
            json!(null),
        );
        let direct = s.check_table_filter(&id, "nope > 1").unwrap().unwrap();
        assert_inspect_matches(
            &mut s,
            "table.filter.check",
            json!({"layer_id": id, "filter": "nope > 1"}),
            json!(direct),
        );
        assert_reads_every_argument(
            &mut s,
            "table.filter.check",
            json!({"layer_id": id, "filter": "pop > 1"}),
        );
    }

    /// The bounded read handed off from #43: 20 rows by default, 1 to 1000
    /// at most, typed cells as plain JSON scalars.
    #[test]
    fn table_page_query_matches_session_and_bounds_pages() {
        let (mut s, _dir, id) = places_session();
        let default = TableQuery {
            limit: 20,
            ..TableQuery::default()
        };
        let direct = result_json(&s.query_table(&id, &default).unwrap()).unwrap();
        assert_eq!(direct["total"], 3);
        assert_eq!(direct["rows"][0]["feature_id"], 0);
        assert_eq!(direct["rows"][2]["cells"], json!([3, "C", null]));
        assert_eq!(
            direct["columns"][0],
            json!({"name": "key", "data_type": "INTEGER"})
        );
        assert_inspect_matches(&mut s, "table.page.query", json!({"layer_id": id}), direct);
        let query = TableQuery {
            offset: 1,
            limit: 1,
            sort: Some(crate::SortSpec {
                column: "pop".into(),
                descending: true,
            }),
            filter: Some("key < 3".into()),
        };
        let direct = result_json(&s.query_table(&id, &query).unwrap()).unwrap();
        assert_eq!(direct["rows"][0]["cells"][1], "A");
        let args = json!({"layer_id": id, "limit": 1, "offset": 1, "sort": "pop:desc",
                          "filter": "key < 3"});
        assert_inspect_matches(&mut s, "table.page.query", args.clone(), direct);
        assert_reads_every_argument(&mut s, "table.page.query", args);
        for limit in [0, 1001] {
            let outcome = call(
                &mut s,
                "table.page.query",
                json!({"layer_id": id, "limit": limit}),
            );
            refused(&outcome, "/limit", "range");
        }
        let checks = [
            (json!({"offset": -1}), "/offset", "range"),
            (json!({"sort": "nope"}), "/sort", "enum"),
            (json!({"sort": "geom"}), "/sort", "enum"),
            (json!({"sort": ":desc"}), "/sort", "format"),
            (json!({"rows": 5}), "/rows", "unknown_field"),
        ];
        for (extra, path, code) in checks {
            let mut args = extra;
            args["layer_id"] = json!(id);
            let outcome = call(&mut s, "table.page.query", args);
            refused(&outcome, path, code);
        }
        let nan = InvokeRequest::from_json(
            "table.page.query",
            &format!(r#"{{"layer_id": "{id}", "limit": NaN}}"#),
            None,
        );
        match nan {
            Err(outcome) => assert_eq!(outcome.name(), "validation_error"),
            Ok(request) => assert_eq!(s.invoke(request).name(), "validation_error"),
        }
    }

    #[test]
    fn data_join_file_describe_matches_session() {
        let (mut s, dir, _) = places_session();
        let file = csv(dir.path());
        let direct = result_json(&s.table_columns(&file).unwrap()).unwrap();
        assert_eq!(direct[1], json!({"name": "hdi", "data_type": "DOUBLE"}));
        assert_inspect_matches(
            &mut s,
            "data.join_file.describe",
            json!({"path": file}),
            direct,
        );
        assert_reads_every_argument(&mut s, "data.join_file.describe", json!({"path": file}));
    }

    fn sheet_mapping(s: &Session, path: &Path) -> crate::local::SheetMapping {
        let inspected = s.inspect_local(path).unwrap();
        serde_json::from_value(json!({"key":"key","other_key":"code","prefix":"ws_","selection":{
            "version":1,"digest":inspected.digest,
            "layers":[{"index":0,"fields":[{"name":"code","policy":"text"},{"name":"hdi","policy":"real"}],"sheet":inspected.sheet.unwrap().options,"accept_warnings":true}]
        }})).unwrap()
    }

    #[test]
    fn sheet_review_through_registry() {
        let (mut s, dir, id) = places_session();
        let path = csv(dir.path());
        let mapping = sheet_mapping(&s, &path);
        let review = s
            .review_sheet_join(&id, &path, Some(mapping.clone()), &Default::default())
            .unwrap();
        assert_eq!(review.diagnostics.matched, 2);
        let args = json!({"layer_id":id,"path":path,"mapping":mapping});
        assert_inspect_matches(&mut s, "data.sheet.preview", args.clone(), json!(review));
        assert_reads_every_argument(&mut s, "data.sheet.preview", args);
        let apply = json!({"layer_id":id,"path":path,"report":review});
        assert_eq!(
            success(call(&mut s, "data.sheet.apply", apply.clone())).1,
            json!(true)
        );
        assert_reads_every_argument(&mut s, "data.sheet.apply", apply);
        assert_eq!(s.revision(), 2);
        let detach = json!({"layer_id":id,"expected_revision":s.revision()});
        assert_eq!(
            success(call(&mut s, "data.sheet.remove_binding", detach)).1,
            json!(true)
        );
        assert!(s.workbook_link(&id).unwrap().is_none());
        s.undo().unwrap();
        assert!(s.workbook_link(&id).unwrap().is_some());
        let restored = json!({"layer_id":id,"expected_revision":s.revision()});
        assert_reads_every_argument(&mut s, "data.sheet.remove_binding", restored);
    }

    #[test]
    fn staged_sheet_join_rejects_cancel_and_stale_publication() {
        let (mut s, dir, id) = places_session();
        let path = csv(dir.path());
        let mapping = sheet_mapping(&s, &path);
        let stop = crate::local::LocalStop::default();
        let review = s
            .review_sheet_join(&id, &path, Some(mapping), &stop)
            .unwrap();
        let original = s.describe_layer(&id).unwrap().columns;
        let version = s.vector_import_version();
        let prepare = |stop: &crate::local::LocalStop| {
            let capture = s.capture_sheet_join(&id).unwrap();
            std::thread::scope(|scope| {
                scope
                    .spawn(|| capture.prepare(&path, &review, stop))
                    .join()
                    .unwrap()
                    .unwrap()
            })
        };
        // Both candidates have already run the SQL. Neither has published.
        let cancelled = prepare(&stop);
        let stale = prepare(&Default::default());
        assert_eq!(s.describe_layer(&id).unwrap().columns, original);
        stop.cancel();
        assert!(s.publish_sheet_join(cancelled).is_err());
        assert_eq!(s.revision(), review.revision);
        assert_eq!(s.vector_import_version(), version);
        s.rename_layer(&id, "Renamed during preparation").unwrap();
        let changed = s.revision();
        assert!(s.publish_sheet_join(stale).is_err());
        assert_eq!(s.revision(), changed);
        assert_eq!(s.vector_import_version(), version);
        assert_eq!(s.describe_layer(&id).unwrap().columns, original);
        assert!(
            s.review_sheet_join(&id, &path, None, &Default::default())
                .is_err()
        );
    }

    #[test]
    fn refresh_preserves_mapping_and_guards_edits() {
        let (mut s, dir, id) = places_session();
        let path = csv(dir.path());
        let mapping = sheet_mapping(&s, &path);
        let stop = crate::local::LocalStop::default();
        let initial = s
            .review_sheet_join(&id, &path, Some(mapping.clone()), &stop)
            .unwrap();
        std::fs::write(&path, "code,hdi\n1,0.7\n01,0.9\n").unwrap();
        assert!(s.apply_sheet_join(&id, &path, &initial).is_err());
        let duplicate = sheet_mapping(&s, &path);
        let review = s
            .review_sheet_join(&id, &path, Some(duplicate), &stop)
            .unwrap();
        assert_eq!(review.diagnostics.duplicate_sheet, 1);
        assert!(s.apply_sheet_join(&id, &path, &review).is_err());
        assert_eq!(s.revision(), 1);
        csv(dir.path());
        s.apply_sheet_join(&id, &path, &initial).unwrap();
        s.undo().unwrap();
        assert!(s.review_sheet_join(&id, &path, None, &stop).is_err());
        s.redo().unwrap();
        let pkg = dir.path().join("review.bcarto");
        s.save_package(&pkg).unwrap();
        drop(s);
        let mut s = Session::open_package(&pkg).unwrap();
        std::fs::write(&path, "code,hdi\n1,1\n2,2\n").unwrap();
        let refresh = s.review_sheet_join(&id, &path, None, &stop).unwrap();
        assert_eq!(refresh.diagnostics.added_keys, 1);
        assert_eq!(refresh.diagnostics.removed_keys, 1);
        assert!(refresh.changed_types.contains(&"hdi".to_string()));
        assert_eq!(refresh.mapping.selection.layers, mapping.selection.layers);
        s.apply_sheet_join(&id, &path, &refresh).unwrap();
        s.undo().unwrap();
        s.redo().unwrap();
        s.set_column(&id, "ws_hdi", "33").unwrap();
        let changed = s.review_sheet_join(&id, &path, None, &stop).unwrap();
        assert!(changed.diagnostics.edited_rows > 0);
        assert!(s.apply_sheet_join(&id, &path, &changed).is_err());
        stop.cancel();
        assert!(s.review_sheet_join(&id, &path, None, &stop).is_err());
    }

    #[test]
    fn data_join_apply_matches_session_and_undoes() {
        let (mut s, dir, id) = places_session();
        let (mut d, _ddir, did) = places_session();
        let file = csv(dir.path());
        let columns = vec!["hdi".to_string()];
        let summary = d
            .join_table(&did, &file, "key", "code", Some(&columns), Some("j_"))
            .unwrap();
        let args = json!({"layer_id": id, "path": file, "key": "key", "other_key": "code",
                          "columns": ["hdi"], "prefix": "j_"});
        let (revision, result) = success(call(&mut s, "data.join.apply", args));
        assert_eq!(revision, 2);
        assert_eq!(result, result_json(&summary).unwrap());
        assert_eq!(
            result,
            json!({"matched": 2, "unmatched_layer_rows": 1, "unmatched_other_rows": 0,
                   "unconvertible_keys": 0})
        );
        assert_eq!(
            s.describe_layer(&id).unwrap(),
            d.describe_layer(&did).unwrap()
        );
        let page = TableQuery::default();
        assert_eq!(
            s.query_table(&id, &page).unwrap(),
            d.query_table(&did, &page).unwrap()
        );
        let events = s.take_change_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].layers[0].facets, vec![ChangeFacet::Data]);
        s.undo().unwrap();
        assert!(!column_names(&s, &id).contains(&"j_hdi".to_string()));
        s.redo().unwrap();
        assert!(column_names(&s, &id).contains(&"j_hdi".to_string()));
        assert_reads_every_argument(
            &mut s,
            "data.join.apply",
            json!({"layer_id": id, "path": file, "key": "key", "other_key": "code",
                   "columns": ["rank"], "prefix": "k_"}),
        );
    }

    /// Locked layers are refused as `denied prerequisite.unlocked` by every
    /// edit, before their SQL is looked at; nothing is committed.
    #[test]
    fn data_edits_refuse_locked_layers() {
        let (mut s, dir, id) = places_session();
        let file = csv(dir.path());
        assert!(s.set_layer_locked(&id, true).unwrap());
        s.take_change_events();
        let revision = s.revision();
        for (operation, args) in [
            (
                "data.column.add",
                json!({"layer_id": id, "name": "x", "expression": "1"}),
            ),
            (
                "data.column.add",
                json!({"layer_id": id, "name": "x", "expression": "nope"}),
            ),
            (
                "data.column.set",
                json!({"layer_id": id, "name": "pop", "expression": "1"}),
            ),
            ("data.column.remove", json!({"layer_id": id, "name": "pop"})),
            (
                "data.join.apply",
                json!({"layer_id": id, "path": file, "key": "key", "other_key": "code"}),
            ),
        ] {
            let outcome = call(&mut s, operation, args);
            denied(&outcome, "prerequisite.unlocked");
        }
        assert_eq!(s.revision(), revision);
        assert!(s.take_change_events().is_empty());
        // Reading a locked layer is fine.
        let outcome = call(&mut s, "table.page.query", json!({"layer_id": id}));
        assert_eq!(outcome.name(), "success");
        // A raster layer is no table.
        let raster = dir.path().join("rgb.tif");
        carto_data::raster::test_rasters::write_rgb(&raster);
        let raster = s.import_raster(&raster, None).unwrap().id;
        let outcome = call(
            &mut s,
            "data.column.add",
            json!({"layer_id": raster, "name": "x", "expression": "1"}),
        );
        denied(&outcome, "prerequisite.vector_layer");
        let outcome = call(&mut s, "table.page.query", json!({"layer_id": raster}));
        denied(&outcome, "prerequisite.vector_layer");
    }

    #[test]
    fn data_database_import_and_query_match_carto_import_and_sql() {
        let dir = tempfile::tempdir().unwrap();
        let file = places(dir.path());
        let database = dir.path().join("standalone.duckdb");
        let mut s = Session::new("Tooling");
        let args = json!({"path": file, "database": database});
        let staged = s.invoke(InvokeRequest::new("data.database.import", args.clone()));
        assert_eq!(staged.name(), "needs_approval", "{}", staged.to_json());
        assert!(!database.exists(), "nothing before approval");
        let (revision, result) = success(call(&mut s, "data.database.import", args));
        assert_eq!(revision, 0, "a file, not the document");
        assert_eq!(result["table"], "places");
        assert_eq!(result["rows"], 3);
        assert_eq!(result["geometry_column"], "geom");
        assert_eq!(result["rollback_scope"], "document-only");
        assert_eq!(result["import_diagnostics"]["geometry"]["retained_rows"], 3);
        assert_eq!(result["import_diagnostics"]["applied_crs"], Value::Null);
        let query = "SELECT key, name FROM places ORDER BY key";
        let direct: Vec<Value> = {
            let db = carto_data::Database::open(&database).unwrap();
            db.query_json(query)
                .unwrap()
                .iter()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect()
        };
        assert_eq!(direct[0], json!({"key": 1, "name": "A"}));
        assert_inspect_matches(
            &mut s,
            "data.database.query",
            json!({"database": database, "query": query}),
            result_json(&crate::query_database(&database, query).unwrap()).unwrap(),
        );
        for (sql, words) in [
            (
                "SELECT 1) q; DROP TABLE places; SELECT * FROM (SELECT 1",
                // The bounded carrier has another outer subquery, so this
                // escape is malformed before statement counting. It must
                // remain a trusted parser input refusal, never execute.
                "Parser Error:",
            ),
            ("SELECT 1; DROP TABLE places", ""),
            (
                "SELECT * FROM read_csv('/etc/passwd')",
                "SQL can only read the layer's own tables: it reads",
            ),
            (
                "SELECT * FROM 'https://example.invalid/x.csv'",
                "SQL can only read the layer's own tables: it reads",
            ),
            ("DROP TABLE places", ""),
        ] {
            let outcome = call(
                &mut s,
                "data.database.query",
                json!({"database": database, "query": sql}),
            );
            let message = refused(&outcome, "/query", "format");
            assert!(message.contains(words), "{sql}: {message}");
        }
        let (_, rows) = success(call(
            &mut s,
            "data.database.query",
            json!({"database": database, "query": "SELECT count(*) AS n FROM places"}),
        ));
        assert_eq!(rows["rows"], json!([{"n": 3}]), "the table is intact");
        assert_eq!(rows["truncated"], false);
        let missing = dir.path().join("missing.duckdb");
        let outcome = call(
            &mut s,
            "data.database.query",
            json!({"database": missing, "query": "SELECT 1"}),
        );
        assert_eq!(outcome.name(), "failed");
        assert!(!missing.exists(), "an inspection makes no file");
        assert_reads_every_argument(
            &mut s,
            "data.database.import",
            json!({"path": file, "database": dir.path().join("other.duckdb"), "table": "pts"}),
        );
        assert_reads_every_argument(
            &mut s,
            "data.database.query",
            json!({"database": database, "query": "SELECT 1"}),
        );
    }

    #[test]
    fn asset_rows_match_session() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("marker.svg");
        std::fs::write(
            &marker,
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="4"/>"#,
        )
        .unwrap();
        let mut s = Session::new("Assets");
        let mut d = Session::new("Direct");
        let args = json!({"path": marker});
        let staged = s.invoke(InvokeRequest::new("asset.file.import", args.clone()));
        assert_eq!(staged.name(), "needs_approval");
        assert_eq!(
            success(call(&mut s, "asset.file.import", args.clone())).1,
            json!("marker.svg")
        );
        assert_eq!(d.import_asset(&marker).unwrap(), "marker.svg");
        assert_eq!(
            success(call(&mut s, "asset.file.import", args.clone())).1,
            json!(d.import_asset(&marker).unwrap())
        );
        assert_eq!(s.list_assets(), d.list_assets());
        let direct = result_json(&s.list_assets()).unwrap();
        let names: Vec<&str> = direct
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|a| a["name"].as_str())
            .collect();
        assert_eq!(names.len(), 2);
        assert!(names.contains(&"marker.svg") && names.contains(&"marker-2.svg"));
        assert!(direct[0]["bytes"].is_u64() && direct[0]["kind"].is_string());
        assert_inspect_matches(&mut s, "asset.file.list", json!({}), direct);
        assert_reads_every_argument(&mut s, "asset.file.list", json!({}));
        assert_reads_every_argument(&mut s, "asset.file.import", args);
    }

    /// A `path` argument names a local file: a URL or a GDAL network path
    /// would reach the network without `policy.download`, so it is refused
    /// at its argument before anything is read.
    #[test]
    fn path_arguments_refuse_remote_locations() {
        let (mut s, dir, id) = places_session();
        let local = dir.path().join("places.geojson");
        let revision = s.revision();
        let remote = [
            "https://example.invalid/x.geojson",
            "s3://bucket/x.csv",
            "/vsicurl/https://example.invalid/x.tif",
            "/vsizip//vsicurl/http://example.invalid/x.zip",
            "/vsis3/bucket/x.tif",
            "PG:host=example.invalid dbname=gis",
            "MySQL:gis,host=example.invalid",
            "OCI:user/pass@example.invalid",
            "WFS:https://example.invalid/wfs",
        ];
        for location in remote {
            for (operation, args, path) in [
                ("data.file.import", json!({"path": location}), "/path"),
                ("data.vector.import", json!({"path": location}), "/path"),
                ("data.raster.import", json!({"path": location}), "/path"),
                ("data.file.describe", json!({"path": location}), "/path"),
                (
                    "data.join_file.describe",
                    json!({"path": location}),
                    "/path",
                ),
                (
                    "data.join.apply",
                    json!({"layer_id": id, "path": location, "key": "key", "other_key": "code"}),
                    "/path",
                ),
                (
                    "data.database.import",
                    json!({"path": location, "database": dir.path().join("x.duckdb")}),
                    "/path",
                ),
                (
                    "data.database.import",
                    json!({"path": local, "database": location}),
                    "/database",
                ),
                (
                    "data.database.query",
                    json!({"database": location, "query": "SELECT 1"}),
                    "/database",
                ),
                ("asset.file.import", json!({"path": location}), "/path"),
                (
                    "tile.pmtiles.describe",
                    json!({"path_or_url": location}),
                    "/path_or_url",
                ),
            ] {
                let outcome = call(&mut s, operation, args);
                let message = refused(&outcome, path, "format");
                assert!(
                    message.contains("not a local path"),
                    "{operation}: {message}"
                );
            }
        }
        assert_eq!(s.revision(), revision);
        assert_eq!(s.list_layers().len(), 1);
        assert!(s.list_assets().is_empty());
        assert!(!dir.path().join("x.duckdb").exists());
        // A local GDAL wrapper is still a local path.
        let outcome = call(
            &mut s,
            "data.file.describe",
            json!({"path": "/vsizip/missing.zip/x.shp"}),
        );
        assert_eq!(outcome.name(), "success", "{}", outcome.to_json());
    }
}
