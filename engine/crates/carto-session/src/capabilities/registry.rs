//! The registry (#43, ADR 0012): what `Session::invoke` dispatches to.
//!
//! The manifest ([`super::manifest`]) says what each operation is; this
//! module adds what an agent needs to call one: a draft 2020-12 JSON Schema
//! of each row's arguments ([`argument_schema`]), validation against it
//! ([`validate_arguments`], every problem with a JSON pointer and a code),
//! and the table of handlers ([`handlers`]) for the rows that are
//! `implemented`. Model schema generation (#502), dispatch and policy
//! (#322) stay separate: Swift derives its tools from [`argument_schema`],
//! [`crate::Session::invoke`] validates, gates and dispatches, and a handler
//! only adapts typed arguments to one `Session` call.
//!
//! # Adding an operation
//!
//! A feature is callable by the agent once it has, in one PR:
//!
//! 1. a manifest row in `capabilities/<domain>.rs` with its arguments, units,
//!    effect, prerequisites and bindings;
//! 2. a handler in `capabilities/adapters/<domain>.rs`, listed in that file's
//!    `pub(super) const HANDLERS: &[(&str, Handler)]` and that list appended
//!    to [`adapters::LISTS`](super::adapters) (a new domain file is one more
//!    line there);
//! 3. conformance tests registered through `capabilities::conformance`
//!    (`assert_inspect_matches` for an inspection, `assert_reads_every_argument`
//!    for every row, and an undo check for an edit), named in the row's
//!    `tests`;
//! 4. the row flipped to `Availability::Implemented`.
//!
//! `implemented_rows_have_handlers_and_handlers_have_rows` fails when a row
//! is implemented without a handler or a handler exists for a row that is
//! not; `cited_tests_and_schemas_exist` fails when a cited test does not
//! exist. A row that is not `implemented` is never dispatched, whatever
//! handlers exist: `invoke` reports it `unavailable` with its state.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, OnceLock};

use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use super::{Availability, Capability, Parameter, Unit, ValueType};
use crate::invoke::{Outcome, ValidationProblem};
use crate::{Session, SessionError};

/// One operation's adapter: typed arguments in, a result or an outcome
/// out. Arguments are already validated against the row's schema.
pub type Handler = fn(&mut Session, &mut Arguments) -> Result<Reply, SessionError>;

/// What a handler returns.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// A result, reported as `success` (or as `unchanged` for an action row
    /// that left the revision where it was).
    Value { result: Value, summary: String },
    /// An outcome other than success, as is (`needs_input`, `job_started`,
    /// a dispatched row's outcome).
    Outcome(Outcome),
    /// Same wire with retained native output ownership through host serialization.
    Transport(crate::InvokeTransport),
}

impl Reply {
    pub fn value(result: impl Into<Value>, summary: impl Into<String>) -> Reply {
        Reply::Value {
            result: result.into(),
            summary: summary.into(),
        }
    }
}

pub(crate) fn decode_outcome(arguments: &mut Arguments, error: SessionError) -> Outcome {
    match arguments.take_decode_problem() {
        Some(problem) => Outcome::validation(vec![problem]),
        None => Outcome::Failed {
            message: error.to_string(),
        },
    }
}

/// A row source: production uses the manifest, the registry's own tests
/// add the fake rows of `fake.rs` (which never reach the manifest).
#[derive(Clone, Copy)]
pub(crate) struct Registry {
    pub(crate) row: fn(&str) -> Option<&'static Capability>,
}

impl Registry {
    pub(crate) const PRODUCTION: Registry = Registry { row: super::find };

    #[cfg(test)]
    pub(crate) fn with_fakes() -> Registry {
        Registry {
            row: |id| super::fake::find(id).or_else(|| super::find(id)),
        }
    }
}

/// A row's validated arguments, read by name through typed getters. Every
/// name read is recorded (given or not), so that conformance can find a
/// declared argument a handler never reads.
pub struct Arguments {
    values: Map<String, Value>,
    read: BTreeSet<String>,
    /// The first given argument that did not decode as the handler asked
    /// (`dispatch` reports it as a `validation_error`).
    decode_problem: Option<ValidationProblem>,
    idempotency_key: Option<String>,
    approval_id: Option<String>,
    pub(crate) registry: Registry,
}

impl std::fmt::Debug for Arguments {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Arguments")
            .field("values", &self.values)
            .field("read", &self.read)
            .finish()
    }
}

/// A declared argument a handler requires but its row makes optional: a
/// handler and its row disagree, which is a bug, not the caller's error.
fn mismatch(name: &str, e: impl std::fmt::Display) -> SessionError {
    SessionError::Other(format!("argument {name}: {e}"))
}

impl Arguments {
    pub(crate) fn new(values: Map<String, Value>, registry: Registry) -> Arguments {
        Arguments {
            values,
            read: BTreeSet::new(),
            decode_problem: None,
            idempotency_key: None,
            approval_id: None,
            registry,
        }
    }

    /// An optional argument, decoded; `None` when it was not given.
    ///
    /// A given value the schema accepted but the handler's type cannot hold
    /// (`-1` or `1e30` for a `u64`, a `u8` above 255) is the caller's
    /// problem: the call ends in a `validation_error` at `/<name>` (`range`
    /// for a number, `type` otherwise), not in `failed`.
    pub fn opt<T: DeserializeOwned>(&mut self, name: &str) -> Result<Option<T>, SessionError> {
        self.read.insert(name.to_string());
        match self.values.get(name) {
            None => Ok(None),
            Some(v) => serde_json::from_value(v.clone()).map(Some).map_err(|e| {
                let code = if v.is_number() { "range" } else { "type" };
                let message = format!("{v} is not accepted here: {e}");
                self.decode_problem.get_or_insert_with(|| {
                    problem(format!("/{}", pointer_segment(name)), code, message)
                });
                SessionError::Other(format!("argument {name}: {e}"))
            }),
        }
    }

    /// Refuse given argument `name` as the caller's problem: the call ends
    /// in a `validation_error` at `/<name>` with `code`, as a value that
    /// did not decode does.
    pub(crate) fn refuse(&mut self, name: &str, code: &str, message: String) -> SessionError {
        let error = SessionError::Other(format!("argument {name}: {message}"));
        self.decode_problem
            .get_or_insert_with(|| problem(format!("/{}", pointer_segment(name)), code, message));
        error
    }

    /// Set argument `name` to `value`, as if the caller had sent it: a
    /// change-set step pins what it resolved at `begin` (#505), so that its
    /// record shows it and its commit runs on exactly that.
    pub(crate) fn pin(&mut self, name: &str, value: Value) {
        self.values.insert(name.to_string(), value);
    }

    /// The problem of the first given argument that did not decode.
    pub(crate) fn take_decode_problem(&mut self) -> Option<ValidationProblem> {
        self.decode_problem.take()
    }

