use super::{
    ExportLayout, ExportPublication, MapExportControl, MapExportFormat, MapExportJob, SceneMemory,
    publication::StagedExport,
    timing::{Phase, Span, Timings},
};
use crate::{ExportProgress, RasterFormat, SessionError, terrain_render::TerrainRenderWorker};
use carto_core::{
    LayerId,
    display_list::{DisplayList, Group, ImageItem, Item, Path as ClipPath},
};
use carto_render::{
    PngWriter, RenderError, SampleDepth, Strip, has_alpha,
    raster::{StripSource, render_export_tile},
};
use carto_terrain::{
    TerrainMemoryReservation, TerrainReadControl,
    executor::{Backend, TerrainExecutor},
};
use std::{
    io::{BufWriter, Write},
    path::Path,
};

pub(super) const TILE: u32 = 256;
const MAX_PAGE_PIXELS: u64 = 1_000_000_000;
const MAX_PAGE_CONTRIBUTIONS: u64 = 1_024_000_000;

/// Shared across all terrain layers and tiles. Work is admitted before each
/// callback, including failed/outside samples; splitting a page cannot reset it.
#[derive(Default)]
pub(super) struct ExportWork {
    contributions: u64,
    transforms: u64,
    windows: u64,
    timing: Option<Timings>,
}
impl ExportWork {
    pub fn new(control: &MapExportControl) -> Self {
        Self {
            timing: control.measurement(),
            ..Self::default()
        }
    }
    pub fn render(
        &mut self,
        worker: &mut TerrainRenderWorker,
        executor: &mut TerrainExecutor,
        grid: carto_render::terrain_scene::TerrainOutputGrid,
    ) -> Result<crate::terrain_render::ImmutableTerrainImage, SessionError> {
        let _span = Span::new(self.timing.clone(), Phase::TerrainRender);
        let mut limits = crate::terrain_render::WarpLimits::default();
        limits.max_total_contributions = limits
            .max_total_contributions
            .min(MAX_PAGE_CONTRIBUTIONS.saturating_sub(self.contributions));
        limits.max_transform_samples = limits
            .max_transform_samples
            .min(2_048_000_000u64.saturating_sub(self.transforms));
        limits.max_executed_windows = limits
            .max_executed_windows
            .min(262_144u64.saturating_sub(self.windows));
        if limits.max_total_contributions == 0
            || limits.max_transform_samples < 9
            || limits.max_executed_windows == 0
        {
            return Err(SessionError::Other(
                "export terrain work budget exhausted; reduce extent, page size or DPI".into(),
            ));
        }
        let image = worker.render_with_limits(executor, grid, limits)?;
        if let Some(timing) = &self.timing {
            timing.completed_warp(&image.stats);
        }
        self.contributions += image.stats.candidate_contributions;
        self.transforms += image.stats.transform_samples;
        self.windows += image.stats.executed_windows;
        Ok(image)
    }
}

pub struct MapExportResult {
    pub publication: ExportPublication,
    pub layout: ExportLayout,
    pub warnings: Vec<String>,
    /// Terrain enters shared IR as RGBA8. A UInt16 container preserves later
    /// compositing precision but does not invent additional terrain precision.
    pub terrain_color_bits: u8,
    /// True only for an uncommitted job whose independent control was cancelled.
    pub cancelled: bool,
}

pub(super) struct ExportStrips {
    pub scene: DisplayList,
    pub terrain: Vec<(LayerId, TerrainRenderWorker)>,
    pub layout: ExportLayout,
    pub control: TerrainReadControl,
    pub executor: TerrainExecutor,
    measurement: MapExportControl,
    background: Option<carto_core::style::Color>,
    strip: Strip,
    next_y: u32,
    work: ExportWork,
    // Field order releases drawing buffers/providers before their leases.
    _working: TerrainMemoryReservation,
    _metadata: TerrainMemoryReservation,
    _scene: SceneMemory,
}

fn error(error: impl std::fmt::Display) -> RenderError {
    RenderError::Build(error.to_string())
}
fn io(error: std::io::Error) -> SessionError {
    SessionError::Other(error.to_string())
}

