//! `terrain.*` (#328): every Terrain v1 operation the engine, the CLI and
//! the app support, as the same `Session` calls they make.
//!
//! - Inspections read the session (`terrain_summary`, `terrain_document`,
//!   `terrain_editor_node_summaries`, the catalog, presets, masks, render
//!   status, contour/class source settings, local source inspection).
//! - Undoable edits call the `Session::prepare_terrain_*` preparer of their
//!   row (`terrain/prepare.rs`, the same ones the change-set steps use) and
//!   record its command as one undo step (`execute_terrain_command`).
//! - Job rows (`kind: job`) run inline, under the caller's engine lock, as
//!   one #497 job each (`JobRequest.idempotency_key` from the call's key): a
//!   cancel through the registry (`Engine.cancel_job`, `job.registry.cancel`)
//!   reaches the job's `TerrainReadControl`, the call ends `cancelled` and
//!   nothing is committed; a replayed key returns the existing job record.
//! - A read-only document (`set_terrain_edit_permission(false)`) is `denied`
//!   with `prerequisite.terrain_writable`; a layer that is not terrain is
//!   `denied` with `prerequisite.terrain_layer`.
//!
//! - #318's rows replace or relink a layer's DEM, list the conflicts and
//!   prepare remote terrain offline ([`crate::terrain_source`]).
//!
//! The Terrain v2 retouch rows stay `unavailable` and have no handler here.

use serde_json::{Value, json};

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::derived_terrain::{
    ClassSettings, ClassSpec, ContourSettings, ContourSimplification, ContourSpec, ContourUnit,
    GridWindow,
};
use crate::invoke::Outcome;
use crate::terrain::{
    StatsMode, TerrainGridRequest, TerrainImportSpec, TerrainInput, TerrainLocation, TerrainNode,
    TerrainNodeId, TerrainParameterValue, TerrainPipeline, TerrainPreset, TerrainReadControl,
    TerrainResolver, TerrainSourceOwnership, TerrainSourceRequest, TerrainTileSelection,
    VerticalUnit, default_terrain_node, initial_preprocessing, inspect_elevation_source,
    terrain_editor_diagnostics, terrain_node_parameters, terrain_node_ports,
    terrain_operation_catalog, terrain_operation_key,
};
use crate::terrain::{is_remote_refusal, local_only_url_resolver};
use crate::terrain_execution::{Backend, TerrainRunRequest};
use crate::{JobRecord, JobRequest, Session, SessionError, Started};
use carto_core::{Crs, LayerId, LayerKind};

/// Read budgets, as the CLI's: inspection and import, contours and classes.
const IMPORT_BUDGET: u64 = 128 * 1024 * 1024;
const DERIVED_BUDGET: u64 = 256 * 1024 * 1024;

fn denied(row: &str, prerequisite: &str) -> Reply {
    Reply::Outcome(Outcome::Denied {
        diagnostic: None,
        reason_code: format!("prerequisite.{prerequisite}"),
        scope: row.into(),
    })
}

/// `denied prerequisite.terrain_writable` while terrain authoring is
/// read-only (a locked or read-only document), before any work starts.
fn read_only(s: &Session, row: &str) -> Option<Reply> {
    match s.terrain_writable() {
        Err(SessionError::TerrainReadOnly) => Some(denied(row, "terrain_writable")),
        _ => None,
    }
}

/// What a handler continues with, or the reply that ends it first.
enum Gate<T> {
    Go(T),
    Stop(Reply),
}

/// Ends the handler with the reply of a `Gate::Stop`.
macro_rules! gate {
    ($gate:expr) => {
        match $gate? {
            Gate::Go(value) => value,
            Gate::Stop(reply) => return Ok(reply),
        }
    };
}

/// The terrain layer of argument `name`: a missing layer is `missing_target`
/// at the argument, a layer of another kind `denied prerequisite.terrain_layer`,
/// and, for a row that `writes`, a read-only document `denied
/// prerequisite.terrain_writable`.
fn terrain_layer(
    s: &Session,
    a: &mut Arguments,
    name: &str,
    row: &str,
    writes: bool,
) -> Result<Gate<String>, SessionError> {
    let id = a.layer_id(name)?;
    if writes && let Some(reply) = read_only(s, row) {
        return Ok(Gate::Stop(reply));
    }
    let layer = s.existing_layer(&id)?;
    if !matches!(
        s.project.layer(layer).map(|l| &l.kind),
        Some(LayerKind::Terrain { .. })
    ) {
        return Ok(Gate::Stop(denied(row, "terrain_layer")));
    }
    Ok(Gate::Go(id))
}

/// `missing_target` at `/<name>` when layer `id`'s pipeline has no node
/// `node`.
fn require_node(
    s: &Session,
    id: &str,
    name: &str,
    node: TerrainNodeId,
) -> Result<Gate<()>, SessionError> {
    if s.terrain_document(id)?
        .pipeline
        .nodes
        .iter()
        .any(|n| n.id == node)
    {
        Ok(Gate::Go(()))
    } else {
        Ok(Gate::Stop(Reply::Outcome(Outcome::problem(
            &format!("/{name}"),
            "missing_target",
            format!(
                "the terrain layer has no node {}; terrain.node.list lists them",
                node.0
            ),
        ))))
    }
}

pub(super) fn request_of(a: &Arguments) -> JobRequest {
    JobRequest {
        idempotency_key: a.idempotency_key().map(Into::into),
        label: None,
    }
}

/// A replayed idempotency key: the job it started, as it is now.
pub(super) fn existing(record: &JobRecord) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(record)?,
        format!("Job {} already {}", record.id, record.state.as_str()),
    ))
}

/// The pipeline and scale of layer `id` now.
fn pipeline_of(s: &Session, id: &str) -> Result<Value, SessionError> {
    result_json(&s.terrain_document(id)?.pipeline)
}

/// Only local files: an `https` or tile-template location is the Network
/// rows' (`terrain.source_url.describe`, `terrain.layer_url.import`), and a
/// legacy raster is never an elevation source.
fn local_only(
    a: &mut Arguments,
    name: &str,
    sources: &[TerrainSourceRequest],
    managed: bool,
) -> Result<(), SessionError> {
    for (i, source) in sources.iter().enumerate() {
        let message = match &source.location {
            TerrainLocation::LinkedFile { .. } => continue,
            TerrainLocation::Managed { .. } if managed => continue,
            TerrainLocation::Managed { .. } => {
                "a managed package asset is inspected through terrain.layer.get".to_string()
            }
            TerrainLocation::Https { .. } | TerrainLocation::TerrainTiles { .. } => format!(
                "source {i} is remote: remote sources need {}",
                if name == "source" {
                    "terrain.source_url.describe"
                } else {
                    "terrain.layer_url.import"
                }
            ),
            TerrainLocation::LegacyRaster { .. } => {
                format!("source {i} is a legacy raster, not an elevation source")
            }
        };
        return Err(a.refuse(name, "enum", message));
    }
    Ok(())
}

// ---------------------------------------------------------------- sources

/// A resolver that refuses every URL: a local row's linked VRT whose
/// children are `https://` or `/vsicurl/` never reaches the network.
fn local_resolver() -> TerrainResolver {
    TerrainResolver::local_only(None)
}

/// [`local_resolver`]'s refusal as `validation_error` code `enum` at
/// argument `name`, naming the Network row; any other error unchanged.
fn remote_member(
    a: &mut Arguments,
    name: &str,
    network_row: &str,
    e: SessionError,
) -> SessionError {
    if is_remote_refusal(&e) {
        a.refuse(
            name,
            "enum",
            format!(
                "a source reads a remote member (a VRT child at an https:// or /vsicurl/ \
                 location); this row reads local files only, remote sources need {network_row}"
            ),
        )
    } else {
        e
    }
}

