//! Refresh a catalog layer with a preview (#360, CAT-06, board 16).
//!
//! A refresh fetches the current snapshot of the *same* request a layer was
//! added from (dataset, frozen area, clip, credential by reference) with the
//! runner the add used, writes it into a private candidate database beside
//! a copy of the live table, compares the two by the snapshot's feature key
//! and stages the result as a [`RefreshPreview`]; applying it publishes the
//! candidate database and repoints the layer at the new table as one Undo
//! step, "Refresh “<name>”" ([`carto_core::command::SetLayerSource`]).
//!
//! Three steps, as an add (`super`'s module documentation), so that no lock
//! and no History transaction spans network or decode work:
//!
//! 1. [`Session::begin_refresh_preview`], under the lock: the layer's
//!    source record is read back, the request rebuilt and planned again
//!    against the catalog *now* (its release is the one the catalog pins
//!    today; the preview says whether it is the same), the plan checked as
//!    an add's is, and a `catalog.refresh.preview` job registered.
//! 2. [`RefreshSnapshot::prepare`], off the lock: the runner's stages up to
//!    `clip_write`, then `compare`, which diffs the candidate table against
//!    the live one inside the candidate database.
//! 3. [`Session::stage_refresh`], under the lock: the preview is kept (one
//!    per session; a newer one replaces it) and becomes the job's result.
//!    [`Session::apply_refresh`] later checks that nothing changed since,
//!    merges and publishes.
//!
//! Matching is by `CAST(<feature key> AS VARCHAR)` only, never by name or
//! row order. A key found more than once on either side is *ambiguous* and
//! a row without a key is *unkeyed*: neither is ever merged, the
//! candidate's rows replace them.
//!
//! Newly acquired layers retain the selected provider rows. A refresh
//! compares each field and geometry to this baseline. Local edits and
//! independent upstream changes coexist. Every conflicting cell needs a
//! reviewed decision. Older packages without a baseline disclose uncertain
//! history and retain the explicit whole-row policy for their first refresh.
//!
//! A column the provider renamed is proposed as a rename when its values
//! agree on at least 90 % of the matched features; applying renames the
//! candidate's column back to the live name, so style and label SQL is
//! never rewritten. A live column with no counterpart that style or label
//! SQL names (found by identifier text, not by parsing) blocks the apply
//! with `missing_columns`: it would otherwise silently become NULL.
//!
//! The retired table stays in the database (Undo reads it), and so in the
//! package after Save, until unreferenced tables are pruned.
//!
//! Feature overrides (#876) are carried by the same key (#883): one whose
//! key names one feature on both sides is kept; one whose feature is gone
//! is *orphaned*, one whose key names several features is *ambiguous*, and
//! both are held back as inactive conflicts in the layer's
//! `FeatureOverrides::conflicts` (never dropped, never drawn) until they are
//! kept, relinked or reset (`Session::feature_override_resolve`). Overrides
//! keyed by rowid (or by a column that is not the feature key) are carried
//! as label overrides are: old key → feature key → the new table's row.
//! The preview reports each with its scope, frame and key
//! ([`RefreshFeatureOverrides`]); the apply replaces them in the same Undo
//! step as the table and source record.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use carto_catalog::{
    AcquisitionPlan, Area, CatalogError, DatasetDescriptor, FeatureKey, KEPT_INTERSECTING_AREA,
    NetworkDisclosure, PlanRequest, Release, SourceSnapshot, Stage,
};
use carto_core::command::{CommitControl, SetLayerSource};
use carto_core::feature_override::{
    FeatureOverrideConflict, FeatureOverrideConflictReason, FeatureScope,
};
use carto_core::{
    Crs, FeatureOverride, FeatureOverrides, LabelOverride, LayerId, LayerKind, LayerSource,
    VectorSource,
};
use carto_data::{Database, quote_ident};
use serde::{Deserialize, Serialize};

use super::runner::AcquisitionRunner;
use super::{
    AcquisitionOptions, Basis, CancellableSleep, Runner, Sleeper, StageContext, problem,
    write_working_copy,
};
use crate::jobs::{JobRequest, JobSpec, JobTicket, Started};
use crate::{JobHandle, JobId, PreparedVectorImport, Session, SessionError, VectorImportSnapshot};

mod baseline;
mod cells;
mod inspection;
pub use baseline::{RefreshHistory, RefreshRecord};
pub use cells::{
    RefreshAnalysis, RefreshApproval, RefreshConflict, RefreshFieldDelta, RefreshResolution,
};
pub use inspection::{RefreshDiff, RefreshGrid, RefreshInspection, RefreshVersion};

pub(super) fn retain_baseline(
    db: &Database,
    table: &str,
    snapshot: &SourceSnapshot,
) -> Result<(), SessionError> {
    baseline::capture(db, table, snapshot)
}

/// The preview's capability row and job operation id.
pub const REFRESH_PREVIEW_OPERATION: &str = "catalog.refresh.preview";
/// The apply's capability row.
pub const REFRESH_APPLY_OPERATION: &str = "catalog.refresh.apply";
/// The preview job's last stage, after the runner's `clip_write`.
pub const REFRESH_COMPARE_STAGE: &str = "compare";

/// Most keys listed in each of the preview's lists.
const LISTED: usize = 50;
/// Most differing columns listed per changed feature.
const LISTED_COLUMNS: usize = 10;
/// The share of matched features whose values must agree for a removed and
/// an added column of the same type to be proposed as one renamed column.
const RENAME_AGREEMENT: f64 = 0.9;

/// The `evidence` of a `dropped` mapping: the new release has no such
/// column, so applying removes it under either edits policy, whether the
/// provider delivered it or it was made by hand (the engine cannot tell).
const DROPPED_EVIDENCE: &str = "the new release has no such column: applying removes it from \
                                    the layer under either edits policy, even a column you made; \
                                    Undo restores it";

const EDITS_REASON: &str = "The original provider rows are unavailable for this layer. Local edit history is uncertain. Review the whole-row policy before applying.";

/// What applying does with a changed feature.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EditPolicy {
    /// Keep the live row's values (the default).
    #[default]
    KeepMine,
    /// Take the new release's values.
    TakeTheirs,
}

/// The counts of a preview (and of its outcome).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefreshCounts {
    pub live_total: u64,
    pub candidate_total: u64,
    pub added: u64,
    pub removed: u64,
    /// Matched features whose attributes or geometry differ.
    pub changed: u64,
    pub changed_attributes: u64,
    pub changed_geometry: u64,
    pub unchanged: u64,
    /// Keys found more than once on either side: never merged.
    pub ambiguous: u64,
    /// Rows without a key: replaced, never kept.
    pub unkeyed_live: u64,
    pub unkeyed_candidate: u64,
}

/// One differing column of a changed feature.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshAttributeChange {
    /// The live column's name.
    pub column: String,
    pub live: serde_json::Value,
    pub candidate: serde_json::Value,
}

/// A matched feature that differs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshChange {
    pub key: String,
    pub geometry_changed: bool,
    /// At most ten.
    pub attributes: Vec<RefreshAttributeChange>,
}

/// What is known about hand edits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshEdits {
    /// `three_way` for retained provider rows or `unknown` for a legacy package.
    pub detection: String,
    pub reason: String,
    /// The changed keys (at most fifty).
    pub candidates: Vec<String>,
    pub default: EditPolicy,
}

/// How a live column maps to the candidate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshColumnMapping {
    /// The live column.
    pub from: String,
    /// The candidate column; `None` when dropped.
    pub to: Option<String>,
    pub data_type_from: String,
    pub data_type_to: Option<String>,
    /// `same`, `renamed`, `type_changed` or `dropped`.
    pub kind: String,
    /// Why a rename is proposed; for `dropped`, what applying does to the
    /// column (removes it, even one made by hand).
    pub evidence: Option<String>,
}

/// A candidate column with no live counterpart.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshAddedColumn {
    pub name: String,
    pub data_type: String,
}

/// The schema comparison.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshSchema {
    pub geometry_column: String,
    pub crs_from: String,
    pub crs_to: String,
    pub mapping: Vec<RefreshColumnMapping>,
    pub added: Vec<RefreshAddedColumn>,
}

/// Style or label SQL naming a live column the refresh drops.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshReference {
    pub column: String,
    /// `style` or `labels`.
    #[serde(rename = "where")]
    pub place: String,
    pub expression: String,
}

/// What happens to the layer's label overrides.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefreshLabelOverrides {
    pub kept: u64,
    /// The keys (or `rowid <n>` for an unkeyed row) whose override goes.
    pub lost: Vec<String>,
}

/// One feature override a refresh carries or holds back (#883), with the
/// objects it refers to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshFeatureOverride {
    pub layer_id: String,
    /// `layer`, or `frame:<id>`.
    pub scope: String,
    /// The map frame's artwork id of a frame-local override.
    pub frame_id: Option<String>,
    /// Its key before the refresh.
    pub key: String,
    /// A kept override's key after the refresh when it differs (a layer
    /// whose overrides are keyed by rowid).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_key: Option<String>,
    #[serde(rename = "override")]
    pub feature_override: FeatureOverride,
}

/// What happens to the layer's feature overrides: `kept` stay active,
/// `orphaned` (their feature is gone) and `ambiguous` (their key names
/// several features) are held back as inactive conflicts.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RefreshFeatureOverrides {
    pub kept: Vec<RefreshFeatureOverride>,
    pub orphaned: Vec<RefreshFeatureOverride>,
    pub ambiguous: Vec<RefreshFeatureOverride>,
    /// Stable key, but different authoritative geometry or CRS. Only nodes are held back.
    #[serde(default)]
    pub geometry_changed: Vec<RefreshFeatureOverride>,
    /// Previously inactive edits. A changed-path conflict with a still
    /// identifiable feature follows that feature if a refresh reorders rowids.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previously_held: Vec<FeatureOverrideConflict>,
}

/// Why a preview cannot be applied as proposed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefreshBlocker {
    /// `missing_columns`, `crs_changed` or `geometry_column_changed`.
    pub code: String,
    pub reason: String,
}

/// A staged refresh preview: what applying would change. Serialized as
/// the `catalog.refresh.preview` result and the job's result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshPreview {
    pub refresh_id: String,
    pub job_id: String,
    pub layer_id: String,
    pub layer_name: String,
    /// The document revision the preview was made at; applying needs it
    /// unchanged.
    pub revision: u64,
    pub dataset_id: String,
    pub provider_id: String,
    pub from_release: Release,
    pub to_release: Release,
    pub same_release: bool,
    /// The refresh plan's id.
    pub plan_id: String,
    /// The stored frozen area, re-frozen at `revision`.
    pub area: Area,
    pub clip: bool,
    pub destination: NetworkDisclosure,
    pub download_bytes: Option<u64>,
    pub feature_key: FeatureKey,
    pub counts: RefreshCounts,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub ambiguous: Vec<String>,
    pub changed: Vec<RefreshChange>,
    pub edits: RefreshEdits,
    pub analysis: RefreshAnalysis,
    pub schema: RefreshSchema,
    pub references: Vec<RefreshReference>,
    pub label_overrides: RefreshLabelOverrides,
    pub blockers: Vec<RefreshBlocker>,
    pub applicable: bool,
    /// What happens to the layer's feature overrides (#883).
    #[serde(default)]
    pub overrides: RefreshFeatureOverrides,
}

