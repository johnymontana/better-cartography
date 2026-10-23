use super::*;
use crate::capabilities::{
    conformance,
    registry::{Arguments, Registry},
};
use crate::{InvokeRequest, Outcome};
fn result(outcome: Outcome) -> Value {
    match outcome {
        Outcome::Success { result, .. } => result,
        other => panic!("{}", other.to_json()),
    }
}
fn approved(s: &mut Session, id: &str, args: Value, key: &str) -> Value {
    result(conformance::invoke_approved(
        s,
        InvokeRequest::new(id, args).with_idempotency_key(Some(key.into())),
    ))
}
fn decoded(path: &std::path::Path) -> (Vec<u8>, [f64; 6], String) {
    let ds = gdal::Dataset::open(path).unwrap();
    let (w, h) = ds.raster_size();
    let bytes = ds
        .rasterband(1)
        .unwrap()
        .read_as::<u8>((0, 0), (w, h), (w, h), None)
        .unwrap()
        .data()
        .to_vec();
    (
        bytes,
        ds.geo_transform().unwrap_or([0.; 6]),
        ds.projection(),
    )
}
#[test]
fn output_adapter_parameters_match_established_writers() {
    let (mut s, dir, _) = conformance::session_with_layer();
    let before = s.project_json().unwrap();
    let undo = s.undo_label().map(str::to_owned);
    let revision = s.revision();
    let extent = Bbox::new(-0.2, -0.5, 1.3, 1.5);
    let mut seen = std::collections::BTreeSet::new();
    let mut cases = vec![
        json!({"format":"png","transparent":true,"world_file":true}),
        json!({"format":"jpeg","quality":1}),
        json!({"format":"jpeg","quality":100}),
    ];
    for bits in [8, 16] {
        for compression in ["none", "lzw", "deflate"] {
            cases.push(json!({"format":"tiff","compression":compression,"bits":bits,"transparent":true,"world_file":true}));
        }
    }
    for (i, mut args) in cases.into_iter().enumerate() {
        let format = args["format"].as_str().unwrap().to_owned();
        let extension = match format.as_str() {
            "jpeg" => "jpg",
            "tiff" => "tif",
            _ => "png",
        };
        let output = dir.path().join(format!("agent-{i}.{extension}"));
        args["path"] = json!(output);
        args["dpi"] = json!(150.);
        args["extent_mode"] = json!("custom");
        args["extent"] = json!(extent);
        if i % 2 == 0 {
            args["width"] = json!(48);
            args["height"] = json!(32);
        } else {
            args["page_width"] = json!(25.4);
            args["page_height"] = json!(12.7);
        }
        let mut parsed = Arguments::new(args.as_object().unwrap().clone(), Registry::PRODUCTION);
        let plan = options(&mut parsed, "export.raster.run").unwrap();
        seen.extend(parsed.names_read().map(str::to_owned));
        let MapExportFormat::Raster {
            format,
            bits,
            background,
            world_file,
        } = plan.options.format
        else {
            panic!()
        };
        let direct = dir.path().join(format!("direct-{i}.{extension}"));
        s.prepare_raster_export(&crate::RasterExportOptions {
            format,
            bits,
            background,
            world_file,
            size: plan.options.size,
            extent: Some(extent),
        })
        .unwrap()
        .run(&direct, &mut |_| true)
        .unwrap();
        let actual = approved(
            &mut s,
            "export.raster.run",
            args.clone(),
            &format!("raster-{i}"),
        );
        assert_eq!(actual["commit_state"], "committed");
        assert_eq!(actual["file_effect_undoable"], false);
        assert_eq!(decoded(&output), decoded(&direct));
        for ext in [format.world_file_extension(), "prj"] {
            if direct.with_extension(ext).exists() {
                assert_eq!(
                    std::fs::read(output.with_extension(ext)).unwrap(),
                    std::fs::read(direct.with_extension(ext)).unwrap()
                );
            }
        }
        let stamp = std::fs::metadata(&output).unwrap().modified().unwrap();
        let replay = approved(&mut s, "export.raster.run", args, &format!("raster-{i}"));
        assert_eq!(replay["id"], actual["job_id"]);
        assert_eq!(
            std::fs::metadata(&output).unwrap().modified().unwrap(),
            stamp
        );
    }
    for arg in crate::capabilities::find("export.raster.run")
        .unwrap()
        .arguments
    {
        assert!(seen.contains(arg.name), "unread {}", arg.name);
    }
    for (i, unit) in ["px", "pt", "mm"].into_iter().enumerate() {
        let sub = dir.path().join(format!("svg-{i}"));
        std::fs::create_dir(&sub).unwrap();
        let direct_dir = dir.path().join(format!("direct-svg-{i}"));
        std::fs::create_dir(&direct_dir).unwrap();
        let args = json!({"path":sub.join("map.svg"),"width":48,"height":32,"dpi":300.,"extent_mode":"custom","extent":extent,"precision":i+1,"size_attribute_unit":unit,"illustrator":true,"link_images":true,"outline_text":true});
        let mut parsed = Arguments::new(args.as_object().unwrap().clone(), Registry::PRODUCTION);
        let plan = options(&mut parsed, "export.svg.run").unwrap();
        let MapExportFormat::Svg(mut options) = plan.options.format else {
            panic!()
        };
        options.extent = Some(extent);
        s.prepare_svg_export(48, 32, &options)
            .unwrap()
            .run(&direct_dir.join("map.svg"), &mut |_| true)
            .unwrap();
        approved(&mut s, "export.svg.run", args, &format!("svg-{i}"));
        assert_eq!(
            std::fs::read(sub.join("map.svg")).unwrap(),
            std::fs::read(direct_dir.join("map.svg")).unwrap()
        );
    }
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.revision(), revision);
    assert_eq!(s.undo_label(), undo.as_deref());
    assert!(s.take_change_events().is_empty());
}
#[test]
fn output_inspection_and_validation_cover_size_extent_and_terrain() {
    let (mut s, dir, _) = conformance::session_with_layer();
    conformance::assert_inspect_matches(&mut s, "export.terrain.check", json!({}), json!(false));
    let extent = s.project.view.extent;
    conformance::assert_inspect_matches(
        &mut s,
        "export.extent.check",
        json!({"extent_mode":"current_view"}),
        json!(extent),
    );
    for args in [
        json!({"type":"pixels","width":48,"height":32,"dpi":150.}),
        json!({"type":"page","width_mm":25.4,"height_mm":12.7,"dpi":300.}),
    ] {
        let size = match serde_json::from_value::<SizeInput>(args.clone()).unwrap() {
            SizeInput::Pixels { width, height, dpi } => ExportSize::Pixels { width, height, dpi },
            SizeInput::Page {
                width_mm,
                height_mm,
                dpi,
            } => ExportSize::Page {
                width_mm,
                height_mm,
                dpi,
            },
        };
        conformance::assert_inspect_matches(
            &mut s,
            "export.layout.get",
            json!({"size":args,"extent":extent}),
            layout_value(&ExportLayout::new(size, extent).unwrap()),
        );
    }
    for args in [
        json!({"format":"png","width":0,"height":8}),
        json!({"format":"png","width":8,"height":8,"page_width":10.,"page_height":10.}),
        json!({"format":"jpeg","width":8,"height":8,"transparent":true}),
        json!({"format":"tiff","width":8,"height":8,"bits":12}),
        json!({"format":"png","width":8,"height":8,"extent_mode":"custom"}),
    ] {
        let mut args = args;
        args["path"] = json!(dir.path().join("invalid.png"));
        assert!(matches!(
            conformance::invoke_approved(&mut s, InvokeRequest::new("export.raster.run", args)),
            Outcome::ValidationError { .. }
        ));
    }
    assert!(!dir.path().join("invalid.png").exists());
    let actual = approved(
        &mut s,
        "export.raster.run",
        json!({"path":dir.path().join("all.png"),"format":"png","width":48,"height":32,"extent_mode":"all_layers"}),
        "all",
    );
    let timing = result(s.invoke(InvokeRequest::new(
        "export.timing.get",
        json!({"job_id":actual["job_id"]}),
    )));
    assert!(timing.is_null(), "legacy M1 timings are unavailable");
}

