//! Read-only previews of the same captured IR and Final terrain as exports.
//! No destination, external publication or job record is created here.
use super::raster::{ExportStrips, TILE};
use super::{
    MapExportCapture, MapExportControl, MapExportFormat, MapExportJob, MapExportOptions,
    PreparedMapExport,
};
use crate::{Session, SessionError, SvgDocument};
use carto_core::{
    display_list::{Group, Item},
    style::Color,
};
use carto_render::{
    PngWriter, RenderError, SvgImages,
    raster::StripSource,
    svg::{SvgStream, write_svg_stream_header},
};
use carto_terrain::{
    NativeResourceContext, NativeResourceKind, NativeResourcePriority, TerrainMemoryReservation,
};
use std::io::Write;

/// Previews are bounded responses, not a replacement for full-size exports.
pub const MAX_PREVIEW_SIDE: u32 = 1024;
const MAX_OUTPUT_BYTES: usize = 8 << 20;

/// Closed JSON options for the existing SVG writer, not another style model.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct PreviewSvgOptions {
    #[schemars(range(min = 0, max = 6))]
    pub precision: u8,
    pub unit: PreviewSvgUnit,
    pub illustrator: bool,
    pub outline_text: bool,
}
#[derive(
    Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum PreviewSvgUnit {
    #[default]
    Px,
    Pt,
    Mm,
}
impl Default for PreviewSvgOptions {
    fn default() -> Self {
        Self {
            precision: crate::SvgOptions::default().precision as u8,
            unit: PreviewSvgUnit::default(),
            illustrator: false,
            outline_text: false,
        }
    }
}
impl From<PreviewSvgOptions> for crate::SvgExportOptions {
    fn from(options: PreviewSvgOptions) -> Self {
        Self {
            precision: options.precision.into(),
            unit: match options.unit {
                PreviewSvgUnit::Px => crate::SvgUnit::Px,
                PreviewSvgUnit::Pt => crate::SvgUnit::Pt,
                PreviewSvgUnit::Mm => crate::SvgUnit::Mm,
            },
            illustrator: options.illustrator,
            outline_text: options.outline_text,
            ..Default::default()
        }
    }
}
#[derive(schemars::JsonSchema)]
#[allow(dead_code)]
#[schemars(transparent)]
pub(crate) struct PreviewSide(#[schemars(range(min = 1, max = MAX_PREVIEW_SIDE))] u32);
#[derive(schemars::JsonSchema)]
#[allow(dead_code)]
struct PreviewSchemas {
    options: PreviewSvgOptions,
    side: PreviewSide,
}

pub(crate) fn preview_schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<PreviewSchemas>();
    let mut text = serde_json::to_string_pretty(&schema).expect("a schema serializes");
    text.push('\n');
    text
}

/// The encoded preview and warnings. The native output reservation is retained
/// until the caller finishes copying/encoding it for its own transport.
pub struct MapPreview {
    pub width: u32,
    pub height: u32,
    pub warnings: Vec<String>,
    pub(crate) detail: Option<std::sync::Arc<crate::proposal::ProofPage>>,
    payload: Payload,
    // Field order drops owned output buffers before their allocation grant.
    _output: TerrainMemoryReservation,
}
enum Payload {
    Png(Vec<u8>),
    Svg(SvgDocument),
}
fn placement_notice(warning: &str) -> bool {
    let Some((source, counts)) = warning
        .strip_suffix(" labels found no room and are not shown")
        .and_then(|text| text.rsplit_once("”: "))
    else {
        return false;
    };
    if !source.starts_with("map frame “") || !source.contains("”: layer “") {
        return false;
    }
    let Some((omitted, total)) = counts.split_once(" of ") else {
        return false;
    };
    matches!((omitted.parse::<usize>(), total.parse::<usize>()), (Ok(n), Ok(all)) if n > 0 && n <= all)
}

#[test]
fn only_explicit_label_collisions_are_advisory() {
    assert!(placement_notice(
        "map frame “Map 1”: layer “Rivers”: 5 of 8 labels found no room and are not shown"
    ));
    for warning in [
        "map frame “Map 1”: layer “Relief” requires a prepared terrain scene source",
        "map frame “Map 1”: layer “Rivers”: 9 of 8 labels found no room and are not shown",
        "map frame “Map 1”: layer “Rivers”: source missing, labels found no room and are not shown",
    ] {
        assert!(!placement_notice(warning));
    }
}

