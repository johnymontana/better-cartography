use super::{
    MapExportFormat, MapExportJob,
    publication::StagedExport,
    raster::{ExportStrips, ExportWork, MapExportResult, TILE},
    timing::Phase,
};
use crate::{ExportProgress, SessionError};
use carto_core::display_list::{Group, ImageItem, Item, Path as ClipPath};
use carto_render::{
    RenderError, SvgImages,
    svg::{SvgStream, write_svg_stream_header},
};
use std::{
    io::{Read, Seek, Write},
    path::Path,
};

fn failure(e: impl std::fmt::Display) -> RenderError {
    RenderError::Build(e.to_string())
}
fn io(e: std::io::Error) -> SessionError {
    SessionError::Other(e.to_string())
}

impl MapExportJob {
    pub(super) fn run_svg(
        self,
        path: &Path,
        progress: &mut dyn FnMut(ExportProgress) -> bool,
        job: Option<&crate::JobHandle>,
    ) -> Result<MapExportResult, SessionError> {
        let agent = self.agent.clone();
        let MapExportFormat::Svg(options) = self.options.format else {
            unreachable!()
        };
        let measurement = self.measurement.clone();
        let layout = self.layout;
        let control = self.control.clone();
        let mut staged = StagedExport::new(path, &control).map_err(io)?;
        let mut writer_options = options.writer_options(path);
        if options.link_images {
            writer_options.images = SvgImages::Link {
                prefix: format!("{}-image-", staged.generation()),
            };
        }
        // Definitions, IDs and temporary XML copies have a separate retained
        // allowance; per-image PNG/base64 scratch is leased at encoding time.
        let _xml_memory = control.reserve_bytes(128 << 20)?;
        let xml_admission = std::sync::Arc::new(
            carto_render::export_admission::ExportSceneAdmission::new(control.clone(), 64 << 20),
        );
        let mut worker = ExportStrips::new(self, 8, None)?;
        let scene = std::mem::take(&mut worker.scene);
        let total_rows = layout
            .height
            .div_ceil(TILE)
            .saturating_mul(worker.terrain.len() as u32)
            .max(1);
        let mut done_rows = 0;
        let mut warnings = scene.warnings.clone();
        let mut work = ExportWork::new(&measurement);
        let mut body = tempfile::tempfile().map_err(io)?;
        let mut image_sink = |image: carto_render::LinkedImage| -> Result<(), RenderError> {
            control.check_cancelled().map_err(failure)?;
            let target = path.parent().unwrap_or(Path::new("")).join(image.path);
            let output = staged.companion(target).map_err(failure)?;
            std::fs::write(output, image.png).map_err(failure)
        };
        let mut fragments = |group: &Group,
                             emit: &mut dyn FnMut(&Item) -> Result<(), RenderError>|
         -> Result<(), RenderError> {
            let Some((_, terrain)) = worker
                .terrain
                .iter_mut()
                .find(|(id, _)| group.id.as_deref() == Some(&id.to_string()))
            else {
                return Ok(());
            };
            for y in (0..layout.height).step_by(TILE as usize) {
                for x in (0..layout.width).step_by(TILE as usize) {
                    control.check_cancelled().map_err(failure)?;
                    let width = TILE.min(layout.width - x);
                    let height = TILE.min(layout.height - y);
                    let left = x.saturating_sub(1);
                    let top = y.saturating_sub(1);
                    let right = (x + width + 1).min(layout.width);
                    let bottom = (y + height + 1).min(layout.height);
                    let grid = layout
                        .grid(left, top, right - left, bottom - top)
                        .map_err(failure)?;
                    let rendered = work
                        .render(terrain, &mut worker.executor, grid)
                        .map_err(failure)?;
                    for reason in rendered.stats.fallback_reasons.as_slice() {
                        if !warnings.contains(reason) && warnings.len() < 128 {
                            warnings.push(reason.clone());
                        }
                    }
                    let dest = layout
                        .grid(x, y, width, height)
                        .map_err(failure)?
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
                done_rows += 1;
                if !progress(ExportProgress {
                    done_rows,
                    total_rows,
                }) {
                    control.cancel();
                }
                control.check_cancelled().map_err(failure)?;
            }
            Ok(())
        };
        let mut check = || control.check_cancelled().map_err(failure);
        let stream_span = measurement.phase(Phase::SvgStream);
        let header = write_svg_stream_header(
            &scene,
            layout.page_points,
            None,
            &writer_options,
            SvgStream {
                body: &mut body,
                image: &mut image_sink,
                terrain: &mut fragments,
                check: &mut check,
                admission: xml_admission,
                control: control.clone(),
            },
        )?;
        // Spool and final writer each use only a fixed copy buffer. No complete
        // map raster, base64 payload set or XML body is retained in memory.
        let mut out = std::io::BufWriter::new(std::fs::File::create(staged.main()).map_err(io)?);
        out.write_all(header.as_bytes()).map_err(io)?;
        body.rewind().map_err(io)?;
        let mut buffer = [0u8; 64 * 1024];
        loop {
            control.check_cancelled()?;
            let count = body.read(&mut buffer).map_err(io)?;
            if count == 0 {
                break;
            }
            out.write_all(&buffer[..count]).map_err(io)?;
        }
        out.write_all(b"</svg>\n").map_err(io)?;
        out.flush().map_err(io)?;
        drop(out);
        drop(stream_span);
        // The scene moved out of the worker; destroy its IR before the worker
        // releases the corresponding scene-memory grant.
        drop(scene);
        drop(worker);
        let publication_span = measurement.phase(Phase::Publication);
        let publication = staged.publish_issued(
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
