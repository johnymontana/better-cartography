//! Private, admitted export assets. Never populate canvas/process caches with
//! allocations whose export reservation will be released at job completion.
use super::*;
use crate::export_admission::ExportSceneAdmission;
use carto_core::display_list::ImageData;
use std::sync::Arc;

#[derive(Default)]
pub(super) struct ExportAssets {
    symbols: HashMap<String, ParsedSymbol>,
    patterns: HashMap<(String, u64), Arc<ImageData>>,
}
impl ExportAssets {
    fn symbol(
        &mut self,
        name: &str,
        assets: &Assets,
        admission: &ExportSceneAdmission,
    ) -> Result<ParsedSymbol, RenderError> {
        if let Some(symbol) = self.symbols.get(name) {
            return Ok(symbol.clone());
        }
        let asset = assets
            .get(name)
            .ok_or_else(|| RenderError::Build(format!("export SVG asset “{name}” is missing")))?;
        let symbol = Arc::new(Ok(parse_svg(&asset.bytes, admission)?));
        admission.charge((name.len() + 512) as u64, "SVG cache entry")?;
        self.symbols
            .try_reserve(1)
            .map_err(|e| RenderError::Build(e.to_string()))?;
        self.symbols.insert(name.into(), symbol.clone());
        Ok(symbol)
    }
    fn pattern(
        &mut self,
        name: &str,
        scale: f64,
        assets: &Assets,
        admission: &ExportSceneAdmission,
    ) -> Result<Arc<ImageData>, RenderError> {
        if !scale.is_finite() || scale <= 0.0 || !(scale as f32).is_finite() || scale as f32 == 0.0
        {
            return Err(RenderError::Build(
                "export pattern scale must be representable and positive".into(),
            ));
        }
        let key = (name.to_owned(), scale.to_bits());
        if let Some(image) = self.patterns.get(&key) {
            return Ok(image.clone());
        }
        let asset = assets.get(name).ok_or_else(|| {
            RenderError::Build(format!("export pattern asset “{name}” is missing"))
        })?;
        let image = if carto_core::Asset::kind(name) == "svg" {
            let parsed = self.symbol(name, assets, admission)?;
            let symbol = parsed
                .as_ref()
                .as_ref()
                .map_err(|e| RenderError::Build(e.to_string()))?;
            // Preserve the ordinary pattern period: round to f32 before ceil.
            let long = symbol.native_size * scale as f32;
            let (width, height) = tile_size(
                f64::from(symbol.width * long),
                f64::from(symbol.height * long),
            )?;
            admission.charge(
                u64::from(width) * u64::from(height) * 32,
                "SVG pattern pixels and native raster allowance",
            )?;
            admission.charge(
                symbol_bytes(symbol)?.saturating_mul(3),
                "SVG pattern path copies",
            )?;
            let mut dl = DisplayList::default();
            for p in symbol.place(
                [symbol.width * long / 2.0, symbol.height * long / 2.0],
                long,
                0.0,
                None,
                None,
            ) {
                admission.check()?;
                dl.root.push(Item::Path(PathItem {
                    path: p.path,
                    fill: p.fill.map(Into::into),
                    stroke: p.stroke.map(|s| Stroke {
                        paint: s.color.into(),
                        width: s.width,
                        cap: s.cap,
                        join: s.join,
                        dash: s.dash,
                    }),
                    feature: None,
                }));
            }
            let rgba = crate::raster::render_rgba(&dl, width, height, Some(Color::TRANSPARENT))?;
            ImageData {
                width,
                height,
                rgba: rgba.into(),
            }
        } else if carto_core::Asset::kind(name) == "png" {
            decode_png(&asset.bytes, admission)?
        } else {
            return Err(RenderError::Build(
                "bounded export pattern assets must be PNG or plain SVG".into(),
            ));
        };
        admission.charge((name.len() + 512) as u64, "pattern cache entry")?;
        self.patterns
            .try_reserve(1)
            .map_err(|e| RenderError::Build(e.to_string()))?;
        let image = Arc::new(image);
        self.patterns.insert(key, image.clone());
        Ok(image)
    }
    pub(super) fn constants(
        &mut self,
        symbol: &Symbol,
        assets: &Assets,
        admission: &ExportSceneAdmission,
    ) -> Result<ResolvedSymbol, RenderError> {
        // Reuse the ordinary constant interpretation, replacing only its asset
        // acquisition. A one-layer slice avoids any hidden global asset parse.
        admission.charge((symbol.layers.len() * 1024) as u64, "resolved symbol")?;
        let mut layers = Vec::new();
        layers
            .try_reserve_exact(symbol.layers.len())
            .map_err(|e| RenderError::Build(e.to_string()))?;
        for layer in &symbol.layers {
            admission.check()?;
            let resolved = match layer {
                SymbolLayer::SvgMarker(m) => ResolvedLayer::SvgMarker(SvgMarker {
                    symbol: Some(self.symbol(&m.asset, assets, admission)?),
                    size: number_of(&m.size, DEFAULT_MARKER_SIZE) as f32,
                    rotation: number_of(&m.rotation, 0.0) as f32,
                    placement: m.placement,
                    offset: number_of(&m.offset, 0.0) as f32,
                    smooth: m.smooth,
                    fill: m.fill.as_ref().and_then(|e| e.constant().copied()),
                    stroke: m.stroke.as_ref().and_then(|e| e.constant().copied()),
                }),
                SymbolLayer::Pattern(p) => ResolvedLayer::Pattern(Ok(Paint {
                    tagged: None,
                    overprint: false,
                    color: Color::WHITE.with_alpha((p.opacity * 255.0).round() as u8),
                    gradient: None,
                    pattern: Some(carto_core::display_list::Pattern {
                        image: self.pattern(&p.asset, p.scale, assets, admission)?,
                        scale: if carto_core::Asset::kind(&p.asset) == "svg" {
                            1.0
                        } else {
                            p.scale as f32
                        },
                        origin: carto_core::display_list::PatternOrigin::Page,
                    }),
                })),
                _ => ResolvedSymbol::constants(
                    &Symbol {
                        layers: vec![layer.clone()],
                    },
                    assets,
                )
                .layers
                .remove(0),
            };
            layers.push(resolved);
        }
        Ok(ResolvedSymbol { layers })
    }
}