impl MapPreview {
    /// Offline canvas display list, aspect-fitted to the same bounded preview
    /// dimensions as map comparisons. No destination or GPU is required.
    pub(crate) fn layout_page(
        s: &Session,
        page: carto_core::art::PageId,
        keep_detail: bool,
        width: u32,
        height: u32,
        control: &carto_terrain::TerrainReadControl,
        comparison: Option<&mut crate::page_export::ComparisonTerrain>,
    ) -> Result<Self, SessionError> {
        if width == 0 || height == 0 || width > MAX_PREVIEW_SIDE || height > MAX_PREVIEW_SIDE {
            return Err(SessionError::Other(
                "Layout preview must be 1 to 1024 pixels per side".into(),
            ));
        }
        control.check_cancelled()?;
        let sheet = s
            .project
            .page(page)
            .ok_or_else(|| SessionError::PageNotFound(page.to_string()))?;
        let [w, h] = sheet.size_pt;
        let scale = (width as f64 / w).min(height as f64 / h);
        let width = ((w * scale).ceil() as u32).clamp(1, width);
        let height = ((h * scale).ceil() as u32).clamp(1, height);
        let output = control.reserve_bytes(8 * u64::from(width) * u64::from(height) + 65536)?;
        let (_, mut dl) = s.compile_canvas_page(&page.to_string())?;
        control.check_cancelled()?;
        // The offline canvas emits an empty group for relief. Prepare the
        // actual frame image on this shadow only, including at apply-time
        // pixel revalidation. Never mutate the cached canvas display list.
        if crate::page_canvas::needs_relief(&dl) {
            s.hydrate_page_terrain_controlled(
                sheet,
                std::sync::Arc::make_mut(&mut dl),
                Some(control.clone()),
                comparison,
            )?;
            control.check_cancelled()?;
        }
        // Label collisions are the renderer’s real placement result. Carry
        // their counts to Proof Room. Unknown omissions still block review.
        if dl.warnings.iter().any(|warning| !placement_notice(warning)) {
            return Err(SessionError::Other(format!(
                "Cannot reliably preview this page: {}",
                dl.warnings.join(", ")
            )));
        }
        let mut writer = PngWriter::new(Vec::new(), width, height, false, 72.)
            .map_err(|_| RenderError::Encode)?;
        carto_render::raster::render_tiled(
            &dl,
            scale,
            (width, height),
            Some(Color::WHITE),
            512,
            &mut |strip| {
                if control.check_cancelled().is_err() {
                    return Ok(false);
                }
                writer.write_strip(strip).map_err(|_| RenderError::Encode)?;
                Ok(true)
            },
        )?;
        control.check_cancelled()?;
        let png = writer.finish().map_err(|_| RenderError::Encode)?;
        Ok(Self {
            width,
            height,
            warnings: dl.warnings.clone(),
            detail: if keep_detail {
                crate::proposal::ProofPage::retain(dl, [w, h], control)
            } else {
                None
            },
            payload: Payload::Png(png),
            _output: output,
        })
    }

    pub(crate) fn into_output_lease(self) -> std::sync::Arc<TerrainMemoryReservation> {
        let Self {
            payload, _output, ..
        } = self;
        drop(payload);
        std::sync::Arc::new(_output)
    }

    pub fn png(&self) -> Option<&[u8]> {
        match &self.payload {
            Payload::Png(bytes) => Some(bytes),
            _ => None,
        }
    }
    pub fn svg(&self) -> Option<&SvgDocument> {
        match &self.payload {
            Payload::Svg(document) => Some(document),
            _ => None,
        }
    }
}