/// `denied prerequisite.network` when terrain or a generated vector's own
/// physical input requires a remote root/member. Parse current descriptors,
/// not just dependency metadata saved by an earlier preparation. Workers also
/// retain the local-only resolver through every reopen.
fn remote_layer(
    s: &Session,
    a: &Arguments,
    id: &str,
    row: &str,
) -> Result<Option<Reply>, SessionError> {
    // A replay reports the original physical outcome, even if its source file
    // has since changed. It never reopens the input or starts another job.
    if let Some(record) = s.existing_job(&request_of(a)) {
        return existing(&record).map(Some);
    }
    let control = TerrainReadControl::new(IMPORT_BUDGET)?;
    #[cfg(test)]
    let control = s
        .terrain_source_validation_control
        .clone()
        .unwrap_or(control);
    // Descriptor validation precedes job registration. Keep those bounded reads
    // attached to the actual run's independent Stop boundary too.
    let agent = s.active_agent_run();
    let _cancel = agent
        .as_ref()
        .map(|agent| agent.track_read_cancellation(control.cancellation_token()))
        .transpose()?;
    match s.validate_local_terrain_input(id, &control) {
        Ok(()) => Ok(None),
        // Stop is control flow, not a per-source verification diagnostic. End
        // before making another control, reservation or registration attempt.
        Err(SessionError::Terrain(carto_terrain::TerrainReadError::Cancelled))
        | Err(SessionError::Cancelled) => Err(SessionError::Cancelled),
        Err(error) if is_remote_refusal(&error) => Ok(Some(denied(row, "network"))),
        // Explicit verification owns missing/changed-source diagnostics and
        // Final-image invalidation. Its worker retains the rejecting resolver.
        Err(_) if matches!(row, "terrain.source.verify" | "terrain.mask.verify") => Ok(None),
        Err(error) => Err(error),
    }
}

fn source_describe(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let source: TerrainSourceRequest = a.get("source")?;
    local_only(a, "source", std::slice::from_ref(&source), false)?;
    describe_source(s, &source, &local_resolver())
        .map_err(|e| remote_member(a, "source", "terrain.source_url.describe", e))
}

fn describe_source(
    s: &Session,
    source: &TerrainSourceRequest,
    resolver: &TerrainResolver,
) -> Result<Reply, SessionError> {
    #[cfg(test)]
    let injected = s.terrain_inspection_test_control.clone();
    #[cfg(not(test))]
    let injected = None::<TerrainReadControl>;
    let control = match injected {
        Some(control) => control,
        None => TerrainReadControl::new(IMPORT_BUDGET)?,
    };
    // Own the exact token before any source resolution, staging, hashing,
    // native open or statistics. Stop only signals it; actual reservations
    // and this lease survive until the native inspector physically returns.
    let agent = s.active_agent_run();
    let _cancel = agent
        .as_ref()
        .map(|agent| agent.track_read_cancellation(control.cancellation_token()))
        .transpose()?;
    let inspected = inspect_elevation_source(source, resolver, StatsMode::default(), &control);
    control
        .check_cancelled()
        .map_err(|_| SessionError::Cancelled)?;
    let info = inspected.map_err(|error| match error {
        carto_terrain::TerrainReadError::Cancelled => SessionError::Cancelled,
        other => other.into(),
    })?;
    let summary = format!("{} source", info.driver);
    Ok(Reply::value(result_json(&info)?, summary))
}

/// A source at a URL: an HTTPS COG, or a Terrarium/Mapbox Terrain-RGB tile
/// template with an explicit tile selection.
fn url_source(a: &mut Arguments) -> Result<TerrainSourceRequest, SessionError> {
    let url = a.str("url")?;
    let encoding = a.opt_str("encoding")?;
    let selection: Option<TerrainTileSelection> = a.opt("tile_selection")?;
    let tile_size: Option<u32> = a.opt("tile_size")?;
    let mut request = TerrainSourceRequest::linked(url.clone());
    request.band = a.opt("band")?.unwrap_or(1);
    request.location = match (encoding.as_deref(), selection) {
        (None, None) if tile_size.is_none() => {
            if !url.starts_with("https://") {
                return Err(a.refuse(
                    "url",
                    "format",
                    "a remote elevation source is an https:// URL".into(),
                ));
            }
            TerrainLocation::Https { url }
        }
        (Some(encoding), Some(selection)) => {
            if request.band != 1 {
                return Err(a.refuse(
                    "band",
                    "range",
                    "packed terrain RGB tiles are band 1".into(),
                ));
            }
            request.tile_selection = Some(selection);
            TerrainLocation::TerrainTiles {
                template: url,
                encoding: match encoding {
                    "terrarium" => carto_core::terrain::TerrainEncoding::Terrarium,
                    _ => carto_core::terrain::TerrainEncoding::MapboxTerrainRgb,
                },
                min_zoom: selection.zoom,
                max_zoom: selection.zoom,
                tile_size: tile_size.unwrap_or(256),
            }
        }
        (None, _) => {
            return Err(a.refuse(
                "encoding",
                "missing_required",
                "a tile template needs its encoding".into(),
            ));
        }
        (Some(_), None) => {
            return Err(a.refuse(
                "tile_selection",
                "missing_required",
                "a tile template needs an explicit tile selection".into(),
            ));
        }
    };
    request.vertical_unit = a.opt_str("vertical_unit")?.map(|unit| vertical_unit(&unit));
    request.horizontal_crs = a
        .opt_str("horizontal_crs")?
        .map(|crs| Crs::parse_auth_string(&crs));
    request.provenance.attribution = a.opt_str("attribution")?.unwrap_or_default();
    Ok(request)
}

fn vertical_unit(name: &str) -> VerticalUnit {
    match name {
        "international_feet" => VerticalUnit::InternationalFeet,
        "us_survey_feet" => VerticalUnit::UsSurveyFeet,
        _ => VerticalUnit::Metres,
    }
}

fn source_url_describe(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let source = url_source(a)?;
    #[cfg(test)]
    let resolver = TerrainResolver {
        package_dir: None,
        // Existing logical HTTPS -> HTTP loopback engineering seam. This
        // translates a URL only; the real acquisition/range/native work runs.
        url_resolver: s.terrain_inspection_test_url_resolver.clone(),
    };
    #[cfg(not(test))]
    let resolver = TerrainResolver::default();
    describe_source(s, &source, &resolver)
}

// ------------------------------------------------------------------ layers

/// The import spec of the `terrain.layer.import` arguments other than the
/// sources: managed copy or link, the processing grid fitted to the
/// sources' extent at `resolution` metres, the initial preprocessing and
/// the initial pipeline.
fn import_spec(
    s: &Session,
    a: &mut Arguments,
    sources: Vec<TerrainSourceRequest>,
) -> Result<Gate<TerrainImportSpec>, SessionError> {
    let copy = a.bool("copy_into_map")?;
    let crs = a.str("processing_crs")?;
    let resolution_m = a.f64("resolution")?;
    let map_scale_denominator = a.f64("map_scale_denominator")?;
    let parent = match a.opt_layer_id("parent_id")? {
        Some(parent) => {
            let parent = s.existing_layer(&parent)?;
            s.check_unlocked(parent)?;
            Some(parent)
        }
        None => None,
    };
    s.check_terrain_write_constraints(
        parent.as_slice(),
        crate::constraint_edits::EditIntent::Capability,
    )?;
    Ok(Gate::Go(TerrainImportSpec {
        sources,
        ownership: if copy {
            TerrainSourceOwnership::ManagedCopy
        } else {
            TerrainSourceOwnership::Linked
        },
        processing: TerrainGridRequest::SourceExtent {
            crs: Crs::parse_auth_string(&crs),
            resolution_m,
        },
        preprocessing: initial_preprocessing(),
        map_scale_denominator,
        pipeline: None,
        parent,
        index: None,
    }))
}