    /// The caller's retry key ([`InvokeRequest::idempotency_key`](crate::InvokeRequest::idempotency_key)), for a
    /// row that starts a #497 job (`JobRequest.idempotency_key`); rows that
    /// start no job ignore it.
    pub fn idempotency_key(&self) -> Option<&str> {
        self.idempotency_key.as_deref()
    }

    pub(crate) fn set_idempotency_key(&mut self, key: Option<String>) {
        self.idempotency_key = key;
    }

    /// The approval the caller presented ([`InvokeRequest::approval_id`](crate::InvokeRequest::approval_id)),
    /// which `invoke`'s policy gate has already checked; a row that
    /// dispatches another (`capability.registry.run`) passes it on.
    pub fn approval_id(&self) -> Option<&str> {
        self.approval_id.as_deref()
    }

    pub(crate) fn set_approval_id(&mut self, id: Option<String>) {
        self.approval_id = id;
    }

    /// A required argument, decoded.
    pub fn get<T: DeserializeOwned>(&mut self, name: &str) -> Result<T, SessionError> {
        self.opt(name)?
            .ok_or_else(|| mismatch(name, "required but not given"))
    }

    pub fn str(&mut self, name: &str) -> Result<String, SessionError> {
        self.get(name)
    }
    pub fn opt_str(&mut self, name: &str) -> Result<Option<String>, SessionError> {
        self.opt(name)
    }
    pub fn u64(&mut self, name: &str) -> Result<u64, SessionError> {
        self.get(name)
    }
    pub fn opt_u64(&mut self, name: &str) -> Result<Option<u64>, SessionError> {
        self.opt(name)
    }
    pub fn f64(&mut self, name: &str) -> Result<f64, SessionError> {
        self.get(name)
    }
    pub fn opt_f64(&mut self, name: &str) -> Result<Option<f64>, SessionError> {
        self.opt(name)
    }
    pub fn bool(&mut self, name: &str) -> Result<bool, SessionError> {
        self.get(name)
    }
    pub fn opt_bool(&mut self, name: &str) -> Result<Option<bool>, SessionError> {
        self.opt(name)
    }
    /// A layer id (a UUID string, as the schema's pattern checked).
    pub fn layer_id(&mut self, name: &str) -> Result<String, SessionError> {
        self.get(name)
    }
    pub fn opt_layer_id(&mut self, name: &str) -> Result<Option<String>, SessionError> {
        self.opt(name)
    }
    /// A required `path` argument naming a local file (#505). A URL
    /// (`https://…`, `s3://…`), a GDAL network path (`/vsicurl/…`) or a
    /// GDAL/OGR connection string (`PG:…`) is refused at `/<name>`
    /// (`format`): GDAL and DuckDB would read it over
    /// the network, which only rows with the `network` prerequisite do,
    /// behind `policy.download` (#322).
    pub fn local_path(&mut self, name: &str) -> Result<String, SessionError> {
        let path: String = self.get(name)?;
        // Anywhere in the path, so that a local wrapper (`/vsizip/`) around a
        // remote one is refused too.
        const LOCAL_VSI: &[&str] = &[
            "zip", "tar", "gzip", "7z", "rar", "mem", "subfile", "sparse",
        ];
        let network_vsi = path.match_indices("/vsi").any(|(i, _)| {
            let rest = &path[i + 4..];
            !LOCAL_VSI.iter().any(|local| rest.starts_with(local))
        });
        // A GDAL/OGR connection string (`PG:host=…`, `MySQL:…`, `OCI:…`,
        // `WFS:…`) names a server without `://`: any value that opens with
        // `<identifier>:` is one, a one-letter drive (`C:`) excepted. A
        // relative file name with a colon is refused with them; `./a:b`
        // names it.
        let connection = path.split_once(':').is_some_and(|(prefix, _)| {
            prefix.len() > 1
                && prefix.starts_with(|c: char| c.is_ascii_alphabetic())
                && prefix
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
        });
        if path.contains("://") || network_vsi || connection {
            return Err(self.refuse(
                name,
                "format",
                format!(
                    "{path:?} is not a local path; remote sources are added by \
                     data.raster_url.import, tile.pmtiles.import, tile.xyz.add or tile.mvt.add, \
                     which ask before reaching the network"
                ),
            ));
        }
        Ok(path)
    }

    /// An argument as JSON, undecoded.
    pub fn json(&mut self, name: &str) -> Option<Value> {
        self.read.insert(name.to_string());
        self.values.get(name).cloned()
    }

    /// Every name a getter was asked for, sorted.
    pub fn names_read(&self) -> impl Iterator<Item = &str> {
        self.read.iter().map(String::as_str)
    }

    /// The arguments as given.
    pub fn values(&self) -> &Map<String, Value> {
        &self.values
    }
}

/// A result as the model reads it: serialized through JSON text, so that
/// an `f32` such as an opacity of 0.6 is `0.6`, not its `f64` widening
/// `0.6000000238418579`.
pub fn result_json<T: serde::Serialize>(value: &T) -> Result<Value, SessionError> {
    Ok(serde_json::from_str(&serde_json::to_string(value)?)?)
}

