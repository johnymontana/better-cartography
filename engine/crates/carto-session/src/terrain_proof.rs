//! Revision-bound CPU proof and export. Only cropped views leave the preview
//! object. Publication always builds its own private native-resolution plates.
use crate::{
    JobHandle, JobId, JobKind, JobRequest, JobSpec, JobTicket, PreflightBasis, Session,
    SessionError, Started, scene_plate::PagePlates, scene_surface::SceneSurfaceSnapshot,
};
use carto_core::{Color, art::PageId, display_list::DisplayList};
use carto_render::{SceneOptions, page::compile_page_canvas, raster::SampleDepth};
use carto_terrain::{TerrainMemoryReservation, TerrainReadControl};
use serde::Serialize;
use std::sync::Mutex;

mod admission;
mod export;
mod png_export;
mod svg_export;
pub use png_export::{
    IssuedTerrainPng, PreparedTerrainPng, TerrainPngOptions, TerrainPngReport, TerrainPngSnapshot,
    parse_terrain_png_review, terrain_png_preflight,
};
pub use svg_export::{
    IssuedTerrainSvg, PreparedTerrainSvg, TerrainSvgOptions, TerrainSvgReport, TerrainSvgSnapshot,
    parse_terrain_svg_review, terrain_svg_preflight,
};

pub const PROOF_MEMORY_BYTES: u64 = 1 << 30;
const DISK_LIMIT: u64 = 1 << 30;
const MAX_VIEW_PIXELS: u64 = 2_097_152;

fn fail(message: impl Into<String>) -> SessionError {
    SessionError::Other(message.into())
}

#[derive(Debug, Clone, Serialize)]
pub struct TerrainProofUsage {
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub tile_side: u32,
    pub tiles: u32,
    pub frames: u32,
    pub disk_bytes: u64,
    pub peak_memory_bytes: u64,
    pub revision: u64,
    pub warnings: Vec<String>,
}

struct Source {
    shadow: Session,
    database: Option<carto_data::DatabaseReadCapture>,
    page: PageId,
    inputs: Vec<SceneSurfaceSnapshot>,
}

struct PlateContext {
    usage: TerrainProofUsage,
    basis: PreflightBasis,
    plates: PagePlates,
    control: TerrainReadControl,
    _memory: TerrainMemoryReservation,
    _artwork: Vec<TerrainMemoryReservation>,
}

pub struct TerrainProofSnapshot {
    job: JobHandle,
    source: Source,
    context: PlateContext,
}

pub struct PreparedTerrainProof {
    job: JobHandle,
    proof: TerrainPageProof,
}

pub struct TerrainPageProof {
    context: PlateContext,
    // Workers may read the same page concurrently. Bind only one crop to
    // its image slots at a time. Never lock this mutex under the session.
    list: Mutex<DisplayList>,
}

impl Session {
    pub fn snapshot_terrain_proof(
        &self,
        page_id: &str,
        expected_revision: u64,
        dpi: u32,
        tile_side: u32,
        control: TerrainReadControl,
    ) -> Result<TerrainProofSnapshot, SessionError> {
        self.capture_terrain_proof(
            page_id,
            expected_revision,
            dpi,
            tile_side,
            control,
            JobRequest::default(),
        )?
        .into_new()
    }

    pub(crate) fn capture_terrain_proof(
        &self,
        page_id: &str,
        expected_revision: u64,
        dpi: u32,
        tile_side: u32,
        control: TerrainReadControl,
        request: JobRequest,
    ) -> Result<Started<TerrainProofSnapshot>, SessionError> {
        let mut spec = JobSpec::import("page.terrain_proof.preview", request)
            .labelled("Prepare terrain proof");
        spec.kind = JobKind::Terrain;
        self.capture_proof_job(page_id, expected_revision, dpi, tile_side, control, spec)
    }