/// Prepare and commit an import as one inline job of `row`; a `local`
/// import refuses every URL (a VRT's remote child) before any network
/// access.
fn run_import(
    s: &mut Session,
    a: &mut Arguments,
    row: &'static str,
    spec: TerrainImportSpec,
    local: bool,
) -> Result<Reply, SessionError> {
    let name = a.str("name")?;
    let control = TerrainReadControl::new(IMPORT_BUDGET)?;
    #[cfg(test)]
    let control = s.terrain_job_test_control.clone().unwrap_or(control);
    let mut snapshot =
        match s.snapshot_terrain_import_registered(row, spec, control, request_of(a), true)? {
            Started::New(snapshot) => snapshot,
            Started::Existing(record) => return existing(&record),
        };
    if local {
        snapshot = snapshot.with_url_resolver(local_only_url_resolver());
    }
    #[cfg(test)]
    if !local && let Some(resolver) = s.terrain_job_test_url_resolver.clone() {
        snapshot = snapshot.with_url_resolver(resolver);
    }
    let job_id = snapshot.job_id().map(ToString::to_string);
    let prepared = snapshot
        .prepare()
        .map_err(|e| remote_member(a, "sources", "terrain.layer_url.import", e))?;
    let warnings = prepared.warnings().to_vec();
    let layer = s.commit_terrain_import(prepared, &name)?;
    let summary = format!("Added terrain layer “{}”", layer.name);
    Ok(Reply::value(
        json!({"job_id": job_id, "layer": result_json(&layer)?, "warnings": warnings}),
        summary,
    ))
}

fn layer_import(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    const ROW: &str = "terrain.layer.import";
    let sources: Vec<TerrainSourceRequest> = a.get("sources")?;
    local_only(a, "sources", &sources, true)?;
    if let Some(reply) = read_only(s, ROW) {
        return Ok(reply);
    }
    let spec = gate!(import_spec(s, a, sources));
    run_import(s, a, ROW, spec, true)
}

fn layer_url_import(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    const ROW: &str = "terrain.layer_url.import";
    let source = url_source(a)?;
    // The asset store copies local numeric TIFFs only: a managed copy of a
    // remote source would fail after the download, so it is refused first.
    if a.bool("copy_into_map")? {
        return Err(a.refuse(
            "copy_into_map",
            "range",
            "a remote source is kept as a remote link: copy_into_map must be false (a managed \
             copy needs a local numeric TIFF; import one with terrain.layer.import)"
                .into(),
        ));
    }
    if let Some(reply) = read_only(s, ROW) {
        return Ok(reply);
    }
    let spec = gate!(import_spec(s, a, vec![source]));
    run_import(s, a, ROW, spec, false)
}

fn layer_get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(s, a, "layer_id", "terrain.layer.get", false));
    let summary = s.terrain_summary(&id)?;
    let text = format!(
        "{} source(s), {} node(s), {} diagnostic(s)",
        summary.document.sources.len(),
        summary.document.pipeline.nodes.len(),
        summary.diagnostics.len()
    );
    Ok(Reply::value(result_json(&summary)?, text))
}

fn layer_check(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(
        s,
        a,
        "layer_id",
        "terrain.layer.check",
        false
    ));
    let diagnostics = Session::validate_terrain_document(&s.terrain_document(&id)?);
    let summary = format!("{} diagnostic(s)", diagnostics.len());
    Ok(Reply::value(result_json(&diagnostics)?, summary))
}

fn layer_remove(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(
        s,
        a,
        "layer_id",
        "terrain.layer.remove",
        true
    ));
    s.remove_terrain_layer(&id)?;
    Ok(Reply::value(Value::Null, "Terrain layer removed"))
}

// ---------------------------------------------------------------- pipeline

fn scale_set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(s, a, "layer_id", "terrain.scale.set", true));
    let scale = a.f64("map_scale_denominator")?;
    let command = s.prepare_terrain_scale(&id, scale)?;
    let changed = s.execute_terrain_command(command)?;
    Ok(Reply::value(
        changed,
        format!("Terrain map scale 1:{scale}"),
    ))
}

fn pipeline_get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(
        s,
        a,
        "layer_id",
        "terrain.pipeline.get",
        false
    ));
    let pipeline = s.terrain_document(&id)?.pipeline;
    let summary = format!("{} node(s)", pipeline.nodes.len());
    Ok(Reply::value(result_json(&pipeline)?, summary))
}

fn pipeline_set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(
        s,
        a,
        "layer_id",
        "terrain.pipeline.set",
        true
    ));
    let pipeline: TerrainPipeline = a.get("pipeline")?;
    let scale = a.opt_f64("map_scale_denominator")?;
    let command = s.prepare_terrain_pipeline(&id, pipeline, scale)?;
    let changed = s.execute_terrain_command(command)?;
    Ok(Reply::value(changed, "Terrain pipeline replaced"))
}

fn pipeline_check(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(
        s,
        a,
        "layer_id",
        "terrain.pipeline.check",
        false
    ));
    let pipeline: TerrainPipeline = a.get("pipeline")?;
    let scale = a.opt_f64("map_scale_denominator")?;
    let mut document = s.terrain_document(&id)?;
    document.pipeline = pipeline;
    if let Some(scale) = scale {
        document.map_scale_denominator = Some(scale);
    }
    let errors = terrain_editor_diagnostics(&document);
    let summary = if errors.is_empty() {
        "The candidate is valid on this terrain's fixed grid".to_string()
    } else {
        format!("{} problem(s)", errors.len())
    };
    Ok(Reply::value(json!(errors), summary))
}

/// `dem` as a local source in `vertical_unit`; a URL is refused.
fn run_source(a: &mut Arguments) -> Result<TerrainSourceRequest, SessionError> {
    let dem = a.str("dem")?;
    if dem.contains("://") {
        return Err(a.refuse(
            "dem",
            "format",
            "terrain.pipeline.run reads a local DEM path".into(),
        ));
    }
    let unit = a.str("vertical_unit")?;
    let mut source = TerrainSourceRequest::linked(dem);
    source.vertical_unit = Some(vertical_unit(&unit));
    Ok(source)
}

fn backend(a: &mut Arguments) -> Result<Backend, SessionError> {
    Ok(match a.opt_str("backend")?.as_deref() {
        Some("cpu") => Backend::Cpu,
        Some("metal") => Backend::RequireMetal,
        _ => Backend::Auto,
    })
}

fn budget_bytes(a: &mut Arguments) -> Result<u64, SessionError> {
    Ok(a.opt_u64("budget_bytes")?.unwrap_or(256 * 1024 * 1024))
}

fn pipeline_run(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let source = run_source(a)?;
    let pipeline: Option<TerrainPipeline> = a.opt("pipeline")?;
    let run = TerrainRunRequest {
        source,
        pipeline,
        map_scale_denominator: a.opt_f64("map_scale")?.unwrap_or(25_000.),
        grid: carto_core::terrain::ProcessingGrid {
            crs: Crs::parse_auth_string(&a.str("processing_crs")?),
            origin: [a.f64("origin_x")?, a.f64("origin_y")?],
            resolution_m: a.f64("resolution")?,
            width: a.u64("width")?,
            height: a.u64("height")?,
        },
        tile_size: a.opt("tile_size")?.unwrap_or(512),
        backend: backend(a)?,
    };
    let budget = budget_bytes(a)?;
    let started = s
        .run_terrain_pipeline_job(run, budget, request_of(a))
        .map_err(|e| remote_member(a, "dem", "terrain.layer_url.import", e))?;
    match started {
        Started::New(report) => {
            let summary = format!(
                "{} tile(s), {} valid cell(s)",
                report["tiles"], report["valid_cells"]
            );
            Ok(Reply::value(report, summary))
        }
        Started::Existing(record) => existing(&record),
    }
}

