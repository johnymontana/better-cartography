//! Freeze a frame's live layers into editable page artwork (#905).
//!
//! A preview is a receipt, not an object tree supplied by the caller.
//! CLI apply rebuilds from durable sources and compares the receipt (including
//! a hash of the complete converted tree and embedded image digests). A
//! native sheet holds the reviewed tree until apply and rechecks its source.
//! Dropping a preview cancels it. A caller can also stop preparation or
//! conversion in flight. Nothing is published before the final command.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, atomic::AtomicBool};

use carto_core::art::{ArtId, ArtKind, ArtNode, PageId, frame, group};
use carto_core::assets::Assets;
use carto_core::command::{Command, FreezeArt};
use carto_core::{DocumentId, Layer, LayerId, LayerKind, RasterSource, VectorSource};
use carto_render::export_admission::ExportSceneAdmission;
use carto_render::page::frame::{frame_turn, frame_viewport, page_rotation_deg};
use carto_render::scene::{SceneTurn, build_export_scene};
use carto_terrain::TerrainReadControl;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{Session, SessionError, ValidationProblem, art::attribution::Collected};

mod convert;
#[cfg(test)]
mod tests;

const BUDGET: u64 = 256 << 20;
const MAX_LAYERS: usize = 128;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FreezeRequest {
    /// Leaf layers, by id. Their order in the map determines paint order.
    pub layers: Vec<LayerId>,
    pub frame: ArtId,
    /// Keep crossing geometry editable under a rectangular clipping path.
    pub clip: bool,
    /// Hide the originals in this frame only, on the same undo step.
    #[serde(default)]
    pub hide_original: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FreezeReport {
    pub request: FreezeRequest,
    pub document_id: DocumentId,
    pub revision: u64,
    pub page: PageId,
    pub crs: String,
    pub scale_denominator: f64,
    pub extent: [f64; 4],
    pub rotation_deg: f64,
    /// Distinct source features with at least one included mark or label.
    pub feature_count: u64,
    /// Table rows outside the frame, filtered or without a drawable mark.
    pub excluded_features: u64,
    /// Included features with mark bounds crossing the clip.
    pub clipped_features: u64,
    pub paths: u64,
    pub labels: u64,
    pub images: u64,
    pub losses: Vec<String>,
    /// Missing inputs or unsupported rendering operations block apply.
    pub unavailable: Vec<String>,
    /// SHA-256 of the reviewed document, selection, report and conversion.
    pub snapshot: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FreezeResult {
    pub group: ArtId,
    pub report: FreezeReport,
}

#[derive(schemars::JsonSchema)]
#[allow(dead_code)]
struct FreezeSchemas {
    request: FreezeRequest,
    report: FreezeReport,
    result: FreezeResult,
}

pub(crate) fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<FreezeSchemas>();
    let mut s = serde_json::to_string_pretty(&schema).expect("a schema serializes");
    s.push('\n');
    s
}

fn refuse(path: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: "invalid".into(),
        message: message.into(),
    }])
}

fn failure(e: impl std::fmt::Display) -> SessionError {
    SessionError::Other(format!("freezing artwork: {e}"))
}

/// A disconnected native preparation. The database capture owns its
/// private connection. Conversion never borrows the live Session.
pub struct FreezeCapture {
    project: carto_core::Project,
    scene: carto_render::scene::SceneOptions,
    database: Option<carto_data::DatabaseReadCapture>,
    credits: HashMap<LayerId, Vec<String>>,
    request: FreezeRequest,
    source: Source,
}

struct Source {
    incarnation: String,
    data_revision: u64,
    database_id: Option<u64>,
    assets: Assets,
}

/// One prepared tree. Only a Session holding its original source can publish it.
pub struct PreparedFreeze {
    source: Source,
    command: FreezeArt,
    assets: Assets,
    report: FreezeReport,
    admission: Arc<ExportSceneAdmission>,
}

