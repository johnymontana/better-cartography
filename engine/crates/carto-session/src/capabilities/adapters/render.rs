//! Read-only render adapters (#506), through shared captured map IR.
use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::invoke::Outcome;
use crate::map_export::{
    MAX_PREVIEW_SIDE, MapExportControl, MapExportFormat, MapExportOptions, PreviewSvgOptions,
};
use crate::{Bbox, ExportSize, RasterExportOptions, Session, SessionError};
use base64::Engine as _;

pub(crate) enum RenderInput {
    Immediate(crate::InvokeTransport),
    Capture {
        capture: Box<crate::map_export::MapExportCapture>,
        gpu: bool,
    },
}
pub(crate) fn complete_render_output(
    id: &str,
    revision: u64,
    preview: crate::map_export::MapPreview,
) -> Result<(crate::InvokeTransport, Vec<String>), SessionError> {
    let width = preview.width;
    let height = preview.height;
    let (result, format) = if id.starts_with("render.png") {
        (
            base64::engine::general_purpose::STANDARD.encode(preview.png().ok_or_else(|| {
                SessionError::Other("PNG preview returned another format".into())
            })?),
            "PNG",
        )
    } else {
        (
            preview
                .svg()
                .ok_or_else(|| SessionError::Other("SVG preview returned another format".into()))?
                .svg
                .clone(),
            "self-contained SVG",
        )
    };
    let warnings = preview.warnings.clone();
    let transport = crate::InvokeTransport::from_parts(
        Outcome::Success {
            revision,
            result: result.into(),
            summary: format!(
                "{width} × {height} {format} preview with Final relief; document unchanged"
            ),
        },
        Some(preview.into_output_lease()),
    );
    Ok((transport, warnings))
}
fn dimensions(args: &mut Arguments) -> Result<(u32, u32), SessionError> {
    let width: u32 = args.get("width")?;
    let height: u32 = args.get("height")?;
    for (name, value) in [("width", width), ("height", height)] {
        if value == 0 || value > MAX_PREVIEW_SIDE {
            return Err(args.refuse(name, "range", format!("a preview {name} must be 1 to {MAX_PREVIEW_SIDE}; use export for a larger image")));
        }
    }
    Ok((width, height))
}
fn extent(args: &mut Arguments, width: u32, height: u32) -> Result<Option<Bbox>, SessionError> {
    let extent: Option<Bbox> = args.opt("extent")?;
    if let Some(extent) = extent
        && (!extent.is_valid()
            || !extent.width().is_finite()
            || !extent.height().is_finite()
            || !crate::fit_extent(extent, width.into(), height.into()).is_valid()
            || !crate::fit_extent(extent, width.into(), height.into())
                .width()
                .is_finite()
            || !crate::fit_extent(extent, width.into(), height.into())
                .height()
                .is_finite())
    {
        return Err(args.refuse(
            "extent",
            "range",
            "extent must have finite increasing bounds and finite dimensions".into(),
        ));
    }
    Ok(extent)
}
pub(crate) fn prepare_render_input(
    s: &Session,
    id: &str,
    args: &mut Arguments,
    control: &MapExportControl,
) -> Result<RenderInput, SessionError> {
    if let Some(outcome) = crate::output::network_denial(s, id, None, false, control.terrain())? {
        return Ok(RenderInput::Immediate(outcome.into()));
    }
    let (width, height) = dimensions(args)?;
    let extent = extent(args, width, height)?;
    let (format, gpu) = if id.starts_with("render.png") {
        let gpu = args.opt_bool("gpu")?.unwrap_or(false);
        if gpu {
            #[cfg(not(feature = "offscreen"))]
            return Ok(RenderInput::Immediate(
                Outcome::Unavailable {
                    state: "gpu-backend-not-built".into(),
                    owner: Some("#506".into()),
                    milestone: None,
                }
                .into(),
            ));
        }
        (
            MapExportOptions::from(RasterExportOptions::default()).format,
            gpu,
        )
    } else {
        let options: PreviewSvgOptions = args.opt("options")?.unwrap_or_default();
        (MapExportFormat::Svg(options.into()), false)
    };
    let capture = s.capture_map_preview(
        MapExportOptions {
            size: ExportSize::Pixels {
                width,
                height,
                dpi: 72.,
            },
            extent,
            format,
            terrain_layer: None,
        },
        control,
    )?;
    let capture = if matches!(id, "render.png_remote.render" | "render.svg_remote.render") {
        capture
    } else {
        capture.with_url_resolver(crate::terrain::local_only_url_resolver())
    };
    Ok(RenderInput::Capture {
        capture: Box::new(capture),
        gpu,
    })
}
fn run_now(s: &mut Session, id: &str, args: &mut Arguments) -> Result<Reply, SessionError> {
    let control = MapExportControl::preview()?;
    let agent = s.active_agent_run();
    let _cancel = agent
        .as_ref()
        .map(|agent| agent.track_read_cancellation(control.terrain().cancellation_token()))
        .transpose()?;
    let (capture, gpu) = match prepare_render_input(s, id, args, &control)? {
        RenderInput::Immediate(transport) => return Ok(Reply::Transport(transport)),
        RenderInput::Capture { capture, gpu } => (capture, gpu),
    };
    let source = capture.preview_source()?;
    let job = s.finish_map_preview(capture.prepare()?)?;
    let preview = if gpu {
        #[cfg(feature = "offscreen")]
        {
            job.render_preview_gpu()?
        }
        #[cfg(not(feature = "offscreen"))]
        {
            return Err(SessionError::Other("GPU backend not built".into()));
        }
    } else {
        job.render_preview()?
    };
    control.terrain().check_cancelled()?;
    if let Some(agent) = &agent
        && let Err(outcome) = s.check_agent_control(agent, id)
    {
        return Ok(Reply::Outcome(outcome));
    }
    source.check(s)?;
    let (transport, warnings) = complete_render_output(id, s.revision(), preview)?;
    s.last_warnings.replace(warnings);
    Ok(Reply::Transport(transport))
}
fn png(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    run_now(s, "render.png.render", args)
}
fn svg(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    run_now(s, "render.svg.render", args)
}
fn warnings(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.last_render_warnings())?,
        "Warnings from the last rendered scene",
    ))
}
fn png_remote(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run_now(s, "render.png_remote.render", a)
}
fn svg_remote(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    run_now(s, "render.svg_remote.render", a)
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("render.png.render", png),
    ("render.png_remote.render", png_remote),
    ("render.svg_remote.render", svg_remote),
    ("render.svg.render", svg),
    ("render.warnings.list", warnings),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::conformance::{
        self, assert_inspect_matches, assert_reads_every_argument,
    };
    use serde_json::{Value, json};

    fn result(outcome: Outcome) -> Value {
        match outcome {
            Outcome::Success { result, .. } => result,
            other => panic!("{}", other.to_json()),
        }
    }
    fn pixels(bytes: &[u8]) -> Vec<u8> {
        let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut pixels).unwrap();
        pixels.truncate(info.buffer_size());
        pixels
    }
    #[test]
    fn render_preview_adapters_match_shared_ir_without_mutation() {
        let (mut s, _dir, _) = conformance::session_with_layer();
        let extent = Bbox::new(-0.25, -0.5, 1.25, 1.5);
        let before = s.project_json().unwrap();
        let revision = s.revision();
        let undo = s.undo_label().map(str::to_owned);
        let jobs = s.jobs().list();
        // The independent native reference owns its own fixture ledger.
        // Actual adapter calls below still use the production process budget.
        let control = MapExportControl::from_terrain(
            carto_terrain::TerrainReadControl::new(512 << 20).unwrap(),
        );
        let options = RasterExportOptions {
            size: ExportSize::Pixels {
                width: 48,
                height: 32,
                dpi: 72.,
            },
            extent: Some(extent),
            ..Default::default()
        };
        let direct = s
            .finish_map_preview(
                s.capture_map_preview(options.into(), &control)
                    .unwrap()
                    .prepare()
                    .unwrap(),
            )
            .unwrap()
            .render_preview()
            .unwrap();
        let encoded = base64::engine::general_purpose::STANDARD.encode(direct.png().unwrap());
        let args = json!({"width":48,"height":32,"extent":extent,"gpu":false});
        s.take_change_events();
        assert_inspect_matches(&mut s, "render.png.render", args.clone(), json!(encoded));
        assert_reads_every_argument(&mut s, "render.png.render", args);
        // An independent established CPU renderer consumes the same IR; compare
        // pixels rather than encoders' compression/chunk layouts.
        let legacy = s
            .prepare_raster_export(&options)
            .unwrap()
            .png_bytes()
            .unwrap();
        assert_eq!(pixels(direct.png().unwrap()), pixels(&legacy));
        for (unit, expected) in [
            // SVG CSS pixels are 96/in; the captured scene uses points (72/in).
            ("px", 64.),
            ("pt", 48.),
            ("mm", 48. / 72. * 25.4),
        ] {
            let args = json!({"width":48,"height":32,"extent":extent,
                "options":{"precision":3,"unit":unit,"illustrator":true,"outline_text":true}});
            let value =
                result(s.invoke(crate::InvokeRequest::new("render.svg.render", args.clone())));
            let text = value.as_str().unwrap();
            let document = roxmltree::Document::parse(text).unwrap();
            let width = document.root_element().attribute("width").unwrap();
            if unit != "px" {
                assert!(width.ends_with(unit), "{width}");
            }
            let width: f64 = width.strip_suffix(unit).unwrap_or(width).parse().unwrap();
            assert!((width - expected).abs() < 1e-9, "{text}");
            assert!(text.contains("data-layer=\"square\""));
            assert_reads_every_argument(&mut s, "render.svg.render", args);
            assert!(s.take_change_events().is_empty());
        }
        assert_eq!(s.project_json().unwrap(), before);
        assert_eq!(s.revision(), revision);
        assert_eq!(s.undo_label(), undo.as_deref());
        assert_eq!(
            s.jobs().list(),
            jobs,
            "previews never register fake file jobs"
        );
    }

    #[test]
    fn render_remote_preview_requires_its_own_network_approval() {
        let (mut s, _dir, _) = conformance::session_with_layer();
        for id in ["render.png_remote.render", "render.svg_remote.render"] {
            let request = crate::InvokeRequest::new(id, json!({"width":32,"height":32}));
            let Outcome::NeedsApproval { approval_id, .. } = s.invoke(request.clone()) else {
                panic!("network-capable rendering needs explicit consent")
            };
            assert_eq!(
                s.pending_approvals()
                    .iter()
                    .find(|p| p.approval_id == approval_id)
                    .unwrap()
                    .reason_code,
                "policy.download"
            );
            s.grant_approval(&approval_id).unwrap();
            let value = result(s.invoke(crate::InvokeRequest {
                approval_id: Some(approval_id),
                ..request
            }));
            assert!(value.as_str().is_some());
        }
    }
    #[test]
    fn render_preview_bounds_and_closed_options_are_field_errors() {
        let (mut s, _dir, _) = conformance::session_with_layer();
        let before = s.project_json().unwrap();
        for (operation, args, path) in [
            ("render.png.render", json!({"width":0,"height":8}), "/width"),
            (
                "render.png.render",
                json!({"width":8,"height":1025}),
                "/height",
            ),
            (
                "render.svg.render",
                json!({"width":u64::MAX,"height":8}),
                "/width",
            ),
            (
                "render.svg.render",
                json!({"width":8,"height":8,"options":{"precision":7}}),
                "/options/precision",
            ),
            (
                "render.svg.render",
                json!({"width":8,"height":8,"options":{"unit":"em"}}),
                "/options/unit",
            ),
            (
                "render.svg.render",
                json!({"width":8,"height":8,"options":{"outline_text":"yes"}}),
                "/options/outline_text",
            ),
            (
                "render.svg.render",
                json!({"width":8,"height":8,"options":{"outlineText":true}}),
                "/options/outlineText",
            ),
            (
                "render.png.render",
                json!({"width":8,"height":8,"extent":{"min_x":1,"min_y":0,"max_x":0,"max_y":1}}),
                "/extent",
            ),
            (
                "render.png.render",
                json!({"width":8,"height":8,"extent":{"min_x":-1e308,"min_y":0,"max_x":1e308,"max_y":1}}),
                "/extent",
            ),
        ] {
            let Outcome::ValidationError { errors } =
                s.invoke(crate::InvokeRequest::new(operation, args))
            else {
                panic!("{operation} accepted {path}")
            };
            assert_eq!(errors[0].path, path);
            assert_eq!(s.project_json().unwrap(), before);
        }
        let mut request =
            crate::InvokeRequest::new("render.png.render", json!({"width":8,"height":8}));
        request.expected_revision = Some(0);
        assert!(matches!(s.invoke(request), Outcome::StaleRevision { .. }));
        #[cfg(not(feature = "offscreen"))]
        assert!(
            matches!(s.invoke(crate::InvokeRequest::new("render.png.render",json!({"width":8,"height":8,"gpu":true}))),Outcome::Unavailable{state,..} if state == "gpu-backend-not-built")
        );
        assert_eq!(s.project_json().unwrap(), before);
    }
    #[test]
    fn render_preview_warnings_are_actual_shared_scene_warnings() {
        let (mut s, _dir, layer) = conformance::session_with_layer();
        s.set_style_json(&layer, &json!({"generalize":false,"rules":[{"name":"Broken fill","symbol":{"layers":[{"type":"fill","color":{"sql":"no_such_preview_proof_column"}}]}}]}).to_string()).unwrap();
        result(s.invoke(crate::InvokeRequest::new(
            "render.png.render",
            json!({"width":32,"height":32}),
        )));
        let warnings = s.last_render_warnings();
        assert!(
            warnings
                .iter()
                .any(|warning| warning.contains("no_such_preview_proof_column")),
            "{warnings:?}"
        );
        s.take_change_events();
        assert_inspect_matches(&mut s, "render.warnings.list", json!({}), json!(warnings));
        assert_reads_every_argument(&mut s, "render.warnings.list", json!({}));
    }
}