fn benchmark_run(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let width = a
        .opt_u64("width")?
        .unwrap_or(crate::terrain_execution::AGENT_BENCHMARK_DEFAULT_SIZE);
    let height = a
        .opt_u64("height")?
        .unwrap_or(crate::terrain_execution::AGENT_BENCHMARK_DEFAULT_SIZE);
    let tile_size = a.opt("tile_size")?.unwrap_or(512);
    let backend = backend(a)?;
    let budget = budget_bytes(a)?;
    let maximum = crate::terrain_execution::AGENT_BENCHMARK_MAX_SIZE;
    for (name, size) in [("width", width), ("height", height)] {
        if size == 0 || size > maximum {
            return Err(a.refuse(
                name,
                "range",
                format!("agent benchmark dimensions must be 1..{maximum}"),
            ));
        }
    }
    crate::terrain_execution::validate_agent_benchmark(width, height, tile_size)
        .map_err(|error| a.refuse("tile_size", "range", error.to_string()))?;
    match s.terrain_benchmark_job((width, height), tile_size, backend, budget, request_of(a))? {
        Started::New(report) => Ok(Reply::value(
            result_json(&report)?,
            format!("Benchmarked {width} × {height} cells"),
        )),
        Started::Existing(record) => existing(&record),
    }
}

fn kernel_describe(_s: &mut Session, _a: &mut Arguments) -> Result<Reply, SessionError> {
    let info = crate::terrain_execution::compiled_kernel_info();
    let summary = format!("Kernel {}", info.build_id);
    Ok(Reply::value(result_json(&info)?, summary))
}

// -------------------------------------------------------------------- nodes

fn catalog_list(_s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let catalog = terrain_operation_catalog()?;
    let default_node = match a.opt_str("key")? {
        Some(key) => {
            if !catalog.iter().any(|e| e.key == key) {
                return Err(a.refuse(
                    "key",
                    "enum",
                    format!("no terrain operation has the key {key:?}"),
                ));
            }
            Some(result_json(&default_terrain_node(&key, &[], None)?)?)
        }
        None => None,
    };
    let summary = format!("{} operation(s)", catalog.len());
    Ok(Reply::value(
        json!({"catalog": result_json(&catalog)?, "default_node": default_node}),
        summary,
    ))
}

fn node_list(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(s, a, "layer_id", "terrain.node.list", false));
    let nodes = s.terrain_editor_node_summaries(&id)?;
    let summary = format!("{} node(s)", nodes.len());
    Ok(Reply::value(result_json(&nodes)?, summary))
}

fn node_describe(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(
        s,
        a,
        "layer_id",
        "terrain.node.describe",
        false
    ));
    let node: TerrainNode = a.get("node")?;
    let scale = match a.opt_f64("map_scale_denominator")? {
        Some(scale) => scale,
        None => s.terrain_settings(&id)?.map_scale_denominator,
    };
    let key = terrain_operation_key(&node)?;
    let details = s.terrain_node_effective_details(&id, &node, scale)?;
    Ok(Reply::value(
        json!({
            "key": key,
            "parameters": result_json(&terrain_node_parameters(&node)?)?,
            "ports": result_json(&terrain_node_ports(&node)?)?,
            "effective_details": details,
        }),
        format!("{key} at 1:{scale}"),
    ))
}

fn node_set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(s, a, "layer_id", "terrain.node.set", true));
    let node: TerrainNode = a.get("node")?;
    gate!(require_node(s, &id, "node", node.id));
    let command = s.prepare_terrain_node(&id, node)?;
    let changed = s.execute_terrain_command(command)?;
    Ok(Reply::value(changed, "Terrain node replaced"))
}

/// The node `node` of layer `id` now, as JSON.
fn node_of(s: &Session, id: &str, node: TerrainNodeId) -> Result<Value, SessionError> {
    let document = s.terrain_document(id)?;
    let node = document
        .pipeline
        .nodes
        .iter()
        .find(|n| n.id == node)
        .ok_or_else(|| SessionError::Other("terrain node not found".into()))?;
    result_json(node)
}

fn node_set_parameter(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(
        s,
        a,
        "layer_id",
        "terrain.node.set_parameter",
        true
    ));
    let node: TerrainNodeId = a.get("node_id")?;
    let key = a.str("key")?;
    let value: TerrainParameterValue = a.get("value")?;
    gate!(require_node(s, &id, "node_id", node));
    let command = s.prepare_terrain_node_parameter(&id, node, &key, value)?;
    s.execute_terrain_command(command)?;
    Ok(Reply::value(node_of(s, &id, node)?, format!("Set {key}")))
}

fn node_set_port(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(
        s,
        a,
        "layer_id",
        "terrain.node.set_port",
        true
    ));
    let node: TerrainNodeId = a.get("node_id")?;
    let key = a.str("key")?;
    let input: Option<TerrainInput> = a.opt("input")?;
    gate!(require_node(s, &id, "node_id", node));
    let command = s.prepare_terrain_node_port(&id, node, &key, input)?;
    s.execute_terrain_command(command)?;
    let summary = if input.is_some() {
        format!("Connected {key}")
    } else {
        format!("Disconnected {key}")
    };
    Ok(Reply::value(node_of(s, &id, node)?, summary))
}

fn node_add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(s, a, "layer_id", "terrain.node.add", true));
    let node: TerrainNode = a.get("node")?;
    let index: usize = a.get("index")?;
    let command = s.prepare_terrain_node_add(&id, node, index)?;
    s.execute_terrain_command(command)?;
    Ok(Reply::value(pipeline_of(s, &id)?, "Terrain node added"))
}

fn node_remove(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(s, a, "layer_id", "terrain.node.remove", true));
    let node: TerrainNodeId = a.get("node_id")?;
    let replacement: Option<TerrainInput> = a.opt("replacement")?;
    gate!(require_node(s, &id, "node_id", node));
    let command = s.prepare_terrain_node_remove(&id, node, replacement)?;
    s.execute_terrain_command(command)?;
    Ok(Reply::value(pipeline_of(s, &id)?, "Terrain node removed"))
}

fn node_move(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(s, a, "layer_id", "terrain.node.move", true));
    let order: Vec<TerrainNodeId> = a.get("order")?;
    let command = s.prepare_terrain_node_order(&id, &order)?;
    let changed = s.execute_terrain_command(command)?;
    Ok(Reply::value(changed, "Terrain nodes reordered"))
}

fn node_set_enabled(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(
        s,
        a,
        "layer_id",
        "terrain.node.set_enabled",
        true
    ));
    let node: TerrainNodeId = a.get("node_id")?;
    let enabled = a.bool("enabled")?;
    let bypass: Option<TerrainInput> = a.opt("bypass")?;
    gate!(require_node(s, &id, "node_id", node));
    let command = s.prepare_terrain_node_enabled(&id, node, enabled, bypass)?;
    let changed = s.execute_terrain_command(command)?;
    let summary = if enabled {
        "Terrain node enabled"
    } else {
        "Terrain node disabled"
    };
    Ok(Reply::value(changed, summary))
}