#[test]
fn output_remote_requires_distinct_approval_and_uses_shared_path() {
    let (mut s, dir, _) = conformance::session_with_layer();
    for (local, remote, ext) in [
        ("export.raster.run", "export.raster_remote.run", "png"),
        ("export.svg.run", "export.svg_remote.run", "svg"),
    ] {
        let path = dir.path().join(format!("network-approved.{ext}"));
        let mut args = json!({"path":path,"width":48,"height":32});
        if ext == "png" {
            args["format"] = json!("png");
        }
        let local_request = InvokeRequest::new(local, args.clone());
        let Outcome::NeedsApproval { approval_id, .. } = s.invoke(local_request) else {
            panic!("local write must be authorized")
        };
        s.grant_approval(&approval_id).unwrap();
        let mut request = InvokeRequest::new(remote, args.clone());
        request.approval_id = Some(approval_id);
        assert!(
            matches!(s.invoke(request),Outcome::Denied{reason_code,..} if reason_code=="policy.approval_mismatch")
        );
        assert!(!path.exists());
        let remote_request = InvokeRequest::new(remote, args);
        let Outcome::NeedsApproval {
            approval_id,
            effect,
            ..
        } = s.invoke(remote_request.clone())
        else {
            panic!("remote read plus output needs its own authorization")
        };
        assert_eq!(effect, crate::capabilities::Effect::FileOverwrite);
        let pending = s
            .pending_approvals()
            .into_iter()
            .find(|p| p.approval_id == approval_id)
            .unwrap();
        assert_eq!(pending.reason_code, "policy.download");
        assert_eq!(
            pending.destination,
            Some(path.to_string_lossy().into_owned())
        );
        assert!(pending.summary.contains("network"));
        s.grant_approval(&approval_id).unwrap();
        let output = result(s.invoke(InvokeRequest {
            approval_id: Some(approval_id),
            ..remote_request
        }));
        assert_eq!(output["commit_state"], "committed");
        assert_eq!(output["job"]["operation_id"], remote);
        assert!(path.is_file());
    }
}