impl PreparedFreeze {
    pub fn report(&self) -> &FreezeReport {
        &self.report
    }
}

// Preserve ancestor opacity, effects, scale gates, label overrides and
// stacking order. Never request generalized copies, even at a small scale.
fn select(layers: &mut Vec<Layer>, ids: &HashSet<LayerId>) {
    layers.retain_mut(|layer| match &mut layer.kind {
        LayerKind::Group { children } => {
            select(children, ids);
            !children.is_empty()
        }
        LayerKind::Vector { style, .. } => {
            style.generalize = false;
            ids.contains(&layer.id)
        }
        _ => ids.contains(&layer.id),
    });
}

impl Session {
    /// Prepare a reviewable preview. The source, package and history stay unchanged.
    pub fn freeze_prepare(&self, request: FreezeRequest) -> Result<FreezeReport, SessionError> {
        self.freeze_prepare_with_cancel(request, Arc::default())
    }

    pub fn freeze_prepare_with_cancel(
        &self,
        request: FreezeRequest,
        cancel: Arc<AtomicBool>,
    ) -> Result<FreezeReport, SessionError> {
        Ok(self.stage_freeze(request, cancel)?.report)
    }

    pub fn freeze_apply(&mut self, receipt: &FreezeReport) -> Result<FreezeResult, SessionError> {
        self.freeze_apply_with_cancel(receipt, Arc::default())
    }

    pub fn freeze_apply_with_cancel(
        &mut self,
        receipt: &FreezeReport,
        cancel: Arc<AtomicBool>,
    ) -> Result<FreezeResult, SessionError> {
        let stale = || refuse("/report", "stale freeze preview; prepare again");
        if receipt.document_id != self.project.document_id
            || receipt.revision != self.project.revision
        {
            return Err(stale());
        }
        let prepared = self.stage_freeze(receipt.request.clone(), cancel)?;
        if prepared.report() != receipt {
            return Err(stale());
        }
        self.insert_freeze(prepared)
    }

    /// Publish a reviewed native result without rerendering on the caller's thread.
    pub fn insert_freeze(
        &mut self,
        prepared: PreparedFreeze,
    ) -> Result<FreezeResult, SessionError> {
        let PreparedFreeze {
            source,
            command,
            report,
            assets,
            admission,
        } = prepared;
        self.check_page_snapshot(&source.incarnation, report.revision)?;
        if self.project.document_id != report.document_id
            || self.data_revision != source.data_revision
            || self.database().map(|db| db.id()) != source.database_id
            || self.assets != source.assets
        {
            return Err(refuse(
                "/report",
                "The map changed. Review the updated snapshot before applying.",
            ));
        }
        if !report.unavailable.is_empty() {
            return Err(refuse("/report", report.unavailable.join("\n")));
        }
        let id = command.group.id;
        admission.check().map_err(failure)?;
        self.execute_art_command(Box::new(command))?;
        // The command now owns all references. Unreferenced bytes survive
        // only as redo leases and Assets::for_package filters them on save.
        self.assets = assets;
        Ok(FreezeResult { group: id, report })
    }

    fn stage_freeze(
        &self,
        request: FreezeRequest,
        cancel: Arc<AtomicBool>,
    ) -> Result<PreparedFreeze, SessionError> {
        self.capture_freeze(request)?.prepare(cancel)
    }