fn output_set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(s, a, "layer_id", "terrain.output.set", true));
    let output: TerrainInput = a.get("output")?;
    let command = s.prepare_terrain_output(&id, output)?;
    s.execute_terrain_command(command)?;
    Ok(Reply::value(pipeline_of(s, &id)?, "Terrain output set"))
}

fn tone_add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(s, a, "layer_id", "terrain.tone.add", true));
    let shade: TerrainInput = a.get("shade")?;
    let kind = a.str("kind")?;
    let command = s.prepare_terrain_tone(&id, shade, &kind)?;
    s.execute_terrain_command(command)?;
    Ok(Reply::value(pipeline_of(s, &id)?, format!("Added {kind}")))
}

fn lake_flattening_add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(
        s,
        a,
        "layer_id",
        "terrain.lake_flattening.add",
        true
    ));
    let shade: TerrainInput = a.get("shade")?;
    let polygon = a.layer_id("polygon_layer")?;
    let polygon: LayerId = s.existing_layer(&polygon)?;
    let filter = a.opt_str("filter")?;
    let feather = a.f64("feather")?;
    let command = s.prepare_terrain_lake_flattening(&id, shade, polygon, filter, feather)?;
    s.execute_terrain_command(command)?;
    Ok(Reply::value(pipeline_of(s, &id)?, "Added lake flattening"))
}

fn tint_add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(s, a, "layer_id", "terrain.tint.add", true));
    let shade: TerrainInput = a.get("shade")?;
    let elevation: TerrainInput = a.get("elevation")?;
    let strength = a.f64("strength")?;
    let command = s.prepare_terrain_tint(&id, shade, elevation, strength)?;
    s.execute_terrain_command(command)?;
    Ok(Reply::value(pipeline_of(s, &id)?, "Added hypsometric tint"))
}

// ------------------------------------------------------- editor and compare

fn editor_preview(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(
        s,
        a,
        "layer_id",
        "terrain.editor.preview",
        true
    ));
    s.check_terrain_write_constraints(
        &[s.existing_layer(&id)?],
        crate::constraint_edits::EditIntent::Capability,
    )?;
    let pipeline: TerrainPipeline = a.get("pipeline")?;
    let scale = match a.opt_f64("map_scale_denominator")? {
        Some(scale) => scale,
        None => s.terrain_settings(&id)?.map_scale_denominator,
    };
    let command = s.prepare_terrain_editor_candidate(&id, pipeline, Some(scale))?;
    #[cfg(test)]
    if let Some(gate) = s.terrain_job_before_publication.take() {
        gate.hold();
    }
    let changed = s.execute_terrain_command(command)?;
    Ok(Reply::value(
        changed,
        "Validated and committed the terrain candidate",
    ))
}

fn compare_toggle(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(
        s,
        a,
        "layer_id",
        "terrain.compare.toggle",
        false
    ));
    let enabled = a.bool("enabled")?;
    let changed = s.set_terrain_comparison(&id, enabled)?;
    if !changed {
        return Ok(Reply::Outcome(Outcome::Unchanged {
            revision: s.revision(),
        }));
    }
    Ok(Reply::Outcome(Outcome::Success {
        revision: s.revision(),
        result: json!(true),
        summary: if enabled {
            "Showing the original terrain".into()
        } else {
            "Showing the edited terrain".into()
        },
    }))
}

fn baseline_revert(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(
        s,
        a,
        "layer_id",
        "terrain.baseline.revert",
        true
    ));
    // A locked layer is refused as every edit's, whether or not an
    // original was captured.
    s.check_unlocked(s.existing_layer(&id)?)?;
    let Some(baseline) = s.terrain_comparison_baseline(&id) else {
        return Ok(Reply::Outcome(Outcome::problem(
            "/layer_id",
            "missing_target",
            "no original captured for this layer in this session: terrain.compare.toggle \
             captures it the first time it is used on the layer"
                .to_string(),
        )));
    };
    let changed = s.reset_terrain_to_baseline(&baseline)?;
    Ok(Reply::value(
        changed,
        "Reset to the original terrain settings",
    ))
}

// ------------------------------------------------------------------ presets

fn sorted(mut presets: Vec<TerrainPreset>) -> Vec<TerrainPreset> {
    presets.sort_by(|a, b| a.id.cmp(&b.id));
    presets
}

fn preset_list(s: &mut Session, _a: &mut Arguments) -> Result<Reply, SessionError> {
    let presets = sorted(s.list_terrain_presets());
    let summary = format!("{} preset(s)", presets.len());
    Ok(Reply::value(result_json(&presets)?, summary))
}

fn builtin_preset_list(_s: &mut Session, _a: &mut Arguments) -> Result<Reply, SessionError> {
    let presets = sorted(crate::terrain::builtin_terrain_presets()?);
    let summary = format!("{} built-in preset(s)", presets.len());
    Ok(Reply::value(result_json(&presets)?, summary))
}

fn preset_save(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(s, a, "layer_id", "terrain.preset.save", true));
    let name = a.str("name")?;
    let changed = s.save_new_terrain_preset(&id, &name)?;
    Ok(Reply::value(changed, format!("Saved preset “{name}”")))
}

fn preset_set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(s, a, "layer_id", "terrain.preset.set", true));
    let name = a.str("name")?;
    let revision: u32 = a.get("expected_revision")?;
    let changed = s.replace_terrain_preset(&id, &name, revision)?;
    Ok(Reply::value(changed, format!("Replaced preset “{name}”")))
}

fn preset_rename(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    if let Some(reply) = read_only(s, "terrain.preset.rename") {
        return Ok(reply);
    }
    let name = a.str("name")?;
    let revision: u32 = a.get("expected_revision")?;
    let new_name = a.str("new_name")?;
    let changed = s.rename_terrain_preset(&name, revision, &new_name)?;
    Ok(Reply::value(
        changed,
        format!("Renamed preset to “{new_name}”"),
    ))
}

fn preset_add_copy(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    if let Some(reply) = read_only(s, "terrain.preset.add_copy") {
        return Ok(reply);
    }
    let name = a.str("name")?;
    let revision: u32 = a.get("expected_revision")?;
    let new_name = a.str("new_name")?;
    let changed = s.duplicate_terrain_preset(&name, revision, &new_name)?;
    Ok(Reply::value(
        changed,
        format!("Copied preset to “{new_name}”"),
    ))
}

fn preset_import(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    if let Some(reply) = read_only(s, "terrain.preset.import") {
        return Ok(reply);
    }
    let preset: TerrainPreset = a.get("preset")?;
    let name = preset.id.clone();
    let changed = s.put_terrain_preset(preset)?;
    Ok(Reply::value(changed, format!("Imported preset “{name}”")))
}

fn preset_remove(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    if let Some(reply) = read_only(s, "terrain.preset.remove") {
        return Ok(reply);
    }
    let name = a.str("name")?;
    let changed = s.remove_terrain_preset(&name)?;
    Ok(Reply::value(changed, format!("Removed preset “{name}”")))
}

fn preset_apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(
        s,
        a,
        "layer_id",
        "terrain.preset.apply",
        true
    ));
    let name = a.str("name")?;
    let preset = s.terrain_preset(&name)?;
    let command = s.prepare_terrain_preset_apply(&id, &preset)?;
    let changed = s.execute_terrain_command(command)?;
    Ok(Reply::value(changed, format!("Applied preset “{name}”")))
}

fn builtin_preset_apply(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(
        s,
        a,
        "layer_id",
        "terrain.builtin_preset.apply",
        true
    ));
    let name = a.str("name")?;
    let preset = crate::terrain::builtin_terrain_preset(&name)?;
    let command = s.prepare_terrain_preset_apply(&id, &preset)?;
    let changed = s.execute_terrain_command(command)?;
    Ok(Reply::value(
        changed,
        format!("Applied built-in preset {name}"),
    ))
}