impl MapExportControl {
    /// Host-owned preview scope; policy stays in the installed coordinator.
    pub fn preview() -> Result<Self, SessionError> {
        Ok(Self::from_terrain(
            carto_terrain::process_terrain_budget()?
                .control()
                .with_resource_context(NativeResourceContext::new(
                    NativeResourceKind::Preview,
                    NativeResourcePriority::UserRequest,
                    "map preview",
                )),
        ))
    }
}
impl Session {
    /// Finish only a read-only preview snapshot under the shared exact-source
    /// barrier. Warnings publish only after the final completed-source check.
    pub fn finish_map_preview(
        &self,
        candidate: PreparedMapExport,
    ) -> Result<MapExportJob, SessionError> {
        if candidate.job_id().is_some() {
            return Err(SessionError::Other(
                "a registered export cannot become a preview".into(),
            ));
        }
        let job = self.finish_map_export(candidate)?;
        Ok(job)
    }

    /// Capture a bounded PNG or self-contained SVG preview with the existing
    /// immutable map/terrain snapshot. prepare()/finish_map_export() retain the
    /// exact document/data barrier; this capture never registers an export job.
    pub fn capture_map_preview(
        &self,
        options: MapExportOptions,
        control: &MapExportControl,
    ) -> Result<MapExportCapture, SessionError> {
        let (width, height) = options.size.pixels()?;
        if width > MAX_PREVIEW_SIDE || height > MAX_PREVIEW_SIDE {
            return Err(SessionError::Other(format!(
                "a preview is at most {MAX_PREVIEW_SIDE} pixels per side; use an export for a larger image"
            )));
        }
        match options.format {
            MapExportFormat::Raster { format: crate::RasterFormat::Png, bits: 8, world_file: false, .. } => (),
            MapExportFormat::Svg(options) if !options.link_images => (),
            _ => return Err(SessionError::Other(
                "a read-only preview is an 8-bit PNG or self-contained SVG, with no companion files".into())),
        }
        self.capture_map_for_use(options, control, crate::catalog_rights::CatalogUse::Viewing)
            .map(MapExportCapture::for_preview)
    }
}

/// Fallible bounded writer shared by PNG's encoder and SVG's streamed body.
/// A fixed output allowance is admitted before any of its buffer growth.
struct Output(Vec<u8>);
impl Output {
    fn new() -> Self {
        Self(Vec::new())
    }
}
impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let length = self
            .0
            .len()
            .checked_add(bytes.len())
            .filter(|n| *n <= MAX_OUTPUT_BYTES)
            .ok_or_else(|| {
                std::io::Error::other(
                    "preview exceeds 8 MiB; reduce extent or dimensions, or export to a file",
                )
            })?;
        self.0
            .try_reserve_exact(bytes.len())
            .map_err(std::io::Error::other)?;
        if self.0.capacity() > MAX_OUTPUT_BYTES {
            return Err(std::io::Error::other(
                "preview allocator exceeds output allowance",
            ));
        }
        self.0.extend_from_slice(bytes);
        debug_assert_eq!(self.0.len(), length);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn error(error: impl std::fmt::Display) -> RenderError {
    RenderError::Build(error.to_string())
}

