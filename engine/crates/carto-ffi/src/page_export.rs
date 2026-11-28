//! Page export through the FFI (#840): `Engine.prepare_page_export` compiles
//! the page under the engine lock and returns a `PageExportJob`, which holds
//! nothing of the engine; `PageExportJob.run` writes the PNG or SVG on the
//! caller's thread (off the main thread) as an `export.page.run` job, as
//! `RasterExportJob.run` does for a map. The result is `PageExport` as JSON
//! (`schemas/art.schema.json`), what `carto page export --json` prints.

use std::path::Path;
use std::sync::Arc;

use carto_session::{
    JobRequest, PageExportFormat, PageExportOptions, SessionError, SvgUnit as CoreSvgUnit,
};

use crate::{Engine, EngineError, ExportListener, SvgUnit, jobs};

/// A captured frame or single-frame page. Writing happens outside the engine lock.
#[derive(uniffi::Object)]
pub struct FrameRasterJob {
    job: carto_session::FrameRasterJob,
    jobs: Arc<carto_session::JobRegistry>,
}

#[uniffi::export]
impl FrameRasterJob {
    pub fn run(
        &self,
        path: String,
        listener: Option<Arc<dyn ExportListener>>,
    ) -> Result<String, EngineError> {
        let result = self
            .job
            .run(
                &self.jobs,
                JobRequest::default(),
                Path::new(&path),
                &mut |p| {
                    listener
                        .as_ref()
                        .is_none_or(|l| l.progress(p.done_rows, p.total_rows))
                },
                &|| listener.as_ref().is_some_and(|l| l.cancel_requested()),
            )?
            .into_new()?;
        serde_json::to_string(&result).map_err(|e| EngineError::from(SessionError::from(e)))
    }
}
#[uniffi::export]
impl Engine {
    pub fn frame_raster_targets(&self) -> Result<String, EngineError> {
        self.with(|s| Ok(serde_json::to_string(&s.frame_raster_targets())?))
    }
    pub fn prepare_frame_raster(
        &self,
        options_json: String,
    ) -> Result<Arc<FrameRasterJob>, EngineError> {
        let options = serde_json::from_str(&options_json).map_err(SessionError::from)?;
        self.with(|s| {
            Ok(Arc::new(FrameRasterJob {
                job: s.prepare_frame_raster(&options)?,
                jobs: s.jobs(),
            }))
        })
    }
}

/// A page export with its page compiled, from `Engine.prepare_page_export`.
#[derive(uniffi::Object)]
pub struct PageExportJob {
    job: carto_session::PageExportJob,
    /// Resolved when `run` starts, as for `RasterExportJob`: a session
    /// replaced between prepare and run must not receive the job.
    jobs: jobs::CurrentRegistry,
}

#[uniffi::export]
impl PageExportJob {
    /// Write the page to `path`, reporting each strip (PNG) or step (SVG)
    /// to `listener`, which can cancel: nothing is then written and an
    /// existing file is untouched. Blocks until done; call it off the main
    /// thread. Returns `PageExport` as JSON.
    pub fn run(
        &self,
        path: String,
        listener: Option<Arc<dyn ExportListener>>,
    ) -> Result<String, EngineError> {
        let mut progress = |p: carto_session::ExportProgress| {
            listener
                .as_ref()
                .is_none_or(|l| l.progress(p.done_rows, p.total_rows))
        };
        let cancelled = || listener.as_ref().is_some_and(|l| l.cancel_requested());
        let done = self
            .job
            .run_registered_unless_cancelled(
                &self.jobs.get(),
                JobRequest::default(),
                Path::new(&path),
                &mut progress,
                &cancelled,
            )?
            .into_new()?;
        serde_json::to_string(&done).map_err(|e| EngineError::from(SessionError::from(e)))
    }
}

#[uniffi::export]
impl Engine {
    /// Compile page `page_id` for export as PNG at `dpi` (`svg` false) or
    /// as SVG with `width`/`height` in `svg_unit` (`Mm` or `Pt`), the trim
    /// box or with `include_bleed` the media box. A missing page, a DPI out
    /// of range or an artwork node that cannot be drawn fails here.
    pub fn prepare_page_export(
        &self,
        page_id: String,
        svg: bool,
        dpi: f64,
        include_bleed: bool,
        svg_unit: SvgUnit,
    ) -> Result<Arc<PageExportJob>, EngineError> {
        let options = PageExportOptions {
            format: if svg {
                PageExportFormat::Svg
            } else {
                PageExportFormat::Png
            },
            dpi,
            include_bleed,
            svg_unit: CoreSvgUnit::from(svg_unit),
            // PNG and SVG draw the glyphs; the font policy is PDF's (#862).
            fonts: Default::default(),
        };
        let job = self.with(|s| s.prepare_page_export(&page_id, &options))?;
        Ok(Arc::new(PageExportJob {
            job,
            jobs: self.jobs.clone(),
        }))
    }
}

