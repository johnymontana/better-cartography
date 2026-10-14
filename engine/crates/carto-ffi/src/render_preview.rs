//! Read-only agent/native previews. Capture/finish hold the engine briefly;
//! SQL, terrain sampling and encoding own immutable input outside that lock.
use crate::{Engine, EngineError, SvgDocument, SvgOptions, ViewExtent};
use base64::Engine as _;
use carto_session::{InvokeRequest, InvokeTransport, PreparedInvocation};
use serde_json::{Value, json};

impl Engine {
    /// Only orchestration lives in FFI: shared Session owns all schema/policy,
    /// immutable work, resource/cancellation and exact-source outcome checks.
    pub(crate) fn complete_prepared_invocation(
        &self,
        prepared: PreparedInvocation,
    ) -> Result<InvokeTransport, EngineError> {
        let preview = match prepared {
            PreparedInvocation::Complete(outcome) => return Ok(outcome),
            PreparedInvocation::Preview(preview) => preview,
        };
        let prepared = match preview.prepare() {
            Ok(prepared) => prepared,
            Err(outcome) => return Ok(outcome),
        };
        let rendering =
            match self.with(|session| Ok(session.finish_preview_preparation(prepared)))? {
                Ok(rendering) => rendering,
                Err(outcome) => return Ok(outcome),
            };
        let completed = match rendering.render() {
            Ok(completed) => completed,
            Err(outcome) => return Ok(outcome),
        };
        self.with(|session| Ok(session.finish_preview_invocation(completed)))
    }
    fn map_preview_call(
        &self,
        operation: &str,
        args: Value,
    ) -> Result<InvokeTransport, EngineError> {
        let prepared = self
            .with(|session| Ok(session.prepare_invocation(InvokeRequest::new(operation, args))))?;
        self.complete_prepared_invocation(prepared)
    }
}
fn with_extent(args: &mut Value, extent: Option<ViewExtent>) {
    if let Some(extent) = extent {
        args["extent"] = json!({"min_x":extent.min_x,"min_y":extent.min_y,"max_x":extent.max_x,"max_y":extent.max_y});
    }
}
fn preview_string(outcome: &InvokeTransport) -> Result<&str, EngineError> {
    match outcome.outcome() {
        carto_session::Outcome::Success { result, .. } => result.as_str().ok_or_else(|| {
            EngineError::Failed("Preview returned an invalid transport payload".into())
        }),
        carto_session::Outcome::Failed { message } => Err(EngineError::Failed(message.clone())),
        carto_session::Outcome::Cancelled { .. } => {
            Err(EngineError::Failed("Preview was cancelled".into()))
        }
        carto_session::Outcome::StaleRevision { .. } => Err(EngineError::Failed(
            "The map changed while the preview was running; try again".into(),
        )),
        carto_session::Outcome::ValidationError { errors } => Err(EngineError::Failed(
            errors
                .iter()
                .map(|error| format!("{}: {}", error.path, error.message))
                .collect::<Vec<_>>()
                .join("; "),
        )),
        carto_session::Outcome::Unavailable { .. } => Err(EngineError::Failed(
            "The requested preview backend is unavailable in this build".into(),
        )),
        _ => Err(EngineError::Failed(
            "This document cannot produce the requested preview; reopen it and retry".into(),
        )),
    }
}
#[uniffi::export]
impl Engine {
    /// The exact bounded read-only render.png.render result, returned as native
    /// bytes. The native grant survives decoding and the final FFI handoff.
    pub fn render_map_png(
        &self,
        width: u32,
        height: u32,
        extent: Option<ViewExtent>,
    ) -> Result<Vec<u8>, EngineError> {
        let mut args = json!({"width":width,"height":height,"gpu":false});
        with_extent(&mut args, extent);
        let outcome = self.map_preview_call("render.png.render", args)?;
        base64::engine::general_purpose::STANDARD
            .decode(preview_string(&outcome)?)
            .map_err(|error| EngineError::Failed(error.to_string()))
    }
    /// Same closed self-contained SVG preview as the agent; no external files.
    pub fn render_map_svg(
        &self,
        width: u32,
        height: u32,
        options: SvgOptions,
    ) -> Result<SvgDocument, EngineError> {
        if options.link_prefix.is_some() {
            return Err(EngineError::Failed(
                "Read-only SVG embeds its images; use export for linked companions".into(),
            ));
        }
        let unit = match options.unit {
            crate::SvgUnit::Px => "px",
            crate::SvgUnit::Pt => "pt",
            crate::SvgUnit::Mm => "mm",
        };
        let mut args = json!({"width":width,"height":height,"options":{"precision":options.precision,"unit":unit,"illustrator":options.illustrator,"outline_text":options.outline_text}});
        with_extent(&mut args, options.extent);
        let outcome = self.map_preview_call("render.svg.render", args)?;
        Ok(SvgDocument {
            svg: preview_string(&outcome)?.to_string(),
            linked_images: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SvgUnit;
    use base64::Engine as _;
    use serde_json::{Value, json};
    #[test]
    fn native_preview_wrappers_match_invoke_and_preserve_document_history() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("square.geojson");
        std::fs::write(&source,r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},"geometry":{"type":"Polygon","coordinates":[[[0,0],[1,0],[1,1],[0,1],[0,0]]]}}]}"#).unwrap();
        let engine = Engine::new();
        engine
            .import_vector(source.to_string_lossy().into_owned(), None)
            .unwrap();
        let extent = ViewExtent {
            min_x: -0.25,
            min_y: -0.5,
            max_x: 1.25,
            max_y: 1.5,
        };
        let before = engine.project_json().unwrap();
        let undo = engine
            .with(|s| {
                Ok((
                    s.revision(),
                    s.undo_label().map(str::to_owned),
                    s.jobs().list(),
                ))
            })
            .unwrap();
        let direct = engine.render_map_png(48, 32, Some(extent)).unwrap();
        let args = json!({"width":48,"height":32,"gpu":false,"extent":{"min_x":extent.min_x,"min_y":extent.min_y,"max_x":extent.max_x,"max_y":extent.max_y}});
        let wire: Value = serde_json::from_str(
            &engine
                .invoke("render.png.render".into(), args.to_string(), None, None)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(wire["outcome"], "success");
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(wire["result"].as_str().unwrap())
                .unwrap(),
            direct
        );
        for unit in [SvgUnit::Px, SvgUnit::Pt, SvgUnit::Mm] {
            let name = match unit {
                SvgUnit::Px => "px",
                SvgUnit::Pt => "pt",
                SvgUnit::Mm => "mm",
            };
            let direct = engine
                .render_map_svg(
                    48,
                    32,
                    SvgOptions {
                        precision: 3,
                        unit,
                        illustrator: true,
                        link_prefix: None,
                        outline_text: true,
                        extent: Some(extent),
                    },
                )
                .unwrap();
            let mut svg_args = args.clone();
            svg_args.as_object_mut().unwrap().remove("gpu");
            svg_args["options"] =
                json!({"precision":3,"unit":name,"illustrator":true,"outline_text":true});
            let wire: Value = serde_json::from_str(
                &engine
                    .invoke("render.svg.render".into(), svg_args.to_string(), None, None)
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(wire["outcome"], "success");
            assert_eq!(wire["result"], direct.svg);
            assert!(direct.linked_images.is_empty());
        }
        assert_eq!(engine.project_json().unwrap(), before);
        assert_eq!(
            engine
                .with(|s| Ok((
                    s.revision(),
                    s.undo_label().map(str::to_owned),
                    s.jobs().list()
                )))
                .unwrap(),
            undo
        );
        assert!(engine.render_map_png(1025, 8, None).is_err());
        assert!(
            engine
                .render_map_svg(
                    8,
                    8,
                    SvgOptions {
                        precision: 2,
                        unit: SvgUnit::Px,
                        illustrator: false,
                        link_prefix: Some("file-".into()),
                        outline_text: false,
                        extent: None
                    }
                )
                .is_err()
        );
        assert_eq!(engine.project_json().unwrap(), before);
    }
}