impl MapExportJob {
    /// The optional GPU backend consumes the same immutable Final IR. A
    /// dedicated context cannot replace the application's renderer/cache/queue.
    #[cfg(feature = "offscreen")]
    pub fn render_preview_gpu(self) -> Result<MapPreview, SessionError> {
        use carto_render::metal::{MetalRenderer, offscreen::Offscreen};
        if self.job.is_some()
            || self.layout.width > MAX_PREVIEW_SIDE
            || self.layout.height > MAX_PREVIEW_SIDE
        {
            return Err(SessionError::Other(
                "GPU preview requires a bounded read-only capture".into(),
            ));
        }
        let control = self.measurement.clone();
        let render = || {
            let width = self.layout.width;
            let height = self.layout.height;
            let token = self.control.clone();
            token.check_cancelled()?;
            let output = token.reserve_bytes((MAX_OUTPUT_BYTES * 4) as u64)?;
            let mut worker = ExportStrips::new(self, 8, Some(Color::WHITE))?;
            worker.hydrate(0, 0, width, height)?;
            token.check_cancelled()?;
            let gpu = Offscreen::system_default().ok_or_else(|| {
                RenderError::Gpu(
                    "No Metal device is available for the requested GPU preview".into(),
                )
            })?;
            let texture = gpu.try_texture(width, height)?;
            let target = gpu.target(&texture);
            let (device, queue) = gpu.handles();
            // SAFETY: this dedicated device/queue and texture remain alive until
            // readback waits for actual command completion and the context drops.
            let mut renderer = unsafe { MetalRenderer::new(device, queue) }?;
            // The preallocated fence is declared last, so it also waits before
            // earlier GPU/IR owners drop during an unexpected unwind.
            let mut fence = gpu.completion_fence()?;
            token.check_cancelled()?;
            // SAFETY: target belongs to that renderer; captured IR stays retained.
            let submitted = unsafe {
                renderer.render(
                    &target,
                    &worker.scene,
                    Some(Color::WHITE),
                    carto_render::ViewTransform::IDENTITY,
                )
            };
            // Even a failed submission can have issued GPU work. Readback waits
            // for this queue before any owner/physical grant is dropped.
            let completion = fence.wait();
            completion?;
            let readback = gpu.try_read_png(&texture);
            submitted?;
            let bytes = readback?;
            token.check_cancelled()?;
            if bytes.len() > MAX_OUTPUT_BYTES {
                return Err(SessionError::Other("GPU preview exceeds 8 MiB".into()));
            }
            let warnings = worker.scene.warnings.clone();
            drop(renderer);
            drop(texture);
            drop(gpu);
            drop(worker);
            Ok(MapPreview {
                width,
                height,
                warnings,
                detail: None,
                payload: Payload::Png(bytes),
                _output: output,
            })
        };
        control.cancelled_or(render())
    }