    /// Clone the model and a private database handle while the document is
    /// current. Reading, placement, conversion and size checks happen later.
    pub fn capture_freeze(&self, request: FreezeRequest) -> Result<FreezeCapture, SessionError> {
        if !(1..=MAX_LAYERS).contains(&request.layers.len()) {
            return Err(refuse("/layers", "choose from 1 to 128 distinct layers"));
        }
        self.check_art_unlocked(request.frame)?;
        let mut credits = HashMap::new();
        for id in &request.layers {
            let layer = self
                .project
                .layer(*id)
                .ok_or_else(|| refuse("/layers", format!("no layer {id}")))?;
            let mut captured = Collected::default();
            self.collect_layer(layer, &mut captured);
            credits.insert(*id, captured.credits);
        }
        let database = self
            .database()
            .map(|db| db.capture_read_snapshot())
            .transpose()?;
        Ok(FreezeCapture {
            project: self.project.clone(),
            scene: self.export_scene_options(),
            source: Source {
                incarnation: self.agent_document_control().incarnation_id().to_string(),
                data_revision: self.data_revision,
                database_id: database.as_ref().map(|d| d.id()),
                assets: self.assets.clone(),
            },
            database,
            credits,
            request,
        })
    }
}

impl FreezeCapture {
    pub fn prepare(self, cancel: Arc<AtomicBool>) -> Result<PreparedFreeze, SessionError> {
        let control = TerrainReadControl::with_cancellation(BUDGET, cancel).map_err(failure)?;
        let admission = Arc::new(ExportSceneAdmission::new(control.clone(), BUDGET * 3 / 4));
        admission.check().map_err(failure)?;
        let request = self.request;
        let frame_id = request.frame;
        let node = self
            .project
            .art(frame_id)
            .ok_or_else(|| refuse("/frame", "no such map frame"))?;
        let ArtKind::Frame { view, w, h, .. } = &node.kind else {
            return Err(refuse("/frame", "choose a map frame"));
        };
        let (w, h) = (*w, *h);
        let (page, _) = self.project.locate_art(frame_id).expect("located frame");
        let world = self
            .project
            .world_transform(frame_id)
            .expect("located frame");
        // A detached map, without unrelated pages or their artwork.
        let mut project = carto_core::Project::new("Freeze");
        project.layers = self.project.layers.clone();
        project.crs = view.crs.as_ref().unwrap_or(&self.project.crs).clone();
        carto_core::art::frame_overrides::apply_overrides(&mut project, &view.overrides);
        let mut project =
            carto_core::feature_override::for_frame(std::borrow::Cow::Owned(project), frame_id)
                .into_owned();
        let crs = project.crs.to_auth_string();
        let degrees = carto_data::geographic_degrees_per_unit(&crs);
        let vp = frame_viewport(view, w, h, degrees);
        let scale = vp.scale_denominator(degrees);
        let mut report = FreezeReport {
            request,
            document_id: self.project.document_id,
            revision: self.project.revision,
            page,
            crs,
            scale_denominator: scale,
            extent: frame::extent(view, w, h, degrees),
            rotation_deg: view.rotation_deg,
            feature_count: 0,
            excluded_features: 0,
            clipped_features: 0,
            paths: 0,
            labels: 0,
            images: 0,
            snapshot: String::new(),
            losses: vec![
                "Geometry and labels become editable artwork in page points. Feature attributes and live styles stay with the original.".into(),
                "Labels are placed among the selected layers. Map view changes and source refreshes leave the copy unchanged.".into(),
            ],
            unavailable: Vec::new(),
        };
        // Counts, geometry, overrides and label SQL share one read snapshot.
        // Constrain DuckDB result rows separately from expanded artwork.
        let mut snapshot = self
            .database
            .map(|db| db.prepare_cancellable(&control, "freeze"))
            .transpose()
            .map_err(failure)?;
        if let Some(s) = &mut snapshot {
            s.set_export_row_limit(control.clone(), BUDGET / 4);
        }
        let db = snapshot.as_ref().map(|s| s.database());
        let mut rows = 0;
        let mut ids = HashSet::new();
        for id in &report.request.layers {
            admission.check().map_err(failure)?;
            let layer = project
                .layer(*id)
                .ok_or_else(|| refuse("/layers", format!("no layer {id}")))?;
            if ids.contains(id) {
                return Err(refuse("/layers", format!("layer {id} is repeated")));
            }
            match &layer.kind {
                LayerKind::Vector {
                    source: VectorSource::Table { table, .. },
                    ..
                } => {
                    let db =
                        db.ok_or_else(|| refuse("/layers", "open the project database first"))?;
                    rows += db.row_count(table).map_err(failure)? as u64;
                }
                // Only engine-written, GTiff-only managed files are local-safe.
                // A generic GDAL file could name remote dependencies.
                LayerKind::Raster {
                    source:
                        RasterSource::File {
                            managed: Some(_), ..
                        },
                    ..
                } => {}
                _ => {
                    report.unavailable.push(format!(
                        "“{}” needs an imported vector table or a managed raster snapshot",
                        layer.name
                    ));
                    continue;
                }
            }
            if project
                .lineage(*id)
                .iter()
                .any(|l| !l.visible || !l.shows_at_scale(scale))
            {
                report.unavailable.push(format!(
                    "“{}” is hidden or outside the frame's scale range",
                    layer.name
                ));
                continue;
            }
            ids.insert(*id);
        }
        select(&mut project.layers, &ids);
        let mut options = self.scene;
        options.offline = true;
        let view_deg = frame::turn_deg(view);
        let page_deg = page_rotation_deg(&world);
        if view_deg != 0.0 || page_deg != 0.0 {
            options.turn = Some(SceneTurn {
                transform: frame_turn(view, w, h, &vp),
                box_pt: [w, h],
                view_deg,
                page_deg,
            });
        }
        let dl =
            build_export_scene(db, &project, &vp, options, admission.clone()).map_err(failure)?;
        if let Some(snapshot) = snapshot {
            snapshot.validate().map_err(failure)?;
        }
        for warning in dl.warnings {
            if warning.contains("labels found no room") {
                report.losses.push(warning);
            } else {
                report.unavailable.push(warning);
            }
        }
        let mut assets = self.source.assets.clone();
        // Reproducible ids let an independent CLI process verify the reviewed
        // tree. Project revision distinguishes subsequent freezes.
        let mut hash = Sha256::new();
        serde_json::to_writer(&mut hash, &(&report, node, world, &project.layers))
            .map_err(failure)?;
        let seed = hash.clone().finalize();
        let mut group = convert::convert(
            dl.root,
            &project,
            node,
            [w, h],
            &mut report,
            &mut assets,
            &admission,
            self.credits,
            &seed,
        )?;
        report.excluded_features = rows.saturating_sub(report.feature_count);
        if report.labels + report.paths + report.images == 0 {
            report
                .unavailable
                .push("No marks at the selected extent and scale".into());
        }
        let existing = &self.project.page(page).expect("located frame").items;
        if group::count(existing) + group::count(std::slice::from_ref(&group))
            > carto_core::art::MAX_ITEMS_PER_PAGE
        {
            return Err(refuse(
                "/frame",
                "the artwork would exceed the page's node limit",
            ));
        }
        admission.check().map_err(failure)?;
        serde_json::to_writer(&mut hash, &(&report, &group)).map_err(failure)?;
        report.snapshot = format!("{:x}", hash.finalize());
        convert::stamp(&mut group, &report.snapshot);
        let hide = if report.request.hide_original {
            report.request.layers.clone()
        } else {
            Vec::new()
        };
        let mut command = FreezeArt::new(report.request.frame, group, hide);
        if report.unavailable.is_empty() {
            // Exercise the real destination (including nested group transforms,
            // visibility overrides and metadata growth) before offering Apply.
            let mut candidate = self.project;
            command.apply(&mut candidate)?;
            crate::art::image_links::check_package_images(&candidate, &assets)?;
            if !crate::package_io::fits_after_import(candidate)? {
                return Err(refuse(
                    "/layers",
                    "This snapshot would exceed the 32 MiB project metadata limit. Select fewer layers or a smaller extent.",
                ));
            }
        }
        admission.check().map_err(failure)?;
        Ok(PreparedFreeze {
            source: self.source,
            command,
            report,
            assets,
            admission,
        })
    }
}