pub(super) fn symbol_bytes(symbol: &SvgSymbol) -> Result<u64, RenderError> {
    symbol.paths.iter().try_fold(256u64, |total, path| {
        let commands = path.path.commands.len() as u64;
        let dash = path
            .stroke
            .as_ref()
            .and_then(|s| s.dash.as_ref())
            .map_or(0, |d| d.len()) as u64;
        total
            .checked_add(commands * 64 + dash * 16 + 512)
            .ok_or_else(|| RenderError::Build("export SVG path size overflow".into()))
    })
}

fn parse_svg(bytes: &[u8], admission: &ExportSceneAdmission) -> Result<SvgSymbol, RenderError> {
    // XML input and all preflight metadata are admitted before parsing. This
    // subset has no reference expansion, glyph shaping, decoded image, CSS or
    // compressed payload whose size could exceed the lexical bound. Convert
    // those constructs to plain solid vector paths before exporting.
    if bytes.len() > 128 * 1024
        || bytes.starts_with(&[0x1f, 0x8b])
        || bytes.windows(5).any(|w| w == b"<text")
    {
        return Err(RenderError::Build("bounded export requires plain SVG assets up to 128 KiB; decompress/simplify this asset first".into()));
    }
    let lexical_nodes = bytes.iter().filter(|&&b| b == b'<').count();
    if lexical_nodes > 4096 {
        return Err(RenderError::Build(
            "export SVG lexical node count exceeds 4096".into(),
        ));
    }
    admission.charge(
        bytes.len() as u64 * 128 + lexical_nodes as u64 * 4096 + 65536,
        "SVG parser and path workspace",
    )?;
    let text = std::str::from_utf8(bytes).map_err(|e| RenderError::Build(e.to_string()))?;
    let doc = usvg::roxmltree::Document::parse_with_options(
        text,
        usvg::roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 4096,
            ..Default::default()
        },
    )
    .map_err(|e| RenderError::Build(format!("bounded export SVG: {e}")))?;
    let mut inherited_bytes = 0usize;
    let mut elements = 0u64;
    for node in doc.descendants().filter(|n| n.is_element()) {
        elements += 1;
        admission.check()?;
        if node.ancestors().take(66).count() > 64 {
            return Err(RenderError::Build("export SVG nesting exceeds 64".into()));
        }
        if !matches!(
            node.tag_name().name(),
            "svg"
                | "g"
                | "path"
                | "rect"
                | "circle"
                | "ellipse"
                | "line"
                | "polyline"
                | "polygon"
                | "title"
                | "desc"
        ) {
            return Err(RenderError::Build(format!(
                "bounded export SVG does not admit <{}>; convert referenced, text, gradient or image content to solid vector paths",
                node.tag_name().name()
            )));
        }
        for attribute in node.attributes() {
            // Dash arrays (including inline style) are copied separately by
            // usvg for every stroked descendant, and again into marker paths.
            if matches!(attribute.name(), "stroke-dasharray" | "style") {
                inherited_bytes = inherited_bytes.max(attribute.value().len());
            }
            if matches!(attribute.name(), "href" | "filter" | "mask" | "clip-path")
                || attribute.value().contains("url(")
            {
                return Err(RenderError::Build("bounded export SVG does not admit external/reference effects; expand them to plain vector paths".into()));
            }
        }
    }
    admission.charge(
        (inherited_bytes as u64)
            .checked_mul(elements)
            .and_then(|n| n.checked_mul(64))
            .ok_or_else(|| RenderError::Build("SVG inherited style size overflow".into()))?,
        "SVG inherited style replication",
    )?;
    let symbol = SvgSymbol::parse(bytes).map_err(|e| RenderError::Build(e.to_string()))?;
    // The lexical allowance includes parser/tree/output simultaneously. The
    // count also drives admission before every later marker replication.
    if symbol_bytes(&symbol)? > bytes.len() as u64 * 64 + 32768 {
        return Err(RenderError::Build(
            "SVG expansion exceeds its admitted lexical bound".into(),
        ));
    }
    Ok(symbol)
}
fn tile_size(w: f64, h: f64) -> Result<(u32, u32), RenderError> {
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 || w > 4096.0 || h > 4096.0 {
        return Err(RenderError::Build(
            "export pattern dimensions must be finite and no larger than 4096".into(),
        ));
    }
    Ok((w.ceil() as u32, h.ceil() as u32))
}
fn decode_png(bytes: &[u8], admission: &ExportSceneAdmission) -> Result<ImageData, RenderError> {
    if bytes.len() > 4 * 1024 * 1024
        || bytes.get(..8) != Some(b"\x89PNG\r\n\x1a\n")
        || bytes.get(12..16) != Some(b"IHDR")
    {
        return Err(RenderError::Build(
            "export PNG pattern must have a standard header and be at most 4 MiB".into(),
        ));
    }
    let read = |at| {
        bytes
            .get(at..at + 4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map(u32::from_be_bytes)
    };
    let (width, height) = tile_size(
        f64::from(read(16).unwrap_or(0)),
        f64::from(read(20).unwrap_or(0)),
    )?;
    admission.charge(
        u64::from(width) * u64::from(height) * 32 + bytes.len() as u64 * 4 + 65536,
        "PNG pattern decode and pixels",
    )?;
    // The canvas decoder also owns color-profile and 16-bit conversion
    // semantics. Preflight every chunk before calling that same decoder; no
    // compressed metadata, animations or reference-bearing payload is admitted.
    let mut offset = 8usize;
    let mut ended = false;
    while offset < bytes.len() {
        admission.check()?;
        let length =
            read(offset).ok_or_else(|| RenderError::Build("truncated PNG chunk".into()))? as usize;
        let end = offset
            .checked_add(12)
            .and_then(|v| v.checked_add(length))
            .filter(|v| *v <= bytes.len())
            .ok_or_else(|| RenderError::Build("PNG chunk exceeds encoded asset".into()))?;
        let name = &bytes[offset + 4..offset + 8];
        let max=match name {b"IHDR"=>13,b"PLTE"=>768,b"tRNS"=>256,b"sRGB"=>1,b"gAMA"=>4,b"cHRM"=>32,b"pHYs"=>9,b"bKGD"=>6,b"sBIT"=>4,b"tIME"=>7,b"IDAT"=>4<<20,b"IEND"=>{ended=true;0},_=>return Err(RenderError::Build("bounded export PNG patterns require a static image without compressed text/profile or unbounded ancillary chunks; normalize the asset first".into()))};
        if length > max {
            return Err(RenderError::Build(
                "PNG control chunk exceeds admitted size".into(),
            ));
        }
        offset = end;
        if ended {
            break;
        }
    }
    if !ended || offset != bytes.len() {
        return Err(RenderError::Build(
            "PNG asset must end at its IEND chunk".into(),
        ));
    }
    crate::pattern::decode(
        "export-pattern.png",
        &carto_core::Asset::new(bytes.to_vec()),
        1.0,
    )
    .map_err(RenderError::Build)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn admission(limit: u64) -> ExportSceneAdmission {
        ExportSceneAdmission::new(
            carto_terrain::TerrainReadControl::new(64 << 20).unwrap(),
            limit,
        )
    }
    #[test]
    fn export_plain_svg_matches_canvas_paths_but_rejects_unbounded_constructs_before_parse() {
        let svg=br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><g transform="translate(1 2)"><path d="M0 0L3 0L3 4Z" fill="#c04"/><circle cx="5" cy="5" r="2"/></g></svg>"##;
        assert_eq!(
            parse_svg(svg, &admission(1 << 20)).unwrap(),
            SvgSymbol::parse(svg).unwrap()
        );
        for svg in [
            br##"<svg><use href="#a"/></svg>"##.as_slice(),
            b"<svg><text>label</text></svg>",
            b"<svg><image href=\"data:image/png;base64,ignored\"/></svg>",
            b"<svg><filter/></svg>",
            b"\x1f\x8bnot-actually-compressed",
        ] {
            assert!(parse_svg(svg, &admission(1 << 20)).is_err());
        }
        assert!(
            parse_svg(svg, &admission(1))
                .unwrap_err()
                .to_string()
                .contains("budget")
        );
    }
    #[test]
    fn inherited_dash_expansion_is_admitted_before_usvg_and_pattern_period_matches_canvas() {
        let dash = "1 ".repeat(1000);
        let descendants = "<path d='M0 0L1 1'/>".repeat(1000);
        for attr in [
            format!("stroke-dasharray='{dash}'"),
            format!("style='stroke-dasharray:{dash}'"),
        ] {
            let svg = format!(
                "<svg width='8' height='8'><g stroke='black' {attr}>{descendants}</g></svg>"
            );
            let error = parse_svg(svg.as_bytes(), &admission(32 << 20)).unwrap_err();
            assert!(
                error.to_string().contains("inherited style replication"),
                "{error}"
            );
        }
        let mut assets = Assets::new();
        assets
            .insert(
                "tile.svg",
                br##"<svg width="8" height="8"><rect width="4" height="8" fill="#cc0033"/></svg>"##
                    .to_vec(),
            )
            .unwrap();
        let mut cache = ExportAssets::default();
        let image = cache
            .pattern("tile.svg", 1.00000001, &assets, &admission(2 << 20))
            .unwrap();
        let canvas =
            crate::pattern::tile_for("tile.svg", assets.get("tile.svg").unwrap(), 1.00000001);
        assert_eq!((image.width, image.height), (8, 8));
        assert_eq!(&*image, canvas.as_ref().as_ref().unwrap());
    }

    #[test]
    fn export_asset_cache_is_private_and_encoded_png_dimensions_are_admitted_before_decode() {
        let svg = carto_core::Asset::new(
            br#"<svg width="8" height="8"><rect width="8" height="8"/></svg>"#.to_vec(),
        );
        let mut assets = Assets::new();
        assets.insert("shape.svg", svg.bytes.to_vec()).unwrap();
        let a = admission(1 << 20);
        let mut cache = ExportAssets::default();
        let first = cache.symbol("shape.svg", &assets, &a).unwrap();
        let used = a.used();
        assert!(Arc::ptr_eq(
            &first,
            &cache.symbol("shape.svg", &assets, &a).unwrap()
        ));
        assert_eq!(a.used(), used);
        let other = ExportAssets::default()
            .symbol("shape.svg", &assets, &a)
            .unwrap();
        assert!(!Arc::ptr_eq(&first, &other));
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(4096u32.to_be_bytes());
        png.extend(4096u32.to_be_bytes());
        // No IDAT/CRC exists: a budget error proves admission precedes decoding.
        assert!(
            decode_png(&png, &admission(1 << 20))
                .unwrap_err()
                .to_string()
                .contains("budget")
        );
    }
}
