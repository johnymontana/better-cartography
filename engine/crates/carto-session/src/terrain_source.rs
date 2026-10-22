//! Replace or relink the DEM of a terrain layer, and list what a
//! replacement would conflict with (#318, M4).
//!
//! A replacement keeps everything the layer was authored with: the
//! pipeline (relief settings, tone, tint, masks), the fixed processing grid,
//! the preprocessing policy and the map scale. Only the terrain document's
//! `sources` and `managed_files`, and the layer's source record, change, as
//! one Undo step ([`carto_core::command::SetTerrainSource`]). The new source
//! is validated by the M2 import preparation itself: a
//! [`crate::terrain::TerrainImportSpec`] on the layer's own explicit grid,
//! prepared off the lock exactly as `terrain.layer.import` prepares, so the
//! CRS, unit and grid rules are the import's, never a second
//! interpretation.
//!
//! Three steps, so that no lock and no History transaction is held across
//! preparation:
//!
//! 1. [`Session::begin_terrain_source_replacement`] /
//!    [`Session::begin_terrain_relink`], short and under the lock: the layer
//!    is checked (terrain, writable, unlocked), the conflicts are listed and
//!    an unaccepted blocking one refuses, and the import job is registered.
//! 2. [`TerrainSourceSnapshot::prepare`], off the lock: the M2 preparation.
//! 3. [`Session::commit_terrain_source_replacement`], under the lock: the
//!    terrain document must still be the one captured (edits elsewhere are
//!    kept); one Undo step.
//!
//! Conflicts ([`Session::terrain_source_conflicts`]) compare a candidate
//! with what the processing grid was set up for: its horizontal CRS, its
//! vertical unit, a pixel coarser than the grid, and a footprint that does
//! not contain the grid. Those four block until the caller accepts them by
//! code. Generated layers whose lineage names the current sources (contours,
//! class polygons) and missing linked files are reported, not blocking:
//! generated layers keep their lineage and are not regenerated. Retouch
//! assets do not exist in this build (#317), so preserving them is a no-op
//! and the report says so.
//!
//! A relink differs from a replacement: the file must have exactly the
//! recorded SHA-256 (its `expected_revision`), so a matching file repairs a
//! moved path, and changed data is refused (`source_changed`) and needs
//! `terrain.source.set`. Copying into the map makes a managed copy of the
//! same bytes.

mod offline;
pub use offline::{
    MaterialisedTerrainFile, PreparedTerrainOffline, TERRAIN_OFFLINE_OPERATION,
    TerrainOfflineOptions, TerrainOfflineOutcome, TerrainOfflineSnapshot,
};

use std::collections::BTreeSet;

use carto_core::command::TerrainSourceChangeKind;
use carto_core::terrain::{
    ProcessingGrid, SourceRevision, TerrainDocument, TerrainLocation, TerrainSource,
};
use carto_core::{LayerId, LayerKind, LayerSource, VectorSource};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::invoke::ValidationProblem;
use crate::terrain::{
    PreparedTerrainImport, StatsMode, TerrainGridRequest, TerrainImportSnapshot, TerrainImportSpec,
    TerrainReadControl, TerrainResolver, TerrainSourceRequest, TerrainUrlResolver,
    inspect_elevation_source, local_only_url_resolver,
};
use crate::{JobId, JobRequest, LayerSummary, Session, SessionError, Started};
use crate::{TerrainAssetStore, TerrainSourceOwnership};

/// The capability row and job operation id of a replacement.
pub const TERRAIN_SOURCE_SET_OPERATION: &str = "terrain.source.set";
/// The capability row and job operation id of a relink or copy into the map.
pub const TERRAIN_SOURCE_LINK_OPERATION: &str = "terrain.source_link.set";

/// What the conflict report says of retouch assets in this build.
pub const RETOUCH_NOTE: &str = "none in this build (#317)";

/// A conflict between a candidate source and the layer, by code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerrainConflictCode {
    /// The candidate's horizontal CRS is not the recorded source's.
    CrsDiffers,
    /// The candidate's vertical unit is not the recorded source's.
    VerticalUnitDiffers,
    /// A candidate pixel is larger than the processing grid's cell.
    ResolutionCoarser,
    /// The candidate's footprint does not contain the part of the
    /// processing grid the current sources cover (the whole grid when their
    /// footprint is unknown), with one candidate pixel of slack. Not the
    /// whole grid: a grid fitted to whole cells can overhang its own DEM.
    CoverageIncomplete,
    /// Generated layers record the current sources in their lineage.
    DerivedLayers,
    /// A linked source file is not at its recorded path.
    LinkedFileMissing,
}

impl TerrainConflictCode {
    /// Whether the conflict refuses a replacement until accepted.
    pub fn blocking(self) -> bool {
        matches!(
            self,
            Self::CrsDiffers
                | Self::VerticalUnitDiffers
                | Self::ResolutionCoarser
                | Self::CoverageIncomplete
        )
    }