/// One explicit column choice: live column `from` reads candidate column
/// `to` (of the same type).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefreshMappingChoice {
    pub from: String,
    pub to: String,
}

/// Apply a staged preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefreshApplyRequest {
    pub refresh_id: String,
    #[serde(default)]
    pub edits: EditPolicy,
    /// Overrides of the proposed mapping; `None` keeps it.
    #[serde(default)]
    pub mapping: Option<Vec<RefreshMappingChoice>>,
    #[serde(default)]
    pub review: Option<RefreshApproval>,
}

/// A published refresh.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshOutcome {
    pub job_id: String,
    pub layer_id: String,
    /// The table the layer now reads.
    pub table: String,
    /// The new source record.
    pub snapshot: SourceSnapshot,
    pub previous_release: Release,
    pub counts: RefreshCounts,
    /// The keys whose live values were kept.
    pub kept: Vec<String>,
    pub label_overrides: RefreshLabelOverrides,
    /// What happened to the layer's feature overrides (#883).
    #[serde(default)]
    pub overrides: RefreshFeatureOverrides,
}

/// The live layer a refresh starts from.
#[derive(Clone)]
struct Live {
    layer_id: LayerId,
    name: String,
    table: String,
    geometry_column: String,
    crs: Crs,
    style: serde_json::Value,
    label_overrides: BTreeMap<i64, LabelOverride>,
    /// The layer's feature overrides (#883).
    feature_overrides: FeatureOverrides,
    snapshot: SourceSnapshot,
    /// The layer's source record as read, which the apply's
    /// [`SetLayerSource`] requires still to be the layer's.
    record: Option<LayerSource>,
    key: FeatureKey,
}

/// A registered refresh preview, ready to run off the lock.
pub struct RefreshSnapshot {
    job: JobHandle,
    cancel: Arc<AtomicBool>,
    publication: Arc<CommitControl>,
    live: Live,
    plan: AcquisitionPlan,
    descriptor: DatasetDescriptor,
    runner: &'static dyn AcquisitionRunner,
    vector: VectorImportSnapshot,
    basis: Basis,
    revision: u64,
    credential: Option<crate::Secret>,
    options: AcquisitionOptions,
}

impl std::fmt::Debug for RefreshSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RefreshSnapshot")
            .field("job", self.job.id())
            .field("layer", &self.live.layer_id)
            .field("plan_id", &self.plan.plan_id)
            .field("credential", &self.credential)
            .finish_non_exhaustive()
    }
}

/// A computed preview with its candidate database, not yet staged.
/// Dropping it publishes nothing and removes its staging.
pub struct PreparedRefresh {
    /// Ended when the preview is staged.
    job: Option<JobHandle>,
    cancel: Arc<AtomicBool>,
    publication: Arc<CommitControl>,
    prepared: PreparedVectorImport,
    preview: RefreshPreview,
    live: Live,
    /// The candidate's source record, before the refresh's notes.
    delivered: SourceSnapshot,
    // Memory only, excluded from every report, journal, debug view and receipt.
    grant: Option<String>,
    descriptor: DatasetDescriptor,
    candidate_table: String,
    candidate_columns: Vec<carto_data::ColumnInfo>,
    /// Every changed key, not only the listed ones.
    changed_keys: Vec<String>,
    basis: Basis,
    // Dropped last: the downloaded files.
    _staging: tempfile::TempDir,
}

impl std::fmt::Debug for PreparedRefresh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedRefresh")
            .field("refresh_id", &self.preview.refresh_id)
            .field("layer", &self.live.layer_id)
            .finish_non_exhaustive()
    }
}

impl PreparedRefresh {
    pub fn preview(&self) -> &RefreshPreview {
        &self.preview
    }
}

fn unavailable() -> SessionError {
    problem(
        "/layer_id",
        "unavailable",
        "Review saved footprints and pixel grids first. Add a new terrain or raster version separately to keep the original layer.",
    )
}

fn stale() -> SessionError {
    problem(
        "/layer_id",
        "stale",
        "the document changed since the preview; preview the refresh again",
    )
}

impl Session {
    /// Inspect the retained table generation without contacting a provider.
    pub fn refresh_history(&self, layer_id: &str) -> Result<Option<RefreshHistory>, SessionError> {
        let live = self.refresh_live(layer_id)?;
        baseline::history(
            self.db.as_ref().ok_or(SessionError::NoDatabase)?,
            &live.table,
            &live.snapshot,
        )
    }

    /// The live layer `layer_id` and its source record, refused as the
    /// contract says: `no_source`, `unavailable` (terrain or raster),
    /// `no_feature_key`.
    fn refresh_live(&self, layer_id: &str) -> Result<Live, SessionError> {
        let id = self.existing_layer(layer_id)?;
        let layer = self
            .project
            .layer(id)
            .ok_or_else(|| SessionError::LayerNotFound(layer_id.to_string()))?;
        let Some(LayerSource::Catalog { snapshot }) = &layer.source else {
            return Err(problem(
                "/layer_id",
                "no_source",
                format!(
                    "“{}” was not added from the catalog; only a catalog layer can be refreshed",
                    layer.name
                ),
            ));
        };
        let (table, geometry_column, crs, style, overrides) = match &layer.kind {
            LayerKind::Vector {
                source:
                    VectorSource::Table {
                        table,
                        geometry_column,
                        crs,
                        ..
                    },
                style,
                label_overrides,
            } => (table, geometry_column, crs, style, label_overrides),
            LayerKind::Terrain { .. } | LayerKind::Raster { .. } => return Err(unavailable()),
            _ => {
                return Err(problem(
                    "/layer_id",
                    "range",
                    "only a vector layer read from a table of the project can be refreshed",
                ));
            }
        };
        let snapshot = SourceSnapshot::from_stored(snapshot).map_err(|e| {
            problem(
                "/layer_id",
                "range",
                format!("its source record is not readable by this build: {e}"),
            )
        })?;
        let Some(key) = snapshot.feature_key.clone() else {
            return Err(problem(
                "/layer_id",
                "no_feature_key",
                format!(
                    "{} names no feature key, so features cannot be matched; refresh is refused \
                     rather than matching by name or row order",
                    snapshot.dataset_id
                ),
            ));
        };
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        if !db.describe(table)?.iter().any(|c| c.name == key.column) {
            return Err(problem(
                "/layer_id",
                "no_feature_key",
                format!(
                    "the layer's table has no {} column, its feature key; features cannot be \
                     matched",
                    key.column
                ),
            ));
        }
        Ok(Live {
            layer_id: id,
            name: layer.name.clone(),
            table: table.clone(),
            geometry_column: geometry_column.clone(),
            crs: crs.clone(),
            style: serde_json::to_value(style)?,
            label_overrides: overrides.clone(),
            feature_overrides: layer.feature_overrides.clone(),
            snapshot,
            record: layer.source.clone(),
            key,
        })
    }

    /// A reused column name does not imply the same identity domain.
    /// Connected feature services bind the endpoint and collection in scope.
    fn refresh_identity_issue(
        old: &SourceSnapshot,
        current: &DatasetDescriptor,
    ) -> Option<(&'static str, &'static str)> {
        if old.provider_id != current.provider_id
            || old
                .feature_key
                .as_ref()
                .zip(current.feature_key.as_ref())
                .is_none_or(|(a, b)| a.column != b.column || a.scope != b.scope)
        {
            return Some((
                "key_changed",
                "The provider or feature key scope changed. Review the new source separately.",
            ));
        }
        if let Some(edition) = &current.natural_earth
            && (old.release.id != current.release.id
                || old
                    .delivered_detail
                    .as_ref()
                    .is_some_and(|detail| detail != &edition.detail())
                || old.resolved_assets.len() != 1
                || current.pinned_assets.len() != 1
                || old.resolved_assets[0].sha256 != current.pinned_assets[0].sha256)
        {
            return Some((
                "conflict",
                "The pinned Natural Earth edition, scale or viewpoint has changed. Compare scales and review a new layer before replacing it.",
            ));
        }
        None
    }

    /// Check layer `layer_id` can be refreshed, plan its request again and
    /// register the preview job; see the module documentation. A retried
    /// idempotency key returns the recorded job.
    pub fn begin_refresh_preview(
        &self,
        layer_id: &str,
        request: JobRequest,
        options: AcquisitionOptions,
    ) -> Result<Started<RefreshSnapshot>, SessionError> {
        self.begin_refresh_job(layer_id, request, options, false)
    }