/// Several pages into one PDF (#901), from `Engine.prepare_pages_export`:
/// the pages compiled under the engine lock and nothing of the engine.
#[derive(uniffi::Object)]
pub struct PagesExportJob {
    job: carto_session::PagesExportJob,
    /// Resolved when `run` starts, as for `PageExportJob`.
    jobs: jobs::CurrentRegistry,
}

#[uniffi::export]
impl PagesExportJob {
    /// Write the PDF as an `export.pages.run` job. The listener receives
    /// 0 of 2 during effect tile rendering, 1 after document assembly and
    /// 2 after staging. Returning false at any checkpoint cancels before
    /// publication. While admission holds the job, `cancel_requested` polls
    /// the caller's cancellation state.
    /// Blocks until done; call it off the main thread. Returns
    /// `PagesExport` as JSON (`schemas/art.schema.json`).
    pub fn run(
        &self,
        path: String,
        listener: Option<Arc<dyn ExportListener>>,
    ) -> Result<String, EngineError> {
        let mut progress = |p: carto_session::ExportProgress| {
            listener
                .as_ref()
                .is_none_or(|l| l.progress(p.done_rows, p.total_rows))
        };
        let cancelled = || listener.as_ref().is_some_and(|l| l.cancel_requested());
        let done = self
            .job
            .run_registered_unless_cancelled(
                &self.jobs.get(),
                JobRequest::default(),
                Path::new(&path),
                &mut progress,
                &cancelled,
            )?
            .into_new()?;
        serde_json::to_string(&done).map_err(|e| EngineError::from(SessionError::from(e)))
    }
}

#[uniffi::export]
impl Engine {
    /// The ids of the pages `pages` names, in that order: `all` (every
    /// page, in page order), or comma-separated 1-based numbers, ranges
    /// (`1-2`, `1–2`, `3-1`) and page ids, as `carto page export --pages`
    /// reads them. A number out of range or an empty item fails at
    /// `/pages`; an unknown id is a missing page.
    pub fn resolve_page_range(&self, pages: String) -> Result<Vec<String>, EngineError> {
        self.with(|s| {
            Ok(match s.resolve_page_range(&pages)? {
                Some(ids) => ids,
                None => s
                    .page_list()
                    .into_iter()
                    .map(|p| p.id.to_string())
                    .collect(),
            })
        })
    }

    /// Compile the pages `pages` names (see `resolve_page_range`) for one
    /// PDF, each at its trim box or with `include_bleed` its media box,
    /// under the engine lock (map frames and their terrain are built here,
    /// so the engine is busy until this returns). A page listed twice, no
    /// pages, or what the PDF cannot encode on any page fails here, naming
    /// the page, before any job or file.
    pub fn prepare_pages_export(
        &self,
        pages: String,
        include_bleed: bool,
    ) -> Result<Arc<PagesExportJob>, EngineError> {
        self.prepare_pages_export_at_dpi(
            pages,
            include_bleed,
            carto_session::PagesExportOptions::default().effect_dpi,
        )
    }