    /// The code's snake_case name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CrsDiffers => "crs_differs",
            Self::VerticalUnitDiffers => "vertical_unit_differs",
            Self::ResolutionCoarser => "resolution_coarser",
            Self::CoverageIncomplete => "coverage_incomplete",
            Self::DerivedLayers => "derived_layers",
            Self::LinkedFileMissing => "linked_file_missing",
        }
    }

    /// The code named `name`, as the CLI and the FFI pass it.
    pub fn parse(name: &str) -> Option<Self> {
        serde_json::from_value(Value::String(name.into())).ok()
    }
}

/// One conflict.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TerrainSourceConflict {
    pub code: TerrainConflictCode,
    pub blocking: bool,
    pub reason: String,
    /// The values compared, by name.
    pub detail: Value,
}

/// What one set of sources is, as compared.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TerrainSourceFacts {
    /// The first source's horizontal CRS (`EPSG:2056`); `None` when unknown.
    pub crs: Option<String>,
    /// The first source's vertical unit (`metres`, …).
    pub vertical_unit: Option<String>,
    /// The first source's pixel, measured in metres on the processing
    /// grid's CRS; `None` when it cannot be measured.
    pub pixel_size_m: Option<f64>,
    /// `[min_x, min_y, max_x, max_y]` of the sources sharing the first
    /// source's CRS, in that CRS.
    pub extent: Option<[f64; 4]>,
    /// Where each source is read from.
    pub locations: Vec<String>,
    /// Each location's kind, in the same order: `linked_file`, `managed`,
    /// `https`, `terrain_tiles` or `legacy_raster`.
    pub location_kinds: Vec<String>,
}

/// The conflicts of layer `layer_id`'s current sources, and of a candidate
/// replacement.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TerrainSourceConflicts {
    pub layer_id: String,
    pub layer_name: String,
    pub recorded: TerrainSourceFacts,
    pub candidate: Option<TerrainSourceFacts>,
    pub conflicts: Vec<TerrainSourceConflict>,
    /// Some conflict blocks a replacement until accepted.
    pub blocking: bool,
    /// Retouch assets kept across a replacement: [`RETOUCH_NOTE`].
    pub retouch: String,
}

impl TerrainSourceConflicts {
    /// The blocking codes not in `accept`.
    pub fn unaccepted(&self, accept: &[TerrainConflictCode]) -> Vec<TerrainConflictCode> {
        self.conflicts
            .iter()
            .filter(|c| c.blocking && !accept.contains(&c.code))
            .map(|c| c.code)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}

/// What `terrain.source.set` replaces a layer's DEM with.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TerrainReplacementSpec {
    /// Local sources (linked files or managed package assets), mosaicked in
    /// order; empty with `from_layer_id`.
    #[serde(default)]
    pub sources: Vec<TerrainSourceRequest>,
    /// Use another terrain layer's delivered sources and its source record
    /// (a catalog acquisition's terrain).
    #[serde(default)]
    pub from_layer_id: Option<String>,
    /// Copy linked sources into the map, or keep them linked.
    #[serde(default)]
    pub ownership: TerrainSourceOwnership,
    /// The blocking conflicts the caller accepts.
    #[serde(default)]
    pub accept: Vec<TerrainConflictCode>,
}

/// What `terrain.source_link.set` makes of one source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum TerrainLinkMode {
    /// Link the file at `path`, whose SHA-256 must be the recorded one.
    Linked { path: String },
    /// Copy the linked file into the map.
    Managed,
}

/// A finished replacement, relink or copy into the map.
#[derive(Debug, Clone, Serialize)]
pub struct TerrainSourceOutcome {
    pub job_id: JobId,
    pub layer: LayerSummary,
    pub warnings: Vec<String>,
    pub conflicts: TerrainSourceConflicts,
}

/// A registered replacement or relink, ready to prepare off the lock.
pub struct TerrainSourceSnapshot {
    layer: LayerId,
    kind: TerrainSourceChangeKind,
    expected: TerrainDocument,
    old_source: Option<LayerSource>,
    new_source: Option<LayerSource>,
    conflicts: TerrainSourceConflicts,
    import: TerrainImportSnapshot,
}

/// The prepared new sources, not yet published. Dropping it publishes
/// nothing and ends the job.
pub struct PreparedTerrainSource {
    layer: LayerId,
    kind: TerrainSourceChangeKind,
    expected: TerrainDocument,
    old_source: Option<LayerSource>,
    new_source: Option<LayerSource>,
    conflicts: TerrainSourceConflicts,
    import: PreparedTerrainImport,
}

impl TerrainSourceSnapshot {
    /// An ephemeral resolver for remote members (tests and hosts only); the
    /// rows keep the local-only resolver.
    pub fn with_url_resolver(mut self, resolver: std::sync::Arc<TerrainUrlResolver>) -> Self {
        self.import = self.import.with_url_resolver(resolver);
        self
    }

    pub fn job_id(&self) -> Option<&JobId> {
        self.import.job_id()
    }

    pub fn conflicts(&self) -> &TerrainSourceConflicts {
        &self.conflicts
    }