#[test]
fn output_network_capable_route_preserves_local_raster_formats_and_worldfiles() {
    for (name, format) in [
        ("png", RasterFormat::Png),
        ("jpg", RasterFormat::Jpeg { quality: 87 }),
        (
            "tif",
            RasterFormat::Tiff {
                compression: crate::TiffCompression::Lzw,
            },
        ),
    ] {
        let (mut s, dir, _) = conformance::session_with_layer();
        let source = dir.path().join(format!("source.{name}"));
        let options = crate::RasterExportOptions {
            format,
            size: ExportSize::Pixels {
                width: 48,
                height: 32,
                dpi: 150.,
            },
            world_file: true,
            ..Default::default()
        };
        s.prepare_raster_export(&options)
            .unwrap()
            .run(&source, &mut |_| true)
            .unwrap();
        s.import_raster(&source, None).unwrap();
        let before = s.project_json().unwrap();
        let jobs = s.jobs().list().len();
        let output = dir.path().join("output.png");
        let native = dir.path().join("native.png");
        let args = json!({"path":output,"format":"png","width":48,"height":32,"dpi":150.,"world_file":true});
        let refused = conformance::invoke_approved(
            &mut s,
            InvokeRequest::new("export.raster.run", args.clone()),
        );
        assert!(
            matches!(refused,Outcome::ValidationError{ref errors} if errors[0].code=="network_authority_required" && errors[0].message.contains("export.raster_remote.run")),
            "{}",
            refused.to_json()
        );
        assert!(!output.exists());
        assert_eq!(s.jobs().list().len(), jobs);
        let native_options = crate::RasterExportOptions {
            format: RasterFormat::Png,
            ..options
        };
        s.prepare_raster_export(&native_options)
            .unwrap()
            .run(&native, &mut |_| true)
            .unwrap();
        let actual = approved(&mut s, "export.raster_remote.run", args, "local-generic");
        assert_eq!(actual["commit_state"], "committed");
        assert_eq!(decoded(&output), decoded(&native));
        assert_eq!(
            std::fs::read(output.with_extension("pgw")).unwrap(),
            std::fs::read(native.with_extension("pgw")).unwrap()
        );
        assert_eq!(s.project_json().unwrap(), before);
    }
}
#[test]
fn output_network_capable_route_makes_no_request_before_explicit_approval() {
    use carto_testkit::terrain::http::{HttpResource, TerrainHttpServer};
    let (mut s, dir, _) = conformance::session_with_layer();
    let source = dir.path().join("source.tif");
    let options = crate::RasterExportOptions {
        format: RasterFormat::Tiff {
            compression: crate::TiffCompression::None,
        },
        size: ExportSize::Pixels {
            width: 48,
            height: 32,
            dpi: 72.,
        },
        ..Default::default()
    };
    s.prepare_raster_export(&options)
        .unwrap()
        .run(&source, &mut |_| true)
        .unwrap();
    let raster = s.import_raster(&source, None).unwrap().id.parse().unwrap();
    let server = TerrainHttpServer::start();
    server.set(
        "/source.tif",
        HttpResource::new(
            std::fs::read(source).unwrap(),
            "\"raster-output-1\"",
            "image/tiff",
        ),
    );
    let layer = s.project.layer_mut(raster).unwrap();
    let carto_core::LayerKind::Raster { source, .. } = &mut layer.kind else {
        panic!()
    };
    *source = carto_core::RasterSource::File {
        path: format!("/vsicurl/{}", server.url("/source.tif")).into(),
        managed: None,
    };
    let output = dir.path().join("authorized.png");
    let args = json!({"path":output,"format":"png","width":48,"height":32,"dpi":72.});
    let denied = conformance::invoke_approved(
        &mut s,
        InvokeRequest::new("export.raster.run", args.clone()),
    );
    assert!(matches!(denied, Outcome::ValidationError { .. }));
    assert!(server.requests().is_empty());
    assert!(!output.exists());
    let request = InvokeRequest::new("export.raster_remote.run", args);
    let Outcome::NeedsApproval { approval_id, .. } = s.invoke(request.clone()) else {
        panic!("network permission is explicit")
    };
    assert!(server.requests().is_empty());
    assert!(!output.exists());
    s.grant_approval(&approval_id).unwrap();
    let outcome = s.invoke(InvokeRequest {
        approval_id: Some(approval_id),
        ..request
    });
    assert!(outcome.is_ok(), "{}", outcome.to_json());
    assert!(output.is_file());
    assert!(
        !server.requests().is_empty(),
        "actual loopback transport ran only after authorization"
    );
}