    fn begin_refresh_job(
        &self,
        layer_id: &str,
        request: JobRequest,
        options: AcquisitionOptions,
        inline: bool,
    ) -> Result<Started<RefreshSnapshot>, SessionError> {
        if let Some(record) = self.existing_job(&request) {
            return Ok(Started::Existing(record));
        }
        let live = self.refresh_live(layer_id)?;
        let old = &live.snapshot;
        // The original observation choices are review text, not a typed
        // request to replay. NWI image object IDs may change across edits.
        // Neither permits a safe automatic match.
        if old.dataset_id == carto_catalog::water::READINGS {
            return Err(problem(
                "/layer_id",
                "unsupported",
                "Choose stations, measurement and dates again in USGS Water Data and add a separate observation layer.",
            ));
        }
        if old.dataset_id == carto_catalog::water::IMAGERY {
            return Err(problem(
                "/layer_id",
                "no_feature_key",
                "Image date object IDs may change. Add the latest NWI image dates as a separate layer.",
            ));
        }
        let mut area = old.requested_area.clone();
        area.frozen_at_revision = self.revision();
        // On a different Overture edition retain only the selected columns
        // still offered. The preview reports dropped columns and held edits
        // before Apply. Never substitute a broader projection or new fields.
        let service_options = old.overture.as_ref().map(|subset| {
            let mut options = subset.options.clone();
            if let Some(next) = self.catalog().describe(&old.dataset_id)
                && next.release.id != old.release.id
            {
                options
                    .fields
                    .retain(|field| next.columns.iter().any(|c| &c.name == field));
            }
            carto_catalog::ServiceOptions {
                water: None,
                survey: None,
                imagery: None,
                overture: Some(options),
            }
        });
        let plan_request = PlanRequest {
            dataset_id: old.dataset_id.clone(),
            area: area.kind.clone(),
            clip: old
                .transformations
                .iter()
                .any(|t| t == KEPT_INTERSECTING_AREA || t == carto_catalog::CUT_TO_AREA),
            area_rule: if old
                .transformations
                .iter()
                .any(|t| t == carto_catalog::CUT_TO_AREA)
            {
                carto_catalog::AreaRule::Clip
            } else {
                carto_catalog::AreaRule::Intersect
            },
            layer_name: Some(live.name.clone()),
            // The profile the add used, by reference: never a broader one.
            credential: old.credential.clone(),
            zoom: None,
            service_options,
            ogc_imagery: None,
        };
        let mut plan = self
            .catalog()
            .plan(&plan_request, area.clone())
            .map_err(|e| match e {
                CatalogError::UnknownDataset(id) => problem(
                    "/layer_id",
                    "missing_target",
                    format!("the catalog no longer lists {id}, the layer's dataset"),
                ),
                CatalogError::InvalidRequest(message) => problem("/layer_id", "range", message),
            })?;
        if let Some(next) = self.catalog().describe(&old.dataset_id) {
            carto_catalog::boundary::review_refresh(old, next)
                .map_err(|reason| problem("/layer_id", "conflict", reason))?;
        }
        self.review_water(&mut plan)?;
        let (descriptor, runner) = self.check_plan_for_area(&plan, Some(&area))?;
        if old.provider_id == "arcgis" && descriptor.feature_key.as_ref() != Some(&live.key) {
            return Err(problem(
                "/layer_id",
                "missing_target",
                "ArcGIS item, owner, endpoint, selected columns or global ID changed. Inspect and add a separate copy.",
            ));
        }
        if let Some((code, reason)) = Self::refresh_identity_issue(old, &descriptor) {
            return Err(problem("/layer_id", code, reason));
        }
        let Runner::Vector(runner) = runner else {
            return Err(unavailable());
        };
        let credential = self.plan_credential(&plan, &descriptor)?;
        let vector = self.snapshot_vector_import(Path::new("refresh"), Some(&live.name))?;
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        // The one-step command can still be cancelled during comparison
        // and merge, until the final database and history publication.
        let publication = self.agent_document_control().native_commit_control()?;
        let stop = publication.clone();
        let mut spec = JobSpec::import(REFRESH_PREVIEW_OPERATION, request)
            .labelled(format!("Refreshing {}", live.name))
            .on_cancel(move || {
                stop.stop();
                flag.store(true, Ordering::Release);
            });
        if inline {
            spec = spec.run_inline();
        }
        let job = match self.register_job_with_read_cancellation(spec, &cancel)? {
            JobTicket::New(handle) => handle,
            JobTicket::Existing(record) => return Ok(Started::Existing(record)),
        };
        self.latest_refresh_job.replace(Some(job.id().clone()));
        Ok(Started::New(RefreshSnapshot {
            job,
            cancel,
            publication,
            live,
            plan,
            descriptor,
            runner,
            vector,
            basis: Basis {
                document_id: self.document_id(),
                instance: self.terrain_instance(),
            },
            revision: self.revision(),
            credential,
            options,
        }))
    }

    /// Keep a computed preview as this session's staged refresh (replacing
    /// an older one) and end its job with the preview as its result.
    /// Refused, staging nothing, when the job was cancelled or the document
    /// changed while the data was downloaded.
    pub fn stage_refresh(
        &mut self,
        prepared: PreparedRefresh,
    ) -> Result<RefreshPreview, SessionError> {
        let (job, preview) = self.stage_unfinished(prepared)?;
        match serde_json::to_value(&preview) {
            Ok(value) => job.finish(Ok(preview), Vec::new(), Some(value)),
            Err(e) => {
                self.staged_refresh = None;
                job.finish(Err(e.into()), Vec::new(), None)
            }
        }
    }

    /// Stage `prepared` and hand back its still-running job, for the
    /// caller to finish with what it does next: [`stage_refresh`] with the
    /// preview, [`run_refresh`] with the apply's outcome or refusal. A
    /// refusal here (cancelled, stale) ends the job itself.
    ///
    /// [`stage_refresh`]: Self::stage_refresh
    /// [`run_refresh`]: Self::run_refresh
    pub(super) fn stage_unfinished(
        &mut self,
        mut prepared: PreparedRefresh,
    ) -> Result<(JobHandle, RefreshPreview), SessionError> {
        let Some(job) = prepared.job.take() else {
            return Err(SessionError::Other(
                "the refresh preview was already staged".into(),
            ));
        };
        let checked = if prepared.cancel.load(Ordering::Acquire) || job.cancel_requested() {
            Err(SessionError::Cancelled)
        } else if self.latest_refresh_job.borrow().as_ref() != Some(job.id()) {
            Err(problem(
                "/layer_id",
                "stale_preview",
                "A newer refresh was started. Review its comparison instead.",
            ))
        } else if !self.refresh_basis_holds(&prepared) {
            Err(stale())
        } else {
            self.check_refresh_grant(&prepared)
        };
        if let Err(error) = checked {
            drop(prepared);
            return job.finish(Err(error), Vec::new(), None);
        }
        let preview = prepared.preview.clone();
        let publication = prepared.publication.clone();
        let next = Box::new(prepared);
        let previous = {
            let Ok(_permit) = publication.admit() else {
                drop(next);
                return job.finish(Err(SessionError::Cancelled), Vec::new(), None);
            };
            self.staged_refresh.replace(next)
        };
        drop(previous);
        Ok((job, preview))
    }

    /// Drop the staged preview, and its candidate database and download
    /// staging with it, when its id is `refresh_id` (any staged preview
    /// when `None`): the sheet's Cancel after a preview, so a preview that
    /// is not applied does not keep a copy of the project's data on disk
    /// while the document stays open. Returns whether one was dropped.
    pub fn discard_staged_refresh(&mut self, refresh_id: Option<&str>) -> bool {
        let matches = self
            .staged_refresh
            .as_deref()
            .is_some_and(|s| refresh_id.is_none_or(|id| s.preview.refresh_id == id));
        if matches {
            self.staged_refresh = None;
        }
        matches
    }

    fn refresh_basis_holds(&self, prepared: &PreparedRefresh) -> bool {
        prepared.basis.document_id == self.document_id()
            && prepared.basis.instance == self.terrain_instance()
            && prepared.prepared.basis_matches(self)
            && prepared.preview.revision == self.revision()
            && self.catalog().describe(&prepared.preview.dataset_id) == Some(&prepared.descriptor)
    }

    // Check the grant only at host-authorized boundaries. An offline
    // inspection of a comparison must never resolve a saved credential.
    fn check_refresh_grant(&self, prepared: &PreparedRefresh) -> Result<(), SessionError> {
        let current = self.credential_for(&prepared.delivered.credential, &prepared.descriptor)?;
        if current
            .as_ref()
            .map(|key| super::checkpoint::digest(key.expose()))
            != prepared.grant
        {
            return Err(problem(
                "/credential",
                "stale",
                "The connection changed. Review the source and compare versions again.",
            ));
        }
        Ok(())
    }

    /// The staged preview, if any.
    pub fn staged_refresh_preview(&self) -> Option<&RefreshPreview> {
        self.staged_refresh.as_deref().map(PreparedRefresh::preview)
    }

    /// Ask every live `catalog.refresh.preview` job to stop, as Cancel
    /// does; returns how many were asked. Closing the document cancels
    /// them through [`cancel_acquisitions`](Self::cancel_acquisitions).
    pub fn cancel_refresh_previews(&self) -> usize {
        let live: Vec<String> = self
            .jobs
            .list()
            .into_iter()
            .filter(|r| {
                r.operation_id.as_deref() == Some(REFRESH_PREVIEW_OPERATION)
                    && !r.state.is_terminal()
            })
            .map(|r| r.id.to_string())
            .collect();
        live.iter()
            .filter(|id| self.jobs.cancel(id).unwrap_or(false))
            .count()
    }

    /// Apply the staged preview `request.refresh_id`: merge as
    /// `request.edits` says, with the mapping it gives, and publish as one
    /// Undo step "Refresh “<name>”". Refused when no staged preview has the
    /// id (`stale_preview`), the layer is locked, the document changed
    /// since the preview (`stale`, and the preview is dropped), the mapping
    /// is not one (`ambiguous_mapping`, `range`) or a blocker remains.
    pub fn apply_refresh(
        &mut self,
        request: RefreshApplyRequest,
    ) -> Result<RefreshOutcome, SessionError> {
        let Some(staged) = self
            .staged_refresh
            .as_deref()
            .filter(|s| s.preview.refresh_id == request.refresh_id)
        else {
            return Err(problem(
                "/refresh_id",
                "stale_preview",
                "no staged refresh preview has this id (a newer preview replaces an older one); \
                 preview again",
            ));
        };
        self.check_unlocked(staged.live.layer_id)?;
        if !self.refresh_basis_holds(staged) {
            self.staged_refresh = None;
            return Err(stale());
        }
        if let Err(error) = self.check_refresh_grant(staged) {
            self.staged_refresh = None;
            return Err(error);
        }
        let mapping = resolve_mapping(staged, request.mapping.as_deref())?;
        let blockers = blockers_for(staged, &mapping);
        if let Some(blocker) = blockers.first() {
            let path = if blocker.code == "missing_columns" {
                "/mapping"
            } else {
                "/layer_id"
            };
            return Err(problem(path, &blocker.code, blocker.reason.clone()));
        }
        if let Some(blocker) = staged
            .preview
            .blockers
            .iter()
            .find(|b| b.code != "missing_columns")
        {
            return Err(problem("/layer_id", &blocker.code, blocker.reason.clone()));
        }
        if staged.preview.analysis.has_baseline
            && mapping
                .iter()
                .zip(&staged.preview.schema.mapping)
                .any(|(a, b)| a.to != b.to)
        {
            return Err(problem(
                "/mapping",
                "stale_preview",
                "Mapping changes require a fresh comparison. Do not apply decisions to unreviewed fields.",
            ));
        }
        staged.preview.analysis.validate(request.review.as_ref())?;
        let Some(staged) = self.staged_refresh.take() else {
            return Err(SessionError::Other("the staged refresh went away".into()));
        };
        let decisions = request.review.map(|r| r.decisions).unwrap_or_default();
        self.publish_refresh(*staged, &mapping, request.edits, decisions)
    }