/// Sorts `lists` into one table by id, refusing an id listed twice: two
/// handlers for one id could otherwise send a call to the wrong one.
pub(crate) fn build_table(
    lists: &[&'static [(&'static str, Handler)]],
) -> Result<Vec<(&'static str, Handler)>, String> {
    let mut table: Vec<(&'static str, Handler)> = lists.concat();
    table.sort_by(|a, b| a.0.cmp(b.0));
    let repeated: Vec<&str> = table
        .windows(2)
        .filter(|w| w[0].0 == w[1].0)
        .map(|w| w[0].0)
        .collect();
    if repeated.is_empty() {
        Ok(table)
    } else {
        Err(format!("handler ids repeated: {repeated:?}"))
    }
}

/// Every handler, sorted by id.
pub fn handlers() -> &'static [(&'static str, Handler)] {
    static TABLE: OnceLock<Vec<(&'static str, Handler)>> = OnceLock::new();
    TABLE.get_or_init(|| {
        #[cfg(not(test))]
        let lists = super::adapters::LISTS;
        #[cfg(test)]
        let lists = &[super::adapters::LISTS, &[super::fake::HANDLERS]].concat();
        build_table(lists).unwrap_or_else(|e| panic!("{e}"))
    })
}

/// The handler of operation `id`.
pub fn handler(id: &str) -> Option<Handler> {
    let table = handlers();
    table
        .binary_search_by(|(h, _)| (*h).cmp(id))
        .ok()
        .map(|i| table[i].1)
}

/// `^#rrggbb(aa)?$`.
pub const COLOR_PATTERN: &str = "^#[0-9a-fA-F]{6}([0-9a-fA-F]{2})?$";
/// A UUID, as layer ids are.
pub const UUID_PATTERN: &str =
    "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$";
/// URLs and URL templates are `http(s)://`; `format: uri` is an annotation
/// only, since a template's `{z}` is not valid in a URI.
pub const URL_PATTERN: &str = "^https?://";

fn unit_name(unit: Unit) -> String {
    serde_json::to_value(unit)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

/// The schema files a `ValueType::Json` may name, as generated.
fn schema_file(file: &str) -> Option<Value> {
    use carto_core::schema;
    let generated = match file {
        "project.schema.json" => schema::project(),
        "measurement.schema.json" => schema::measurement(),
        "thematic.schema.json" => schema::thematic(),
        "editable.schema.json" => schema::editable(),
        "coverage.schema.json" => schema::coverage(),
        "style.schema.json" => schema::style(),
        "preset.schema.json" => schema::preset(),
        "terrain.schema.json" => schema::terrain(),
        "terrain-preset.schema.json" => schema::terrain_preset(),
        "eval-task.schema.json" => schema::eval_task(),
        "eval-fixture.schema.json" => schema::eval_fixture(),
        "capabilities.schema.json" => {
            return serde_json::from_str(&super::schema_file_contents()).ok();
        }
        "context.schema.json" => {
            return serde_json::from_str(&super::context_schema_file_contents()).ok();
        }
        "label-visual.schema.json" => {
            return serde_json::from_str(&crate::label_visual::schema_file_contents()).ok();
        }
        "proposal.schema.json" => {
            return serde_json::from_str(&crate::proposal::schema_file_contents()).ok();
        }
        "changeset.schema.json" => {
            return serde_json::from_str(&super::changeset_schema_file_contents()).ok();
        }
        "output.schema.json" => {
            return serde_json::from_str(&super::adapters::output::schema_file_contents()).ok();
        }
        "render-preview.schema.json" => {
            return serde_json::from_str(&crate::map_export::preview_schema_file_contents()).ok();
        }
        "style-patch.schema.json" => {
            return serde_json::from_str(&crate::style_patch::schema_file_contents()).ok();
        }
        "catalog.schema.json" => {
            return serde_json::from_str(&carto_catalog::schema_file_contents()).ok();
        }
        "representation.schema.json" => {
            return serde_json::from_str(&crate::feature_override::schema_file_contents()).ok();
        }
        "visibility.schema.json" => {
            return serde_json::from_str(&crate::visibility::schema_file_contents()).ok();
        }
        "route-profile.schema.json" => {
            return serde_json::from_str(&crate::profile::schema_file_contents()).ok();
        }
        "delivery.schema.json" => {
            return serde_json::from_str(&carto_data::delivery::schema_file_contents()).ok();
        }
        "gpx.schema.json" => {
            return serde_json::from_str(&carto_data::local::gpx::schema_file_contents()).ok();
        }
        "raster-preparation.schema.json" => {
            return serde_json::from_str(&crate::raster_prepare::schema_file_contents()).ok();
        }
        "intake.schema.json" => {
            return serde_json::from_str(&carto_data::local::schema_file_contents()).ok();
        }
        "derived.schema.json" => {
            return serde_json::from_str(&crate::derived::schema_file_contents()).ok();
        }
        "art-freeze.schema.json" => {
            return serde_json::from_str(&crate::freeze::schema_file_contents()).ok();
        }
        "art-library.schema.json" => {
            return serde_json::from_str(&crate::art_library::schema_file_contents()).ok();
        }
        "art.schema.json" => {
            return serde_json::from_str(&crate::art::schema_file_contents()).ok();
        }
        "art-select.schema.json" => {
            return serde_json::from_str(&crate::art_select::schema_file_contents()).ok();
        }
        _ => return None,
    };
    serde_json::to_value(generated).ok()
}

/// `project.schema.json` → `project`.
fn file_key(file: &str) -> &str {
    file.strip_suffix(".schema.json").unwrap_or(file)
}

/// Rewrites a schema file's local `#/$defs/X` references to `#/$defs/<key>.X`,
/// so that the file's definitions can live beside others in one schema.
fn rewrite_refs(value: &mut Value, key: &str) {
    match value {
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if k == "$ref"
                    && let Some(s) = v.as_str()
                {
                    if let Some(def) = s.strip_prefix("#/$defs/") {
                        *v = Value::String(format!("#/$defs/{key}.{def}"));
                    } else if s == "#" {
                        *v = Value::String(format!("#/$defs/{key}"));
                    }
                } else {
                    rewrite_refs(v, key);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| rewrite_refs(v, key)),
        _ => {}
    }
}

/// Adds schema `file` to `defs`: its root as `<key>`, each of its `$defs`
/// as `<key>.<Name>`.
fn embed_file(file: &str, defs: &mut Map<String, Value>) {
    let key = file_key(file);
    if defs.contains_key(key) {
        return;
    }
    let mut root = schema_file(file).unwrap_or_else(|| json!({}));
    rewrite_refs(&mut root, key);
    if let Value::Object(map) = &mut root {
        map.remove("$schema");
        if let Some(Value::Object(inner)) = map.remove("$defs") {
            for (name, def) in inner {
                defs.insert(format!("{key}.{name}"), def);
            }
        }
    }
    defs.insert(key.to_string(), root);
}

fn value_schema(value: &ValueType, defs: &mut Map<String, Value>) -> Map<String, Value> {
    let mut s = Map::new();
    let string = |s: &mut Map<String, Value>| {
        s.insert("type".into(), "string".into());
    };
    match value {
        ValueType::String
        | ValueType::Path
        | ValueType::Crs
        | ValueType::NodeId
        | ValueType::PresetId
        | ValueType::Sql => string(&mut s),
        ValueType::Bytes => string(&mut s),
        ValueType::Url => {
            string(&mut s);
            s.insert("format".into(), "uri".into());
            s.insert("pattern".into(), URL_PATTERN.into());
        }
        ValueType::Color => {
            string(&mut s);
            s.insert("pattern".into(), COLOR_PATTERN.into());
        }
        ValueType::LayerId => {
            string(&mut s);
            s.insert("pattern".into(), UUID_PATTERN.into());
        }
        ValueType::FeatureId | ValueType::Integer => {
            s.insert("type".into(), "integer".into());
        }
        ValueType::Number => {
            s.insert("type".into(), "number".into());
        }
        ValueType::Boolean => {
            s.insert("type".into(), "boolean".into());
        }
        ValueType::Enum { values } => {
            string(&mut s);
            s.insert("enum".into(), json!(values));
        }
        ValueType::Array { of } => {
            s.insert("type".into(), "array".into());
            s.insert("items".into(), Value::Object(value_schema(of, defs)));
        }
        ValueType::Object { doc } => {
            s.insert("type".into(), "object".into());
            s.insert("x-shape".into(), (*doc).into());
        }
        ValueType::Json { schema } => {
            let (file, fragment) = schema.split_once('#').unwrap_or((schema, ""));
            embed_file(file, defs);
            let key = file_key(file);
            let target = match fragment.strip_prefix("/$defs/") {
                Some(def) => format!("#/$defs/{key}.{def}"),
                None => format!("#/$defs/{key}"),
            };
            s.insert("$ref".into(), target.into());
        }
    }
    s
}

fn parameter_schema(p: &Parameter, defs: &mut Map<String, Value>) -> Value {
    let mut s = value_schema(&p.value, defs);
    s.insert("description".into(), p.doc.into());
    s.insert("x-unit".into(), unit_name(p.unit).into());
    match p.unit {
        Unit::Fraction => {
            s.insert("minimum".into(), 0.into());
            s.insert("maximum".into(), 1.into());
        }
        Unit::Dpi | Unit::ScaleDenominator => {
            s.insert("exclusiveMinimum".into(), 0.into());
        }
        Unit::ZoomLevel | Unit::Bytes | Unit::Revision => {
            s.insert("minimum".into(), 0.into());
        }
        _ => {}
    }
    if let Some(minimum) = p.minimum {
        s.insert("minimum".into(), minimum.into());
    }
    if let Some(maximum) = p.maximum {
        s.insert("maximum".into(), maximum.into());
    }
    Value::Object(s)
}

/// The draft 2020-12 JSON Schema of `row`'s arguments: an object with one
/// property per argument (its type, `description`, `x-unit` and the unit's
/// bounds), `required` from the row, and `additionalProperties: false`, so
/// an unknown field is an error rather than dropped. A `Json` argument
/// refers into the embedded schema file, whose definitions are under
/// `$defs` as `<file>.<Name>` (`project.Bbox`).
pub fn argument_schema(row: &Capability) -> Value {
    // Only the exact immutable production row may use this cache. A synthetic row
    // sharing its id/version must build its own shape instead of poisoning metadata.
    if let Some(production) =
        super::find(row.id).filter(|production| std::ptr::eq(*production, row))
    {
        return production_description(production).argument_schema().clone();
    }
    build_argument_schema(row)
}

pub(crate) fn build_argument_schema(row: &Capability) -> Value {
    let mut defs = Map::new();
    let mut properties = Map::new();
    for p in row.arguments {
        properties.insert(p.name.to_string(), parameter_schema(p, &mut defs));
    }
    let required: Vec<&str> = row
        .arguments
        .iter()
        .filter(|p| p.required)
        .map(|p| p.name)
        .collect();
    let mut schema = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": row.id,
        "description": row.summary,
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    });
    if !defs.is_empty() {
        schema["$defs"] = Value::Object(defs);
    }
    schema
}