    fn capture_proof_job(
        &self,
        page_id: &str,
        expected_revision: u64,
        dpi: u32,
        tile_side: u32,
        control: TerrainReadControl,
        job_spec: JobSpec,
    ) -> Result<Started<TerrainProofSnapshot>, SessionError> {
        self.check_revision(Some(expected_revision))?;
        control.check_cancelled()?;
        if control.max_bytes() > PROOF_MEMORY_BYTES
            || !(72..=450).contains(&dpi)
            || !matches!(tile_side, 256 | 512 | 1024)
        {
            return Err(fail(
                "Choose 72–450 ppi and 256, 512 or 1,024 pixel tiles within the 1 GiB proof budget.",
            ));
        }
        let page = self.existing_page(page_id)?;
        let sheet = self
            .project
            .page(page)
            .ok_or_else(|| SessionError::PageNotFound(page_id.into()))?;
        let (width, height) = crate::page_export::pixels(sheet.size_pt, f64::from(dpi))?;
        let cancel = control.clone();
        let mut spec = job_spec.on_cancel(move || cancel.cancel());
        // The local assistant may invoke this while holding the document. Never
        // wait for a held admission from that path. Native reads still run off-lock.
        spec.inline = true;
        let job =
            match self.register_job_with_read_cancellation(spec, control.cancellation_token())? {
                JobTicket::New(handle) => handle,
                JobTicket::Existing(record) => return Ok(Started::Existing(record)),
            };
        let capture = (|| {
            let memory = control.reserve_bytes(2 << 20)?;
            let plates =
                PagePlates::new(&self.project, page, f64::from(dpi), tile_side, DISK_LIMIT)?;
            let inputs = plates
                .scenes()
                .into_iter()
                .map(|id| self.snapshot_plate_surface(id, control.clone()))
                .collect::<Result<Vec<_>, _>>()?;
            if inputs.is_empty() {
                return Err(fail("Choose a page with a visible terrain frame."));
            }
            let source = Source {
                shadow: self.proposal_shadow(),
                database: self
                    .db
                    .as_ref()
                    .map(|db| db.capture_read_snapshot())
                    .transpose()?,
                page,
                inputs,
            };
            let context = PlateContext {
                usage: TerrainProofUsage {
                    width,
                    height,
                    dpi,
                    tile_side,
                    tiles: 0,
                    frames: 0,
                    disk_bytes: 0,
                    peak_memory_bytes: 0,
                    revision: expected_revision,
                    warnings: vec![],
                },
                basis: self.preflight_snapshot().basis(),
                plates,
                control,
                _memory: memory,
                _artwork: vec![],
            };
            Ok((source, context))
        })();
        match capture {
            Ok((source, context)) => Ok(Started::New(TerrainProofSnapshot {
                job,
                source,
                context,
            })),
            Err(error) => job.finish(Err(error), vec![], None),
        }
    }

    pub fn finish_terrain_proof(
        &self,
        prepared: PreparedTerrainProof,
    ) -> Result<TerrainPageProof, SessionError> {
        let PreparedTerrainProof { job, mut proof } = prepared;
        let result = (|| {
            proof.context.control.check_cancelled()?;
            proof.context.basis.verify(self)?;
            proof.context.plates.finish(self)?;
            proof.verify(self)?;
            Ok(proof)
        })();
        let summary=result.as_ref().ok().map(|p|serde_json::json!({"width":p.context.usage.width,"height":p.context.usage.height,"tiles":p.context.usage.tiles}));
        job.finish(result, vec![], summary)
    }
}

impl TerrainProofSnapshot {
    pub fn job_id(&self) -> &JobId {
        self.job.id()
    }

    pub fn prepare(self) -> Result<PreparedTerrainProof, SessionError> {
        self.prepare_with(|_, _| Ok(())).map(|(proof, ())| proof)
    }

    fn prepare_with<T>(
        self,
        inspect: impl FnOnce(&JobHandle, &TerrainReadControl) -> Result<T, SessionError>,
    ) -> Result<(PreparedTerrainProof, T), SessionError> {
        let Self {
            job,
            source,
            mut context,
        } = self;
        let control = &context.control;
        job.start_unless_cancelled(&|| control.check_cancelled().is_err())?;
        let built = (|| {
            let Source {
                shadow,
                database,
                page,
                inputs,
            } = source;
            let total = inputs.len() as u64 + 1;
            let sheet = shadow
                .project
                .page(page)
                .ok_or_else(|| SessionError::PageNotFound(page.to_string()))?;
            context._artwork = admission::admit(&shadow, sheet, control)?;
            let inspected = inspect(&job, control)?;
            control.check_cancelled()?;
            context.plates.prepare_labels(&shadow.project, control)?;
            for (index, input) in inputs.into_iter().enumerate() {
                control.check_cancelled()?;
                job.progress("terrain", index as u64, Some(total));
                context.plates.add(input.prepare()?)?;
            }
            job.progress("artwork", total - 1, Some(total));
            control.check_cancelled()?;
            let read = database
                .map(carto_data::DatabaseReadCapture::prepare)
                .transpose()?;
            let options = SceneOptions {
                offline: true,
                ..shadow.export_scene_options()
            };
            let mut list = compile_page_canvas(
                &shadow.project,
                read.as_ref().map(|v| v.database()),
                page,
                &options,
                &context.plates.images()?,
            )
            .map_err(|e| fail(format!("Could not compose this proof. {e}")))?;
            if crate::page_canvas::needs_relief(&list) {
                let sheet = shadow
                    .project
                    .page(page)
                    .ok_or_else(|| SessionError::PageNotFound(page.to_string()))?;
                shadow.hydrate_page_terrain_controlled(
                    sheet,
                    &mut list,
                    Some(control.clone()),
                    None,
                )?;
            }
            if crate::page_canvas::needs_relief(&list)
                || list.warnings.iter().any(|s| {
                    s.contains("” is not drawn:") || s.contains("is waiting for a preview")
                })
            {
                return Err(fail(list.warnings.join(" ")));
            }
            if let Some(snapshot) = read {
                snapshot.validate()?;
            }
            control.check_cancelled()?;
            let stats = context.plates.usage();
            context.usage.tiles = stats.tiles;
            context.usage.frames = stats.frames;
            context.usage.tile_side = stats.tile_side;
            context.usage.disk_bytes = stats.disk_bytes;
            context.usage.peak_memory_bytes = stats.peak_memory_bytes.max(control.peak_bytes());
            context.usage.warnings = list.warnings.clone();
            context
                .usage
                .warnings
                .extend_from_slice(context.plates.warnings());
            Ok((list, inspected))
        })();
        match built {
            Ok((list, inspected)) => Ok((
                PreparedTerrainProof {
                    job,
                    proof: TerrainPageProof {
                        context,
                        list: Mutex::new(list),
                    },
                },
                inspected,
            )),
            Err(error) => job.finish(Err(error), vec![], None),
        }
    }
}