#[test]
fn output_vector_tiles_require_network_authority_and_preserve_cached_compatibility() {
    use carto_data::tiles::{TileCoord, test_tiles};
    use carto_testkit::tiles::TileServer;
    let server = TileServer::start(|_| Some(("application/x-protobuf", test_tiles::mvt())));
    let mut s = Session::new("Network-capable tile output");
    s.set_view_extent(TileCoord::new(0, 0, 0).unwrap().bounds())
        .unwrap();
    s.add_vector_tile_layer(crate::VectorTileSpec {
        name: "Water".into(),
        url: carto_core::TileUrl::Xyz(server.url("/{z}/{x}/{y}.pbf")),
        source_layer: "water".into(),
        min_zoom: 0,
        max_zoom: 0,
        attribution: None,
    })
    .unwrap();
    let before = s.project_json().unwrap();
    let revision = s.revision();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tiles.png");
    let args = json!({"path":path,"format":"png","width":64,"height":64,"dpi":72.});
    assert!(matches!(
        conformance::invoke_approved(
            &mut s,
            InvokeRequest::new("export.raster.run", args.clone())
        ),
        Outcome::ValidationError { .. }
    ));
    assert!(server.requests().is_empty());
    assert!(!path.exists());
    assert!(s.jobs().list().is_empty());
    let request = InvokeRequest::new("export.raster_remote.run", args.clone());
    let Outcome::NeedsApproval { approval_id, .. } = s.invoke(request.clone()) else {
        panic!("explicit tile network authorization")
    };
    assert!(server.requests().is_empty());
    assert!(!path.exists());
    s.grant_approval(&approval_id).unwrap();
    let actual = s.invoke(InvokeRequest {
        approval_id: Some(approval_id),
        ..request
    });
    assert!(actual.is_ok(), "{}", actual.to_json());
    assert!(
        !server.requests().is_empty(),
        "the existing tile builder fetched actual missing MVT only after approval"
    );
    let fetched = server.requests();
    let native = dir.path().join("native.png");
    let native_options = crate::RasterExportOptions {
        size: ExportSize::Pixels {
            width: 64,
            height: 64,
            dpi: 72.,
        },
        ..Default::default()
    };
    s.prepare_raster_export(&native_options)
        .unwrap()
        .run(&native, &mut |_| true)
        .unwrap();
    assert_eq!(decoded(&path), decoded(&native));
    assert!(
        decoded(&path).0.iter().any(|value| *value != 255),
        "actual MVT geometry appears in the artifact"
    );
    assert_eq!(
        server.requests(),
        fetched,
        "native cached compatibility does not refetch"
    );
    let mut cached = args;
    cached["path"] = json!(dir.path().join("cached.png"));
    let outcome = approved(&mut s, "export.raster_remote.run", cached, "cached-tiles");
    assert_eq!(outcome["commit_state"], "committed");
    assert_eq!(decoded(&dir.path().join("cached.png")), decoded(&native));
    assert_eq!(
        server.requests(),
        fetched,
        "admitted legacy scene retains normal cache reuse"
    );
    let svg = dir.path().join("cached.svg");
    let outcome = approved(
        &mut s,
        "export.svg_remote.run",
        json!({"path":svg,"width":64,"height":64}),
        "cached-svg",
    );
    assert_eq!(outcome["commit_state"], "committed");
    assert_eq!(
        std::fs::read_to_string(svg).unwrap(),
        s.render_svg(64, 64, None, &crate::SvgOptions::default())
            .unwrap()
            .svg
    );
    assert_eq!(
        server.requests(),
        fetched,
        "native SVG cached behavior is preserved"
    );
    let files = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|file| file.unwrap().file_name())
        .collect::<std::collections::BTreeSet<_>>();
    for (local, remote) in [
        ("render.png.render", "render.png_remote.render"),
        ("render.svg.render", "render.svg_remote.render"),
    ] {
        let mut args = json!({"width":64,"height":64});
        if remote.starts_with("render.svg") {
            // Final previews use point scene units. Explicit point attributes
            // compare the same physical page with the native M1 writer.
            args["options"] = json!({"unit":"pt"});
        }
        assert!(matches!(
            s.invoke(InvokeRequest::new(local, args.clone())),
            Outcome::ValidationError { .. }
        ));
        assert_eq!(server.requests(), fetched);
        let preview = conformance::invoke_approved(&mut s, InvokeRequest::new(remote, args));
        let preview = result(preview);
        if remote.starts_with("render.png") {
            use base64::Engine as _;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(preview.as_str().unwrap())
                .unwrap();
            let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
                .read_info()
                .unwrap();
            let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
            let info = reader.next_frame(&mut pixels).unwrap();
            pixels.truncate(info.buffer_size());
            let red = pixels
                .chunks_exact(info.color_type.samples())
                .map(|pixel| pixel[0])
                .collect::<Vec<_>>();
            assert_eq!(red, decoded(&native).0);
        } else {
            assert_eq!(
                preview.as_str().unwrap(),
                s.render_svg(
                    64,
                    64,
                    None,
                    &crate::SvgOptions {
                        unit: crate::SvgUnit::Pt,
                        ..Default::default()
                    },
                )
                .unwrap()
                .svg
            );
        }
        assert_eq!(
            server.requests(),
            fetched,
            "bounded previews use prepared cached rows"
        );
    }
    assert_eq!(
        std::fs::read_dir(dir.path())
            .unwrap()
            .map(|file| file.unwrap().file_name())
            .collect::<std::collections::BTreeSet<_>>(),
        files,
        "preview creates no file artifacts"
    );
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.revision(), revision);
}

#[test]
fn output_existing_key_reports_actual_job_before_reopening_changed_sources() {
    let (mut s, dir, _) = conformance::session_with_layer();
    let path = dir.path().join("keyed.png");
    let args = json!({"path":path,"format":"png","width":16,"height":16});
    let original = approved(&mut s, "export.raster.run", args.clone(), "existing-first");
    let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
    s.project.layers.push(carto_core::Layer::raster(
        "Changed sources",
        carto_core::RasterSource::File {
            path: dir.path().join("missing.vrt"),
            managed: None,
        },
        Default::default(),
    ));
    let replay = approved(&mut s, "export.raster.run", args, "existing-first");
    assert_eq!(replay["id"], original["job_id"]);
    assert_eq!(replay["state"], "completed");
    assert_eq!(std::fs::metadata(path).unwrap().modified().unwrap(), stamp);
}