fn validator(row: &'static Capability) -> Result<Arc<jsonschema::Validator>, String> {
    // A custom test row may reuse a production id. Its validator must stay outside
    // the production cache just like its schema/descriptor.
    if !super::find(row.id).is_some_and(|production| std::ptr::eq(production, row)) {
        return jsonschema::validator_for(&build_argument_schema(row))
            .map(Arc::new)
            .map_err(|error| format!("{}: the argument schema does not compile: {error}", row.id));
    }
    static CACHE: OnceLock<Mutex<HashMap<&'static str, Arc<jsonschema::Validator>>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(Mutex::default);
    if let Some(v) = cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(row.id)
    {
        return Ok(v.clone());
    }
    let compiled = Arc::new(
        jsonschema::validator_for(&argument_schema(row))
            .map_err(|e| format!("{}: the argument schema does not compile: {e}", row.id))?,
    );
    cache
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(row.id, compiled.clone());
    Ok(compiled)
}

/// A JSON pointer segment: `~` and `/` escaped.
fn pointer_segment(s: &str) -> String {
    s.replace('~', "~0").replace('/', "~1")
}

fn problem(path: String, code: &str, message: String) -> ValidationProblem {
    ValidationProblem {
        path,
        code: code.into(),
        message,
    }
}

/// Every problem `validator` finds in `instance`, each at `prefix` and the
/// JSON pointer of the value it is about, with the registry's codes:
/// `unknown_field`, `missing_required`, `type`, `range`, `enum` or
/// `format`. A value matching no branch of a `oneOf`/`anyOf` is reported
/// inside the one branch it was meant for: branches for another JSON type
/// (an `Option`'s `null`, an expression's constant beside its `{"sql"}`
/// object) are left out, and of a tagged union (a style's symbol layer, a
/// label placement) the branch whose `"type"` tag the value carries. With
/// no such branch it is a `type` problem at the value itself, saying the
/// tag is missing or unknown when every branch it could be is tagged.
pub(crate) fn schema_problems(
    validator: &jsonschema::Validator,
    instance: &Value,
    prefix: &str,
) -> Vec<ValidationProblem> {
    let mut problems = Vec::new();
    for e in validator.iter_errors(instance) {
        push_problems(&e, prefix, &mut problems);
    }
    problems
}

fn push_problems(
    e: &jsonschema::ValidationError<'_>,
    prefix: &str,
    problems: &mut Vec<ValidationProblem>,
) {
    use jsonschema::error::ValidationErrorKind as K;
    let path = format!("{prefix}{}", e.instance_path());
    let message = e.to_string();
    match e.kind() {
        K::AdditionalProperties { unexpected } | K::UnevaluatedProperties { unexpected } => {
            for field in unexpected {
                problems.push(problem(
                    format!("{path}/{}", pointer_segment(field)),
                    "unknown_field",
                    format!("unknown field {field:?}"),
                ));
            }
        }
        K::Required { property } => {
            let name = property.as_str().unwrap_or_default();
            problems.push(problem(
                format!("{path}/{}", pointer_segment(name)),
                "missing_required",
                message,
            ));
        }
        K::Type { .. } => problems.push(problem(path, "type", message)),
        K::Minimum { .. }
        | K::Maximum { .. }
        | K::ExclusiveMinimum { .. }
        | K::ExclusiveMaximum { .. }
        | K::MinLength { .. }
        | K::MaxLength { .. }
        | K::MinItems { .. }
        | K::MaxItems { .. }
        | K::MinProperties { .. }
        | K::MaxProperties { .. } => problems.push(problem(path, "range", message)),
        K::Enum { .. } | K::Constant { .. } => problems.push(problem(path, "enum", message)),
        K::OneOfNotValid { context } | K::AnyOf { context } => {
            let at = e.instance_path().to_string();
            // A problem about tag `key`: the branch is for another kind of
            // value (or the value has no tag).
            let about = |key: &str, b: &jsonschema::ValidationError<'_>| {
                let p = b.instance_path().to_string();
                p == format!("{at}/{}", pointer_segment(key))
                    || (p == at && matches!(b.kind(), K::Required { property } if property == key))
            };
            // Branches for another JSON type altogether (an Option's
            // `null`, an expression's number or string beside its `{sql}`
            // object) say nothing about the value; leave them out.
            let candidates: Vec<&Vec<jsonschema::ValidationError<'static>>> = context
                .iter()
                .filter(|branch| {
                    !branch.iter().all(|b| {
                        matches!(b.kind(), K::Type { .. }) && b.instance_path().to_string() == at
                    })
                })
                .collect();
            // The tag: `"type"` (a style's symbol layer, a label placement)
            // or, when that does not single out one branch, a member every
            // other branch reports a constant/enum problem about (a proposal
            // step's `"operation"`, #731).
            let mut keys = vec!["type".to_string()];
            for branch in &candidates {
                for b in branch.iter() {
                    if matches!(b.kind(), K::Constant { .. } | K::Enum { .. })
                        && let Some(key) = b
                            .instance_path()
                            .to_string()
                            .strip_prefix(&format!("{at}/"))
                            .filter(|rest| !rest.contains('/'))
                            .map(|rest| rest.replace("~1", "/").replace("~0", "~"))
                        && !keys.contains(&key)
                    {
                        keys.push(key);
                    }
                }
            }
            let matching_for = |key: &str| -> Vec<&&Vec<jsonschema::ValidationError<'static>>> {
                candidates
                    .iter()
                    .filter(|branch| !branch.iter().any(|b| about(key, b)))
                    .collect()
            };
            // `"type"` first, so a type-tagged union reads as it always did;
            // another member is the tag only where there are branches to
            // choose between and it singles out at most one of them. With a
            // single candidate (an `Option<T>` whose `null` was left out) an
            // enum member such as a stroke's `cap` is a value, not a tag, and
            // its own problem is the precise one.
            let key = keys
                .iter()
                .find(|key| {
                    (key.as_str() == "type" || candidates.len() >= 2)
                        && candidates
                            .iter()
                            .any(|branch| branch.iter().any(|b| about(key, b)))
                        && matching_for(key).len() <= 1
                })
                .cloned()
                .unwrap_or_else(|| "type".to_string());
            // The branches whose tag the value carries (every candidate,
            // when the union is not tagged).
            let matching = matching_for(&key);
            let tagged = !candidates.is_empty()
                && candidates
                    .iter()
                    .all(|branch| branch.iter().any(|b| about(&key, b)));
            if let [branch] = matching.as_slice()
                && !branch.is_empty()
            {
                for b in branch.iter() {
                    push_problems(b, prefix, problems);
                }
            } else {
                let message = match (tagged, e.instance().get(key.as_str())) {
                    (true, None) => format!(
                        "{} has no {key:?} tag saying which kind it is",
                        e.instance()
                    ),
                    (true, Some(t)) => format!("{t} is not a kind this value may be ({message})"),
                    (false, _) => message,
                };
                problems.push(problem(path, "type", message));
            }
        }
        _ => problems.push(problem(path, "format", message)),
    }
}