impl TerrainPageProof {
    pub fn usage(&self) -> TerrainProofUsage {
        let mut result = self.context.usage.clone();
        result.peak_memory_bytes = result
            .peak_memory_bytes
            .max(self.context.control.peak_bytes());
        result
    }

    pub fn verify(&self, session: &Session) -> Result<(), SessionError> {
        self.context.control.check_cancelled()?;
        self.context.basis.verify(session)?;
        self.context.plates.verify(session)
    }

    /// Fit and actual size use the same plate as 1:1 inspection. The only
    /// resampling is requested explicitly by the viewer. The origin of the
    /// crop stays on the native lattice, even at fractional display scale.
    pub fn read_png(&self, crop: [u32; 4], out: [u32; 2]) -> Result<Vec<u8>, SessionError> {
        let [x, y, w, h] = crop;
        let [ow, oh] = out;
        let n = u64::from(ow) * u64::from(oh);
        let usage = &self.context.usage;
        if n == 0
            || n > MAX_VIEW_PIXELS
            || ow > 2048
            || oh > 2048
            || ow > w
            || oh > h
            || x.checked_add(w).is_none_or(|v| v > usage.width)
            || y.checked_add(h).is_none_or(|v| v > usage.height)
        {
            return Err(fail(
                "Choose a region inside the sheet up to 2,048 pixels per side and two megapixels of output.",
            ));
        }
        let scale = [f64::from(ow) / f64::from(w), f64::from(oh) / f64::from(h)];
        let control = &self.context.control;
        control.check_cancelled()?;
        let mut list = self
            .list
            .lock()
            .map_err(|_| fail("Prepare the proof again."))?;
        // RGBA readback, draw surface, encoded PNG, encoder workspace and
        // the host bridge's copy. Plate windows hold their own reservations.
        let _memory = control.reserve_bytes(
            (n * 24 + (2 << 20)).saturating_add(admission::surface_bytes(&list.root, n)),
        )?;
        let strip = self
            .context
            .plates
            .with_crop(&mut list, crop, scale, control, |list| {
                let pixels = scale.map(|v| v * f64::from(usage.dpi) / 72.);
                carto_render::raster::render_export_window(
                    list,
                    [f64::from(x) * scale[0], f64::from(y) * scale[1]],
                    out,
                    pixels,
                    Some(Color::rgb(255, 255, 255)),
                    SampleDepth::Eight,
                    control,
                )
                .map_err(Into::into)
            })?;
        drop(list);
        let mut bytes = Vec::with_capacity((n * 5 + 65536) as usize);
        {
            let mut encoder = png::Encoder::new(&mut bytes, ow, oh);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
            encoder.set_compression(png::Compression::Fast);
            let mut writer = encoder.write_header().map_err(|e| fail(e.to_string()))?;
            writer
                .write_image_data(&strip.rgba)
                .map_err(|e| fail(e.to_string()))?;
            writer.finish().map_err(|e| fail(e.to_string()))?;
        }
        control.check_cancelled()?;
        Ok(bytes)
    }
}

impl TerrainPageProof {
    /// Compare renders without persisting an unmarked draft or its source material.
    pub fn check_crop(
        &self,
        session: &Session,
        region: Option<[u32; 4]>,
    ) -> Result<serde_json::Value, SessionError> {
        use sha2::{Digest, Sha256};
        self.verify(session)?;
        let u = &self.context.usage;
        let crop = region.unwrap_or([0, 0, u.width, u.height]);
        let size = if region.is_some() {
            [crop[2], crop[3]]
        } else {
            let k = (1200. / f64::from(u.width.max(u.height))).min(1.);
            [u.width, u.height].map(|n| (k * f64::from(n)).round().max(1.) as u32)
        };
        let bytes = self.read_png(crop, size)?;
        self.verify(session)?;
        Ok(
            serde_json::json!({"draft":true,"usage":self.usage(),"crop":crop,"output_size":size,
            "png_sha256":format!("{:x}",Sha256::digest(bytes))}),
        )
    }
}