    /// The M2 preparation of the new sources on the layer's grid, off the
    /// lock. A relink to a file whose bytes differ is `validation_error`
    /// `source_changed` at `/path`.
    pub fn prepare(self) -> Result<PreparedTerrainSource, SessionError> {
        let TerrainSourceSnapshot {
            layer,
            kind,
            expected,
            old_source,
            new_source,
            conflicts,
            import,
        } = self;
        let import = import.prepare().map_err(|error| match error {
            SessionError::Terrain(carto_terrain::TerrainReadError::SourceChanged(message))
                if kind != TerrainSourceChangeKind::Replace =>
            {
                problem(
                    "/path",
                    "source_changed",
                    format!(
                        "{message} A file with other data is a new DEM: replace it with \
                         terrain.source.set."
                    ),
                )
            }
            other => other,
        })?;
        Ok(PreparedTerrainSource {
            layer,
            kind,
            expected,
            old_source,
            new_source,
            conflicts,
            import,
        })
    }
}

impl PreparedTerrainSource {
    pub fn job_id(&self) -> Option<&JobId> {
        self.import.job_id()
    }
    /// The prepared document of the new sources (on the layer's grid).
    pub fn document(&self) -> &TerrainDocument {
        self.import.document()
    }
    pub fn warnings(&self) -> &[String] {
        self.import.warnings()
    }
    pub fn conflicts(&self) -> &TerrainSourceConflicts {
        &self.conflicts
    }
}

pub(crate) fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

/// Where a source is read from, for a report.
pub(crate) fn location_text(location: &TerrainLocation) -> String {
    match location {
        TerrainLocation::LinkedFile { path } => path.clone(),
        TerrainLocation::Managed { file } => file.path.clone(),
        TerrainLocation::Https { url } => url.clone(),
        TerrainLocation::TerrainTiles { template, .. } => template.clone(),
        TerrainLocation::LegacyRaster { .. } => "legacy raster".into(),
    }
}

fn remote(location: &TerrainLocation) -> bool {
    matches!(
        location,
        TerrainLocation::Https { .. } | TerrainLocation::TerrainTiles { .. }
    )
}

/// The source's outer pixel edges in its CRS; `None` for a rotated or
/// missing grid.
fn source_extent(source: &TerrainSource) -> Option<[f64; 4]> {
    let gt = source.geo_transform?;
    let [w, h] = source.size?;
    if gt[2] != 0.0 || gt[4] != 0.0 {
        return None;
    }
    let (x0, x1) = (gt[0], gt[0] + w as f64 * gt[1]);
    let (y0, y1) = (gt[3], gt[3] + h as f64 * gt[5]);
    Some([x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)])
}

/// The source's pixel, measured in metres of the grid's CRS at the
/// source's centre.
fn pixel_size_m(source: &TerrainSource, grid: &ProcessingGrid) -> Option<f64> {
    let gt = source.geo_transform?;
    let crs = source.horizontal_crs.as_ref()?;
    let [minx, miny, maxx, maxy] = source_extent(source)?;
    let c = [(minx + maxx) / 2.0, (miny + maxy) / 2.0];
    let points = [c, [c[0] + gt[1].abs(), c[1]], [c[0], c[1] + gt[5].abs()]];
    let mapped = carto_data::window::transform_points(
        &points,
        &crs.to_auth_string(),
        &grid.crs.to_auth_string(),
    );
    let [Some(a), Some(b), Some(d)] = mapped[..] else {
        return None;
    };
    let dist = |p: [f64; 2]| ((p[0] - a[0]).powi(2) + (p[1] - a[1]).powi(2)).sqrt();
    let size = dist(b).max(dist(d));
    size.is_finite().then_some(size)
}