// ------------------------------------------------------ masks and sources

fn mask_list(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(s, a, "layer_id", "terrain.mask.list", false));
    let masks = s.terrain_mask_metadata(&id)?;
    let summary = format!("{} mask(s)", masks.len());
    Ok(Reply::value(result_json(&masks)?, summary))
}

fn mask_verify(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(
        s,
        a,
        "layer_id",
        "terrain.mask.verify",
        false
    ));
    if let Some(reply) = remote_layer(s, a, &id, "terrain.mask.verify")? {
        return Ok(reply);
    }
    let control = TerrainReadControl::new(IMPORT_BUDGET)?;
    #[cfg(test)]
    let control = s.terrain_job_test_control.clone().unwrap_or(control);
    match s.verify_terrain_masks_registered(&id, control, request_of(a))? {
        Started::New((job, dependencies)) => {
            let summary = format!("{} mask dependency(ies) prepared", dependencies.len());
            Ok(Reply::value(
                json!({"job_id": job.as_str(), "dependencies": result_json(&dependencies)?}),
                summary,
            ))
        }
        Started::Existing(record) => existing(&record),
    }
}

fn source_verify(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(
        s,
        a,
        "layer_id",
        "terrain.source.verify",
        false
    ));
    if let Some(reply) = remote_layer(s, a, &id, "terrain.source.verify")? {
        return Ok(reply);
    }
    let control = TerrainReadControl::new(IMPORT_BUDGET)?;
    #[cfg(test)]
    let control = s.terrain_job_test_control.clone().unwrap_or(control);
    match s.verify_terrain_sources_local_registered(&id, control, request_of(a))? {
        Started::New((job, verification)) => {
            let summary = if verification.ready {
                "Every recorded input reopened at its recorded revision".to_string()
            } else {
                format!("{} problem(s)", verification.diagnostics.len())
            };
            Ok(Reply::value(
                json!({
                    "job_id": job.as_str(),
                    "ready": verification.ready,
                    "diagnostics": verification.diagnostics,
                }),
                summary,
            ))
        }
        Started::Existing(record) => existing(&record),
    }
}

// --------------------------------------------------------- render and jobs

fn render_status_get(s: &mut Session, _a: &mut Arguments) -> Result<Reply, SessionError> {
    let statuses = s.terrain_render_status();
    let summary = format!("{} terrain render request(s)", statuses.len());
    Ok(Reply::value(result_json(&statuses)?, summary))
}

fn render_control(
    s: &mut Session,
    a: &mut Arguments,
    row: &str,
    cancel: bool,
) -> Result<Reply, SessionError> {
    let id = gate!(terrain_layer(s, a, "layer_id", row, false));
    let request = a.str("request_id")?;
    let done = if cancel {
        s.cancel_terrain_render(&id, &request)?
    } else {
        s.retry_terrain_render(&id, &request)?
    };
    Ok(Reply::Outcome(Outcome::Success {
        revision: s.revision(),
        result: json!(done),
        summary: match (cancel, done) {
            (true, true) => "Terrain render cancelled".into(),
            (false, true) => "Terrain render retried".into(),
            _ => "Nothing to change for this request".into(),
        },
    }))
}

fn render_cancel(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    render_control(s, a, "terrain.render.cancel", true)
}

fn render_retry(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    render_control(s, a, "terrain.render.retry", false)
}

fn operation_cancel(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let job = a.str("job_id")?;
    let acknowledged = match s.cancel_terrain_operation(&job) {
        Ok(acknowledged) => acknowledged,
        Err(SessionError::JobNotFound(_)) => {
            return Ok(Reply::Outcome(Outcome::problem(
                "/job_id",
                "missing_target",
                format!("no job has the id {job}; job.registry.list lists them"),
            )));
        }
        Err(e) => return Err(e),
    };
    Ok(Reply::Outcome(Outcome::Success {
        revision: s.revision(),
        result: json!({"job_id": job, "acknowledged": acknowledged}),
        summary: if acknowledged {
            "Cancel acknowledged".into()
        } else {
            "The job had already ended".into()
        },
    }))
}

// ------------------------------------------------------- contours, classes

fn aoi(a: &mut Arguments) -> Result<Option<GridWindow>, SessionError> {
    a.opt("aoi")
}

/// Source, replacement and parent of a generation, each an existing layer
/// (`missing_target` at its argument otherwise).
fn generation_layers(
    s: &Session,
    a: &mut Arguments,
) -> Result<(LayerId, Option<LayerId>, Option<LayerId>), SessionError> {
    let source = s.existing_layer(&a.layer_id("source_layer_id")?)?;
    let replace = match a.opt_layer_id("replace_layer_id")? {
        Some(id) => Some(s.existing_layer(&id)?),
        None => None,
    };
    let parent = match a.opt_layer_id("parent_id")? {
        Some(id) => Some(s.existing_layer(&id)?),
        None => None,
    };
    // Locks are a metadata prerequisite, before local descriptor/native
    // preflight. A refused destination never grants source acquisition.
    s.check_unlocked(source)?;
    if let Some(id) = replace {
        s.check_unlocked(id)?;
    }
    if let Some(id) = parent {
        s.check_unlocked(id)?;
    }
    s.check_terrain_write_constraints(
        &[Some(source), replace, parent]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>(),
        crate::constraint_edits::EditIntent::Capability,
    )?;
    Ok((source, replace, parent))
}

/// The contour settings of the arguments: exactly one of `interval_m` and
/// `interval_ft`, the base in the same unit.
fn contour_settings(a: &mut Arguments) -> Result<ContourSettings, SessionError> {
    let metres = a.opt_f64("interval_m")?;
    let feet = a.opt_f64("interval_ft")?;
    let base_m = a.opt_f64("base_m")?;
    let base_ft = a.opt_f64("base_ft")?;
    let (interval, base, unit) = match (metres, feet) {
        (Some(_), Some(_)) | (None, None) => {
            return Err(a.refuse(
                "interval_m",
                "missing_required",
                "give exactly one of interval_m and interval_ft".into(),
            ));
        }
        (Some(interval), None) => {
            if base_ft.is_some() {
                return Err(a.refuse(
                    "base_ft",
                    "unknown_field",
                    "base_ft goes with interval_ft; use base_m with interval_m".into(),
                ));
            }
            (interval, base_m.unwrap_or(0.), ContourUnit::Metres)
        }
        (None, Some(interval)) => {
            if base_m.is_some() {
                return Err(a.refuse(
                    "base_m",
                    "unknown_field",
                    "base_m goes with interval_m; use base_ft with interval_ft".into(),
                ));
            }
            (
                interval,
                base_ft.unwrap_or(0.),
                ContourUnit::InternationalFeet,
            )
        }
    };
    Ok(ContourSettings {
        interval,
        base,
        unit,
        index_every: a.opt("index_every")?.unwrap_or(5),
        index_offset: a.opt("index_offset")?.unwrap_or(0),
        simplification: a
            .opt_f64("simplify_tolerance")?
            .map(|tolerance_m| ContourSimplification::DouglasPeuckerV1 { tolerance_m })
            .unwrap_or(ContourSimplification::None),
    })
}