    fn publish_refresh(
        &mut self,
        staged: PreparedRefresh,
        mapping: &[RefreshColumnMapping],
        edits: EditPolicy,
        decisions: Vec<RefreshResolution>,
    ) -> Result<RefreshOutcome, SessionError> {
        let PreparedRefresh {
            job: _,
            cancel: _,
            publication: gate,
            prepared,
            preview,
            live,
            delivered,
            descriptor: _,
            grant: _,
            candidate_table,
            candidate_columns,
            changed_keys,
            basis: _,
            _staging,
        } = staged;
        let db = prepared.candidate();
        merge(
            db,
            &live,
            &candidate_table,
            &candidate_columns,
            mapping,
            edits,
            &delivered,
            preview
                .analysis
                .has_baseline
                .then_some(decisions.as_slice()),
        )?;
        let (overrides, label_overrides) = remap_overrides(db, &live, &candidate_table)?;
        let feature_overrides = carry_overrides(
            db,
            &live,
            &candidate_table,
            &live.geometry_column,
            &live.crs,
        )?;
        let kept = if preview.analysis.has_baseline {
            cells::kept_keys(db, &live, &candidate_table, &delivered, mapping)?
        } else if edits == EditPolicy::KeepMine {
            changed_keys
        } else {
            Vec::new()
        };
        baseline::record(
            db,
            &RefreshHistory {
                records: baseline::records(db, &live, &candidate_table, &preview, &overrides)?,
                previous_table: live.table.clone(),
                current_table: candidate_table.clone(),
                previous_release: live.snapshot.release.clone(),
                current_release: delivered.release.clone(),
                previous_area: live.snapshot.delivered_area,
                current_area: delivered.delivered_area,
                previous_detail: live.snapshot.delivered_detail.clone(),
                current_detail: delivered.delivered_detail.clone(),
                revision: preview.revision,
                counts: preview.counts.clone(),
                review_id: preview.analysis.review_id.clone(),
                decisions,
                label_overrides: label_overrides.clone(),
            },
            &delivered,
        )?;
        let mut snapshot = delivered;
        snapshot.transformations.push(format!(
            "refreshed from release {} (plan {})",
            live.snapshot.release.id, live.snapshot.plan_id
        ));
        if !kept.is_empty() {
            snapshot.transformations.push(format!(
                "kept your values for {} feature{}",
                kept.len(),
                if kept.len() == 1 { "" } else { "s" }
            ));
        }
        for m in mapping.iter().filter(|m| m.kind == "renamed") {
            if let Some(to) = &m.to {
                snapshot
                    .transformations
                    .push(format!("kept column {} for provider column {to}", m.from));
            }
        }
        let source = LayerSource::Catalog {
            snapshot: serde_json::to_value(&snapshot)?,
        };
        let mut command = SetLayerSource::new(
            live.layer_id,
            candidate_table.clone(),
            live.record.clone(),
            Some(source),
            overrides,
        );
        if let Some(next) = next_overrides(&live, &feature_overrides)? {
            command = command.with_feature_overrides(next);
        }
        let label = format!("Refresh “{}”", live.name);
        let (_, database, linked, _, staging_path) = prepared.into_publication();
        let mut link = self.data.publication_slot();
        let slot = &mut self.db;
        let revision = &mut self.data_revision;
        let publication = self.history.transaction_for_with_job_publication(
            &mut self.project,
            label,
            None,
            Some(&gate),
            |history, project| {
                history.execute(project, Box::new(command))?;
                Ok::<_, SessionError>(())
            },
            || {
                let old_database = slot.replace(database);
                let old_link = link.replace(linked);
                *revision = revision.wrapping_add(1);
                drop(link);
                (old_database, old_link)
            },
        );
        let (_, displaced) = match publication {
            Ok(published) => published,
            Err(error) => {
                if staging_path.exists() {
                    return Err(SessionError::PrivatePreparation {
                        message: error.to_string(),
                        recovery_directory: staging_path,
                    });
                }
                return Err(error);
            }
        };
        drop(displaced);
        drop(_staging);
        self.terrain_model_changed();
        self.scene.invalidate();
        Ok(RefreshOutcome {
            job_id: preview.job_id,
            layer_id: preview.layer_id,
            table: candidate_table,
            snapshot,
            previous_release: live.snapshot.release,
            counts: preview.counts,
            kept,
            label_overrides,
            overrides: feature_overrides,
        })
    }

    /// Begin, prepare and stage on the caller's thread: the CLI and the
    /// `catalog.refresh.preview` row. The job is inline, as
    /// `run_acquisition`'s is.
    pub fn run_refresh_preview(
        &mut self,
        layer_id: &str,
        request: JobRequest,
        options: AcquisitionOptions,
    ) -> Result<Started<RefreshPreview>, SessionError> {
        let snapshot = match self.begin_refresh_job(layer_id, request, options, true)? {
            Started::New(snapshot) => snapshot,
            Started::Existing(record) => return Ok(Started::Existing(record)),
        };
        let prepared = snapshot.prepare()?;
        self.stage_refresh(prepared).map(Started::New)
    }

    /// Preview and apply in one step (`catalog.refresh.apply` without a
    /// `refresh_id`, `carto catalog refresh --apply`): `apply.refresh_id`
    /// is replaced by the new preview's. The apply runs inside the job, so
    /// the record keyed by the caller's idempotency key ends with the
    /// [`RefreshOutcome`] as its result, or failed with the apply's
    /// refusal: a retried key never reports a refused apply as done. A
    /// refused apply leaves the preview staged, as `apply_refresh` does.
    pub fn run_refresh(
        &mut self,
        layer_id: &str,
        mut apply: RefreshApplyRequest,
        request: JobRequest,
        options: AcquisitionOptions,
    ) -> Result<Started<RefreshOutcome>, SessionError> {
        let snapshot = match self.begin_refresh_job(layer_id, request, options, true)? {
            Started::New(snapshot) => snapshot,
            Started::Existing(record) => return Ok(Started::Existing(record)),
        };
        let prepared = snapshot.prepare()?;
        let (job, preview) = self.stage_unfinished(prepared)?;
        apply.refresh_id = preview.refresh_id;
        let outcome = self.apply_refresh(apply);
        // Published either way; a value that does not serialise leaves the
        // record completed without one, never failed.
        let value = outcome
            .as_ref()
            .ok()
            .and_then(|o| serde_json::to_value(o).ok());
        job.finish(outcome, Vec::new(), value).map(Started::New)
    }
}

impl RefreshSnapshot {
    pub fn job_id(&self) -> &JobId {
        self.job.id()
    }

    /// Run the runner's stages up to `clip_write`, then `compare`, off the
    /// lock. On failure or cancel the job ends and nothing remains staged.
    pub fn prepare(self) -> Result<PreparedRefresh, SessionError> {
        let RefreshSnapshot {
            job,
            cancel,
            publication,
            live,
            plan,
            descriptor,
            runner,
            vector,
            basis,
            revision,
            credential,
            options,
        } = self;
        let flag = cancel.clone();
        if let Err(error) = job.start_unless_cancelled(&move || flag.load(Ordering::Acquire)) {
            return job.finish(Err(error), Vec::new(), None);
        }
        let staging = match options.staging_dir.as_deref() {
            Some(dir) => tempfile::Builder::new()
                .prefix("carto-refresh-")
                .tempdir_in(dir),
            None => tempfile::Builder::new().prefix("carto-refresh-").tempdir(),
        };
        let staging = match staging {
            Ok(staging) => staging,
            Err(e) => {
                let error = SessionError::Other(format!("making the staging directory: {e}"));
                return job.finish(Err(error), Vec::new(), None);
            }
        };
        let default_sleeper = CancellableSleep(cancel.clone());
        let mut cx = StageContext {
            local_budget: std::cell::Cell::new(None),
            provider_id: &plan.provider_id,
            checkpoint: None,
            job: &job,
            cancel: &cancel,
            staging: staging.path(),
            limits: &options.limits,
            #[cfg(test)]
            natural_earth_cache: options.natural_earth_cache.as_deref(),
            sleeper: options
                .sleeper
                .as_deref()
                .unwrap_or(&default_sleeper as &dyn Sleeper),
            hook: options.stage_hook.as_deref(),
            stage: Stage::ResolveRelease,
            reached: Vec::new(),
            credential: credential.as_ref(),
            aws: None,
            credential_host: &descriptor.network.destination_host,
            progress_offset: 0,
            progress_total: None,
            tile_index: None,
            role: None,
        };
        let result = (|| {
            let delivered = runner.run(&plan, &descriptor, &mut cx)?;
            cx.enter(Stage::ClipWrite)?;
            let (prepared, snapshot, _) =
                write_working_copy(&plan, &descriptor, vector, delivered, &cx)?;
            if !job.progress(REFRESH_COMPARE_STAGE, 0, None) || cx.cancelled() {
                return Err(SessionError::Cancelled);
            }
            let comparison = compare(&prepared, &live, descriptor.boundary.as_ref())?;
            if cx.cancelled() {
                return Err(SessionError::Cancelled);
            }
            Ok((prepared, snapshot, comparison))
        })();
        drop(cx);
        let (prepared, delivered, comparison) = match result {
            Ok(done) => done,
            Err(error) => {
                drop(staging);
                return job.finish(Err(error), Vec::new(), None);
            }
        };
        let old = &live.snapshot;
        let mut blockers = blockers_for_parts(
            &comparison.schema,
            &comparison.references,
            &comparison.candidate_geometry,
        );
        let (analysis, local_keys) = match cells::analyze(
            prepared.candidate(),
            &live,
            &delivered,
            &comparison,
            basis.document_id,
            revision,
            &mut blockers,
        ) {
            Ok(result) if !cancel.load(Ordering::Acquire) => result,
            Ok(_) => return job.finish(Err(SessionError::Cancelled), Vec::new(), None),
            Err(error) => return job.finish(Err(error), Vec::new(), None),
        };
        let preview = RefreshPreview {
            refresh_id: uuid::Uuid::new_v4().to_string(),
            job_id: job.id().to_string(),
            layer_id: live.layer_id.to_string(),
            layer_name: live.name.clone(),
            revision,
            dataset_id: plan.dataset_id.clone(),
            provider_id: plan.provider_id.clone(),
            from_release: old.release.clone(),
            to_release: plan.release.clone(),
            same_release: old.release.id == plan.release.id,
            plan_id: plan.plan_id.clone(),
            area: plan.area.clone(),
            clip: plan.clip,
            destination: plan.destination.clone(),
            download_bytes: plan.estimates.download_bytes.value,
            feature_key: live.key.clone(),
            counts: comparison.counts,
            added: comparison.added,
            removed: comparison.removed,
            ambiguous: comparison.ambiguous,
            edits: if analysis.has_baseline {
                RefreshEdits {
                    detection: "three_way".into(),
                    reason: "Compare each field with the original provider value. Keep independent local and provider changes. Resolve conflicts individually.".into(),
                    candidates:local_keys,
                    default: EditPolicy::KeepMine,
                }
            } else {
                RefreshEdits {
                    detection: "unknown".into(),
                    reason: EDITS_REASON.into(),
                    candidates: comparison.changed.iter().map(|c| c.key.clone()).collect(),
                    default: EditPolicy::KeepMine,
                }
            },
            analysis,
            changed: comparison.changed,
            schema: comparison.schema,
            references: comparison.references,
            label_overrides: comparison.label_overrides,
            applicable: blockers.is_empty(),
            blockers,
            overrides: comparison.overrides,
        };
        Ok(PreparedRefresh {
            job: Some(job),
            cancel,
            publication,
            candidate_table: comparison.candidate_table,
            candidate_columns: comparison.candidate_columns,
            changed_keys: comparison.changed_keys,
            prepared,
            preview,
            live,
            delivered,
            grant: credential
                .as_ref()
                .map(|key| super::checkpoint::digest(key.expose())),
            descriptor,
            basis,
            _staging: staging,
        })
    }
}