    /// Draw a read-only capture to memory, using the export's strip renderer and
    /// SVG writer. Physical buffer/IR grants survive until their actual owners
    /// drop; requested dimensions and Final terrain quality are never changed.
    pub fn render_preview(self) -> Result<MapPreview, SessionError> {
        if self.job.is_some() {
            return Err(SessionError::Other(
                "a registered file export cannot become a preview".into(),
            ));
        }
        if self.layout.width > MAX_PREVIEW_SIDE || self.layout.height > MAX_PREVIEW_SIDE {
            return Err(SessionError::Other(
                "preview dimensions exceed 1024 pixels per side".into(),
            ));
        }
        let control = self.measurement.clone();
        control.cancelled_or(self.render_preview_inner())
    }
    fn render_preview_inner(self) -> Result<MapPreview, SessionError> {
        let width = self.layout.width;
        let height = self.layout.height;
        let options = self.options.format;
        let dpi = self.options.size.dpi();
        let background = match options {
            MapExportFormat::Raster { background, .. } => background,
            _ => Some(Color::WHITE),
        };
        let control = self.control.clone();
        control.check_cancelled()?;
        // Encoded result plus header/body assembly and base64/JSON transport
        // copies. Copies belong to the receiver after the bridge returns.
        let output = control.reserve_bytes((MAX_OUTPUT_BYTES * 4) as u64)?;
        let mut worker = ExportStrips::new(self, 8, background)?;
        let payload = match options {
            MapExportFormat::Raster {
                format: crate::RasterFormat::Png,
                ..
            } => {
                let mut png = PngWriter::new(
                    Output::new(),
                    width,
                    height,
                    carto_render::has_alpha(background),
                    dpi,
                )
                .map_err(|e| SessionError::Other(e.to_string()))?;
                while let Some(strip) = worker.next_strip()? {
                    png.write_strip(strip)
                        .map_err(|e| SessionError::Other(e.to_string()))?;
                }
                Payload::Png(
                    png.finish()
                        .map_err(|e| SessionError::Other(e.to_string()))?
                        .0,
                )
            }
            MapExportFormat::Svg(options) => {
                let xml = control.reserve_bytes(32 << 20)?;
                let admission =
                    std::sync::Arc::new(carto_render::export_admission::ExportSceneAdmission::new(
                        control.clone(),
                        16 << 20,
                    ));
                let scene = std::mem::take(&mut worker.scene);
                let layout = worker.layout;
                let mut warnings = scene.warnings.clone();
                let mut body = Output::new();
                let mut done_rows = 0;
                let total_rows = layout
                    .height
                    .div_ceil(TILE)
                    .saturating_mul(worker.terrain.len() as u32)
                    .max(1);
                let mut progress = |_| true;
                let mut fragments =
                    |group: &Group, emit: &mut dyn FnMut(&Item) -> Result<(), RenderError>| {
                        worker.emit_svg_terrain(
                            group,
                            emit,
                            &mut progress,
                            &mut done_rows,
                            total_rows,
                            &mut warnings,
                        )
                    };
                let mut image = |_| {
                    Err(RenderError::Build(
                        "a preview cannot link external images".into(),
                    ))
                };
                let mut check = || control.check_cancelled().map_err(error);
                let writer = crate::SvgOptions {
                    precision: options.precision,
                    unit: options.unit,
                    illustrator: options.illustrator,
                    images: SvgImages::Embed,
                    outline_text: options.outline_text,
                };
                let header = write_svg_stream_header(
                    &scene,
                    layout.page_points,
                    Some(Color::WHITE),
                    &writer,
                    SvgStream {
                        body: &mut body,
                        image: &mut image,
                        terrain: &mut fragments,
                        check: &mut check,
                        admission,
                        control: control.clone(),
                    },
                )?;
                let mut svg = Output::new();
                svg.write_all(header.as_bytes())
                    .map_err(|e| SessionError::Other(e.to_string()))?;
                svg.write_all(&body.0)
                    .map_err(|e| SessionError::Other(e.to_string()))?;
                svg.write_all(b"</svg>\n")
                    .map_err(|e| SessionError::Other(e.to_string()))?;
                worker.scene.warnings = warnings;
                let text =
                    String::from_utf8(svg.0).map_err(|e| SessionError::Other(e.to_string()))?;
                drop(xml);
                Payload::Svg(SvgDocument {
                    svg: text,
                    linked_images: Vec::new(),
                })
            }
            _ => return Err(SessionError::Other("unsupported preview format".into())),
        };
        control.check_cancelled()?;
        let warnings = worker.scene.warnings.clone();
        drop(worker);
        Ok(MapPreview {
            width,
            height,
            warnings,
            detail: None,
            payload,
            _output: output,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TerrainSourceOwnership;
    use carto_core::Bbox;
    fn options(format: MapExportFormat) -> MapExportOptions {
        MapExportOptions {
            size: crate::ExportSize::Pixels {
                width: 32,
                height: 32,
                dpi: 72.,
            },
            extent: Some(Bbox::new(0., 0., 32., 32.)),
            format,
            terrain_layer: None,
        }
    }
    fn raster() -> MapExportFormat {
        MapExportFormat::Raster {
            format: crate::RasterFormat::Png,
            bits: 8,
            background: Some(Color::WHITE),
            world_file: false,
        }
    }
    fn pixels(bytes: &[u8]) -> Vec<u8> {
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        let mut data = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut data).unwrap();
        data.truncate(info.buffer_size());
        match info.color_type {
            png::ColorType::Rgb => data
                .chunks_exact(3)
                .flat_map(|rgb| [rgb[0], rgb[1], rgb[2], 255])
                .collect(),
            png::ColorType::Rgba => data,
            other => panic!("unexpected preview color type {other:?}"),
        }
    }
    #[test]
    fn terrain_preview_uses_final_export_pixels_without_files_jobs_or_history() {
        let (dir, session, _) = super::super::tests::setup(TerrainSourceOwnership::ManagedCopy);
        let before = session.project_json().unwrap();
        let jobs = session.jobs().list();
        assert!(matches!(
            session.render_png(32, 32),
            Err(SessionError::PreparedTerrainRequired)
        ));
        assert!(matches!(
            session.prepare_render_png(32, 32),
            Err(SessionError::PreparedTerrainRequired)
        ));
        let files: std::collections::BTreeSet<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        let budget = carto_terrain::TerrainMemoryBudget::new(512 << 20, u64::MAX).unwrap();
        let c = MapExportControl::from_terrain(budget.control());
        let capture = session.capture_map_preview(options(raster()), &c).unwrap();
        assert!(capture.job_id().is_none());
        let preview = session
            .finish_map_preview(capture.prepare().unwrap())
            .unwrap()
            .render_preview()
            .unwrap();
        assert_eq!((preview.width, preview.height), (32, 32));
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.jobs().list(), jobs);
        let after: std::collections::BTreeSet<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(after, files);
        assert!(
            budget.used_bytes() >= (MAX_OUTPUT_BYTES * 4) as u64,
            "encoded output retains its physical grant"
        );
        let image = pixels(preview.png().unwrap());
        assert!(
            image.iter().any(|pixel| *pixel != 255),
            "implemented relief must appear"
        );
        let c2 = MapExportControl::from_terrain(budget.control());
        let export = session
            .finish_map_export(
                session
                    .capture_map_export(options(raster()), &c2)
                    .unwrap()
                    .prepare()
                    .unwrap(),
            )
            .unwrap();
        let path = dir.path().join("parity.png");
        let result = export.run(&path, &mut |_| true);
        assert_eq!(
            result.publication.state,
            super::super::ExportCommitState::Committed
        );
        assert_eq!(image, pixels(&std::fs::read(path).unwrap()));
        drop(result);
        drop(preview);
        assert_eq!(budget.used_bytes(), 0);
    }
    #[test]
    fn terrain_svg_preview_uses_shared_fragment_writer_and_embedded_images() {
        let (_dir, session, _) = super::super::tests::setup(TerrainSourceOwnership::ManagedCopy);
        let c = MapExportControl::preview().unwrap();
        let o = options(MapExportFormat::Svg(crate::SvgExportOptions::default()));
        let preview = session
            .finish_map_preview(
                session
                    .capture_map_preview(o, &c)
                    .unwrap()
                    .prepare()
                    .unwrap(),
            )
            .unwrap()
            .render_preview()
            .unwrap();
        let document = preview.svg().unwrap();
        assert!(document.linked_images.is_empty());
        let parsed = roxmltree::Document::parse(&document.svg).unwrap();
        assert!(parsed.descendants().any(|node| {
            node.has_tag_name("image")
                && node
                    .attributes()
                    .any(|a| a.value().starts_with("data:image/png;base64,"))
        }));
        assert_eq!(
            session
                .jobs()
                .list()
                .iter()
                .filter(|job| job
                    .operation_id
                    .as_deref()
                    .is_some_and(|id| id.starts_with("export.")))
                .count(),
            0
        );
    }
    #[cfg(feature = "offscreen")]
    #[test]
    fn terrain_gpu_preview_uses_actual_final_ir_and_releases_completed_owners() {
        let Some(probe) =
            carto_render::metal::offscreen::Offscreen::for_test("terrain_gpu_preview")
        else {
            return;
        };
        drop(probe);
        let (_dir, session, _) = super::super::tests::setup(TerrainSourceOwnership::ManagedCopy);
        let before = session.project_json().unwrap();
        let jobs = session.jobs().list();
        let budget = carto_terrain::TerrainMemoryBudget::new(512 << 20, u64::MAX).unwrap();
        let control = MapExportControl::from_terrain(budget.control());
        let captured = || {
            session
                .finish_map_preview(
                    session
                        .capture_map_preview(options(raster()), &control)
                        .unwrap()
                        .prepare()
                        .unwrap(),
                )
                .unwrap()
        };
        let cpu = captured().render_preview().unwrap();
        let gpu = captured().render_preview_gpu().unwrap();
        let cpu_pixels = pixels(cpu.png().unwrap());
        let gpu_pixels = pixels(gpu.png().unwrap());
        assert_eq!(cpu_pixels.len(), gpu_pixels.len());
        assert!(
            cpu_pixels.iter().any(|v| *v != 255),
            "Final terrain is rendered"
        );
        for (a, b) in cpu_pixels.iter().zip(&gpu_pixels) {
            assert!(
                a.abs_diff(*b) <= 2,
                "actual CPU/GPU Final pixel {a} versus {b}"
            );
        }
        assert!(
            budget.used_bytes() > 0,
            "encoded GPU output retains its grant after completion"
        );
        drop(cpu);
        drop(gpu);
        assert_eq!(budget.used_bytes(), 0);
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.jobs().list(), jobs);
    }
    #[test]
    fn cancelled_or_insufficient_preview_releases_native_owners_and_keeps_document() {
        let (_dir, session, _) = super::super::tests::setup(TerrainSourceOwnership::ManagedCopy);
        let before = session.project_json().unwrap();
        let jobs = session.jobs().list();
        let budget = carto_terrain::TerrainMemoryBudget::new(512 << 20, u64::MAX).unwrap();
        let c = MapExportControl::from_terrain(budget.control());
        let capture = session.capture_map_preview(options(raster()), &c).unwrap();
        c.cancel();
        assert!(matches!(
            capture.prepare(),
            Err(SessionError::Terrain(
                carto_terrain::TerrainReadError::Cancelled
            ))
        ));
        assert_eq!(budget.used_bytes(), 0);
        let small = carto_terrain::TerrainMemoryBudget::new(32 << 20, u64::MAX).unwrap();
        let c = MapExportControl::from_terrain(small.control());
        let capture = session.capture_map_preview(options(raster()), &c).unwrap();
        assert!(capture.prepare().is_err());
        assert_eq!(small.used_bytes(), 0);
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.jobs().list(), jobs);
    }
    #[test]
    fn host_preview_refusal_releases_actual_owners_without_hidden_fallback() {
        use std::sync::{
            Arc,
            atomic::{AtomicU64, Ordering},
        };
        #[derive(Debug)]
        struct Grant {
            bytes: u64,
            live: Arc<AtomicU64>,
        }
        impl carto_terrain::NativeResourceGrant for Grant {}
        impl Drop for Grant {
            fn drop(&mut self) {
                self.live.fetch_sub(self.bytes, Ordering::AcqRel);
            }
        }
        struct Policy(Arc<AtomicU64>);
        impl carto_terrain::NativeResourceAdmission for Policy {
            fn reserve(
                &self,
                request: carto_terrain::NativeResourceRequest,
            ) -> Result<Arc<dyn carto_terrain::NativeResourceGrant>, carto_terrain::TerrainReadError>
            {
                if request.bytes == (MAX_OUTPUT_BYTES * 4) as u64 {
                    return Err(carto_terrain::TerrainReadError::ResourceRefused {
                        reason: "selected model leaves no preview workspace".into(),
                        scope_id: request.context.scope_id(),
                        capacity_epoch: 7,
                    });
                }
                self.0.fetch_add(request.bytes, Ordering::AcqRel);
                Ok(Arc::new(Grant {
                    bytes: request.bytes,
                    live: self.0.clone(),
                }))
            }
            fn capacity_epoch(&self, _: u64) -> u64 {
                7
            }
        }
        let (_dir, session, _) = super::super::tests::setup(TerrainSourceOwnership::ManagedCopy);
        let before = session.project_json().unwrap();
        let jobs = session.jobs().list();
        let budget = carto_terrain::TerrainMemoryBudget::new(512 << 20, u64::MAX).unwrap();
        let live = Arc::new(AtomicU64::new(0));
        budget
            .install_resources(Arc::new(Policy(live.clone())))
            .unwrap();
        let c = MapExportControl::from_terrain(budget.control().with_resource_context(
            NativeResourceContext::new(
                NativeResourceKind::Preview,
                NativeResourcePriority::UserRequest,
                "test preview",
            ),
        ));
        let capture = session.capture_map_preview(options(raster()), &c).unwrap();
        let job = session
            .finish_map_preview(capture.prepare().unwrap())
            .unwrap();
        assert!(
            live.load(Ordering::Acquire) > 0,
            "captured IR owns actual host grants"
        );
        let Err(error) = job.render_preview() else {
            panic!("preview silently changed budget or quality")
        };
        assert_eq!(
            error.native_resource_failure().unwrap().reason,
            "selected model leaves no preview workspace"
        );
        assert_eq!(live.load(Ordering::Acquire), 0);
        assert_eq!(budget.used_bytes(), 0);
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.jobs().list(), jobs);
    }

    #[test]
    fn bounded_preview_writer_refuses_before_unbounded_growth() {
        let mut out = Output::new();
        out.write_all(&vec![7; MAX_OUTPUT_BYTES]).unwrap();
        assert!(out.write_all(&[1]).is_err());
        assert_eq!(out.0.len(), MAX_OUTPUT_BYTES);
    }
}