fn contours_run(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    const ROW: &str = "terrain.contours.run";
    let settings = contour_settings(a)?;
    let aoi = aoi(a)?;
    let name = a.str("name")?;
    if let Some(reply) = read_only(s, ROW) {
        return Ok(reply);
    }
    let (source, replace, parent) = generation_layers(s, a)?;
    if let Some(reply) = remote_layer(s, a, &source.to_string(), ROW)? {
        return Ok(reply);
    }
    let spec = ContourSpec {
        source,
        aoi,
        settings,
        parent,
        replace,
    };
    let control = TerrainReadControl::new(DERIVED_BUDGET)?;
    #[cfg(test)]
    let control = s.terrain_job_test_control.clone().unwrap_or(control);
    let snapshot = match s.snapshot_contours_registered(spec, control, request_of(a), true)? {
        Started::New(snapshot) => snapshot,
        Started::Existing(record) => return existing(&record),
    };
    let job_id = snapshot.job_id().map(ToString::to_string);
    let prepared = snapshot
        .with_url_resolver(local_only_url_resolver())
        .prepare()?;
    let descriptor = prepared.descriptor().clone();
    let layer = s.commit_contours(prepared, &name)?;
    Ok(Reply::value(
        json!({
            "job_id": job_id,
            "layer": result_json(&layer)?,
            "feature_count": descriptor.feature_count,
        }),
        format!(
            "Generated {} contour line(s) in “{}”",
            descriptor.feature_count, layer.name
        ),
    ))
}

fn classes_run(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    const ROW: &str = "terrain.classes.run";
    let mut settings = match a.str("kind")?.as_str() {
        "aspect" => ClassSettings::aspect(),
        _ => ClassSettings::slope(),
    };
    settings.boundaries_deg = a.get("boundaries")?;
    let aoi = aoi(a)?;
    let name = a.str("name")?;
    if let Some(reply) = read_only(s, ROW) {
        return Ok(reply);
    }
    let (source, replace, parent) = generation_layers(s, a)?;
    if let Some(reply) = remote_layer(s, a, &source.to_string(), ROW)? {
        return Ok(reply);
    }
    let spec = ClassSpec {
        source,
        aoi,
        settings,
        parent,
        replace,
    };
    let control = TerrainReadControl::new(DERIVED_BUDGET)?;
    #[cfg(test)]
    let control = s.terrain_job_test_control.clone().unwrap_or(control);
    let snapshot = match s.snapshot_classes_registered(spec, control, request_of(a), true)? {
        Started::New(snapshot) => snapshot,
        Started::Existing(record) => return existing(&record),
    };
    let job_id = snapshot.job_id().map(ToString::to_string);
    let prepared = snapshot
        .with_url_resolver(local_only_url_resolver())
        .prepare()?;
    let descriptor = prepared.descriptor().clone();
    let layer = s.commit_classes(prepared, &name)?;
    Ok(Reply::value(
        json!({
            "job_id": job_id,
            "layer": result_json(&layer)?,
            "feature_count": descriptor.feature_count,
        }),
        format!(
            "Generated {} class polygon(s) in “{}”",
            descriptor.feature_count, layer.name
        ),
    ))
}

fn surface_recipe_get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.layer_id("layer_id")?;
    let recipe = s.terrain_surface_recipe(&id)?;
    Ok(Reply::value(
        json!({ "recipe": result_json(&recipe)? }),
        if recipe.is_some() {
            "Stored terrain surface parameters"
        } else {
            "No terrain surface recipe on this layer"
        },
    ))
}

fn surface_run(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    const ROW: &str = "terrain.surface.run";
    let id = gate!(terrain_layer(s, a, "source_layer_id", ROW, true));
    let source = s.existing_layer(&id)?;
    s.check_unlocked(source)?;
    s.check_terrain_write_constraints(&[source], crate::constraint_edits::EditIntent::Capability)?;
    let recipe = carto_core::TerrainSurfaceRecipe {
        source_layer: source,
        azimuth_deg: a.f64("azimuth_deg")?,
        altitude_deg: a.f64("altitude_deg")?,
        z_factor: a.f64("z_factor")?,
        fill_small_voids: a.bool("fill_small_voids")?,
        contour_interval_m: a.f64("contour_interval_m")?,
    };
    recipe.validate().map_err(SessionError::Other)?;
    let publish = a.bool("add_to_map")?;
    let name = a.str("name")?;
    if publish && (name.trim().is_empty() || name.chars().any(char::is_control)) {
        return Err(a.refuse(
            "name",
            "invalid_name",
            "Choose a nonempty result group name".into(),
        ));
    }
    if let Some(reply) = remote_layer(s, a, &id, ROW)? {
        return Ok(reply);
    }
    let control = TerrainReadControl::new(DERIVED_BUDGET)?;
    #[cfg(test)]
    let control = s.terrain_job_test_control.clone().unwrap_or(control);
    let snapshot =
        match s.snapshot_terrain_surface_registered(recipe, control, request_of(a), true)? {
            Started::New(snapshot) => snapshot,
            Started::Existing(record) => return existing(&record),
        };
    let id = snapshot.job_id().as_str().to_owned();
    let prepared = snapshot.prepare()?;
    let mut report = json!({"job_id": id, "published": publish, "contour_count": prepared.contour_count(),
        "preview_width": prepared.preview_width, "preview_height": prepared.preview_height });
    if publish {
        let layer = s.commit_terrain_surface(prepared, &name)?;
        report["layer"] = result_json(&layer)?;
        Ok(Reply::value(
            report,
            format!("Added terrain surface group “{}”", layer.name),
        ))
    } else {
        prepared.finish_preview()?;
        Ok(Reply::value(report, "Computed terrain surface preview"))
    }
}

fn contour_source_describe(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.layer_id("layer_id")?;
    s.existing_layer(&id)?;
    let info = s.contour_source_info(&id)?;
    let summary = format!("{} × {} samples", info.width, info.height);
    Ok(Reply::value(result_json(&info)?, summary))
}

fn class_source_describe(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.layer_id("layer_id")?;
    s.existing_layer(&id)?;
    let info = s.class_source_info(&id)?;
    let summary = format!("{} × {} samples", info.width, info.height);
    Ok(Reply::value(result_json(&info)?, summary))
}

fn vector_lineage(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.layer_id("layer_id")?;
    let lineage = s.terrain_vector_lineage(&id)?;
    Ok(Reply::value(
        json!({"lineage": result_json(&lineage)?}),
        if lineage.is_some() {
            "Complete stored terrain-vector lineage; source readiness is not verified"
        } else {
            "Ordinary vector layer; no terrain lineage is recorded"
        },
    ))
}

// ------------------------------------------- source replacement (#318)

/// The `accept` codes, each a blocking conflict code.
fn accept_of(a: &mut Arguments) -> Result<Vec<crate::TerrainConflictCode>, SessionError> {
    let names: Option<Vec<String>> = a.opt("accept")?;
    names
        .unwrap_or_default()
        .iter()
        .map(|name| match crate::TerrainConflictCode::parse(name) {
            Some(code) if code.blocking() => Ok(code),
            _ => Err(a.refuse(
                "accept",
                "enum",
                format!("{name:?} is not a blocking conflict code"),
            )),
        })
        .collect()
}

/// A replacement or relink's reply.
fn source_outcome(
    s: &Session,
    started: Started<crate::TerrainSourceOutcome>,
    with_conflicts: bool,
) -> Result<Reply, SessionError> {
    let outcome = match started {
        Started::New(outcome) => outcome,
        Started::Existing(record) => return existing(&record),
    };
    let label = s.undo_label().unwrap_or_default().to_string();
    let mut value = json!({
        "job_id": outcome.job_id.as_str(),
        "layer": result_json(&outcome.layer)?,
        "warnings": outcome.warnings,
    });
    if with_conflicts {
        let count = s.terrain_document(&outcome.layer.id)?.sources.len();
        value["conflicts"] = result_json(&outcome.conflicts)?;
        value["source_count"] = json!(count);
    }
    Ok(Reply::value(value, label))
}

