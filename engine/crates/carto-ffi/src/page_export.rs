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
}
