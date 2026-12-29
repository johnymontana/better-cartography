use super::*;
use crate::{Started, publication::PublicationStage, terrain_assets::copy_verified};
use carto_core::{
    RasterStyle, Resampling,
    command::{AddLayer, CommitControl},
};

impl Session {
    /// CLI and model clients re-materialize the exact review. A caller cannot
    /// supply a file name, forged output, modified warnings or stale revision.
    pub fn raster_apply(
        &mut self,
        report: RasterReport,
        stop: Arc<AtomicBool>,
    ) -> Result<LayerId, SessionError> {
        if self.document_id() != report.document_id || self.revision() != report.revision {
            return Err(invalid("Document changed. Preview this raster again."));
        }
        let prepared = self
            .capture_raster(report.recipe.request.clone(), stop, Arc::default())?
            .prepare()?;
        if prepared.report() != &report {
            return Err(invalid(
                "Raster review no longer matches. Prepare a fresh preview.",
            ));
        }
        self.insert_prepared_raster(prepared)
    }

    pub fn insert_prepared_raster(
        &mut self,
        prepared: PreparedRaster,
    ) -> Result<LayerId, SessionError> {
        let PreparedRaster {
            report,
            file,
            store,
            incarnation,
            source_state,
            stop,
        } = prepared;
        check(&stop)?;
        if self.document_id() != report.document_id
            || self.revision() != report.revision
            || self.agent_document_control().incarnation_id().to_string() != incarnation
            || self.history.is_open()
        {
            return Err(invalid(
                "This preview belongs to a different document state. Prepare it again.",
            ));
        }
        let request = &report.recipe.request;
        self.check_unlocked(request.source)?;
        let input = self.preparation_input(request.source)?;
        input.validate_categories(request)?;
        if !same_file_state(&source_state, &stamp(&input.path)?)
            || input.class_legend != report.recipe.class_legend
            || report.recipe.input != worker::inspect(&input.path)?
        {
            return Err(invalid("Source changed. Prepare a fresh preview."));
        }
        let style = if let Some(legend) = &report.recipe.class_legend {
            // Restore the exact edition colours even if the catalog has
            // moved on, the source was restyled or the map is offline.
            legend
                .style()
                .ok_or_else(|| invalid("Invalid retained class legend."))?
        } else {
            let mut style = RasterStyle::default_for(request.bands.len() as u32, None);
            style.resampling = if request.categorical {
                Resampling::Nearest
            } else {
                Resampling::Bilinear
            };
            style
        };
        let name = request.name.clone();
        let mut layer = Layer::raster(
            &name,
            RasterSource::File {
                path: PathBuf::from(&file.path),
                managed: Some(file.clone()),
            },
            style,
        );
        let id = layer.id;
        // The receipt describes the grid. Only the source in the verified
        // document can supply publication evidence, including on a rerun.
        let source = self
            .project
            .layer(request.source)
            .ok_or_else(|| SessionError::LayerNotFound(request.source.to_string()))?;
        layer.source = Some(LayerSource::RasterPreparationV1 {
            catalog_snapshot: crate::layer_source::retained_snapshot(source)?,
            recipe: Box::new(report.recipe),
        });
        let mut candidate = self.project.clone();
        candidate
            .attach(None, usize::MAX, layer.clone())
            .map_err(|_| invalid("Cannot add this raster"))?;
        candidate.validate_terrain_storage().map_err(invalid)?;
        if !crate::package_io::fits_after_import(candidate)? {
            return Err(invalid("Raster metadata exceeds the document size limit"));
        }
        let control = CommitControl::default();
        let cancel = stop.clone();
        let gate = control.clone();
        let spec = JobSpec::import("data.raster.apply", JobRequest::default())
            .labelled("Add prepared raster")
            .for_layer(id)
            .run_inline()
            .on_cancel(move || {
                gate.stop();
                cancel.store(true, Ordering::Release);
            });
        let JobTicket::New(job) = self.register_job_with_read_cancellation(spec, &stop)? else {
            return Err(invalid("Cannot register raster adoption"));
        };
        let result = (|| {
            job.start_unless_cancelled(&|| stop.load(Ordering::Acquire))?;
            self.ensure_raster_database()?;
            let mut assets = Some(
                self.terrain_assets
                    .prepare_adoption(&store, std::slice::from_ref(&file))?,
            );
            let current = &mut self.terrain_assets;
            let result = self.history.transaction_for_with_job_publication(
                &mut self.project,
                format!("Add “{name}”"),
                None,
                Some(&control),
                |history, project| {
                    check(&stop)?;
                    history.execute(project, Box::new(AddLayer { layer, index: None }))?;
                    check(&stop)
                },
                || assets.take().map(|next| std::mem::replace(current, next)),
            );
            if result.is_err()
                && self.project.layer(id).is_some()
                && let Some(assets) = assets.take()
            {
                self.terrain_assets = assets;
            }
            self.after_history();
            result?;
            Ok(id)
        })();
        let value = result
            .as_ref()
            .ok()
            .map(|id| serde_json::json!({"layer_id":id}));
        job.finish(result, vec![], value)
    }