/// What `compare` found.
struct Comparison {
    counts: RefreshCounts,
    added: Vec<String>,
    removed: Vec<String>,
    ambiguous: Vec<String>,
    changed: Vec<RefreshChange>,
    changed_keys: Vec<String>,
    schema: RefreshSchema,
    references: Vec<RefreshReference>,
    label_overrides: RefreshLabelOverrides,
    overrides: RefreshFeatureOverrides,
    candidate_table: String,
    candidate_geometry: String,
    candidate_columns: Vec<carto_data::ColumnInfo>,
}

fn literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn rows(db: &Database, sql: &str) -> Result<Vec<serde_json::Value>, SessionError> {
    db.query_json(sql)?
        .iter()
        .map(|row| serde_json::from_str(row).map_err(SessionError::from))
        .collect()
}

fn u64_of(v: &serde_json::Value) -> u64 {
    v.as_u64()
        .or_else(|| v.as_i64().map(|n| n.max(0) as u64))
        .unwrap_or(0)
}

/// Select rows whose key occurs once. Use the reserved namespace so a provider
/// field such as `__key` cannot be shadowed by the normalized join key.
fn unique_rows(table: &str, key: &str) -> String {
    let k = format!("CAST({} AS VARCHAR)", quote_ident(key));
    format!(
        "SELECT {k} AS __carto_refresh_key, * FROM {} WHERE {k} IS NOT NULL QUALIFY count(*) OVER (PARTITION \
         BY {k}) = 1",
        quote_ident(table)
    )
}

fn with_unique(live: &str, candidate: &str, key: &str) -> String {
    format!(
        "WITH lu AS ({}), cu AS ({})",
        unique_rows(live, key),
        unique_rows(candidate, key)
    )
}

/// The diff of the candidate table against the live one, both in the
/// candidate's private database.
fn compare(
    prepared: &PreparedVectorImport,
    live: &Live,
    boundary: Option<&carto_catalog::boundary::BoundaryEdition>,
) -> Result<Comparison, SessionError> {
    let db = prepared.candidate();
    let (candidate_table, candidate_geometry) = prepared
        .table()
        .map(|(t, g)| (t.to_string(), g.to_string()))
        .ok_or_else(|| SessionError::Other("the refresh's working copy is not a table".into()))?;
    let candidate_crs = match &prepared.layer().kind {
        LayerKind::Vector {
            source: VectorSource::Table { crs, .. },
            ..
        } => crs.clone(),
        _ => live.crs.clone(),
    };
    let (l, c) = (live.table.as_str(), candidate_table.as_str());
    let key = live.key.column.as_str();
    let k = quote_ident(key);
    let live_columns = db.describe(l)?;
    let candidate_columns = db.describe(c)?;
    // DuckDB resolves an explicit rowid column before its physical row ID.
    // Repeated user values could collapse unrelated label overrides.
    if live_columns
        .iter()
        .chain(&candidate_columns)
        .any(|col| col.name.eq_ignore_ascii_case("rowid"))
    {
        return Err(problem(
            "/layer_id",
            "conflict",
            "A rowid field hides the physical row IDs used for refresh. Keep the original layer and import the new version separately.",
        ));
    }
    if !candidate_columns.iter().any(|col| col.name == key) {
        return Err(super::AcquisitionFailure::Verify {
            reason: format!("the delivered data has no {key} column, its feature key"),
        }
        .into());
    }
    if let Some(b) = boundary {
        // Compare complete identity tuples including duplicate multiplicity.
        // Labels, original names and styling attributes never identify a unit.
        let mut fields = vec![b.identity.as_str(), b.parent.as_str()];
        if b.viewpoint == carto_catalog::boundary::BoundaryViewpoint::Census {
            fields.push("shapeType");
        }
        let conflict = || {
            problem(
                "/layer_id",
                "conflict",
                "Boundary IDs or hierarchy changed. Keep the original and compare a new layer.",
            )
        };
        if fields.iter().any(|f| {
            !live_columns.iter().any(|col| col.name == *f)
                || !candidate_columns.iter().any(|col| col.name == *f)
        }) {
            return Err(conflict());
        }
        let columns = fields
            .into_iter()
            .map(quote_ident)
            .collect::<Vec<_>>()
            .join(", ");
        let a = format!("SELECT {columns} FROM {}", quote_ident(l));
        let b = format!("SELECT {columns} FROM {}", quote_ident(c));
        if !rows(
            db,
            &format!("({a} EXCEPT ALL {b}) UNION ALL ({b} EXCEPT ALL {a}) LIMIT 1"),
        )?
        .is_empty()
        {
            return Err(conflict());
        }
    }
    // Totals and unkeyed rows.
    let totals = rows(
        db,
        &format!(
            "SELECT (SELECT count(*) FROM {lq}) AS lt, (SELECT count(*) FROM {lq} WHERE {k} IS \
             NULL) AS ln, (SELECT count(*) FROM {cq}) AS ct, (SELECT count(*) FROM {cq} WHERE {k} \
             IS NULL) AS cn",
            lq = quote_ident(l),
            cq = quote_ident(c)
        ),
    )?;
    let totals = totals.first().cloned().unwrap_or_default();
    // Key multiplicity on each side.
    let keyed = |t: &str| {
        format!(
            "SELECT CAST({k} AS VARCHAR) AS key, count(*) AS n FROM {} WHERE {k} IS NOT NULL \
             GROUP BY 1",
            quote_ident(t)
        )
    };
    // Summarise in DuckDB. A million unchanged identities must not
    // become a million Rust JSON objects plus a second set of strings.
    let multiplicity = rows(
        db,
        &format!(
            "WITH l AS ({}), c AS ({}), classified AS (
          SELECT coalesce(l.key,c.key) AS key,
            CASE WHEN l.n=1 AND c.n=1 THEN 'matched'
                 WHEN l.n IS NULL AND c.n=1 THEN 'added'
                 WHEN c.n IS NULL AND l.n=1 THEN 'removed'
                 ELSE 'ambiguous' END AS status
          FROM l FULL OUTER JOIN c ON l.key=c.key)
        SELECT key,status,count(*) OVER (PARTITION BY status) AS n FROM classified
        QUALIFY row_number() OVER (PARTITION BY status ORDER BY key) <= {LISTED}
        ORDER BY key",
            keyed(l),
            keyed(c)
        ),
    )?;
    let mut counts = RefreshCounts {
        live_total: u64_of(&totals["lt"]),
        candidate_total: u64_of(&totals["ct"]),
        unkeyed_live: u64_of(&totals["ln"]),
        unkeyed_candidate: u64_of(&totals["cn"]),
        ..RefreshCounts::default()
    };
    let (mut added, mut removed, mut ambiguous) = (Vec::new(), Vec::new(), Vec::new());
    let mut matched = 0u64;
    for row in &multiplicity {
        let key = row["key"].as_str().unwrap_or_default().to_string();
        let n = u64_of(&row["n"]);
        match row["status"].as_str() {
            Some("matched") => matched = n,
            Some("added") => {
                counts.added = n;
                added.push(key);
            }
            Some("removed") => {
                counts.removed = n;
                removed.push(key);
            }
            _ => {
                counts.ambiguous = n;
                ambiguous.push(key);
            }
        }
    }
    // Schema: the mapping of each live column to the candidate.
    let geometry_column = live.geometry_column.clone();
    let candidate_type = |name: &str| {
        candidate_columns
            .iter()
            .find(|col| col.name == name)
            .map(|col| col.data_type.clone())
    };
    let mut mapping = Vec::new();
    let mut gone = Vec::new();
    for col in live_columns
        .iter()
        .filter(|col| col.name != geometry_column)
    {
        match candidate_type(&col.name) {
            Some(data_type) => mapping.push(RefreshColumnMapping {
                from: col.name.clone(),
                to: Some(col.name.clone()),
                kind: if data_type == col.data_type {
                    "same"
                } else {
                    "type_changed"
                }
                .into(),
                data_type_from: col.data_type.clone(),
                data_type_to: Some(data_type),
                evidence: None,
            }),
            None => gone.push(col.clone()),
        }
    }
    let live_names: BTreeSet<&str> = live_columns.iter().map(|c| c.name.as_str()).collect();
    let mut new_columns: Vec<carto_data::ColumnInfo> = candidate_columns
        .iter()
        .filter(|col| col.name != candidate_geometry && !live_names.contains(col.name.as_str()))
        .cloned()
        .collect();
    let with = with_unique(l, c, key);
    let original = baseline::base(l, &live.snapshot);
    let baseline_columns = if baseline::present(db, &original)? {
        db.describe(&original)?
    } else {
        Vec::new()
    };
    for col in gone {
        let with = if baseline_columns.iter().any(|b| b.name == col.name) {
            with_unique(&original, c, key)
        } else {
            with.clone()
        };
        let mut best: Option<(usize, u64, u64)> = None;
        for (i, candidate) in new_columns.iter().enumerate() {
            if candidate.data_type != col.data_type {
                continue;
            }
            let agreement = rows(
                db,
                &format!(
                    "{with} SELECT count(*) AS n, count(*) FILTER (WHERE CAST(lu.{a} AS VARCHAR) \
                     IS NOT DISTINCT FROM CAST(cu.{b} AS VARCHAR)) AS same FROM lu JOIN cu ON \
                     lu.__carto_refresh_key = cu.__carto_refresh_key",
                    a = quote_ident(&col.name),
                    b = quote_ident(&candidate.name)
                ),
            )?;
            let row = agreement.first().cloned().unwrap_or_default();
            let (n, same) = (u64_of(&row["n"]), u64_of(&row["same"]));
            if n > 0
                && same as f64 >= RENAME_AGREEMENT * n as f64
                && best.is_none_or(|(_, s, _)| same > s)
            {
                best = Some((i, same, n));
            }
        }
        match best {
            Some((i, same, n)) => {
                let to = new_columns.remove(i);
                mapping.push(RefreshColumnMapping {
                    from: col.name.clone(),
                    to: Some(to.name.clone()),
                    data_type_from: col.data_type.clone(),
                    data_type_to: Some(to.data_type),
                    kind: "renamed".into(),
                    evidence: Some(format!(
                        "values agree on {same} of {n} matched features (proposed)"
                    )),
                });
            }
            None => mapping.push(RefreshColumnMapping {
                from: col.name.clone(),
                to: None,
                data_type_from: col.data_type.clone(),
                data_type_to: None,
                kind: "dropped".into(),
                evidence: Some(DROPPED_EVIDENCE.into()),
            }),
        }
    }
    let schema = RefreshSchema {
        geometry_column: geometry_column.clone(),
        crs_from: live.crs.to_auth_string(),
        crs_to: candidate_crs.to_auth_string(),
        mapping,
        added: new_columns
            .iter()
            .map(|col| RefreshAddedColumn {
                name: col.name.clone(),
                data_type: col.data_type.clone(),
            })
            .collect(),
    };
    let geometry_comparable = candidate_geometry == geometry_column;
    // Changed: matched keys whose mapped columns or geometry differ.
    let compared: Vec<&RefreshColumnMapping> = schema
        .mapping
        .iter()
        .filter(|m| m.to.is_some() && m.from != key)
        .collect();
    let mut select = vec!["lu.__carto_refresh_key AS key".to_string()];
    select.push(if geometry_comparable {
        format!(
            "(ST_AsWKB(lu.{g}) IS DISTINCT FROM ST_AsWKB(cu.{g})) AS g",
            g = quote_ident(&geometry_column)
        )
    } else {
        "false AS g".to_string()
    });
    for (i, m) in compared.iter().enumerate() {
        select.push(format!(
            "(CAST(lu.{a} AS VARCHAR) IS DISTINCT FROM CAST(cu.{b} AS VARCHAR)) AS a{i}",
            a = quote_ident(&m.from),
            b = quote_ident(m.to.as_deref().unwrap_or_default())
        ));
    }
    // Only the legacy row policy needs all changed IDs on apply.
    let limit = if baseline_columns.is_empty() {
        String::new()
    } else {
        format!("LIMIT {LISTED}")
    };
    let columns = (0..compared.len())
        .map(|i| format!("a{i}"))
        .chain(std::iter::once("false".into()))
        .collect::<Vec<_>>()
        .join(" OR ");
    let diffs = rows(
        db,
        &format!(
            "{with}, delta AS (SELECT {} FROM lu JOIN cu ON lu.__carto_refresh_key=cu.__carto_refresh_key)
         SELECT *,count(*) OVER () AS changed_rows,
            count(*) FILTER (WHERE g) OVER () AS changed_shapes,
            count(*) FILTER (WHERE {columns}) OVER () AS changed_cells
         FROM delta WHERE g OR {columns} ORDER BY key {limit}",
            select.join(", ")
        ),
    )?;
    if let Some(stats) = diffs.first() {
        counts.changed = u64_of(&stats["changed_rows"]);
        counts.changed_geometry = u64_of(&stats["changed_shapes"]);
        counts.changed_attributes = u64_of(&stats["changed_cells"]);
    }
    let mut changed_keys = Vec::new();
    let mut differing: Vec<(String, bool, Vec<usize>)> = Vec::new();
    for row in &diffs {
        let geometry = row["g"].as_bool().unwrap_or(false);
        let columns: Vec<usize> = (0..compared.len())
            .filter(|i| row[format!("a{i}")].as_bool().unwrap_or(false))
            .collect();
        if !geometry && columns.is_empty() {
            continue;
        }
        let key = row["key"].as_str().unwrap_or_default().to_string();
        if differing.len() < LISTED {
            differing.push((key.clone(), geometry, columns));
        }
        changed_keys.push(key);
    }
    counts.unchanged = matched - counts.changed;
    // The listed changes' values.
    let mut changed = Vec::new();
    if !differing.is_empty() {
        let mut select = vec!["lu.__carto_refresh_key AS key".to_string()];
        for (i, m) in compared.iter().enumerate() {
            select.push(format!(
                "{} AS l{i}, {} AS c{i}",
                cells::preview_value(&format!("lu.{}", quote_ident(&m.from))),
                cells::preview_value(&format!(
                    "cu.{}",
                    quote_ident(m.to.as_deref().unwrap_or_default())
                ))
            ));
        }
        let keys: Vec<String> = differing.iter().map(|(k, ..)| literal(k)).collect();
        let values = rows(
            db,
            &format!(
                "{with} SELECT {} FROM lu JOIN cu ON lu.__carto_refresh_key = cu.__carto_refresh_key WHERE lu.__carto_refresh_key IN ({})",
                select.join(", "),
                keys.join(", ")
            ),
        )?;
        let by_key: BTreeMap<&str, &serde_json::Value> = values
            .iter()
            .filter_map(|v| v["key"].as_str().map(|k| (k, v)))
            .collect();
        for (key, geometry_changed, columns) in &differing {
            let row = by_key.get(key.as_str());
            let attributes = columns
                .iter()
                .take(LISTED_COLUMNS)
                .map(|i| RefreshAttributeChange {
                    column: compared[*i].from.clone(),
                    live: row.map_or(serde_json::Value::Null, |r| r[format!("l{i}")].clone()),
                    candidate: row.map_or(serde_json::Value::Null, |r| r[format!("c{i}")].clone()),
                })
                .collect();
            changed.push(RefreshChange {
                key: key.clone(),
                geometry_changed: *geometry_changed,
                attributes,
            });
        }
    }
    let references = references(&live.style, &schema.mapping);
    let (_, label_overrides) = remap_overrides(db, live, c)?;
    let overrides = carry_overrides(db, live, c, &candidate_geometry, &candidate_crs)?;
    added.truncate(LISTED);
    removed.truncate(LISTED);
    ambiguous.truncate(LISTED);
    Ok(Comparison {
        counts,
        added,
        removed,
        ambiguous,
        changed,
        changed_keys,
        schema,
        references,
        label_overrides,
        overrides,
        candidate_table,
        candidate_geometry,
        candidate_columns,
    })
}