    /// Compile the selected pages with the requested localized PDF effect resolution.
    pub fn prepare_pages_export_at_dpi(
        &self,
        pages: String,
        include_bleed: bool,
        effect_dpi: f64,
    ) -> Result<Arc<PagesExportJob>, EngineError> {
        // `..Default` keeps every other option (the font policy of #862)
        // at the engine's default.
        let options = carto_session::PagesExportOptions {
            include_bleed,
            effect_dpi,
            ..Default::default()
        };
        let job = self.with(|s| {
            let ids = s.resolve_page_range(&pages)?;
            s.prepare_pages_export(ids.as_deref(), &options)
        })?;
        Ok(Arc::new(PagesExportJob {
            job,
            jobs: self.jobs.clone(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::{Value, json};

    use crate::{Engine, SvgUnit};

    #[test]
    fn a_page_exports_off_the_engine_and_a_missing_page_fails_in_prepare() {
        let engine = Engine::new();
        let page: Value = serde_json::from_str(
            &engine
                .page_add(json!({"size_pt": [144.0, 72.0], "name": "Sheet"}).to_string())
                .unwrap(),
        )
        .unwrap();
        let page_id = page["id"].as_str().unwrap().to_string();
        engine
            .art_add_rect(
                page_id.clone(),
                json!({"at_pt": [36.0, 18.0], "size_pt": [72.0, 36.0], "fill": "#cc3333"})
                    .to_string(),
            )
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let job = engine
            .prepare_page_export(page_id.clone(), false, 300.0, false, SvgUnit::Mm)
            .unwrap();
        // The job holds nothing of the engine: it runs on another thread
        // while the engine stays usable.
        let path = dir.path().join("p.png");
        let worker = {
            let job = Arc::clone(&job);
            let path = path.to_str().unwrap().to_string();
            std::thread::spawn(move || job.run(path, None))
        };
        assert_eq!(engine.page_list().matches("\"id\"").count(), 1);
        let done: Value = serde_json::from_str(&worker.join().unwrap().unwrap()).unwrap();
        assert_eq!(
            (done["width_px"].as_u64(), done["height_px"].as_u64()),
            (Some(600), Some(300))
        );
        assert!(path.exists());
        let svg = engine
            .prepare_page_export(page_id, true, 72.0, false, SvgUnit::Pt)
            .unwrap();
        let svg_path = dir.path().join("p.svg");
        svg.run(svg_path.to_str().unwrap().into(), None).unwrap();
        assert!(
            std::fs::read_to_string(&svg_path)
                .unwrap()
                .contains("width=\"144pt\" height=\"72pt\" viewBox=\"0 0 144 72\"")
        );
        let missing = carto_core::art::PageId::new().to_string();
        let error = engine
            .prepare_page_export(missing.clone(), false, 150.0, false, SvgUnit::Mm)
            .err()
            .expect("a missing page");
        assert!(error.to_string().contains(&missing), "{error}");
    }

    /// Says no to the first step: the export is cancelled between steps.
    struct Refuse;

    impl crate::ExportListener for Refuse {
        fn progress(&self, _done: u32, _total: u32) -> bool {
            false
        }

        fn cancel_requested(&self) -> bool {
            false
        }
    }

    #[test]
    fn pages_export_runs_off_the_engine_and_cancel_keeps_an_existing_pdf_byte_identical() {
        let engine = Engine::new();
        for (name, size) in [("A", [144.0, 72.0]), ("B", [72.0, 144.0])] {
            engine
                .page_add(json!({"size_pt": size, "name": name}).to_string())
                .unwrap();
        }
        let ids = engine.resolve_page_range("all".into()).unwrap();
        assert_eq!(ids.len(), 2);
        assert_eq!(
            engine.resolve_page_range("2–1".into()).unwrap(),
            [ids[1].clone(), ids[0].clone()]
        );
        let refused = engine.resolve_page_range("3".into()).unwrap_err();
        assert!(refused.to_string().contains("no page 3"), "{refused}");
        let twice = engine.prepare_pages_export("1,1".into(), false).err();
        assert!(
            twice.expect("refused").to_string().contains("listed twice"),
            "a page listed twice is refused in prepare"
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("out.pdf");
        let job = engine.prepare_pages_export("1–2".into(), true).unwrap();
        // The job holds nothing of the engine: it runs on another thread
        // while the engine answers.
        let worker = {
            let job = Arc::clone(&job);
            let path = path.to_str().unwrap().to_string();
            std::thread::spawn(move || job.run(path, None))
        };
        assert_eq!(engine.page_list().matches("\"id\"").count(), 2);
        let done: Value = serde_json::from_str(&worker.join().unwrap().unwrap()).unwrap();
        assert_eq!(done["format"], "pdf");
        assert_eq!(done["include_bleed"], true);
        let pages = done["pages"].as_array().unwrap();
        assert_eq!(
            pages
                .iter()
                .map(|p| p["page_id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [ids[0].as_str(), ids[1].as_str()]
        );
        assert!(std::fs::read(&path).unwrap().starts_with(b"%PDF-"));

        std::fs::write(&path, b"older").unwrap();
        let again = engine.prepare_pages_export("all".into(), false).unwrap();
        let cancelled = again.run(path.to_str().unwrap().into(), Some(Arc::new(Refuse)));
        assert!(cancelled.is_err(), "cancelled");
        assert_eq!(std::fs::read(&path).unwrap(), b"older");
        let left: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            left,
            [std::ffi::OsString::from("out.pdf")],
            "no staging left"
        );
    }
}