    /// Deliver the reviewed bytes, never a display rendering or an implicit
    /// recomputation. Only a new TIFF in an existing directory is allowed.
    pub fn export_prepared_raster(
        &mut self,
        id: LayerId,
        path: &Path,
    ) -> Result<bool, SessionError> {
        let layer = self
            .project
            .layer(id)
            .ok_or_else(|| SessionError::LayerNotFound(id.to_string()))?;
        let (
            Some(LayerSource::RasterPreparationV1 { recipe, .. }),
            LayerKind::Raster {
                source:
                    RasterSource::File {
                        managed: Some(file),
                        ..
                    },
                ..
            },
        ) = (&layer.source, &layer.kind)
        else {
            return Err(invalid("Select a prepared raster before exporting"));
        };
        recipe.validate_for(layer).map_err(invalid)?;
        let source = self.preparation_input(id)?.path;
        let file = file.clone();
        if !path.is_absolute()
            || !path
                .extension()
                .is_some_and(|s| matches!(s.to_ascii_lowercase().to_str(), Some("tif" | "tiff")))
        {
            return Err(invalid("Choose an absolute .tif or .tiff output path"));
        }
        let parent = path
            .parent()
            .ok_or_else(|| invalid("Missing output directory"))?
            .canonicalize()
            .map_err(invalid)?;
        if parent.ancestors().any(|dir| {
            dir.extension()
                .is_some_and(|v| v.eq_ignore_ascii_case(carto_core::package::EXTENSION))
        }) || self
            .package_dir()
            .and_then(|p| p.canonicalize().ok())
            .is_some_and(|p| parent.starts_with(p))
        {
            return Err(invalid("Export outside the document package"));
        }
        crate::page_export::ensure_no_pam_destination(path)?;
        for ext in ["msk", "ovr"] {
            if path
                .with_added_extension(ext)
                .try_exists()
                .map_err(invalid)?
            {
                return Err(invalid(
                    "Choose a filename without external masks or overviews",
                ));
            }
        }
        let started = self.run_inline_staged(
            JobSpec::export_to("data.raster.export", path, JobRequest::default()),
            |_| {
                let stage = PublicationStage::new_absent(path)?;
                let control = TerrainReadControl::with_cancellation(64 << 20, Arc::default())?;
                copy_verified(&source, stage.candidate(), Some(&file), &control)?;
                fs::File::open(stage.candidate())
                    .and_then(|f| f.sync_all())
                    .map_err(invalid)?;
                Ok((stage, true))
            },
            |value| serde_json::json!(value),
            |_, _| {},
        )?;
        match started {
            Started::New(ok) => Ok(ok),
            Started::Existing(_) => Err(invalid("Export already registered")),
        }
    }
}