/// Whether `text` names `column` as a whole identifier (case-insensitive)
/// or quoted.
fn names_column(text: &str, column: &str) -> bool {
    if text.contains(&format!("\"{column}\"")) {
        return true;
    }
    let hay = text.to_ascii_lowercase();
    let needle = column.to_ascii_lowercase();
    let ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    hay.match_indices(&needle).any(|(i, _)| {
        let before = hay[..i].chars().next_back();
        let after = hay[i + needle.len()..].chars().next();
        !before.is_some_and(ident) && !after.is_some_and(ident)
    })
}

/// Style and label SQL (every `sql` expression and rule `filter`) naming a
/// live column the mapping drops.
fn references(
    style: &serde_json::Value,
    mapping: &[RefreshColumnMapping],
) -> Vec<RefreshReference> {
    fn walk(
        value: &serde_json::Value,
        in_label: bool,
        dropped: &[&str],
        out: &mut Vec<RefreshReference>,
    ) {
        match value {
            serde_json::Value::Object(map) => {
                let in_label =
                    in_label || map.get("type").and_then(|t| t.as_str()) == Some("label");
                for (name, v) in map {
                    if let (true, Some(text)) = (name == "sql" || name == "filter", v.as_str()) {
                        for column in dropped {
                            if names_column(text, column) {
                                out.push(RefreshReference {
                                    column: (*column).to_string(),
                                    place: if in_label { "labels" } else { "style" }.into(),
                                    expression: text.to_string(),
                                });
                            }
                        }
                    } else {
                        walk(v, in_label, dropped, out);
                    }
                }
            }
            serde_json::Value::Array(items) => {
                for v in items {
                    walk(v, in_label, dropped, out);
                }
            }
            _ => {}
        }
    }
    let dropped: Vec<&str> = mapping
        .iter()
        .filter(|m| m.to.is_none())
        .map(|m| m.from.as_str())
        .collect();
    let mut out = Vec::new();
    if !dropped.is_empty() {
        walk(style, false, &dropped, &mut out);
    }
    out
}

pub(super) fn blockers_for_parts(
    schema: &RefreshSchema,
    references: &[RefreshReference],
    candidate_geometry: &str,
) -> Vec<RefreshBlocker> {
    let mut blockers = Vec::new();
    let mut missing: Vec<&str> = references.iter().map(|r| r.column.as_str()).collect();
    missing.sort_unstable();
    missing.dedup();
    if !missing.is_empty() {
        blockers.push(RefreshBlocker {
            code: "missing_columns".into(),
            reason: format!(
                "the new release has no {} column, which the layer's style or labels use; map it \
                 to a column of the new release",
                missing.join(", ")
            ),
        });
    }
    if Crs::parse_auth_string(&schema.crs_from) != Crs::parse_auth_string(&schema.crs_to) {
        blockers.push(RefreshBlocker {
            code: "crs_changed".into(),
            reason: format!(
                "the new release's geometry is in {}, the layer's in {}",
                schema.crs_to, schema.crs_from
            ),
        });
    }
    if candidate_geometry != schema.geometry_column {
        blockers.push(RefreshBlocker {
            code: "geometry_column_changed".into(),
            reason: format!(
                "the new release's geometry column is {candidate_geometry}, the layer's {}",
                schema.geometry_column
            ),
        });
    }
    blockers
}

/// The blockers of `staged` with `mapping` applied: the preview's, with
/// the chosen mapping's missing columns.
fn blockers_for(staged: &PreparedRefresh, mapping: &[RefreshColumnMapping]) -> Vec<RefreshBlocker> {
    let schema = RefreshSchema {
        mapping: mapping.to_vec(),
        ..staged.preview.schema.clone()
    };
    let refs = references(&staged.live.style, mapping);
    let candidate_geometry = staged
        .prepared
        .table()
        .map_or(staged.live.geometry_column.as_str(), |(_, g)| g);
    blockers_for_parts(&schema, &refs, candidate_geometry)
}

/// The proposed mapping with `choices` applied; refused when a choice
/// names no live or candidate column, changes type, or two live columns
/// would read one candidate column.
fn resolve_mapping(
    staged: &PreparedRefresh,
    choices: Option<&[RefreshMappingChoice]>,
) -> Result<Vec<RefreshColumnMapping>, SessionError> {
    let mut mapping = staged.preview.schema.mapping.clone();
    for choice in choices.unwrap_or_default() {
        let Some(entry) = mapping.iter_mut().find(|m| m.from == choice.from) else {
            return Err(problem(
                "/mapping",
                "range",
                format!("{} is not a column of the layer", choice.from),
            ));
        };
        let Some(to) = staged
            .candidate_columns
            .iter()
            .find(|c| c.name == choice.to)
        else {
            return Err(problem(
                "/mapping",
                "range",
                format!("{} is not a column of the new release", choice.to),
            ));
        };
        if to.data_type != entry.data_type_from {
            return Err(problem(
                "/mapping",
                "range",
                format!(
                    "{} is {}, {} is {}: a mapped column keeps its type",
                    choice.to, to.data_type, choice.from, entry.data_type_from
                ),
            ));
        }
        entry.to = Some(choice.to.clone());
        entry.data_type_to = Some(to.data_type.clone());
        entry.kind = if choice.to == choice.from {
            "same"
        } else {
            "renamed"
        }
        .into();
        entry.evidence = Some("chosen".into());
    }
    let mut used = BTreeSet::new();
    for m in &mapping {
        let Some(to) = &m.to else { continue };
        if !used.insert(to.as_str()) {
            return Err(problem(
                "/mapping",
                "ambiguous_mapping",
                format!("two columns of the layer would read the new release's {to}"),
            ));
        }
        if m.from != *to && staged.candidate_columns.iter().any(|c| c.name == m.from) {
            return Err(problem(
                "/mapping",
                "ambiguous_mapping",
                format!(
                    "the new release has a {} column of its own; it cannot also be read from {to}",
                    m.from
                ),
            ));
        }
    }
    Ok(mapping)
}