fn source_set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    const ROW: &str = "terrain.source.set";
    let id = gate!(terrain_layer(s, a, "layer_id", ROW, true));
    let sources: Option<Vec<TerrainSourceRequest>> = a.opt("sources")?;
    let sources = sources.unwrap_or_default();
    local_only(a, "sources", &sources, true)?;
    let from_layer_id = a.opt_layer_id("from_layer_id")?;
    let copy = a.opt_bool("copy_into_map")?.unwrap_or(true);
    let accept = accept_of(a)?;
    let layer = s.existing_layer(&id)?;
    s.check_unlocked(layer)?;
    s.check_terrain_write_constraints(&[layer], crate::constraint_edits::EditIntent::Capability)?;
    let spec = crate::TerrainReplacementSpec {
        sources,
        from_layer_id,
        ownership: if copy {
            TerrainSourceOwnership::ManagedCopy
        } else {
            TerrainSourceOwnership::Linked
        },
        accept,
    };
    let control = TerrainReadControl::new(IMPORT_BUDGET)?;
    #[cfg(test)]
    let control = s.terrain_job_test_control.clone().unwrap_or(control);
    let started = s
        .run_terrain_source_replacement(&id, spec, control, request_of(a))
        .map_err(|e| remote_member(a, "sources", "terrain.layer_url.import", e))?;
    source_outcome(s, started, true)
}

fn source_link_set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    const ROW: &str = "terrain.source_link.set";
    let id = gate!(terrain_layer(s, a, "layer_id", ROW, true));
    let mode = a.str("mode")?;
    let path = match a.opt_str("path")? {
        Some(_) => Some(a.local_path("path")?),
        None => None,
    };
    let index = a.opt_u64("source_index")?.unwrap_or(0);
    let mode = match (mode.as_str(), path) {
        ("linked", Some(path)) => crate::TerrainLinkMode::Linked { path },
        ("linked", None) => {
            return Err(a.refuse(
                "path",
                "missing_required",
                "mode linked needs the path of the file to link".into(),
            ));
        }
        _ => crate::TerrainLinkMode::Managed,
    };
    let layer = s.existing_layer(&id)?;
    s.check_unlocked(layer)?;
    s.check_terrain_write_constraints(&[layer], crate::constraint_edits::EditIntent::Capability)?;
    let control = TerrainReadControl::new(IMPORT_BUDGET)?;
    #[cfg(test)]
    let control = s.terrain_job_test_control.clone().unwrap_or(control);
    let index = usize::try_from(index).unwrap_or(usize::MAX);
    let started = s
        .run_terrain_relink(&id, mode, index, control, request_of(a))
        .map_err(|e| remote_member(a, "path", "terrain.offline.run", e))?;
    source_outcome(s, started, false)
}

fn source_conflict_list(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    const ROW: &str = "terrain.source_conflict.list";
    let id = gate!(terrain_layer(s, a, "layer_id", ROW, false));
    let sources: Option<Vec<TerrainSourceRequest>> = a.opt("sources")?;
    if let Some(sources) = &sources {
        local_only(a, "sources", sources, true)?;
    }
    let control = TerrainReadControl::new(IMPORT_BUDGET)?;
    let report = s
        .terrain_source_conflicts(&id, sources.as_deref(), &control)
        .map_err(|e| remote_member(a, "sources", "terrain.layer_url.import", e))?;
    let blocking = report.conflicts.iter().filter(|c| c.blocking).count();
    let summary = format!(
        "{} conflict(s), {blocking} blocking; retouch: {}",
        report.conflicts.len(),
        report.retouch
    );
    Ok(Reply::value(result_json(&report)?, summary))
}

fn offline_run(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    const ROW: &str = "terrain.offline.run";
    let id = gate!(terrain_layer(s, a, "layer_id", ROW, true));
    let request = request_of(a);
    if let Some(record) = s.existing_job(&request) {
        return existing(&record);
    }
    let layer = s.existing_layer(&id)?;
    s.check_unlocked(layer)?;
    s.check_terrain_write_constraints(&[layer], crate::constraint_edits::EditIntent::Capability)?;
    #[allow(unused_mut)]
    let mut options = crate::TerrainOfflineOptions::default();
    #[cfg(test)]
    {
        options.url_resolver = s.terrain_job_test_url_resolver.clone();
    }
    let outcome = match s.run_terrain_offline(&id, request, options)? {
        Started::New(outcome) => outcome,
        Started::Existing(record) => return existing(&record),
    };
    let summary = format!(
        "Prepared “{}” offline: {} file(s) copied into the map, {} bytes downloaded",
        s.layer(&id)?.name,
        outcome.materialised.len(),
        outcome.bytes
    );
    Ok(Reply::value(result_json(&outcome)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("terrain.baseline.revert", baseline_revert),
    ("terrain.benchmark.run", benchmark_run),
    ("terrain.builtin_preset.apply", builtin_preset_apply),
    ("terrain.builtin_preset.list", builtin_preset_list),
    ("terrain.catalog.list", catalog_list),
    ("terrain.class_source.describe", class_source_describe),
    ("terrain.classes.run", classes_run),
    ("terrain.compare.toggle", compare_toggle),
    ("terrain.contour_source.describe", contour_source_describe),
    ("terrain.contours.run", contours_run),
    ("terrain.surface.run", surface_run),
    ("terrain.surface_recipe.get", surface_recipe_get),
    ("terrain.editor.preview", editor_preview),
    ("terrain.kernel.describe", kernel_describe),
    ("terrain.lake_flattening.add", lake_flattening_add),
    ("terrain.layer.check", layer_check),
    ("terrain.layer.get", layer_get),
    ("terrain.layer.import", layer_import),
    ("terrain.layer.remove", layer_remove),
    ("terrain.layer_url.import", layer_url_import),
    ("terrain.mask.list", mask_list),
    ("terrain.mask.verify", mask_verify),
    ("terrain.node.add", node_add),
    ("terrain.node.describe", node_describe),
    ("terrain.node.list", node_list),
    ("terrain.node.move", node_move),
    ("terrain.node.remove", node_remove),
    ("terrain.node.set", node_set),
    ("terrain.node.set_enabled", node_set_enabled),
    ("terrain.node.set_parameter", node_set_parameter),
    ("terrain.node.set_port", node_set_port),
    ("terrain.offline.run", offline_run),
    ("terrain.operation.cancel", operation_cancel),
    ("terrain.output.set", output_set),
    ("terrain.pipeline.check", pipeline_check),
    ("terrain.pipeline.get", pipeline_get),
    ("terrain.pipeline.run", pipeline_run),
    ("terrain.pipeline.set", pipeline_set),
    ("terrain.preset.add_copy", preset_add_copy),
    ("terrain.preset.apply", preset_apply),
    ("terrain.preset.import", preset_import),
    ("terrain.preset.list", preset_list),
    ("terrain.preset.remove", preset_remove),
    ("terrain.preset.rename", preset_rename),
    ("terrain.preset.save", preset_save),
    ("terrain.preset.set", preset_set),
    ("terrain.render.cancel", render_cancel),
    ("terrain.render.retry", render_retry),
    ("terrain.render_status.get", render_status_get),
    ("terrain.scale.set", scale_set),
    ("terrain.source.describe", source_describe),
    ("terrain.source.set", source_set),
    ("terrain.source.verify", source_verify),
    ("terrain.source_conflict.list", source_conflict_list),
    ("terrain.source_link.set", source_link_set),
    ("terrain.source_url.describe", source_url_describe),
    ("terrain.vector_lineage.get", vector_lineage),
    ("terrain.tint.add", tint_add),
    ("terrain.tone.add", tone_add),
];

#[cfg(test)]
mod tests;