/// Validates `arguments` against `row`'s [`argument_schema`]: every
/// problem, each with the JSON pointer of the value it is about (`/opacity`,
/// `""` for the whole object, `/<name>` for a missing or unknown field) and
/// a code: `unknown_field`, `missing_required`, `type`, `range`, `enum` or
/// `format`.
pub fn validate_arguments(
    row: &'static Capability,
    arguments: &Value,
) -> Result<Arguments, Vec<ValidationProblem>> {
    validate_in(row, arguments, Registry::PRODUCTION)
}

pub(crate) fn validate_in(
    row: &'static Capability,
    arguments: &Value,
    registry: Registry,
) -> Result<Arguments, Vec<ValidationProblem>> {
    let validator = validator(row).map_err(|e| vec![problem(String::new(), "engine", e)])?;
    let parsed;
    let arguments = match step_arguments_from_json_text(row, arguments) {
        Some(value) => {
            parsed = value;
            &parsed
        }
        None => arguments,
    };
    let mut problems = schema_problems(&validator, arguments, "");
    if !problems.is_empty() {
        // JSON Schema formats a rejected value into its error text before
        // the adapter gets a chance to redact it. A catalog request can
        // contain service data, including pasted credentials. Preserve
        // actionable paths and codes, never echo the rejected payload.
        if row.id.starts_with("catalog.") {
            for issue in &mut problems {
                issue.message = match issue.code.as_str() {
                    "unknown_field" => {
                        // Keep a simple top-level argument name for tool
                        // repair. A nested object key can itself be data.
                        if let Some((parent, field)) = issue.path.rsplit_once('/')
                            && (!parent.is_empty()
                                || field.len() > 64
                                || !field.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
                        {
                            issue.path.truncate(parent.len());
                        }
                        "Remove the unsupported catalog field."
                    }
                    "missing_required" => "Supply the required catalog field.",
                    "enum" => "Choose one of the documented catalog values.",
                    "range" => "Use a value within the supported catalog range.",
                    "type" => "Use the catalog argument type shown in the schema.",
                    _ => "Check the catalog argument format.",
                }
                .into();
            }
        }
        return Err(problems);
    }
    match arguments {
        Value::Object(map) => {
            let mut map = map.clone();
            for p in row.arguments {
                if let Some(v) = map.get_mut(p.name) {
                    integral_floats_to_integers(&p.value, v);
                }
            }
            Ok(Arguments::new(map, registry))
        }
        _ => Err(vec![problem(
            String::new(),
            "type",
            "arguments are not a JSON object".into(),
        )]),
    }
}

/// For a row whose `steps` hold other rows' calls (`agent.proposal.begin`,
/// `agent.changeset.begin`), the arguments with every step's JSON-text
/// `arguments` of an object replaced by that object (#731), so validation,
/// approval binding and canonical hashing all see the object. `None` when
/// nothing changes. Any other string is left for validation to refuse.
fn step_arguments_from_json_text(row: &Capability, arguments: &Value) -> Option<Value> {
    if !matches!(row.id, "agent.proposal.begin" | "agent.changeset.begin") {
        return None;
    }
    let mut normalized = arguments.clone();
    let mut changed = false;
    for key in ["steps", "alternative_steps"] {
        if let Some(steps) = normalized.get_mut(key).and_then(Value::as_array_mut) {
            for step in steps {
                if let Some(Value::String(text)) = step.get("arguments")
                    && let Ok(object @ Value::Object(_)) = serde_json::from_str::<Value>(text)
                {
                    step["arguments"] = object;
                    changed = true;
                }
            }
        }
    }
    changed.then_some(normalized)
}

/// JSON Schema (draft 2020-12) counts `1.0` and `1e2` as integers, serde
/// does not decode them as one: an integer argument the schema accepted is
/// rewritten as the integer it is, so a handler's `u64` reads `1.0` as 1.
fn integral_floats_to_integers(ty: &ValueType, value: &mut Value) {
    match (ty, value) {
        (ValueType::Integer | ValueType::FeatureId, v @ Value::Number(_)) => {
            let Some(f) = v
                .as_f64()
                .filter(|_| v.as_i64().is_none() && v.as_u64().is_none())
            else {
                return;
            };
            // The schema passed, so `f` is integral; ±2^63 bounds what an
            // `i64`/`u64` round-trips without saturating.
            const LIMIT: f64 = 9_223_372_036_854_775_808.0;
            if f.fract() == 0.0 && (-LIMIT..2.0 * LIMIT).contains(&f) {
                *v = if f < 0.0 {
                    Value::from(f as i64)
                } else {
                    Value::from(f as u64)
                };
            }
        }
        (ValueType::Array { of }, Value::Array(items)) => {
            for item in items {
                integral_floats_to_integers(of, item);
            }
        }
        _ => {}
    }
}

/// The manifest document with its operations narrowed to `domain` and
/// availability `state` (`implemented`, `pending-adapter`, `host-only` or
/// `unavailable`) when given: `carto capability list`,
/// `capability.registry.list`.
pub fn listing(domain: Option<&str>, state: Option<&str>) -> Value {
    let mut doc = super::to_json();
    if let Some(Value::Array(ops)) = doc.get_mut("operations") {
        ops.retain(|op| {
            domain.is_none_or(|d| op["domain"] == d)
                && state.is_none_or(|s| op["availability"]["state"] == s)
        });
    }
    doc
}

/// One row as `capabilities.json` holds it, with its argument schema:
/// `{"capability": …, "argument_schema": …}` (`carto capability describe`,
/// `Engine.describe_capability`, `capability.registry.describe`).
struct CachedDescription {
    value: Value,
    text: String,
}

impl CachedDescription {
    fn argument_schema(&self) -> &Value {
        &self.value["argument_schema"]
    }
}

/// Each static production row initializes independently, once, including concurrent
/// cold readers. Definitions are owned immutable JSON; public values are deep clones.
struct DescriptionCache {
    rows: HashMap<&'static str, OnceLock<CachedDescription>>,
}

impl DescriptionCache {
    fn new() -> Self {
        Self {
            rows: super::manifest()
                .iter()
                .map(|row| (row.id, OnceLock::new()))
                .collect(),
        }
    }

    fn get(&self, row: &'static Capability) -> &CachedDescription {
        self.rows
            .get(row.id)
            .expect("every production row has a metadata cell")
            .get_or_init(|| {
                let argument_schema = build_argument_schema(row);
                let value = json!({
                    "capability": serde_json::to_value(row).expect("the production row serializes"),
                    "argument_schema": argument_schema,
                });
                let text = value.to_string();
                CachedDescription { value, text }
            })
    }
}

fn production_description(row: &'static Capability) -> &'static CachedDescription {
    static CACHE: OnceLock<DescriptionCache> = OnceLock::new();
    CACHE.get_or_init(DescriptionCache::new).get(row)
}

pub fn describe(id: &str) -> Option<Value> {
    Some(production_description(super::find(id)?).value.clone())
}

/// The exact same description as [`describe`], without rebuilding/serializing the
/// immutable schema on each FFI access. Unknown ids have the same `None` behavior.
pub fn describe_json(id: &str) -> Option<&'static str> {
    Some(&production_description(super::find(id)?).text)
}

/// The availability `state` name of a row.
pub fn state_name(availability: &Availability) -> &'static str {
    match availability {
        Availability::Implemented => "implemented",
        Availability::PendingAdapter { .. } => "pending-adapter",
        Availability::HostOnly => "host-only",
        Availability::Unavailable { .. } => "unavailable",
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::capabilities::{fake, manifest};
    use crate::invoke::InvokeRequest;

    /// #731: an `operation`-tagged `oneOf` reports inside the branch the
    /// value names, as a `"type"`-tagged one always did; an unknown tag is
    /// one `type` problem at the value.
    #[test]
    fn push_problems_follow_an_operation_tagged_union() {
        let schema = json!({"type":"object","properties":{"step":{"oneOf":[
            {"type":"object","properties":{"operation":{"const":"a.set"},
                "arguments":{"type":"object","properties":{"x":{"type":"number"}},"required":["x"],"additionalProperties":false}},
             "required":["operation","arguments"],"additionalProperties":false},
            {"type":"object","properties":{"operation":{"const":"b.set"},
                "arguments":{"type":"object","properties":{"y":{"type":"string"}},"required":["y"],"additionalProperties":false}},
             "required":["operation","arguments"],"additionalProperties":false},
            {"type":"object","properties":{"operation":{"enum":["c.set","d.set"]},"arguments":{"type":"object"}},
             "required":["operation","arguments"],"additionalProperties":false}
        ]}}});
        let validator = jsonschema::validator_for(&schema).unwrap();
        let found = |value: Value| -> Vec<(String, String)> {
            let mut p: Vec<_> = schema_problems(&validator, &json!({"step": value}), "")
                .into_iter()
                .map(|p| (p.code, p.path))
                .collect();
            p.sort();
            p
        };
        assert_eq!(
            found(json!({"operation":"a.set","arguments":{"x":1,"z":2}})),
            vec![("unknown_field".into(), "/step/arguments/z".into())]
        );
        assert_eq!(
            found(json!({"operation":"b.set","arguments":{}})),
            vec![("missing_required".into(), "/step/arguments/y".into())]
        );
        assert_eq!(
            found(json!({"operation":"c.set","arguments":"text"})),
            vec![("type".into(), "/step/arguments".into())]
        );
        assert_eq!(
            found(json!({"operation":"e.set","arguments":{}})),
            vec![("type".into(), "/step".into())]
        );
    }

    #[test]
    fn metadata_cache_preserves_every_production_schema_descriptor_and_owned_isolation() {
        for row in manifest() {
            let schema = build_argument_schema(row);
            let expected = json!({"capability": serde_json::to_value(row).unwrap(), "argument_schema": schema});
            assert_eq!(argument_schema(row), schema, "{}", row.id);
            assert_eq!(describe(row.id).unwrap(), expected, "{}", row.id);
            assert_eq!(
                describe_json(row.id).unwrap(),
                expected.to_string(),
                "{}",
                row.id
            );
            let mut owned_schema = argument_schema(row);
            owned_schema["properties"] = Value::Null;
            owned_schema["$defs"] = json!({"fake": "not production"});
            let mut owned_description = describe(row.id).unwrap();
            owned_description["capability"]["id"] = json!("fake.row.id");
            owned_description["argument_schema"]["$defs"] = Value::Null;
            assert_eq!(argument_schema(row), schema, "{}", row.id);
            assert_eq!(describe(row.id).unwrap(), expected, "{}", row.id);
        }
        assert!(describe("unknown.metadata.id").is_none());
        assert!(describe_json("unknown.metadata.id").is_none());
    }

    #[test]
    fn metadata_cache_initializes_only_one_real_schema_for_concurrent_cold_and_warm_reads() {
        use std::sync::Barrier;
        let cache = Arc::new(DescriptionCache::new());
        assert!(cache.rows.values().all(|cell| cell.get().is_none()));
        let row = crate::capabilities::find("layer.style.set").unwrap();
        let barrier = Arc::new(Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let cache = cache.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    let description = cache.get(row);
                    (
                        description as *const CachedDescription as usize,
                        description.text.as_ptr() as usize,
                    )
                })
            })
            .collect();
        let identities: Vec<_> = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect();
        assert!(identities.iter().all(|identity| *identity == identities[0]));
        assert_eq!(
            cache
                .rows
                .values()
                .filter(|cell| cell.get().is_some())
                .count(),
            1
        );
        let started = std::time::Instant::now();
        for _ in 0..10_000 {
            let description = cache.get(row);
            assert_eq!(
                description as *const CachedDescription as usize,
                identities[0].0
            );
            assert_eq!(description.text.as_ptr() as usize, identities[0].1);
        }
        eprintln!(
            "layer.style.set metadata: 10,000 warm reads reuse one real schema/descriptor in {:?}",
            started.elapsed()
        );
        assert_eq!(
            cache.get(row).argument_schema(),
            &build_argument_schema(row)
        );
        assert!(
            !cache.get(row).argument_schema()["$defs"]
                .as_object()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn metadata_cache_and_validators_isolate_custom_rows_with_the_same_production_id() {
        use crate::capabilities::{Parameter, Unit, ValueType};
        const CUSTOM_ARGUMENTS: &[Parameter] = &[Parameter {
            name: "cache_probe",
            value: ValueType::String,
            unit: Unit::None,
            required: true,
            doc: "Test-only shape sharing a real row id/version.",
            minimum: None,
            maximum: None,
        }];
        for (index, id) in ["layer.tree.list", "document.revision.check"]
            .into_iter()
            .enumerate()
        {
            let production = crate::capabilities::find(id).unwrap();
            let custom = Box::leak(Box::new(Capability {
                arguments: CUSTOM_ARGUMENTS,
                ..*production
            }));
            let expected = build_argument_schema(production);
            // Exercise both orders. Concurrent suites may already have warmed the
            // production row; exact pointer identity still isolates every custom shape.
            if index == 1 {
                assert!(validate_arguments(production, &full_example(production)).is_ok());
            }
            assert_eq!(argument_schema(custom), build_argument_schema(custom));
            assert_ne!(argument_schema(custom), expected);
            assert!(validate_arguments(custom, &json!({"cache_probe": "custom"})).is_ok());
            assert!(validate_arguments(custom, &json!({"cache_probe": 42})).is_err());
            assert!(validate_arguments(production, &full_example(production)).is_ok());
            assert!(validate_arguments(production, &json!({"cache_probe": "custom"})).is_err());
            assert_eq!(argument_schema(production), expected);
            assert_eq!(describe(id).unwrap()["argument_schema"], expected);
            let before = validator(production).unwrap();
            assert!(validate_arguments(custom, &json!({"cache_probe": "again"})).is_ok());
            assert!(Arc::ptr_eq(&before, &validator(production).unwrap()));
        }
    }

    /// An example value of a schema: the first branch of a choice, every
    /// required property, the minimum of a bounded number.
    fn example_of(schema: &Value, root: &Value) -> Value {
        if let Some(r) = schema.get("$ref").and_then(Value::as_str) {
            let def = r.strip_prefix("#/$defs/").expect("a local ref");
            return example_of(&root["$defs"][def], root);
        }
        if let Some(c) = schema.get("const") {
            return c.clone();
        }
        if let Some(e) = schema.get("enum").and_then(Value::as_array) {
            return e[0].clone();
        }
        if let Some(d) = schema.get("default") {
            return d.clone();
        }
        for choice in ["oneOf", "anyOf", "allOf"] {
            if let Some(branches) = schema.get(choice).and_then(Value::as_array) {
                if choice == "allOf" {
                    let mut out = Map::new();
                    for b in branches {
                        if let Value::Object(m) = example_of(b, root) {
                            out.extend(m);
                        }
                    }
                    return Value::Object(out);
                }
                return example_of(&branches[0], root);
            }
        }
        let ty = match schema.get("type") {
            Some(Value::String(t)) => t.as_str(),
            Some(Value::Array(ts)) => ts
                .iter()
                .filter_map(Value::as_str)
                .find(|t| *t != "null")
                .unwrap_or("null"),
            _ if schema.get("properties").is_some() => "object",
            _ => "null",
        };
        match ty {
            "object" => {
                let mut out = Map::new();
                let required: Vec<&str> = schema
                    .get("required")
                    .and_then(Value::as_array)
                    .map(|r| r.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                for name in required {
                    out.insert(name.into(), example_of(&schema["properties"][name], root));
                }
                Value::Object(out)
            }
            "array" => {
                let n = schema.get("minItems").and_then(Value::as_u64).unwrap_or(0);
                let item = schema.get("items").cloned().unwrap_or(json!({}));
                Value::Array((0..n).map(|_| example_of(&item, root)).collect())
            }
            "integer" | "number" => {
                let min = schema.get("minimum").and_then(Value::as_f64);
                let exclusive = schema.get("exclusiveMinimum").and_then(Value::as_f64);
                let n = match (min, exclusive) {
                    (Some(m), _) => m,
                    (_, Some(m)) => m + 1.0,
                    _ => 1.0,
                };
                if ty == "integer" {
                    json!(n as i64)
                } else {
                    json!(n)
                }
            }
            "boolean" => json!(true),
            "string" => match schema.get("pattern").and_then(Value::as_str) {
                Some(COLOR_PATTERN)
                | Some(r"^\s*#([0-9a-fA-F]{3}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})\s*$") => {
                    json!("#336699")
                }
                Some(UUID_PATTERN) => json!("0b6f1c3e-6f4e-4c55-9d43-2a1c7b1f8e10"),
                Some(URL_PATTERN) => json!("https://tiles.example/{z}/{x}/{y}.png"),
                _ => json!("x"),
            },
            _ => Value::Null,
        }
    }

    /// Every argument given (optional ones too), for one row.
    pub(crate) fn full_example(row: &Capability) -> Value {
        let schema = argument_schema(row);
        let mut out = Map::new();
        for p in row.arguments {
            out.insert(
                p.name.into(),
                example_of(&schema["properties"][p.name], &schema),
            );
        }
        Value::Object(out)
    }

    fn codes(problems: &[ValidationProblem]) -> Vec<(&str, &str)> {
        problems
            .iter()
            .map(|p| (p.path.as_str(), p.code.as_str()))
            .collect()
    }

    fn rows_with_fakes() -> Vec<&'static Capability> {
        manifest().iter().chain(fake::ROWS.iter()).collect()
    }

    #[test]
    fn argument_schemas_compile_and_accept_examples() {
        for row in rows_with_fakes() {
            let schema = argument_schema(row);
            assert_eq!(schema["additionalProperties"], false, "{}", row.id);
            for p in row.arguments {
                assert!(
                    schema["properties"][p.name]["x-unit"].is_string(),
                    "{}: {} has no x-unit",
                    row.id,
                    p.name
                );
            }
            let example = full_example(row);
            if let Err(problems) = validate_arguments(row, &example) {
                panic!("{}: {example} is refused: {problems:?}", row.id);
            }
            let mut bogus = example.clone();
            bogus["bogus"] = json!(1);
            let problems = validate_arguments(row, &bogus).unwrap_err();
            assert_eq!(
                codes(&problems),
                [("/bogus", "unknown_field")],
                "{}",
                row.id
            );
            if let Some(p) = row.arguments.iter().find(|p| p.required) {
                let mut dropped = example.clone();
                dropped.as_object_mut().unwrap().remove(p.name);
                let problems = validate_arguments(row, &dropped).unwrap_err();
                let path = format!("/{}", p.name);
                assert_eq!(
                    codes(&problems),
                    [(path.as_str(), "missing_required")],
                    "{}",
                    row.id
                );
            }
        }
    }

    #[test]
    fn units_and_integers_are_enforced() {
        let opacity = crate::capabilities::find("layer.opacity.set").unwrap();
        let layer = "0b6f1c3e-6f4e-4c55-9d43-2a1c7b1f8e10";
        let problems =
            validate_arguments(opacity, &json!({"layer_id": layer, "opacity": 1.5})).unwrap_err();
        assert_eq!(codes(&problems), [("/opacity", "range")]);
        assert_eq!(problems[0].message, "1.5 is greater than the maximum of 1");
        assert!(validate_arguments(opacity, &json!({"layer_id": layer, "opacity": 1})).is_ok());
        let problems = validate_arguments(opacity, &json!({"layer_id": "Rivers", "opacity": 0.5}))
            .unwrap_err();
        assert_eq!(codes(&problems), [("/layer_id", "format")]);
        let problems =
            validate_arguments(opacity, &json!({"layer_id": layer, "opacity": "0.5"})).unwrap_err();
        assert_eq!(codes(&problems), [("/opacity", "type")]);

        // An integer argument never takes 800.5.
        let echo = fake::find("agent.fake_echo.get").unwrap();
        let problems =
            validate_arguments(echo, &json!({"text": "x", "page_width": 800.5})).unwrap_err();
        assert_eq!(codes(&problems), [("/page_width", "type")]);
        assert!(validate_arguments(echo, &json!({"text": "x", "page_width": 800})).is_ok());
        // An integral float is the integer it is (the schema accepts 1.0 as
        // an integer, serde would not decode it as u64), arrays too.
        let check = crate::capabilities::find("document.revision.check").unwrap();
        for given in [json!(1.0), json!(1e2), json!(3)] {
            let mut args = validate_arguments(check, &json!({ "expected_revision": given }))
                .unwrap_or_else(|p| panic!("{given}: {p:?}"));
            let expected = given.as_f64().unwrap() as u64;
            assert_eq!(args.opt_u64("expected_revision").unwrap(), Some(expected));
        }
        let mut args =
            validate_arguments(echo, &json!({"text": "x", "page_width": 800.0})).unwrap();
        assert_eq!(args.u64("page_width").unwrap(), 800);
        assert!(args.take_decode_problem().is_none());
        // A revision is never negative: a range problem, not a failure.
        let schema = argument_schema(check);
        assert_eq!(
            schema["properties"]["expected_revision"]["x-unit"],
            "revision"
        );
        assert_eq!(schema["properties"]["expected_revision"]["minimum"], 0);
        for given in [json!(-1), json!(-1.0)] {
            let problems =
                validate_arguments(check, &json!({ "expected_revision": given })).unwrap_err();
            assert_eq!(
                codes(&problems),
                [("/expected_revision", "range")],
                "{given}"
            );
        }
        // A value the schema accepts but the handler's type cannot hold is
        // the caller's problem, at its pointer (the handler sees an error).
        let mut args = validate_arguments(echo, &json!({"text": "x", "page_width": -5})).unwrap();
        assert!(args.opt_u64("page_width").is_err());
        let problem = args.take_decode_problem().expect("a decode problem");
        assert_eq!(
            (problem.path.as_str(), problem.code.as_str()),
            ("/page_width", "range")
        );
        // Every unit's bounds.
        for (field, value, code) in [
            ("dpi", json!(0), "range"),
            ("scale", json!(-1), "range"),
            ("zoom", json!(-1), "range"),
            ("size", json!(-1), "range"),
            ("size", json!(1.5), "type"),
            ("fraction", json!(-0.1), "range"),
            ("color", json!("#12345"), "format"),
            ("url", json!("ftp://x"), "format"),
            ("choice", json!("c"), "enum"),
            ("degrees", json!(["a"]), "type"),
        ] {
            let problems =
                validate_arguments(echo, &json!({"text": "x", field: value})).unwrap_err();
            let path = format!("/{field}");
            let expected = if field == "degrees" {
                "/degrees/0".to_string()
            } else {
                path
            };
            assert_eq!(
                codes(&problems),
                [(expected.as_str(), code)],
                "{field} {value}"
            );
        }
        // A Json argument is checked against its embedded schema.
        let schema = argument_schema(echo);
        assert_eq!(
            schema["properties"]["extent"]["$ref"],
            "#/$defs/project.Bbox"
        );
        assert!(schema["$defs"]["project.Bbox"].is_object());
        let problems =
            validate_arguments(echo, &json!({"text": "x", "extent": {"min_x": "a"}})).unwrap_err();
        assert!(
            problems.iter().all(|p| p.path.starts_with("/extent")),
            "{problems:?}"
        );
        assert_eq!(schema["properties"]["fraction"]["x-unit"], "fraction");
        assert_eq!(schema["properties"]["fraction"]["minimum"], 0);
        assert_eq!(schema["properties"]["fraction"]["maximum"], 1);
    }

    #[test]
    fn nonfinite_and_malformed_json_are_validation_errors() {
        for text in [
            r#"{"opacity": NaN}"#,
            r#"{"opacity": 1e400}"#,
            r#"{"opacity": Infinity}"#,
            "{",
            "",
        ] {
            let Err(Outcome::ValidationError { errors }) =
                InvokeRequest::from_json("layer.opacity.set", text, None)
            else {
                panic!("{text:?} was accepted");
            };
            assert_eq!(codes(&errors), [("", "invalid_json")], "{text:?}");
        }
        let ok = InvokeRequest::from_json("layer.opacity.set", r#"{"opacity": 1e300}"#, Some(3))
            .unwrap();
        assert_eq!(ok.expected_revision, Some(3));
        assert_eq!(ok.arguments["opacity"], 1e300);
    }

    #[test]
    fn implemented_rows_have_handlers_and_handlers_have_rows() {
        crate::capabilities::conformance::assert_implemented_rows_have_handlers();
    }

    #[test]
    fn duplicate_handler_ids_are_rejected() {
        fn a(_: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
            Ok(Reply::value(1, "a"))
        }
        fn b(_: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
            Ok(Reply::value(2, "b"))
        }
        const ONE: &[(&str, Handler)] = &[("x.y.get", a)];
        const TWO: &[(&str, Handler)] = &[("x.y.get", b), ("x.z.get", b)];
        let err = build_table(&[ONE, TWO]).expect_err("refused");
        assert!(err.contains("x.y.get"), "{err}");
        let table = build_table(&[TWO]).unwrap();
        assert_eq!(
            table.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            ["x.y.get", "x.z.get"]
        );
        // The production table, fakes included, has no repeats: each id
        // reaches exactly one handler.
        let ids: Vec<&str> = handlers().iter().map(|(id, _)| *id).collect();
        let mut unique = ids.clone();
        unique.dedup();
        assert_eq!(ids, unique);
    }
}