/// Merge in the candidate table: rename mapped columns back to the live
/// names, and with Keep my edits copy the live values and geometry of
/// every uniquely matched key. One transaction; never `CREATE TABLE AS`,
/// so rowids stay. The table's indexes are dropped first and made again
/// after, so an update keeps each row in place.
#[allow(clippy::too_many_arguments)]
fn merge(
    db: &Database,
    live: &Live,
    table: &str,
    candidate_columns: &[carto_data::ColumnInfo],
    mapping: &[RefreshColumnMapping],
    edits: EditPolicy,
    incoming: &SourceSnapshot,
    reviewed: Option<&[RefreshResolution]>,
) -> Result<(), SessionError> {
    let t = quote_ident(table);
    let baseline = quote_ident(&baseline::base(table, incoming));
    let indexes = rows(
        db,
        &format!(
            "SELECT index_name AS name, sql FROM duckdb_indexes() WHERE table_name = {} AND \
             database_name = current_database() AND sql IS NOT NULL ORDER BY index_name",
            literal(table)
        ),
    )?;
    let mut sql = String::new();
    for index in &indexes {
        sql.push_str(&format!(
            "DROP INDEX {};\n",
            quote_ident(index["name"].as_str().unwrap_or_default())
        ));
    }
    for m in mapping.iter().filter(|m| m.kind == "renamed") {
        if let Some(to) = &m.to {
            sql.push_str(&format!(
                "ALTER TABLE {t} RENAME COLUMN {a} TO {b};\nALTER TABLE {baseline} RENAME COLUMN {a} TO {b};\n",
                a=quote_ident(to),
                b=quote_ident(&m.from)
            ));
        }
    }
    if let Some(decisions) = reviewed {
        sql.push_str(&cells::merge_sql(live, table, mapping, decisions));
    } else if edits == EditPolicy::KeepMine {
        let key = &live.key.column;
        let k = format!("CAST({} AS VARCHAR)", quote_ident(key));
        let g = quote_ident(&live.geometry_column);
        let mut sets = vec![format!("{g} = l.{g}")];
        for m in mapping.iter().filter(|m| m.to.is_some() && m.from != *key) {
            let c = quote_ident(&m.from);
            let to_type = m
                .data_type_to
                .clone()
                .or_else(|| {
                    candidate_columns
                        .iter()
                        .find(|col| Some(&col.name) == m.to.as_ref())
                        .map(|col| col.data_type.clone())
                })
                .unwrap_or_default();
            sets.push(if m.kind == "type_changed" {
                format!("{c} = CAST(l.{c} AS {to_type})")
            } else {
                format!("{c} = l.{c}")
            });
        }
        sql.push_str(&format!(
            "UPDATE {t} SET {} FROM ({}) AS l WHERE CAST({t}.{kq} AS VARCHAR) = l.__carto_refresh_key AND \
             CAST({t}.{kq} AS VARCHAR) IN (SELECT {k} FROM {t} WHERE {kq} IS NOT NULL GROUP BY 1 \
             HAVING count(*) = 1);\n",
            sets.join(", "),
            unique_rows(&live.table, key),
            kq = quote_ident(key),
        ));
    }
    for index in &indexes {
        sql.push_str(&format!(
            "{};\n",
            index["sql"]
                .as_str()
                .unwrap_or_default()
                .trim()
                .trim_end_matches(';')
        ));
    }
    if sql.is_empty() {
        return Ok(());
    }
    db.alter_table(table, &sql)?;
    Ok(())
}

/// Live rowid → key for the rows that have label overrides.
fn override_keys(
    db: &Database,
    live: &Live,
) -> Result<BTreeMap<i64, Option<String>>, SessionError> {
    if live.label_overrides.is_empty() {
        return Ok(BTreeMap::new());
    }
    let ids: Vec<String> = live.label_overrides.keys().map(i64::to_string).collect();
    let found = rows(
        db,
        &format!(
            "SELECT rowid AS id, CAST({} AS VARCHAR) AS key FROM {} WHERE rowid IN ({})",
            quote_ident(&live.key.column),
            quote_ident(&live.table),
            ids.join(", ")
        ),
    )?;
    Ok(found
        .iter()
        .filter_map(|r| Some((r["id"].as_i64()?, r["key"].as_str().map(str::to_owned))))
        .collect())
}

fn lost_name(id: i64, key: Option<&Option<String>>) -> String {
    match key {
        Some(Some(key)) => key.clone(),
        _ => format!("rowid {id}"),
    }
}

/// The layer's overrides re-keyed to the merged table's rowids, and the
/// report of what was kept and lost.
fn remap_overrides(
    db: &Database,
    live: &Live,
    table: &str,
) -> Result<(BTreeMap<i64, LabelOverride>, RefreshLabelOverrides), SessionError> {
    let keys = override_keys(db, live)?;
    let wanted: BTreeSet<&str> = keys.values().flatten().map(String::as_str).collect();
    let mut new_ids: BTreeMap<String, i64> = BTreeMap::new();
    if !wanted.is_empty() {
        let k = format!("CAST({} AS VARCHAR)", quote_ident(&live.key.column));
        let list: Vec<String> = wanted.iter().map(|k| literal(k)).collect();
        let found = rows(
            db,
            &format!(
                "SELECT {k} AS key, rowid AS id FROM {} WHERE {k} IN ({}) QUALIFY count(*) OVER \
                 (PARTITION BY {k}) = 1",
                quote_ident(table),
                list.join(", ")
            ),
        )?;
        for r in &found {
            if let (Some(key), Some(id)) = (r["key"].as_str(), r["id"].as_i64()) {
                new_ids.insert(key.to_string(), id);
            }
        }
        // A key found more than once in the live table is ambiguous too.
        let live_dupes = rows(
            db,
            &format!(
                "SELECT {k} AS key FROM {} WHERE {k} IN ({}) GROUP BY 1 HAVING count(*) > 1",
                quote_ident(&live.table),
                list.join(", ")
            ),
        )?;
        for r in &live_dupes {
            if let Some(key) = r["key"].as_str() {
                new_ids.remove(key);
            }
        }
    }
    let mut overrides = BTreeMap::new();
    let mut report = RefreshLabelOverrides::default();
    for (id, label) in &live.label_overrides {
        let key = keys.get(id);
        match key.and_then(|k| k.as_ref()).and_then(|k| new_ids.get(k)) {
            Some(new_id) => {
                overrides.insert(*new_id, label.clone());
                report.kept += 1;
            }
            None => report.lost.push(lost_name(*id, key)),
        }
    }
    Ok((overrides, report))
}

/// What one override key names in the live table.
enum Named {
    /// Exactly one row, with this feature key.
    Key(String),
    /// Several rows.
    Several,
    /// No row, or one without a feature key.
    Nothing,
}

/// `values` as a SQL list of string literals.
fn literals<'a>(values: impl IntoIterator<Item = &'a String>) -> String {
    values
        .into_iter()
        .map(|v| literal(v))
        .collect::<Vec<_>>()
        .join(", ")
}

/// How the layer's overrides key rows of `table`: by `rowid`, or by the
/// value of a column (quoted), as text; `None` when `table` has no such
/// column. A rowid is compared as a number, never cast to text: DuckDB's
/// R-tree scan optimiser fails on a cast `rowid` filter.
enum KeyedBy {
    Rowid,
    Column(String),
}

fn keyed_by(
    db: &Database,
    table: &str,
    key_column: Option<&str>,
) -> Result<Option<KeyedBy>, SessionError> {
    Ok(match key_column {
        None => Some(KeyedBy::Rowid),
        Some(c) if db.describe(table)?.iter().any(|col| col.name == c) => {
            Some(KeyedBy::Column(quote_ident(c)))
        }
        Some(_) => None,
    })
}

/// The feature key each stored override key names in the live table. A
/// layer keyed by the feature key itself needs no query: the key is the
/// feature key, and its multiplicity is checked with the others.
fn override_feature_keys(
    db: &Database,
    live: &Live,
    keys: &BTreeSet<&String>,
) -> Result<BTreeMap<String, Named>, SessionError> {
    let column = live.feature_overrides.key_column.as_deref();
    if column == Some(live.key.column.as_str()) {
        return Ok(keys
            .iter()
            .map(|k| ((*k).clone(), Named::Key((*k).clone())))
            .collect());
    }
    let mut named: BTreeMap<String, Named> = keys
        .iter()
        .map(|k| ((*k).clone(), Named::Nothing))
        .collect();
    let Some(by) = keyed_by(db, &live.table, column)? else {
        return Ok(named);
    };
    if keys.is_empty() {
        return Ok(named);
    }
    let fk = format!("CAST({} AS VARCHAR)", quote_ident(&live.key.column));
    let t = quote_ident(&live.table);
    // Each row's stored key: the rowid's key as written (a rowid key is
    // an integer, perhaps written `007`), or the column's value.
    let mut by_key: BTreeMap<String, Vec<Option<String>>> = BTreeMap::new();
    match by {
        KeyedBy::Rowid => {
            let ids: BTreeMap<i64, &String> = keys
                .iter()
                .filter_map(|k| Some((k.parse::<i64>().ok()?, *k)))
                .collect();
            if !ids.is_empty() {
                let list: Vec<String> = ids.keys().map(i64::to_string).collect();
                let found = rows(
                    db,
                    &format!(
                        "SELECT rowid AS r, {fk} AS fk FROM {t} WHERE rowid IN ({})",
                        list.join(", ")
                    ),
                )?;
                for row in &found {
                    if let Some(k) = row["r"].as_i64().and_then(|r| ids.get(&r)) {
                        let fk = row["fk"].as_str().map(str::to_owned);
                        by_key.entry((*k).clone()).or_default().push(fk);
                    }
                }
            }
        }
        KeyedBy::Column(c) => {
            let found = rows(
                db,
                &format!(
                    "SELECT CAST({c} AS VARCHAR) AS k, {fk} AS fk FROM {t} WHERE CAST({c} AS \
                     VARCHAR) IN ({})",
                    literals(keys.iter().copied())
                ),
            )?;
            for row in &found {
                if let Some(k) = row["k"].as_str() {
                    let fk = row["fk"].as_str().map(str::to_owned);
                    by_key.entry(k.to_string()).or_default().push(fk);
                }
            }
        }
    }
    for (k, fks) in by_key {
        let n = match fks.as_slice() {
            [Some(fk)] => Named::Key(fk.clone()),
            [None] => Named::Nothing,
            _ => Named::Several,
        };
        named.insert(k, n);
    }
    Ok(named)
}