fn unit_name(unit: carto_core::terrain::VerticalUnit) -> String {
    serde_json::to_value(unit)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// The facts of `sources` against `grid`.
fn facts(sources: &[TerrainSource], grid: Option<&ProcessingGrid>) -> TerrainSourceFacts {
    let first = sources.first();
    let crs = first.and_then(|s| s.horizontal_crs.clone());
    let mut extent: Option<[f64; 4]> = None;
    for source in sources {
        let same = match (&crs, &source.horizontal_crs) {
            (Some(a), Some(b)) => carto_data::terrain::same_horizontal_crs(a, b),
            _ => false,
        };
        if let (true, Some(e)) = (same, source_extent(source)) {
            extent = Some(match extent {
                None => e,
                Some(u) => [
                    u[0].min(e[0]),
                    u[1].min(e[1]),
                    u[2].max(e[2]),
                    u[3].max(e[3]),
                ],
            });
        }
    }
    TerrainSourceFacts {
        crs: crs.as_ref().map(carto_data::terrain::horizontal_crs_label),
        vertical_unit: first.map(|s| unit_name(s.band.vertical_unit)),
        pixel_size_m: first.zip(grid).and_then(|(s, g)| pixel_size_m(s, g)),
        extent,
        locations: sources.iter().map(|s| location_text(&s.location)).collect(),
        location_kinds: sources
            .iter()
            .map(|s| {
                match s.location {
                    TerrainLocation::LinkedFile { .. } => "linked_file",
                    TerrainLocation::Managed { .. } => "managed",
                    TerrainLocation::Https { .. } => "https",
                    TerrainLocation::TerrainTiles { .. } => "terrain_tiles",
                    TerrainLocation::LegacyRaster { .. } => "legacy_raster",
                }
                .to_string()
            })
            .collect(),
    }
}

fn conflict(code: TerrainConflictCode, reason: String, detail: Value) -> TerrainSourceConflict {
    TerrainSourceConflict {
        code,
        blocking: code.blocking(),
        reason,
        detail,
    }
}

/// The blocking conflicts of `candidate` with `recorded` on `grid`.
fn compare(
    recorded: &[TerrainSource],
    candidate: &[TerrainSource],
    grid: &ProcessingGrid,
    facts: &TerrainSourceFacts,
) -> Vec<TerrainSourceConflict> {
    let mut out = Vec::new();
    let (Some(old), Some(new)) = (recorded.first(), candidate.first()) else {
        return out;
    };
    match (&old.horizontal_crs, &new.horizontal_crs) {
        (Some(a), Some(b)) if carto_data::terrain::same_horizontal_crs(a, b) => {}
        (a, b) => {
            let label = |c: &Option<carto_core::Crs>| {
                c.as_ref()
                    .map_or("unknown".into(), carto_data::terrain::horizontal_crs_label)
            };
            let (a, b) = (label(a), label(b));
            out.push(conflict(
                TerrainConflictCode::CrsDiffers,
                format!(
                    "the new DEM is in {b}, the current one in {a}: it is reprojected onto the \
                     layer's {} processing grid",
                    carto_data::terrain::horizontal_crs_label(&grid.crs)
                ),
                json!({"recorded": a, "candidate": b}),
            ));
        }
    }
    if old.band.vertical_unit != new.band.vertical_unit {
        let (a, b) = (
            unit_name(old.band.vertical_unit),
            unit_name(new.band.vertical_unit),
        );
        out.push(conflict(
            TerrainConflictCode::VerticalUnitDiffers,
            format!(
                "the new DEM's heights are in {b}, the current one's in {a}; relief settings were \
                 tuned for the current heights"
            ),
            json!({"recorded": a, "candidate": b}),
        ));
    }
    if let Some(size) = facts.pixel_size_m
        && size > grid.resolution_m * (1.0 + 1e-6)
    {
        out.push(conflict(
            TerrainConflictCode::ResolutionCoarser,
            format!(
                "a pixel of the new DEM is {size:.2} m, coarser than the layer's {} m processing \
                 cells: relief is interpolated, not sharper",
                grid.resolution_m
            ),
            json!({"candidate_pixel_size_m": size, "grid_resolution_m": grid.resolution_m}),
        ));
    }
    if let Some(crs) = &new.horizontal_crs {
        let crs_text = crs.to_auth_string();
        let target = carto_data::terrain::processing_grid_extent(grid, &crs_text);
        match (target, facts.extent) {
            (Ok(t), Some(e)) => {
                // A grid fitted to whole cells can reach past its own DEM's
                // edge: the area that needs heights is the grid where the
                // current DEM has them (all of it when that is unknown).
                let needed = recorded_footprint(recorded, &crs_text)
                    .map_or(Some(t), |r| {
                        let i = carto_core::Bbox::new(
                            t.min_x.max(r.min_x),
                            t.min_y.max(r.min_y),
                            t.max_x.min(r.max_x),
                            t.max_y.min(r.max_y),
                        );
                        (i.min_x < i.max_x && i.min_y < i.max_y).then_some(i)
                    })
                    .unwrap_or(t);
                // One candidate pixel of slack: reprojected edges are sampled.
                let eps = new
                    .geo_transform
                    .map_or(0.0, |gt| gt[1].abs().max(gt[5].abs()));
                let inside = e[0] <= needed.min_x + eps
                    && e[1] <= needed.min_y + eps
                    && e[2] >= needed.max_x - eps
                    && e[3] >= needed.max_y - eps;
                if !inside {
                    out.push(conflict(
                        TerrainConflictCode::CoverageIncomplete,
                        "the new DEM covers less of the layer's processing grid than the \
                         current one: the uncovered cells have no height"
                            .into(),
                        json!({
                            "grid_extent": [t.min_x, t.min_y, t.max_x, t.max_y],
                            "needed_extent": [needed.min_x, needed.min_y, needed.max_x, needed.max_y],
                            "candidate_extent": e,
                        }),
                    ));
                }
            }
            (Err(error), _) => out.push(conflict(
                TerrainConflictCode::CoverageIncomplete,
                format!("the processing grid cannot be expressed in the new DEM's CRS: {error}"),
                json!({"grid_extent": null, "candidate_extent": facts.extent}),
            )),
            (Ok(t), None) => out.push(conflict(
                TerrainConflictCode::CoverageIncomplete,
                "the new DEM has no north-up extent to compare with the processing grid".into(),
                json!({"grid_extent": [t.min_x, t.min_y, t.max_x, t.max_y], "candidate_extent": null}),
            )),
        }
    }
    out
}

/// The union of the recorded sources' footprints, in `crs`; `None` when a
/// source has no north-up grid or does not map to `crs`.
fn recorded_footprint(recorded: &[TerrainSource], crs: &str) -> Option<carto_core::Bbox> {
    let mut union: Option<carto_core::Bbox> = None;
    for source in recorded {
        let [x0, y0, x1, y1] = source_extent(source)?;
        let from = source.horizontal_crs.as_ref()?.to_auth_string();
        // `layer_window(rect in its third CRS, second CRS, third CRS)`
        // returns the rectangle in the second: here, `from` into `crs`.
        let b =
            carto_data::window::layer_window(carto_core::Bbox::new(x0, y0, x1, y1), crs, &from)?;
        union = Some(match union {
            None => b,
            Some(u) => carto_core::Bbox::new(
                u.min_x.min(b.min_x),
                u.min_y.min(b.min_y),
                u.max_x.max(b.max_x),
                u.max_y.max(b.max_y),
            ),
        });
    }
    union
}

/// A layer's sources as requests that keep them as they are recorded
/// (`expected_revision` set, so a changed file is refused).
///
/// The CRS and vertical unit are passed only when the source's provenance
/// records them as assumed: a detected value would otherwise be recorded as
/// a caller's override. The recorded assumption is removed from the cloned
/// provenance because the reader adds it again, so a kept source carries it
/// once however often it is relinked.
fn keep_request(source: &TerrainSource) -> TerrainSourceRequest {
    let assumed = |field: &str| {
        source
            .provenance
            .assumptions
            .iter()
            .any(|a| a.field == field)
    };
    let horizontal_crs = assumed("horizontal_crs")
        .then(|| source.horizontal_crs.clone())
        .flatten();
    let vertical_unit = assumed("vertical_unit").then_some(source.band.vertical_unit);
    let mut provenance = source.provenance.clone();
    provenance.assumptions.retain(|a| {
        !(a.field == "vertical_unit" && vertical_unit.is_some()
            || a.field == "horizontal_crs" && horizontal_crs.is_some())
    });
    TerrainSourceRequest {
        location: source.location.clone(),
        band: source.band.band,
        horizontal_crs,
        vertical_unit,
        provenance,
        expected_revision: source.revision.clone(),
        tile_selection: None,
    }
}

impl Session {
    /// The terrain layer `layer_id`: its id, name, document and source
    /// record. Not terrain: an error.
    fn terrain_layer_state(
        &self,
        layer_id: &str,
    ) -> Result<(LayerId, String, TerrainDocument, Option<LayerSource>), SessionError> {
        let id = self.existing_layer(layer_id)?;
        let layer = self
            .project
            .layer(id)
            .ok_or_else(|| SessionError::LayerNotFound(layer_id.into()))?;
        let LayerKind::Terrain { document } = &layer.kind else {
            return Err(SessionError::Other(format!(
                "layer “{}” is not a terrain layer",
                layer.name
            )));
        };
        Ok((
            id,
            layer.name.clone(),
            document.clone(),
            layer.source.clone(),
        ))
    }

    /// The informational conflicts of the layer as it is: generated layers
    /// naming its sources, linked files that are missing.
    fn standing_conflicts(&self, document: &TerrainDocument) -> Vec<TerrainSourceConflict> {
        let mut out = Vec::new();
        let ids: BTreeSet<_> = document.sources.iter().map(|s| s.id).collect();
        let mut derived = Vec::new();
        fn walk(
            layers: &[carto_core::Layer],
            ids: &BTreeSet<carto_core::terrain::TerrainSourceId>,
            out: &mut Vec<String>,
        ) {
            for layer in layers {
                match &layer.kind {
                    LayerKind::Group { children } => walk(children, ids, out),
                    LayerKind::Vector {
                        source:
                            VectorSource::Table {
                                derived: Some(derived),
                                ..
                            },
                        ..
                    } => {
                        let theirs: BTreeSet<_> =
                            derived.input.sources.iter().map(|s| s.id).collect();
                        if !ids.is_empty() && theirs == *ids {
                            out.push(layer.id.to_string());
                        }
                    }
                    _ => {}
                }
            }
        }
        walk(&self.project.layers, &ids, &mut derived);
        if !derived.is_empty() {
            out.push(conflict(
                TerrainConflictCode::DerivedLayers,
                format!(
                    "{} generated layer(s) (contours, class polygons) were made from the current \
                     DEM; they keep their lineage and are not regenerated",
                    derived.len()
                ),
                json!({"layer_ids": derived}),
            ));
        }
        for source in &document.sources {
            if let TerrainLocation::LinkedFile { path } = &source.location
                && !std::path::Path::new(path).exists()
            {
                out.push(conflict(
                    TerrainConflictCode::LinkedFileMissing,
                    format!("the linked file {path} is not there; relink it or replace the DEM"),
                    json!({"path": path}),
                ));
            }
        }
        out
    }

    /// The report for `document` and the candidate's resolved sources.
    fn conflict_report(
        &self,
        id: LayerId,
        name: &str,
        document: &TerrainDocument,
        candidate: Option<&[TerrainSource]>,
    ) -> TerrainSourceConflicts {
        let grid = document.processing.as_ref().map(|p| &p.grid);
        let recorded = facts(&document.sources, grid);
        let mut conflicts = Vec::new();
        let candidate_facts = candidate.map(|c| facts(c, grid));
        if let (Some(c), Some(f), Some(grid)) = (candidate, &candidate_facts, grid) {
            conflicts.extend(compare(&document.sources, c, grid, f));
        }
        conflicts.extend(self.standing_conflicts(document));
        TerrainSourceConflicts {
            layer_id: id.to_string(),
            layer_name: name.into(),
            recorded,
            candidate: candidate_facts,
            blocking: conflicts.iter().any(|c| c.blocking),
            conflicts,
            retouch: RETOUCH_NOTE.into(),
        }
    }

    /// Inspect candidate requests without the network: local files read
    /// through the local-only resolver, package assets from this document.
    fn inspect_candidates(
        &self,
        candidate: &[TerrainSourceRequest],
        control: &TerrainReadControl,
    ) -> Result<Vec<TerrainSource>, SessionError> {
        let managed: Vec<_> = candidate
            .iter()
            .filter_map(|r| match &r.location {
                TerrainLocation::Managed { file } => Some(file.clone()),
                _ => None,
            })
            .collect();
        let store = if managed.is_empty() {
            None
        } else {
            Some(self.terrain_assets.materialize(&managed, control)?)
        };
        let root = store.as_ref().map(TerrainAssetStore::root).transpose()?;
        let resolver = TerrainResolver {
            package_dir: root.as_ref().map(|r| r.path().to_path_buf()),
            url_resolver: Some(local_only_url_resolver()),
        };
        candidate
            .iter()
            .map(|request| {
                inspect_elevation_source(request, &resolver, StatsMode::None, control)
                    .map(|info| info.source)
                    .map_err(SessionError::from)
            })
            .collect()
    }

    /// `terrain.source_conflict.list`: what replacing layer `layer_id`'s DEM
    /// with `candidate` would conflict with, and what stands already
    /// (generated layers, missing links). Reads local files only; changes
    /// nothing. A remote candidate is refused (`/sources` `enum`).
    pub fn terrain_source_conflicts(
        &self,
        layer_id: &str,
        candidate: Option<&[TerrainSourceRequest]>,
        control: &TerrainReadControl,
    ) -> Result<TerrainSourceConflicts, SessionError> {
        let (id, name, document, _) = self.terrain_layer_state(layer_id)?;
        let resolved = match candidate {
            Some(requests) => {
                refuse_remote(requests)?;
                Some(self.inspect_candidates(requests, control)?)
            }
            None => None,
        };
        Ok(self.conflict_report(id, &name, &document, resolved.as_deref()))
    }

    /// Check layer `layer_id` and register the replacement of its DEM with
    /// `spec`; see the module documentation. A retried idempotency key
    /// returns the recorded job.
    pub fn begin_terrain_source_replacement(
        &self,
        layer_id: &str,
        spec: TerrainReplacementSpec,
        control: TerrainReadControl,
        request: JobRequest,
    ) -> Result<Started<TerrainSourceSnapshot>, SessionError> {
        self.begin_replacement(layer_id, spec, control, request, false)
    }

    fn begin_replacement(
        &self,
        layer_id: &str,
        spec: TerrainReplacementSpec,
        control: TerrainReadControl,
        request: JobRequest,
        inline: bool,
    ) -> Result<Started<TerrainSourceSnapshot>, SessionError> {
        if let Some(record) = self.existing_job(&request) {
            return Ok(Started::Existing(record));
        }
        let (id, name, document, old_source) = self.terrain_layer_state(layer_id)?;
        self.terrain_writable()?;
        self.check_unlocked(id)?;
        let (requests, candidate, new_source) = match (&spec.from_layer_id, spec.sources.is_empty())
        {
            (Some(_), false) | (None, true) => {
                return Err(problem(
                    "/sources",
                    "missing_required",
                    "give either the new sources or from_layer_id, exactly one of them",
                ));
            }
            (Some(from), true) => {
                let (from_id, from_name, from_document, from_source) = self
                    .terrain_layer_state(from)
                    .map_err(|e| problem("/from_layer_id", "missing_target", e.to_string()))?;
                if from_id == id {
                    return Err(problem(
                        "/from_layer_id",
                        "range",
                        "a layer cannot take its own sources",
                    ));
                }
                if from_document.sources.iter().any(|s| remote(&s.location)) {
                    return Err(problem(
                        "/from_layer_id",
                        "enum",
                        format!(
                            "“{from_name}” reads remote sources; prepare it offline first \
                             (terrain.offline.run)"
                        ),
                    ));
                }
                let requests = from_document.sources.iter().map(keep_request).collect();
                (requests, from_document.sources.clone(), from_source)
            }
            (None, false) => {
                refuse_remote(&spec.sources)?;
                let candidate = self.inspect_candidates(&spec.sources, &control)?;
                (spec.sources.clone(), candidate, None)
            }
        };
        let conflicts = self.conflict_report(id, &name, &document, Some(&candidate));
        let unaccepted = conflicts.unaccepted(&spec.accept);
        if !unaccepted.is_empty() {
            let codes: Vec<&str> = unaccepted.iter().map(|c| c.as_str()).collect();
            let reasons: Vec<&str> = conflicts
                .conflicts
                .iter()
                .filter(|c| unaccepted.contains(&c.code))
                .map(|c| c.reason.as_str())
                .collect();
            return Err(problem(
                "/sources",
                "conflict",
                format!(
                    "{{\"codes\": {}}}: {}; accept them by code to replace the DEM anyway",
                    serde_json::to_string(&codes)?,
                    reasons.join("; ")
                ),
            ));
        }
        self.register_source_change(
            id,
            &name,
            TERRAIN_SOURCE_SET_OPERATION,
            TerrainSourceChangeKind::Replace,
            document,
            requests,
            spec.ownership,
            (old_source, new_source),
            conflicts,
            control,
            request,
            inline,
        )
    }

    /// Register the M2 import job of `requests` on `document`'s grid.
    #[allow(clippy::too_many_arguments)]
    fn register_source_change(
        &self,
        id: LayerId,
        name: &str,
        operation: &'static str,
        kind: TerrainSourceChangeKind,
        document: TerrainDocument,
        requests: Vec<TerrainSourceRequest>,
        ownership: TerrainSourceOwnership,
        (old_source, new_source): (Option<LayerSource>, Option<LayerSource>),
        conflicts: TerrainSourceConflicts,
        control: TerrainReadControl,
        mut request: JobRequest,
        inline: bool,
    ) -> Result<Started<TerrainSourceSnapshot>, SessionError> {
        let (Some(processing), Some(preprocessing), Some(map_scale_denominator)) = (
            &document.processing,
            &document.preprocessing,
            document.map_scale_denominator,
        ) else {
            return Err(problem(
                "/layer_id",
                "unsupported",
                "the terrain layer is an unresolved legacy layer; import a new terrain layer",
            ));
        };
        let spec = TerrainImportSpec {
            sources: requests,
            ownership,
            processing: TerrainGridRequest::Explicit {
                grid: processing.grid.clone(),
            },
            preprocessing: preprocessing.clone(),
            map_scale_denominator,
            pipeline: Some(document.pipeline.clone()),
            parent: None,
            index: None,
        };
        if request.label.is_none() {
            request.label = Some(kind.label(name));
        }
        let import = match self
            .snapshot_terrain_import_registered(operation, spec, control, request, inline)?
        {
            Started::New(snapshot) => snapshot.with_url_resolver(local_only_url_resolver()),
            Started::Existing(record) => return Ok(Started::Existing(record)),
        };
        Ok(Started::New(TerrainSourceSnapshot {
            layer: id,
            kind,
            expected: document,
            old_source,
            new_source,
            conflicts,
            import,
        }))
    }

    /// Publish a prepared replacement, relink or copy into the map as one
    /// Undo step; the job ends with `{layer_id, source_count}`.
    pub fn commit_terrain_source_replacement(
        &mut self,
        mut prepared: PreparedTerrainSource,
    ) -> Result<TerrainSourceOutcome, SessionError> {
        let job = prepared
            .import
            .take_job()
            .ok_or_else(|| SessionError::Other("the terrain source change has no job".into()))?;
        let go_on = job.progress("commit", 0, None);
        let job_id = job.id().clone();
        let warnings = prepared.import.warnings().to_vec();
        let conflicts = prepared.conflicts.clone();
        let layer = prepared.layer;
        let result = if !go_on || job.cancel_requested() || prepared.import.is_cancelled() {
            Err(SessionError::Cancelled)
        } else {
            self.commit_terrain_source_change(
                prepared.import,
                layer,
                prepared.kind,
                prepared.expected,
                prepared.old_source,
                prepared.new_source,
            )
        };
        let result = result
            .and_then(|document| Ok((self.layer(&layer.to_string())?, document.sources.len())));
        let value = result
            .as_ref()
            .ok()
            .map(|(summary, count)| json!({"layer_id": summary.id, "source_count": count}));
        let (summary, _) = job.finish(result, Vec::new(), value)?;
        Ok(TerrainSourceOutcome {
            job_id,
            layer: summary,
            warnings,
            conflicts,
        })
    }

    /// Begin, prepare and commit a replacement on the caller's thread: the
    /// CLI and the `terrain.source.set` row.
    pub fn run_terrain_source_replacement(
        &mut self,
        layer_id: &str,
        spec: TerrainReplacementSpec,
        control: TerrainReadControl,
        request: JobRequest,
    ) -> Result<Started<TerrainSourceOutcome>, SessionError> {
        let snapshot = match self.begin_replacement(layer_id, spec, control, request, true)? {
            Started::New(snapshot) => snapshot,
            Started::Existing(record) => return Ok(Started::Existing(record)),
        };
        let prepared = snapshot.prepare()?;
        self.commit_terrain_source_replacement(prepared)
            .map(Started::New)
    }

    /// Check layer `layer_id` and register relinking its source
    /// `source_index` (`mode` linked: the file at `path`, whose SHA-256 must
    /// be the recorded one) or copying it into the map (`mode` managed);
    /// see the module documentation.
    pub fn begin_terrain_relink(
        &self,
        layer_id: &str,
        mode: TerrainLinkMode,
        source_index: usize,
        control: TerrainReadControl,
        request: JobRequest,
    ) -> Result<Started<TerrainSourceSnapshot>, SessionError> {
        self.begin_relink(layer_id, mode, source_index, control, request, false)
    }

    fn begin_relink(
        &self,
        layer_id: &str,
        mode: TerrainLinkMode,
        source_index: usize,
        control: TerrainReadControl,
        request: JobRequest,
        inline: bool,
    ) -> Result<Started<TerrainSourceSnapshot>, SessionError> {
        if let Some(record) = self.existing_job(&request) {
            return Ok(Started::Existing(record));
        }
        let (id, name, document, old_source) = self.terrain_layer_state(layer_id)?;
        self.terrain_writable()?;
        self.check_unlocked(id)?;
        let Some(source) = document.sources.get(source_index) else {
            return Err(problem(
                "/source_index",
                "range",
                format!(
                    "the layer has {} source(s); source_index is 0 to {}",
                    document.sources.len(),
                    document.sources.len().saturating_sub(1)
                ),
            ));
        };
        if !matches!(source.revision, Some(SourceRevision::Sha256 { .. })) {
            return Err(problem(
                "/source_index",
                "unsupported",
                "only a local source with a recorded SHA-256 can be relinked or copied; a remote \
                 source is prepared with terrain.offline.run",
            ));
        }
        let mut requests: Vec<TerrainSourceRequest> =
            document.sources.iter().map(keep_request).collect();
        let (kind, ownership) = match &mode {
            TerrainLinkMode::Linked { path } => {
                requests[source_index].location =
                    TerrainLocation::LinkedFile { path: path.clone() };
                (
                    TerrainSourceChangeKind::Relink,
                    TerrainSourceOwnership::Linked,
                )
            }
            TerrainLinkMode::Managed => {
                if !matches!(source.location, TerrainLocation::LinkedFile { .. }) {
                    return Err(problem(
                        "/mode",
                        "range",
                        "the source is already a copy in the map",
                    ));
                }
                let others_linked = document.sources.iter().enumerate().any(|(i, s)| {
                    i != source_index && matches!(s.location, TerrainLocation::LinkedFile { .. })
                });
                if others_linked {
                    return Err(problem(
                        "/source_index",
                        "unsupported",
                        "this build copies a layer's linked sources together; the layer has \
                         other linked sources, so copy them with terrain.source.set \
                         (copy_into_map) instead",
                    ));
                }
                (
                    TerrainSourceChangeKind::Materialise,
                    TerrainSourceOwnership::ManagedCopy,
                )
            }
        };
        let conflicts = self.conflict_report(id, &name, &document, None);
        self.register_source_change(
            id,
            &name,
            TERRAIN_SOURCE_LINK_OPERATION,
            kind,
            document,
            requests,
            ownership,
            (old_source.clone(), old_source),
            conflicts,
            control,
            request,
            inline,
        )
    }

    /// Begin, prepare and commit a relink or copy into the map on the
    /// caller's thread: the CLI and the `terrain.source_link.set` row.
    pub fn run_terrain_relink(
        &mut self,
        layer_id: &str,
        mode: TerrainLinkMode,
        source_index: usize,
        control: TerrainReadControl,
        request: JobRequest,
    ) -> Result<Started<TerrainSourceOutcome>, SessionError> {
        let snapshot =
            match self.begin_relink(layer_id, mode, source_index, control, request, true)? {
                Started::New(snapshot) => snapshot,
                Started::Existing(record) => return Ok(Started::Existing(record)),
            };
        let prepared = snapshot.prepare()?;
        self.commit_terrain_source_replacement(prepared)
            .map(Started::New)
    }
}

/// `/sources` `enum` for a remote request: a replacement reads local files.
fn refuse_remote(requests: &[TerrainSourceRequest]) -> Result<(), SessionError> {
    for (i, request) in requests.iter().enumerate() {
        match &request.location {
            TerrainLocation::LinkedFile { .. } | TerrainLocation::Managed { .. } => {}
            TerrainLocation::Https { .. } | TerrainLocation::TerrainTiles { .. } => {
                return Err(problem(
                    "/sources",
                    "enum",
                    format!(
                        "source {i} is remote: a replacement reads local files; add a remote DEM \
                         with terrain.layer_url.import, prepare it offline (terrain.offline.run) \
                         and replace with from_layer_id"
                    ),
                ));
            }
            TerrainLocation::LegacyRaster { .. } => {
                return Err(problem(
                    "/sources",
                    "enum",
                    format!("source {i} is a legacy raster, not an elevation source"),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