#[cfg(not(test))]
fn png_file(path: &Path) -> std::io::Result<std::fs::File> {
    std::fs::File::create(path)
}

#[cfg(test)]
thread_local! {
    static PNG_WRITE_FULL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PNG_WRITE_FAILED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Inject a real writer error at the encoder boundary, independently of
/// cancellation or publication. Thread-local state cannot affect other tests.
#[cfg(test)]
pub(super) struct PngWriteFault;
#[cfg(test)]
impl PngWriteFault {
    pub fn new() -> Self {
        PNG_WRITE_FULL.set(false);
        PNG_WRITE_FAILED.set(false);
        Self
    }
    pub fn arm(&self) {
        PNG_WRITE_FULL.set(true);
    }
    pub fn failed(&self) -> bool {
        PNG_WRITE_FAILED.get()
    }
}
#[cfg(test)]
impl Drop for PngWriteFault {
    fn drop(&mut self) {
        PNG_WRITE_FULL.set(false);
        PNG_WRITE_FAILED.set(false);
    }
}

#[cfg(test)]
struct PngFile(std::fs::File);
#[cfg(test)]
impl Write for PngFile {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if PNG_WRITE_FULL.get() {
            PNG_WRITE_FAILED.set(true);
            // ENOSPC on the supported macOS and Unix test platforms.
            return Err(std::io::Error::from_raw_os_error(28));
        }
        self.0.write(bytes)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}
#[cfg(test)]
fn png_file(path: &Path) -> std::io::Result<PngFile> {
    std::fs::File::create(path).map(PngFile)
}

fn isolated(group: &Group) -> u64 {
    u64::from(
        group.opacity < 1.
            || group.blend != carto_core::display_list::BlendMode::Normal
            || group.clip.is_some()
            || group.mask.is_some(),
    ) + u64::from(group.mask.is_some())
        + group
            .items
            .iter()
            .chain(group.mask.iter().flat_map(|m| m.items.iter()))
            .map(|item| {
                if let Item::Group(g) = item {
                    isolated(g)
                } else {
                    0
                }
            })
            .sum::<u64>()
}

impl ExportStrips {
    pub fn new(
        job: MapExportJob,
        bits: u8,
        background: Option<carto_core::style::Color>,
    ) -> Result<Self, SessionError> {
        let _span = job.measurement.phase(Phase::WorkerOpen);
        job.control.check_cancelled()?;
        let layout = job.layout;
        if u64::from(layout.width) * u64::from(layout.height) > MAX_PAGE_PIXELS
            || layout.width > 65_536
            || layout.height > 65_536
        {
            return Err(SessionError::Other(
                "export exceeds 1 billion pixels or 65,536 pixels per side; reduce page size or DPI"
                    .into(),
            ));
        }
        let depth = if bits == 16 {
            SampleDepth::Sixteen
        } else {
            SampleDepth::Eight
        };
        let sample = depth.bytes_per_pixel() as u64;
        let row_bytes = u64::from(layout.width) * sample;
        // Full-width strip + channel/PNG/JPEG scratch + GDAL tiled band caches;
        // each isolated group has a tile-sized surface, plus raster/readback.
        let working = job.control.reserve_bytes(
            row_bytes * u64::from(TILE) * 6
                + u64::from(TILE).pow(2) * sample * (isolated(&job.scene.root) + 4)
                + (8 << 20),
        )?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(row_bytes as usize * TILE as usize)
            .map_err(|e| SessionError::Other(e.to_string()))?;
        let mut terrain = Vec::new();
        terrain
            .try_reserve_exact(job.terrain.len())
            .map_err(|e| SessionError::Other(e.to_string()))?;
        for (id, snapshot) in job.terrain {
            terrain.push((id, snapshot.into_worker(&job.control)?));
        }
        Ok(Self {
            scene: job.scene,
            terrain,
            layout,
            control: job.control,
            executor: TerrainExecutor::new(Backend::Auto, 64 << 20),
            background,
            strip: Strip {
                y: 0,
                width: layout.width,
                height: 0,
                depth,
                rgba: bytes,
            },
            next_y: 0,
            work: ExportWork::new(&job.measurement),
            measurement: job.measurement,
            _working: working,
            _metadata: job._metadata,
            _scene: job._scene_memory,
        })
    }

    /// Emit bounded terrain IR through the same SVG writer for a file or an
    /// in-memory preview. Grid, gutter, clipping and work admission are shared.
    pub(super) fn emit_svg_terrain(
        &mut self,
        group: &Group,
        emit: &mut dyn FnMut(&Item) -> Result<(), RenderError>,
        progress: &mut dyn FnMut(ExportProgress) -> bool,
        done_rows: &mut u32,
        total_rows: u32,
        warnings: &mut Vec<String>,
    ) -> Result<(), RenderError> {
        let Some((_, terrain)) = self
            .terrain
            .iter_mut()
            .find(|(id, _)| group.id.as_deref() == Some(&id.to_string()))
        else {
            return Ok(());
        };
        for y in (0..self.layout.height).step_by(TILE as usize) {
            for x in (0..self.layout.width).step_by(TILE as usize) {
                self.control.check_cancelled().map_err(error)?;
                let width = TILE.min(self.layout.width - x);
                let height = TILE.min(self.layout.height - y);
                let left = x.saturating_sub(1);
                let top = y.saturating_sub(1);
                let right = (x + width + 1).min(self.layout.width);
                let bottom = (y + height + 1).min(self.layout.height);
                let grid = self
                    .layout
                    .grid(left, top, right - left, bottom - top)
                    .map_err(error)?;
                let rendered = self
                    .work
                    .render(terrain, &mut self.executor, grid)
                    .map_err(error)?;
                for reason in rendered.stats.fallback_reasons.as_slice() {
                    if !warnings.contains(reason) && warnings.len() < 128 {
                        warnings.push(reason.clone());
                    }
                }
                let dest = self
                    .layout
                    .grid(x, y, width, height)
                    .map_err(error)?
                    .dest
                    .map(|v| v as f32);
                let mut clip = ClipPath::new();
                clip.move_to([dest[0], dest[1]])
                    .line_to([dest[0] + dest[2], dest[1]])
                    .line_to([dest[0] + dest[2], dest[1] + dest[3]])
                    .line_to([dest[0], dest[1] + dest[3]])
                    .close();
                emit(&Item::Group(Group {
                    clip: Some(clip),
                    items: vec![Item::Image(ImageItem {
                        width: grid.width,
                        height: grid.height,
                        rgba: rendered.pixels,
                        dest: grid.dest.map(|v| v as f32),
                    })],
                    ..Group::default()
                }))?;
            }
            *done_rows += 1;
            if !progress(ExportProgress {
                done_rows: *done_rows,
                total_rows,
            }) {
                self.control.cancel();
            }
            self.control.check_cancelled().map_err(error)?;
        }
        Ok(())
    }

    pub fn hydrate(&mut self, x: u32, y: u32, width: u32, height: u32) -> Result<(), SessionError> {
        // One output-pixel gutter makes filtering independent of tile edges;
        // the raster surface itself clips to the disjoint requested rectangle.
        let left = x.saturating_sub(1);
        let top = y.saturating_sub(1);
        let right = (x + width + 1).min(self.layout.width);
        let bottom = (y + height + 1).min(self.layout.height);
        let grid = self.layout.grid(left, top, right - left, bottom - top)?;
        for (id, terrain) in &mut self.terrain {
            self.control.check_cancelled()?;
            let image = self.work.render(terrain, &mut self.executor, grid)?;
            for reason in image.stats.fallback_reasons.as_slice() {
                if !self.scene.warnings.contains(reason) && self.scene.warnings.len() < 128 {
                    self.scene.warnings.push(reason.clone());
                }
            }
            fn replace(group: &mut Group, id: &str, image: &mut Option<ImageItem>) -> bool {
                if group.id.as_deref() == Some(id) {
                    group.items.clear();
                    group
                        .items
                        .push(Item::Image(image.take().expect("one layer group")));
                    return true;
                }
                group.items.iter_mut().any(|item| match item {
                    Item::Group(g) => replace(g, id, image),
                    _ => false,
                })
            }
            let mut image = Some(ImageItem {
                width: grid.width,
                height: grid.height,
                rgba: image.pixels,
                dest: grid.dest.map(|v| v as f32),
            });
            if !replace(&mut self.scene.root, &id.to_string(), &mut image) {
                return Err(SessionError::Other(
                    "captured terrain group is missing from export IR".into(),
                ));
            }
        }
        Ok(())
    }
}

impl StripSource for ExportStrips {
    fn size(&self) -> (u32, u32) {
        (self.layout.width, self.layout.height)
    }
    fn depth(&self) -> SampleDepth {
        self.strip.depth
    }
    fn current(&self) -> &Strip {
        &self.strip
    }
    fn next_strip(&mut self) -> Result<Option<&Strip>, RenderError> {
        self.control.check_cancelled().map_err(error)?;
        let y = self.next_y;
        if y == self.layout.height {
            return Ok(None);
        }
        let height = TILE.min(self.layout.height - y);
        let sample = self.strip.depth.bytes_per_pixel();
        let row = self.layout.width as usize * sample;
        self.strip.rgba.resize(row * height as usize, 0);
        self.strip.y = y;
        self.strip.height = height;
        for x in (0..self.layout.width).step_by(TILE as usize) {
            let width = TILE.min(self.layout.width - x);
            self.hydrate(x, y, width, height).map_err(error)?;
            let compose_span = self.measurement.phase(Phase::Composition);
            let tile = render_export_tile(
                &self.scene,
                [x, y, width, height],
                self.layout.pixels_per_point(),
                self.background,
                self.strip.depth,
                &self.control,
            )?;
            for row_index in 0..height as usize {
                let start = row_index * row + x as usize * sample;
                self.strip.rgba[start..start + width as usize * sample].copy_from_slice(
                    &tile.rgba[row_index * width as usize * sample
                        ..(row_index + 1) * width as usize * sample],
                );
            }
            drop(compose_span);
        }
        self.next_y += height;
        if let Some(timing) = self.measurement.measurement() {
            timing.strip();
        }
        Ok(Some(&self.strip))
    }
}

impl MapExportJob {
    /// Branch-only S2 measurement. Resolve terrain in the same Final display
    /// list as the map exporter, for a single bounded 72 dpi viewport.
    pub fn probe_scene(self) -> Result<DisplayList, SessionError> {
        let layout = self.layout;
        if layout.width > 1024 || layout.height > 1024 || layout.dpi != 72. {
            return Err(SessionError::Other(
                "S2 expects up to 1024 × 1024 at 72 dpi".into(),
            ));
        }
        let mut strips = ExportStrips::new(self, 8, None)?;
        strips.hydrate(0, 0, layout.width, layout.height)?;
        Ok(strips.scene)
    }

    /// Write the export, reporting each strip of rows to `progress` and to
    /// the export's job (stage `rows`), and record the job's outcome from
    /// the publication: committed → completed with the published files;
    /// uncommitted → cancelled when cancelled, else failed; recovery
    /// required → unknown effect with the recovery directory.
    pub fn run(
        mut self,
        path: &Path,
        progress: &mut dyn FnMut(ExportProgress) -> bool,
    ) -> MapExportResult {
        let job = self.job.take();
        let measurement = self.measurement.clone();
        let result = self.run_unrecorded(path, progress, job.as_ref());
        if let Some(job) = job {
            let mut value = crate::capabilities::output_layout_value(&result.layout);
            value["files"] = serde_json::json!(result.publication.files);
            value["commit_state"] = serde_json::json!(result.publication.state);
            value["timings"] = serde_json::json!(measurement.timings());
            value["warnings"] = serde_json::json!(result.warnings);
            value["terrain_color_bits"] = serde_json::json!(result.terrain_color_bits);
            record_outcome_with_result(job, &result, Some(value));
        }
        result
    }

    fn run_unrecorded(
        self,
        path: &Path,
        progress: &mut dyn FnMut(ExportProgress) -> bool,
        job: Option<&crate::JobHandle>,
    ) -> MapExportResult {
        let agent = self.agent.clone();
        let listener = progress;
        let mut progress = |p: ExportProgress| {
            if let Some(job) = job {
                job.progress("rows", p.done_rows.into(), Some(p.total_rows.into()));
            }
            listener(p)
                && !job.is_some_and(crate::JobHandle::cancel_requested)
                && !agent
                    .as_ref()
                    .is_some_and(crate::publication::AgentExportBinding::stopped)
        };
        let measurement = self.measurement.clone();
        let run_span = measurement.phase(Phase::Run);
        let layout = self.layout;
        let warnings = self.scene.warnings.clone();
        let control = self.control.clone();
        let result = match self.run_staged(path, &mut progress, job) {
            Ok(mut result) => {
                result.cancelled = result.publication.state
                    == super::ExportCommitState::Uncommitted
                    && (control.check_cancelled().is_err()
                        || agent
                            .as_ref()
                            .is_some_and(crate::publication::AgentExportBinding::stopped));
                result
            }
            // Every fallible render/encode operation precedes publication. A
            // writer error therefore has a precise uncommitted outcome, even
            // if Cancel raced with a different failure. Retain the actual cause.
            Err(error) => MapExportResult {
                publication: ExportPublication {
                    state: super::ExportCommitState::Uncommitted,
                    files: Vec::new(),
                    diagnostic: Some(error.to_string()),
                    recovery_directory: None,
                    _leases: Vec::new(),
                },
                layout,
                warnings,
                terrain_color_bits: 8,
                cancelled: control.check_cancelled().is_err()
                    || matches!(error, SessionError::Cancelled),
            },
        };
        drop(run_span);
        if let Some(timing) = measurement.measurement() {
            timing.outcome(result.publication.state == super::ExportCommitState::Committed);
        }
        result
    }

    fn run_staged(
        self,
        path: &Path,
        progress: &mut dyn FnMut(ExportProgress) -> bool,
        job: Option<&crate::JobHandle>,
    ) -> Result<MapExportResult, SessionError> {
        if self.preview_only {
            return Err(SessionError::Other("A viewing preview cannot be saved as an export. Review the layer’s printing rights.".into()));
        }
        let agent = self.agent.clone();
        let MapExportFormat::Raster {
            format,
            bits,
            background,
            world_file,
        } = self.options.format
        else {
            return self.run_svg(path, progress, job);
        };
        let measurement = self.measurement.clone();
        let crs = self.crs.to_auth_string();
        let layout = self.layout;
        let control = self.control.clone();
        let mut staging = StagedExport::new(path, &control).map_err(io)?;
        let mut strips = ExportStrips::new(self, bits, background)?;
        let total_rows = layout.height.div_ceil(TILE);
        let mut done_rows = 0;
        let mut step = || {
            done_rows += 1;
            if !progress(ExportProgress {
                done_rows,
                total_rows,
            }) {
                control.cancel();
            }
            control.check_cancelled().is_ok()
        };
        match format {
            RasterFormat::Png => {
                let setup_span = measurement.phase(Phase::EncoderWrite);
                let out = BufWriter::new(png_file(staging.main()).map_err(io)?);
                let mut png = PngWriter::new(
                    out,
                    layout.width,
                    layout.height,
                    has_alpha(background),
                    layout.dpi,
                )
                .map_err(io)?;
                drop(setup_span);
                while let Some(strip) = strips.next_strip()? {
                    {
                        let _span = measurement.phase(Phase::EncoderWrite);
                        png.write_strip(strip).map_err(io)?;
                    }
                    if !step() {
                        return Err(SessionError::Cancelled);
                    }
                }
                let _span = measurement.phase(Phase::EncoderFinish);
                let mut out = png.finish().map_err(io)?;
                out.flush().map_err(io)?;
            }
            RasterFormat::Tiff { compression } => {
                let setup_span = measurement.phase(Phase::EncoderWrite);
                let mut tiff = carto_data::GeoTiffWriter::create(
                    staging.main(),
                    carto_data::GeoTiffLayout {
                        width: layout.width,
                        height: layout.height,
                        alpha: has_alpha(background),
                        bits,
                        compression,
                    },
                    layout.geo_transform(),
                    &carto_data::crs_wkt(&crs)?,
                    layout.dpi,
                )?;
                drop(setup_span);
                while let Some(strip) = strips.next_strip()? {
                    control.check_cancelled()?;
                    {
                        let _span = measurement.phase(Phase::EncoderWrite);
                        tiff.write_strip(strip.y, strip.height, &strip.rgba)?;
                    }
                    if !step() {
                        return Err(SessionError::Cancelled);
                    }
                }
                let _span = measurement.phase(Phase::EncoderFinish);
                tiff.finish()?;
            }
            RasterFormat::Jpeg { quality } => {
                let _span = measurement.phase(Phase::JpegStream);
                let out = BufWriter::new(std::fs::File::create(staging.main()).map_err(io)?);
                match carto_render::write_jpeg(&mut strips, out, quality, layout.dpi, &mut |_| {
                    step()
                }) {
                    Ok(true) => (),
                    Ok(false) => return Err(SessionError::Cancelled),
                    Err(e) => return Err(SessionError::Other(e.to_string())),
                }
            }
        }
        let sidecar_span = measurement.phase(Phase::Sidecars);
        if world_file || matches!(format, RasterFormat::Jpeg { .. }) {
            let world = staging
                .companion(path.with_extension(format.world_file_extension()))
                .map_err(io)?;
            std::fs::write(world, crate::world_file_text(&layout.geo_transform())).map_err(io)?;
            let prj = staging.companion(path.with_extension("prj")).map_err(io)?;
            std::fs::write(prj, carto_data::crs_esri_wkt(&crs)?).map_err(io)?;
        }
        drop(sidecar_span);
        let warnings = std::mem::take(&mut strips.scene.warnings);
        drop(strips);
        let publication_span = measurement.phase(Phase::Publication);
        let publication = staging.publish_issued(
            || {
                control.check_cancelled().is_err()
                    || agent
                        .as_ref()
                        .is_some_and(crate::publication::AgentExportBinding::stopped)
            },
            |outputs, recovery, issued| {
                crate::publication::issue_export(agent.as_ref(), job, outputs, recovery, issued)
            },
        );
        drop(publication_span);
        Ok(MapExportResult {
            publication,
            layout,
            warnings,
            terrain_color_bits: 8,
            cancelled: false,
        })
    }
}

/// End `job` with the outcome of a map export (see [`MapExportJob::run`]).
#[cfg(test)]
pub(crate) fn record_outcome(job: crate::JobHandle, result: &MapExportResult) {
    record_outcome_with_result(job, result, None)
}
pub(crate) fn record_outcome_with_result(
    job: crate::JobHandle,
    result: &MapExportResult,
    value: Option<serde_json::Value>,
) {
    let publication = &result.publication;
    let outputs = crate::jobs::published(&publication.files);
    let diagnostic = publication.diagnostic.clone();
    match publication.state {
        super::ExportCommitState::Committed => {
            let _ = job.finish(Ok(()), outputs, value);
        }
        super::ExportCommitState::Uncommitted if result.cancelled => {
            let _ = job.finish::<()>(Err(SessionError::Cancelled), Vec::new(), value);
        }
        super::ExportCommitState::Uncommitted => {
            let _ = job.finish::<()>(
                Err(SessionError::Other(
                    diagnostic.unwrap_or_else(|| "the export was not committed".into()),
                )),
                Vec::new(),
                value,
            );
        }
        super::ExportCommitState::RecoveryRequired => job.finish_unknown(
            diagnostic.unwrap_or_else(|| "companion recovery required".into()),
            outputs,
            publication.recovery_directory.clone(),
        ),
    }
}

/// A recovery-required result, for the job registry's tests.
#[cfg(test)]
pub(crate) fn recovery_required_result(
    files: Vec<std::path::PathBuf>,
    recovery_directory: std::path::PathBuf,
) -> MapExportResult {
    MapExportResult {
        publication: ExportPublication {
            state: super::ExportCommitState::RecoveryRequired,
            files,
            diagnostic: Some("rename failed; companion rollback failed: map.pgw".into()),
            recovery_directory: Some(recovery_directory),
            _leases: Vec::new(),
        },
        layout: ExportLayout::new(
            crate::ExportSize::Pixels {
                width: 2,
                height: 2,
                dpi: 72.,
            },
            carto_core::Bbox::new(0., 0., 1., 1.),
        )
        .expect("a layout"),
        warnings: Vec::new(),
        terrain_color_bits: 8,
        cancelled: false,
    }
}
