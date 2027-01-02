//! Typed native adapters for shared terrain authoring. Heavy source/package I/O
//! runs outside Engine::with; only capture and final command commit take its lock.
use std::sync::{Arc, Mutex};

use crate::{Engine, EngineError};
use carto_session::terrain as core;
mod editor;
mod pipeline;
pub use editor::*;
mod render;
pub use pipeline::*;
pub use render::*;
#[cfg(test)]
mod tests;

fn failed(error: impl std::fmt::Display) -> EngineError {
    EngineError::Failed(error.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TerrainUnitSpec {
    Metres,
    InternationalFeet,
    UsSurveyFeet,
    Unknown,
}
impl From<core::VerticalUnit> for TerrainUnitSpec {
    fn from(unit: core::VerticalUnit) -> Self {
        match unit {
            core::VerticalUnit::Metres => Self::Metres,
            core::VerticalUnit::InternationalFeet => Self::InternationalFeet,
            core::VerticalUnit::UsSurveyFeet => Self::UsSurveyFeet,
            core::VerticalUnit::Unknown => Self::Unknown,
        }
    }
}
impl From<TerrainUnitSpec> for core::VerticalUnit {
    fn from(unit: TerrainUnitSpec) -> Self {
        match unit {
            TerrainUnitSpec::Metres => Self::Metres,
            TerrainUnitSpec::InternationalFeet => Self::InternationalFeet,
            TerrainUnitSpec::UsSurveyFeet => Self::UsSurveyFeet,
            TerrainUnitSpec::Unknown => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum TerrainSourceLocationSpec {
    LinkedFile {
        path: String,
    },
    Https {
        url: String,
    },
    Terrarium {
        template: String,
        zoom: u8,
        min_x: u32,
        min_y: u32,
        max_x: u32,
        max_y: u32,
        tile_size: u32,
    },
    MapboxTerrainRgb {
        template: String,
        zoom: u8,
        min_x: u32,
        min_y: u32,
        max_x: u32,
        max_y: u32,
        tile_size: u32,
    },
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainSourceSpec {
    pub location: TerrainSourceLocationSpec,
    pub band: u32,
    pub assume_horizontal_crs: Option<String>,
    pub assume_vertical_unit: Option<TerrainUnitSpec>,
    pub attribution: String,
}
impl TerrainSourceSpec {
    pub(crate) fn into_request(self) -> core::TerrainSourceRequest {
        let mut selection = None;
        let location = match self.location {
            TerrainSourceLocationSpec::LinkedFile { path } => {
                core::TerrainLocation::LinkedFile { path }
            }
            TerrainSourceLocationSpec::Https { url } => core::TerrainLocation::Https { url },
            TerrainSourceLocationSpec::Terrarium {
                template,
                zoom,
                min_x,
                min_y,
                max_x,
                max_y,
                tile_size,
            } => {
                selection = Some(core::TerrainTileSelection {
                    zoom,
                    min_x,
                    min_y,
                    max_x,
                    max_y,
                });
                core::TerrainLocation::TerrainTiles {
                    template,
                    encoding: core::TerrainEncoding::Terrarium,
                    min_zoom: zoom,
                    max_zoom: zoom,
                    tile_size,
                }
            }
            TerrainSourceLocationSpec::MapboxTerrainRgb {
                template,
                zoom,
                min_x,
                min_y,
                max_x,
                max_y,
                tile_size,
            } => {
                selection = Some(core::TerrainTileSelection {
                    zoom,
                    min_x,
                    min_y,
                    max_x,
                    max_y,
                });
                core::TerrainLocation::TerrainTiles {
                    template,
                    encoding: core::TerrainEncoding::MapboxTerrainRgb,
                    min_zoom: zoom,
                    max_zoom: zoom,
                    tile_size,
                }
            }
        };
        core::TerrainSourceRequest {
            location,
            band: self.band,
            horizontal_crs: self
                .assume_horizontal_crs
                .as_deref()
                .map(core::Crs::parse_auth_string),
            vertical_unit: self.assume_vertical_unit.map(Into::into),
            provenance: core::TerrainProvenance {
                attribution: self.attribution,
                ..Default::default()
            },
            expected_revision: None,
            tile_selection: selection,
        }
    }
}

/// One operation's cancellation can be triggered without acquiring Engine's
/// session mutex, including while a native HTTP/header read is in progress.
#[derive(uniffi::Object)]
pub struct TerrainOperationControl {
    pub(crate) control: core::TerrainReadControl,
}
#[uniffi::export]
impl TerrainOperationControl {
    /// Each proof read can be cancelled without cancelling a sibling, but
    /// retained images in all windows share the process preview budget.
    #[uniffi::constructor]
    pub fn for_print_preview() -> Result<Arc<Self>, EngineError> {
        let preview = carto_session::map_export::MapExportControl::preview()?;
        Ok(Arc::new(Self {
            control: preview.terrain().clone(),
        }))
    }

    #[uniffi::constructor]
    pub fn for_terrain_proof() -> Result<Arc<Self>, EngineError> {
        Ok(Arc::new(Self {
            control: core::TerrainReadControl::new(
                carto_session::terrain_proof::PROOF_MEMORY_BYTES,
            )
            .map_err(failed)?,
        }))
    }

    /// Material encoding retains the native mesh, textures and optional
    /// ribbons together. Keep the ordinary terrain budget unchanged.
    #[uniffi::constructor]
    pub fn for_scene_material() -> Result<Arc<Self>, EngineError> {
        Ok(Arc::new(Self {
            control: core::TerrainReadControl::new(256 * 1024 * 1024).map_err(failed)?,
        }))
    }

    #[uniffi::constructor]
    pub fn new() -> Result<Arc<Self>, EngineError> {
        Ok(Arc::new(Self {
            control: core::TerrainReadControl::new(128 * 1024 * 1024).map_err(failed)?,
        }))
    }
    pub fn cancel(&self) {
        self.control.cancel();
    }
    pub fn is_cancelled(&self) -> bool {
        self.control.check_cancelled().is_err()
    }
    pub fn peak_bytes(&self) -> u64 {
        self.control.peak_bytes()
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainSourceInfoSpec {
    pub driver: String,
    pub width: Option<u64>,
    pub height: Option<u64>,
    pub band: u32,
    pub horizontal_crs: Option<String>,
    pub vertical_unit: TerrainUnitSpec,
    pub raw_unit: String,
    pub scale: f64,
    pub offset: f64,
    pub nodata: String,
    pub minimum_metres: Option<f64>,
    pub maximum_metres: Option<f64>,
    pub sampled_positions: u64,
    pub warnings: Vec<String>,
}
impl From<core::TerrainSourceInfo> for TerrainSourceInfoSpec {
    fn from(info: core::TerrainSourceInfo) -> Self {
        Self {
            driver: info.driver,
            width: info.source.size.map(|size| size[0]),
            height: info.source.size.map(|size| size[1]),
            band: info.source.band.band,
            horizontal_crs: info
                .source
                .horizontal_crs
                .as_ref()
                .map(core::Crs::to_auth_string),
            vertical_unit: info.source.band.vertical_unit.into(),
            raw_unit: info.raw_unit,
            scale: info.source.band.scale,
            offset: info.source.band.offset,
            nodata: format!("{:?}", info.source.band.nodata),
            minimum_metres: info
                .statistics
                .as_ref()
                .and_then(|stats| stats.minimum_metres),
            maximum_metres: info
                .statistics
                .as_ref()
                .and_then(|stats| stats.maximum_metres),
            sampled_positions: info.statistics.map_or(0, |stats| stats.sampled_positions),
            warnings: info.warnings,
        }
    }
}

#[uniffi::export]
impl Engine {
    /// Call on a worker. No session capture/lock is needed for read-only source
    /// inspection; explicit assumptions and statistics come from the engine.
    pub fn inspect_terrain_source(
        &self,
        source: TerrainSourceSpec,
        control: Arc<TerrainOperationControl>,
    ) -> Result<TerrainSourceInfoSpec, EngineError> {
        core::inspect_elevation_source(
            &source.into_request(),
            &core::TerrainResolver::default(),
            core::StatsMode::default(),
            &control.control,
        )
        .map(Into::into)
        .map_err(failed)
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainImportOptions {
    pub sources: Vec<TerrainSourceSpec>,
    pub copy_into_map: bool,
    pub processing_crs: String,
    pub resolution_m: f64,
    pub map_scale_denominator: f64,
    pub parent_id: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainSummarySpec {
    pub processing_crs: Option<String>,
    pub resolution_m: Option<f64>,
    pub width: Option<u64>,
    pub height: Option<u64>,
    pub map_scale_denominator: Option<f64>,
    pub source_count: u32,
    pub source_details: Vec<String>,
    pub managed_bytes: Option<u64>,
    pub node_count: u32,
    pub diagnostics: Vec<String>,
}
impl TerrainSummarySpec {
    pub(crate) fn from_document(
        document: &core::TerrainDocument,
        mut diagnostics: Vec<String>,
    ) -> Self {
        let grid = document
            .processing
            .as_ref()
            .map(|processing| &processing.grid);
        let managed_bytes = document
            .managed_files
            .iter()
            .try_fold(0_u64, |sum, file| sum.checked_add(file.bytes));
        if managed_bytes.is_none() {
            diagnostics.push("Managed terrain inventory size exceeds the supported range".into());
        }
        Self {
            processing_crs: grid.map(|grid| grid.crs.to_auth_string()),
            resolution_m: grid.map(|grid| grid.resolution_m),
            width: grid.map(|grid| grid.width),
            height: grid.map(|grid| grid.height),
            map_scale_denominator: document.map_scale_denominator,
            source_count: document.sources.len() as u32,
            source_details: core::terrain_source_details(document),
            managed_bytes,
            node_count: document.pipeline.nodes.len() as u32,
            diagnostics,
        }
    }
}

#[derive(uniffi::Object)]
pub struct TerrainImportOperation {
    snapshot: Mutex<Option<core::TerrainImportSnapshot>>,
    job_id: String,
}
#[uniffi::export]
impl TerrainImportOperation {
    /// The import's job in `Engine.job_list` (#497): queued until
    /// `prepare`, ended by `Engine.commit_prepared_terrain`.
    pub fn job_id(&self) -> String {
        self.job_id.clone()
    }
    /// Single-use preparation. This never holds the document engine mutex.
    pub fn prepare(&self) -> Result<Arc<PreparedTerrainImport>, EngineError> {
        let snapshot = self
            .snapshot
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Terrain preparation was already started"))?;
        let prepared = snapshot.prepare()?;
        let summary =
            TerrainSummarySpec::from_document(prepared.document(), prepared.warnings().to_vec());
        Ok(Arc::new(PreparedTerrainImport {
            prepared: Mutex::new(Some(prepared)),
            summary,
        }))
    }
}

#[derive(uniffi::Object)]
pub struct PreparedTerrainImport {
    prepared: Mutex<Option<core::PreparedTerrainImport>>,
    summary: TerrainSummarySpec,
}
#[uniffi::export]
impl PreparedTerrainImport {
    pub fn summary(&self) -> TerrainSummarySpec {
        self.summary.clone()
    }
}

#[uniffi::export]
impl Engine {
    /// Short capture before dispatching `.prepare()` to a worker.
    pub fn begin_terrain_import(
        &self,
        options: TerrainImportOptions,
        control: Arc<TerrainOperationControl>,
    ) -> Result<Arc<TerrainImportOperation>, EngineError> {
        let spec = core::TerrainImportSpec {
            sources: options
                .sources
                .into_iter()
                .map(TerrainSourceSpec::into_request)
                .collect(),
            ownership: if options.copy_into_map {
                core::TerrainSourceOwnership::ManagedCopy
            } else {
                core::TerrainSourceOwnership::Linked
            },
            processing: core::TerrainGridRequest::SourceExtent {
                crs: core::Crs::parse_auth_string(&options.processing_crs),
                resolution_m: options.resolution_m,
            },
            preprocessing: core::initial_preprocessing(),
            map_scale_denominator: options.map_scale_denominator,
            pipeline: None,
            parent: options
                .parent_id
                .as_deref()
                .map(str::parse)
                .transpose()
                .map_err(failed)?,
            index: None,
        };
        let snapshot =
            self.with(|session| session.snapshot_terrain_import(spec, control.control.clone()))?;
        Ok(Arc::new(TerrainImportOperation {
            job_id: snapshot
                .job_id()
                .map(ToString::to_string)
                .unwrap_or_default(),
            snapshot: Mutex::new(Some(snapshot)),
        }))
    }

    /// Commit and native Undo registration must occur together on MainActor.
    pub fn commit_prepared_terrain(
        &self,
        prepared: Arc<PreparedTerrainImport>,
        name: String,
    ) -> Result<crate::LayerSummary, EngineError> {
        let prepared = prepared
            .prepared
            .lock()
            .map_err(failed)?
            .take()
            .ok_or_else(|| failed("Terrain preparation was already used"))?;
        self.with(|session| {
            session
                .commit_terrain_import(prepared, &name)
                .map(Into::into)
        })
    }

    pub fn set_terrain_writable(&self, writable: bool) -> Result<(), EngineError> {
        self.with(|session| {
            session.set_terrain_edit_permission(writable);
            Ok(())
        })
    }
    pub fn close_terrain_authoring(&self) -> Result<(), EngineError> {
        self.with(|session| {
            session.close_terrain_authoring();
            Ok(())
        })
    }
    pub fn terrain_summary(&self, layer_id: String) -> Result<TerrainSummarySpec, EngineError> {
        self.with(|session| {
            let summary = session.terrain_summary(&layer_id)?;
            Ok(TerrainSummarySpec::from_document(
                &summary.document,
                summary
                    .diagnostics
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
            ))
        })
    }
    pub fn set_terrain_map_scale(
        &self,
        layer_id: String,
        denominator: f64,
    ) -> Result<bool, EngineError> {
        self.with(|session| {
            session.set_terrain_settings(
                &layer_id,
                core::TerrainSettings {
                    map_scale_denominator: denominator,
                },
            )
        })
    }
    pub fn begin_terrain_edit(
        &self,
        layer_id: String,
    ) -> Result<Arc<TerrainEditHandle>, EngineError> {
        let token = self.with(|session| session.begin_terrain_edit(&layer_id))?;
        Ok(Arc::new(TerrainEditHandle { token }))
    }
    pub fn preview_terrain_map_scale(
        &self,
        edit: Arc<TerrainEditHandle>,
        denominator: f64,
    ) -> Result<(), EngineError> {
        self.with(|session| {
            session.preview_terrain_settings(
                edit.token,
                core::TerrainSettings {
                    map_scale_denominator: denominator,
                },
            )
        })
    }
    pub fn commit_terrain_edit(&self, edit: Arc<TerrainEditHandle>) -> Result<bool, EngineError> {
        self.with(|session| session.commit_terrain_edit(edit.token))
    }
    pub fn cancel_terrain_edit(&self, edit: Arc<TerrainEditHandle>) -> Result<(), EngineError> {
        self.with(|session| {
            session.cancel_terrain_edit(edit.token);
            Ok(())
        })
    }
    pub fn list_terrain_presets(&self) -> Result<Vec<TerrainPresetSummary>, EngineError> {
        self.with(|session| {
            Ok(session
                .list_terrain_presets()
                .into_iter()
                .map(|preset| TerrainPresetSummary {
                    name: preset.id,
                    revision: preset.revision,
                    map_scale_denominator: preset.map_scale_denominator,
                    node_count: preset.pipeline.nodes.len() as u32,
                })
                .collect())
        })
    }
    pub fn save_terrain_preset(&self, layer_id: String, name: String) -> Result<bool, EngineError> {
        self.with(|session| session.save_terrain_preset(&layer_id, &name))
    }
    pub fn apply_terrain_preset(
        &self,
        layer_id: String,
        name: String,
    ) -> Result<bool, EngineError> {
        self.with(|session| session.apply_named_terrain_preset(&layer_id, &name))
    }
    pub fn remove_terrain_preset(&self, name: String) -> Result<bool, EngineError> {
        self.with(|session| session.remove_terrain_preset(&name))
    }
}

#[derive(uniffi::Object)]
pub struct TerrainEditHandle {
    token: core::TerrainEditToken,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainPresetSummary {
    pub name: String,
    pub revision: u32,
    pub map_scale_denominator: f64,
    pub node_count: u32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TerrainSourceVerificationSpec {
    pub ready: bool,
    pub diagnostics: Vec<String>,
}

#[uniffi::export]
impl Engine {
    /// Capture metadata briefly; hash/open the recorded revisions on the worker.
    pub fn verify_terrain_sources(
        &self,
        layer_id: String,
        control: Arc<TerrainOperationControl>,
    ) -> Result<TerrainSourceVerificationSpec, EngineError> {
        let check = self.with(|session| session.snapshot_terrain_sources(&layer_id))?;
        let result = check.verify(&control.control)?;
        let result = self.with(|session| session.finish_terrain_source_verification(result))?;
        Ok(TerrainSourceVerificationSpec {
            ready: result.ready,
            diagnostics: result.diagnostics,
        })
    }
}