/// How often each of `keys` (feature keys) occurs in the live table and in
/// `table`.
fn multiplicities(
    db: &Database,
    live: &Live,
    table: &str,
    keys: &BTreeSet<&String>,
) -> Result<BTreeMap<String, (u64, u64)>, SessionError> {
    if keys.is_empty() {
        return Ok(BTreeMap::new());
    }
    let k = format!("CAST({} AS VARCHAR)", quote_ident(&live.key.column));
    let list = literals(keys.iter().copied());
    let count = |t: &str| {
        format!(
            "SELECT {k} AS key, count(*) AS n FROM {} WHERE {k} IN ({list}) GROUP BY 1",
            quote_ident(t)
        )
    };
    let found = rows(
        db,
        &format!(
            "WITH l AS ({}), c AS ({}) SELECT coalesce(l.key, c.key) AS key, coalesce(l.n, 0) AS \
             ln, coalesce(c.n, 0) AS cn FROM l FULL OUTER JOIN c ON l.key = c.key",
            count(&live.table),
            count(table)
        ),
    )?;
    Ok(found
        .iter()
        .filter_map(|r| {
            let key = r["key"].as_str()?.to_string();
            Some((key, (u64_of(&r["ln"]), u64_of(&r["cn"]))))
        })
        .collect())
}

/// The key each kept feature key has in `table`, as the layer's overrides
/// are keyed: the feature key itself, the row's `rowid`, or its value of
/// the layer's key column, which must then name that row only. A feature
/// key without one is missing from the map.
fn new_keys(
    db: &Database,
    live: &Live,
    table: &str,
    kept: &BTreeSet<&String>,
) -> Result<BTreeMap<String, Result<String, FeatureOverrideConflictReason>>, SessionError> {
    let column = live.feature_overrides.key_column.as_deref();
    if column == Some(live.key.column.as_str()) {
        return Ok(kept
            .iter()
            .map(|k| ((*k).clone(), Ok((*k).clone())))
            .collect());
    }
    let Some(by) = keyed_by(db, table, column)? else {
        return Ok(BTreeMap::new());
    };
    if kept.is_empty() {
        return Ok(BTreeMap::new());
    }
    let fk = format!("CAST({} AS VARCHAR)", quote_ident(&live.key.column));
    let t = quote_ident(table);
    let list = literals(kept.iter().copied());
    let sql = match by {
        // A rowid names its row only.
        KeyedBy::Rowid => format!(
            "SELECT {fk} AS fk, CAST(rowid AS BIGINT) AS r, 1 AS n FROM {t} WHERE {fk} IN ({list})"
        ),
        KeyedBy::Column(c) => format!(
            "SELECT fk, k, n FROM (SELECT {fk} AS fk, CAST({c} AS VARCHAR) AS k, count(*) OVER \
             (PARTITION BY {c}) AS n FROM {t} WHERE {c} IS NOT NULL) WHERE fk IN ({list})"
        ),
    };
    let mut out = BTreeMap::new();
    for row in &rows(db, &sql)? {
        let key = row["k"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| row["r"].as_i64().map(|r| r.to_string()));
        let (Some(fk), Some(k)) = (row["fk"].as_str(), key) else {
            continue;
        };
        let next = if u64_of(&row["n"]) == 1 {
            Ok(k)
        } else {
            Err(FeatureOverrideConflictReason::Ambiguous)
        };
        out.insert(fk.to_string(), next);
    }
    Ok(out)
}

/// Classify the layer's active feature overrides against `table` (the
/// candidate for the preview, the merged table for the apply): kept when
/// the key names one feature before and after, ambiguous when it names
/// several on either side, orphaned otherwise.
fn carry_overrides(
    db: &Database,
    live: &Live,
    table: &str,
    geometry_column: &str,
    crs: &Crs,
) -> Result<RefreshFeatureOverrides, SessionError> {
    let o = &live.feature_overrides;
    let mut report = RefreshFeatureOverrides {
        previously_held: o.conflicts.clone(),
        ..Default::default()
    };
    let keys: BTreeSet<&String> = o
        .active()
        .map(|(_, k, _)| k)
        .chain(
            o.conflicts
                .iter()
                .filter(|c| c.reason == FeatureOverrideConflictReason::GeometryChanged)
                .map(|c| &c.key),
        )
        .collect();
    if keys.is_empty() {
        return Ok(report);
    }
    let named = override_feature_keys(db, live, &keys)?;
    let feature_keys: BTreeSet<&String> = named
        .values()
        .filter_map(|n| match n {
            Named::Key(fk) => Some(fk),
            _ => None,
        })
        .collect();
    let counts = multiplicities(db, live, table, &feature_keys)?;
    let kept_keys: BTreeSet<&String> = feature_keys
        .iter()
        .copied()
        .filter(|fk| counts.get(*fk) == Some(&(1, 1)))
        .collect();
    let next = new_keys(db, live, table, &kept_keys)?;
    // Hash only uniquely matched features that have manual paths. The table
    // can be the candidate or the result of the selected merge policy.
    let path_keys: BTreeSet<&String> = o
        .active()
        .filter(|(_, _, v)| v.geometry.is_some())
        .filter_map(|(_, k, _)| match named.get(k) {
            Some(Named::Key(fk)) if kept_keys.contains(fk) => Some(fk),
            _ => None,
        })
        .collect();
    let mut source_hashes = BTreeMap::new();
    if !path_keys.is_empty() {
        let k = format!("CAST({} AS VARCHAR)", quote_ident(&live.key.column));
        let sql = format!(
            "SELECT {k} AS k, {} AS digest FROM {} WHERE {k} IN ({})",
            carto_data::style_query::editable_geometry_hash(&quote_ident(geometry_column)),
            quote_ident(table),
            literals(path_keys.iter().copied())
        );
        for row in rows(db, &sql)? {
            if let (Some(k), Some(d)) = (row["k"].as_str(), row["digest"].as_str()) {
                source_hashes.insert(k.to_owned(), d.to_owned());
            }
        }
    }
    let classify = |key: &String| match named.get(key) {
        Some(Named::Key(fk)) => match counts.get(fk) {
            Some((1, 1)) => match next.get(fk) {
                Some(Ok(new)) => Ok(new.clone()),
                Some(Err(reason)) => Err(*reason),
                None => Err(FeatureOverrideConflictReason::Orphaned),
            },
            Some((l, c)) if *l > 1 || *c > 1 => Err(FeatureOverrideConflictReason::Ambiguous),
            _ => Err(FeatureOverrideConflictReason::Orphaned),
        },
        Some(Named::Several) => Err(FeatureOverrideConflictReason::Ambiguous),
        _ => Err(FeatureOverrideConflictReason::Orphaned),
    };
    for held in &mut report.previously_held {
        if held.reason == FeatureOverrideConflictReason::GeometryChanged {
            match classify(&held.key) {
                Ok(key) => held.key = key,
                Err(reason) => held.reason = reason,
            }
        }
    }
    let mut held_targets = std::collections::HashSet::new();
    for held in &report.previously_held {
        if !held_targets.insert((held.scope, &held.key)) {
            return Err(problem(
                "/layer_id",
                "conflict",
                format!(
                    "Two held edits would share {} key {} after refresh. Resolve a held edit before refreshing.",
                    held.scope.name(),
                    held.key
                ),
            ));
        }
    }
    for (scope, key, feature_override) in o.active() {
        let class = classify(key);
        let mut entry = RefreshFeatureOverride {
            layer_id: live.layer_id.to_string(),
            scope: scope.name(),
            frame_id: match scope {
                FeatureScope::Layer => None,
                FeatureScope::Frame(id) => Some(id.to_string()),
            },
            key: key.clone(),
            new_key: None,
            feature_override: feature_override.clone(),
        };
        match class {
            Ok(new) => {
                entry.new_key = (new != *key).then_some(new);
                if let Some(path) = &feature_override.geometry {
                    let observed = match named.get(key) {
                        Some(Named::Key(fk)) => source_hashes.get(fk),
                        _ => None,
                    };
                    if crs != &path.crs || observed != Some(&path.base_hash) {
                        let mut held = entry.clone();
                        held.feature_override = FeatureOverride {
                            geometry: entry.feature_override.geometry.take(),
                            ..Default::default()
                        };
                        report.geometry_changed.push(held);
                    }
                }
                if !entry.feature_override.is_empty() {
                    report.kept.push(entry);
                }
            }
            Err(FeatureOverrideConflictReason::Orphaned) => report.orphaned.push(entry),
            Err(FeatureOverrideConflictReason::Ambiguous) => report.ambiguous.push(entry),
            Err(FeatureOverrideConflictReason::GeometryChanged) => {
                report.geometry_changed.push(entry)
            }
        }
    }
    Ok(report)
}

/// The layer's feature overrides after the refresh: the kept ones under
/// their new keys, the others held back as conflicts after those already
/// held; `None` when the layer has none.
fn next_overrides(
    live: &Live,
    report: &RefreshFeatureOverrides,
) -> Result<Option<FeatureOverrides>, SessionError> {
    let o = &live.feature_overrides;
    if o.is_empty() {
        return Ok(None);
    }
    let mut next = FeatureOverrides {
        key_column: o.key_column.clone(),
        conflicts: report.previously_held.clone(),
        ..FeatureOverrides::default()
    };
    let scope_of = |e: &RefreshFeatureOverride| e.scope.parse::<FeatureScope>().ok();
    for e in &report.kept {
        if let Some(scope) = scope_of(e) {
            let key = e.new_key.as_deref().unwrap_or(&e.key);
            next.set(scope, key, Some(e.feature_override.clone()));
        }
    }
    let held = [
        (&report.orphaned, FeatureOverrideConflictReason::Orphaned),
        (&report.ambiguous, FeatureOverrideConflictReason::Ambiguous),
        (
            &report.geometry_changed,
            FeatureOverrideConflictReason::GeometryChanged,
        ),
    ];
    for (entries, reason) in held {
        for e in entries {
            if let Some(scope) = scope_of(e) {
                let key = e.new_key.as_ref().unwrap_or(&e.key);
                let mut held = FeatureOverrideConflict {
                    scope,
                    key: key.clone(),
                    reason,
                    from_release: live.snapshot.release.id.clone(),
                    feature_override: e.feature_override.clone(),
                    kept: false,
                };
                if let Some(previous) = next.conflict(scope, key)
                    && let Some(path) = &previous.feature_override.geometry
                {
                    // A second refresh can hold the remaining appearance after
                    // the path was already held. Never discard its accepted
                    // nodes or silently overwrite a distinct held path.
                    let same_feature = o.conflict(scope, &e.key).is_some_and(|old| {
                        old.reason == FeatureOverrideConflictReason::GeometryChanged
                            && old.feature_override.geometry.as_ref() == Some(path)
                    });
                    if !same_feature
                        || held
                            .feature_override
                            .geometry
                            .as_ref()
                            .is_some_and(|g| g != path)
                    {
                        return Err(problem(
                            "/layer_id",
                            "conflict",
                            format!(
                                "Resolve the previously held path at {} key {key} before refreshing.",
                                scope.name()
                            ),
                        ));
                    }
                    held.feature_override.geometry = Some(path.clone());
                    held.from_release = previous.from_release.clone();
                }
                next.push_conflict(held);
            }
        }
    }
    Ok(Some(next))
}
