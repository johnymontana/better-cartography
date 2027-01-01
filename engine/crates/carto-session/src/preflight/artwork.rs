use super::*;
use carto_core::art::{AppearanceSlot, IDENTITY, MAX_ART_EXTENT_PT, SlotKind, TextFrame};
use carto_core::color::ColorValue;
use std::collections::HashMap;

const PRINT_BLEED_PT: f64 = 3.0 * PT_PER_MM;
pub(super) const PRINT_IMAGE_PPI: f64 = 300.0;

type Bounds = [f64; 4];
type AssetDigests = HashMap<(Option<uuid::Uuid>, String), Option<String>>;

fn intersection(a: Bounds, b: Bounds) -> Option<Bounds> {
    let c = [
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ];
    (c[0] <= c[2] && c[1] <= c[3]).then_some(c)
}

/// Recorded restrictions and absent or unusable required credits cannot be
/// accepted away as ordinary editing warnings. The detailed source diagnostic
/// remains attached for a person to resolve.
fn credit_severity(
    diagnostics: &[crate::AttributionDiagnostic],
    needs_review: bool,
) -> FindingSeverity {
    use crate::AttributionCode::{MissingCredit, Restricted, UnreadableSource, UnusableCredit};
    if diagnostics.iter().any(|d| {
        matches!(
            d.code,
            Restricted | MissingCredit | UnusableCredit | UnreadableSource
        )
    }) {
        FindingSeverity::Error
    } else if needs_review || !diagnostics.is_empty() {
        FindingSeverity::Warning
    } else {
        FindingSeverity::Note
    }
}

fn paints(slot: &AppearanceSlot, assets: &carto_core::Assets) -> bool {
    carto_render::artwork_slot_has_ink(slot, assets)
        && match &slot.kind {
            SlotKind::Fill => true,
            SlotKind::Stroke {
                width_pt,
                width_profile,
                markers,
                ..
            } => {
                !markers.is_empty()
                    || if width_profile.is_empty() {
                        *width_pt > 0.0
                    } else {
                        width_profile.iter().any(|stop| stop[1] > 0.0)
                    }
            }
        }
}

/// Expand the page-space geometry bounds by the centered stroke radius
/// through the affine transform (including scale, rotation and shear).
fn with_strokes(
    bounds: Bounds,
    node: &ArtNode,
    transform: &[f64; 6],
    assets: &carto_core::Assets,
) -> Bounds {
    let radius = node
        .appearance
        .slots()
        .iter()
        .filter(|s| paints(s, assets))
        .filter_map(|s| match s.kind {
            SlotKind::Stroke { width_pt, .. } => Some(width_pt / 2.0),
            SlotKind::Fill => None,
        })
        .reduce(f64::max)
        .unwrap_or(0.0);
    let dx = radius * transform[0].hypot(transform[2]);
    let dy = radius * transform[1].hypot(transform[3]);
    [
        bounds[0] - dx,
        bounds[1] - dy,
        bounds[2] + dx,
        bounds[3] + dy,
    ]
}

/// Detailed slots draw filled outlines. Use the same cap, dash, width profile,
/// alignment and endpoint geometry for trim checks, ignoring unpainted slots.
fn detailed_shape_ink(
    node: &ArtNode,
    transform: &[f64; 6],
    assets: &carto_core::Assets,
) -> Result<Option<Bounds>, SessionError> {
    use carto_core::art::{path, stroke_detail};
    let Some((paths, rule)) = stroke_detail::shape_paths(&node.kind) else {
        return Ok(None);
    };
    let mut combined: Option<Bounds> = None;
    for slot in node.appearance.slots().iter().filter(|s| paints(s, assets)) {
        let bounds = if slot.kind.is_fill() {
            path::bounds(&paths, transform)
        } else {
            let ink = stroke_detail::outline(&paths, rule, slot).map_err(|error| {
                SessionError::Other(format!(
                    "Cannot inspect the printed stroke on “{}”: {error}",
                    node.name
                ))
            })?;
            if ink.is_empty() {
                continue;
            }
            path::bounds(&ink, transform)
        };
        combined = Some(match combined {
            None => bounds,
            Some(b) => [
                b[0].min(bounds[0]),
                b[1].min(bounds[1]),
                b[2].max(bounds[2]),
                b[3].max(bounds[3]),
            ],
        });
    }
    Ok(combined)
}

struct PageCheck<'a> {
    delivered_bleed: Option<f64>,
    session: &'a Session,
    page: &'a Page,
    intent: Option<&'a crate::PdfxReport>,
    assets: &'a mut AssetDigests,
    report: &'a mut PreflightReport,
    spots: std::collections::BTreeMap<ArtId, Vec<ColorValue>>,
    first_trim: Option<(ArtId, Bounds)>,
    credit_scopes: Vec<AttributionScope>,
    frames: Vec<ArtId>,
}

pub(super) fn inspect_page(
    session: &Session,
    page: &Page,
    include_bleed: Option<bool>,
    intent: Option<&crate::PdfxReport>,
    assets: &mut AssetDigests,
    report: &mut PreflightReport,
) -> Result<(), SessionError> {
    let spots = if intent.is_some_and(|i| i.components == 3) {
        carto_render::page::artwork_spot_inks(&session.project, page.id, &session.assets)
            .map_err(|e| SessionError::Other(e.to_string()))?
    } else {
        std::collections::BTreeMap::new()
    };
    let mut check = PageCheck {
        spots,
        session,
        page,
        intent,
        assets,
        report,
        delivered_bleed: include_bleed.map(|include| if include { page.bleed_pt } else { 0.0 }),
        first_trim: None,
        credit_scopes: vec![],
        frames: vec![],
    };
    // Print admission walks the visible tree before geometric ink culling.
    // Include the same frames even when a parent clip hides all their ink.
    crate::page_terrain::visible(&page.items, &mut |node| {
        check.report.push(
            FindingCode::Image, FindingSeverity::Error,
            FindingTarget::Artwork {page_id: page.id, art_id:node.id},
            json!({"reason":"terrain_frame_preview_only","message":"This writer cannot publish a screen preview. Use a freshly prepared terrain PNG or embedded SVG with 300 ppi imagery, or choose another page."}),
            None,
        );
    });
    check.walk(&page.items, &IDENTITY, None, false)?;
    let page_target = FindingTarget::Page { page_id: page.id };
    if let Some((art_id, bounds)) = check.first_trim {
        let evidence = json!({
            "reason":if include_bleed==Some(false){"preset_excludes_bleed"}else{"artwork_at_trim"},
            "art_id":art_id, "bounds_pt":bounds,
            "trim_size_pt":page.size_pt, "bleed_pt":check.delivered_bleed,"page_bleed_pt":page.bleed_pt, "required_bleed_pt":PRINT_BLEED_PT
        });
        let args = json!({"page_id":page.id, "patch":{"bleed_pt":PRINT_BLEED_PT}});
        check.report.push(
            FindingCode::Bleed,
            FindingSeverity::Error,
            page_target,
            evidence,
            (page.bleed_pt < PRINT_BLEED_PT).then_some(("page.setup.set", args)),
        );
    }
    if !check.credit_scopes.contains(&AttributionScope::Page) {
        for id in check.frames {
            if check
                .credit_scopes
                .contains(&AttributionScope::Frame { id })
            {
                continue;
            }
            let scope = AttributionScope::Frame { id };
            let needed = session.collect_credits(page, scope);
            if needed.credits.is_empty() && needed.diagnostics.is_empty() {
                continue;
            }
            let remedy=(!needed.credits.is_empty() && needed.diagnostics.is_empty()).then(|| {
                let at=[page.margins_pt[3],page.size_pt[1]-page.margins_pt[2]];
                ("page.attribution.add",json!({"page_id":page.id,"at_pt":at,"scope":scope,"font":{"family":"Helvetica","size_pt":8.0}}))
            });
            check.report.push(
                FindingCode::Attribution, credit_severity(&needed.diagnostics, true),
                FindingTarget::Artwork {page_id:page.id, art_id:id},
                json!({"reason":"uncovered_frame","credits":needed.credits,"diagnostics":needed.diagnostics}),
                remedy,
            );
        }
    }
    Ok(())
}

impl PageCheck<'_> {
    fn image_damage(
        &mut self,
        node: &ArtNode,
        asset: &str,
        expected: &str,
        link: Option<&carto_core::art::image::ImageLink>,
        source_name: &str,
    ) -> Option<Value> {
        use crate::art::image_links::{LinkStatus, link_status};
        let assets = &self.session.assets;
        // A cached accepted preview can outlive its original. Only a current
        // host observation establishes whether that linked source is available.
        if let Some(link) = link {
            let status = link_status(assets, link);
            if status != LinkStatus::Available {
                return Some(json!({
                    "reason":status, "source_kind":"linked", "source_name":source_name,
                    "bookmark":link.bookmark, "asset":asset, "expected_sha256":expected,
                    "observed_sha256":assets.observed_link(&link.bookmark).and_then(Option::as_ref),
                    "preview_available":assets.image_asset(&node.kind).is_some()
                }));
            }
        }
        let key = match link {
            Some(link) => (Some(link.bookmark), link.last_hash.clone()),
            None => (None, asset.to_owned()),
        };
        let actual = self.assets.entry(key).or_insert_with(|| {
            assets
                .image_asset(&node.kind)
                .map(|a| format!("{:x}", Sha256::digest(a.bytes.as_ref())))
        });
        if actual.as_deref() == Some(expected) {
            return None;
        }
        let reason = if actual.is_some() {
            "hash_mismatch"
        } else {
            "missing"
        };
        let mut evidence = json!({
            "reason": reason, "asset":asset, "expected_sha256":expected, "actual_sha256":actual
        });
        if let Some(link) = link {
            evidence["source_kind"] = json!("linked");
            evidence["source_name"] = json!(source_name);
            evidence["bookmark"] = json!(link.bookmark);
        }
        Some(evidence)
    }

    fn walk(
        &mut self,
        nodes: &[ArtNode],
        parent: &[f64; 6],
        clip: Option<Bounds>,
        locked: bool,
    ) -> Result<(), SessionError> {
        for node in nodes.iter().filter(|n| n.visible) {
            let locked = locked || node.locked;
            let world = carto_core::art::transform::compose(parent, &node.transform);
            if let ArtKind::Group {
                children,
                clip: by,
                mask,
            } = &node.kind
            {
                let mut cut = clip;
                if let Some(source) = carto_core::art::mask::clip_child(children, *by) {
                    let box_pt = source.bounds_through(&carto_core::art::transform::compose(
                        &world,
                        &source.transform,
                    ));
                    if let Some(outer) = cut {
                        let Some(b) = intersection(outer, box_pt) else {
                            continue;
                        };
                        cut = Some(b)
                    } else {
                        cut = Some(box_pt)
                    }
                }
                for child in children {
                    if Some(child.id) != *by && mask.as_ref().is_none_or(|m| m.by != child.id) {
                        self.walk(std::slice::from_ref(child), &world, cut, locked)?;
                    }
                }
                continue;
            }
            let assets = &self.session.assets;
            let bounds = if node
                .appearance
                .slots()
                .iter()
                .any(|s| s.kind.uses_stroke_detail())
            {
                let Some(ink) = detailed_shape_ink(node, &world, assets)? else {
                    continue;
                };
                ink
            } else {
                let geometry = crate::art::shaped_bounds_in(
                    &self.session.project,
                    node,
                    parent,
                    &self.page.items,
                );
                with_strokes(geometry, node, &world, assets)
            };
            if clip.is_some_and(|c| intersection(bounds, c).is_none()) {
                continue;
            }
            let target = FindingTarget::Artwork {
                page_id: self.page.id,
                art_id: node.id,
            };
            let slots = node.appearance.slots();
            let painted = slots.iter().any(|s| paints(s, assets));
            let filled = slots.iter().any(|s| s.kind.is_fill() && paints(s, assets));
            let mut ink = Some(bounds);
            match &node.kind {
                ArtKind::Text { .. } if filled => {
                    let placed = crate::art::with_transform(node, world);
                    ink = self.text(node, &placed, target, locked, "art.text.set");
                }
                ArtKind::Image {
                    asset,
                    sha256,
                    link,
                    source_name,
                    crop_px,
                    w,
                    h,
                    ..
                } => {
                    if let Some(evidence) =
                        self.image_damage(node, asset, sha256, link.as_ref(), source_name)
                    {
                        self.report.push(
                            FindingCode::Asset,
                            FindingSeverity::Error,
                            target,
                            evidence,
                            link.as_ref().map(|_| ("asset.link.list", json!({}))),
                        );
                    } else {
                        let ppi = carto_core::art::image::effective_ppi(&world, *crop_px, *w, *h);
                        if ppi.iter().any(|&p| p < PRINT_IMAGE_PPI) {
                            let evidence = json!({
                                "asset":asset, "effective_ppi":ppi, "required_ppi":PRINT_IMAGE_PPI,
                                "crop_px":crop_px, "size_pt":carto_core::art::image::page_size(&world,*w,*h)
                            });
                            self.report.push(
                                FindingCode::Image,
                                FindingSeverity::Warning,
                                target,
                                evidence,
                                None,
                            );
                        }
                    }
                }
                ArtKind::Attribution { scope, .. } if filled => {
                    let b = self.session.attribution_get(&node.id.to_string())?;
                    if let Some(text) = carto_core::art::attribution::as_point_text(node) {
                        let placed = crate::art::with_transform(&text, world);
                        ink = self.text(&text, &placed, target, locked, "page.attribution.set");
                    } else {
                        ink = None;
                    }
                    let on_page = ink.is_some_and(|b| {
                        credit_ink_on_page(&self.session.project, self.page, node.id, b)
                    });
                    if on_page {
                        self.credit_scopes.push(*scope);
                    }
                    if !b.current.is_empty() || b.stale || !b.diagnostics.is_empty() {
                        let severity = credit_severity(&b.diagnostics, b.stale || !on_page);
                        let evidence = json!({
                            "scope":scope, "stale":b.stale, "ink_box_fully_visible":on_page, "current":b.current,
                            "sources":b.sources, "diagnostics":b.diagnostics
                        });
                        let remedy = (b.stale && !locked && b.diagnostics.is_empty())
                            .then(|| ("page.attribution.apply", json!({"art_id":node.id})));
                        self.report.push(
                            FindingCode::Attribution,
                            severity,
                            target,
                            evidence,
                            remedy,
                        );
                    }
                }
                ArtKind::Frame { .. } => {
                    let trim = [0.0, 0.0, self.page.size_pt[0], self.page.size_pt[1]];
                    if clip
                        .map_or(Some(bounds), |c| intersection(c, bounds))
                        .and_then(|b| intersection(b, trim))
                        .is_some()
                    {
                        self.frames.push(node.id);
                    }
                }
                _ if !painted => ink = None,
                _ => {}
            }
            if self.first_trim.is_none()
                && self.delivered_bleed.is_some_and(|b| b < PRINT_BLEED_PT)
                && let Some(b) = ink
            {
                let [w, h] = self.page.size_pt;
                let clipped = clip.map_or(Some(b), |c| intersection(b, c));
                if let Some(b) = clipped
                    && intersection(b, [0.0, 0.0, w, h]).is_some()
                    && (b[0] <= 0.0 || b[1] <= 0.0 || b[2] >= w || b[3] >= h)
                {
                    self.first_trim = Some((node.id, b));
                }
            }
            if let Some(intent) = self.intent
                && let Some(inks) = self.spots.remove(&node.id)
            {
                // A generated part of a frame or legend can carry this ink as
                // well. Offer a slot edit only on an object whose appearance
                // supplies all of its ink, and only for a single affected slot.
                let all_slot_inks = match &node.kind {
                    ArtKind::Ellipse { .. }
                    | ArtKind::Polygon { .. }
                    | ArtKind::Star { .. }
                    | ArtKind::Line { .. }
                    | ArtKind::Rect { .. }
                    | ArtKind::Path { .. }
                    | ArtKind::Image { .. } => true,
                    ArtKind::Text { runs, .. } => runs.is_empty(),
                    _ => false,
                };
                let slots = slots
                    .iter()
                    .filter(|s| {
                        paints(s, assets)
                            && !s.paint.is_surface()
                            && matches!(s.paint.value(), ColorValue::Spot { .. })
                    })
                    .collect::<Vec<_>>();
                let remedy = match slots.as_slice() {
                    [slot] if all_slot_inks && !locked => Some((
                        "art.appearance.set",
                        json!({"art_id":node.id,"slot_id":slot.id,"paint":slot.paint.color(),"overprint":false}),
                    )),
                    _ => None,
                };
                let evidence = json!({"reason":"spot_under_rgb","output_intent":intent.output_intent,"inks":inks});
                self.report.push(
                    FindingCode::Color,
                    FindingSeverity::Error,
                    target,
                    evidence,
                    remedy,
                );
            }
        }
        Ok(())
    }

    fn text(
        &mut self,
        node: &ArtNode,
        placed: &ArtNode,
        target: FindingTarget,
        locked: bool,
        font_edit: &'static str,
    ) -> Option<Bounds> {
        let items = &self.page.items;
        let layout = carto_render::art_text::layout(placed, items)?;
        let styled = matches!(&placed.kind,ArtKind::Text{runs,..} if !runs.is_empty());
        let uses = carto_render::font_report::node_font_uses(placed, items);
        let mut severity = FindingSeverity::Warning;
        let mut problems = vec![];
        let mut remedy = None;
        for fonts in uses {
            let unembeddable = self.report.request.profile == PreflightProfile::Pdfx4
                && fonts
                    .faces
                    .iter()
                    .any(|f| f.embeddable != crate::Embeddability::Embeddable);
            if !fonts.substituted && fonts.missing_glyphs == 0 && !unembeddable {
                continue;
            }
            if fonts.missing_glyphs > 0 || unembeddable {
                severity = FindingSeverity::Error;
            }
            if !styled && !locked && severity == FindingSeverity::Warning {
                remedy = fonts.resolved_family.as_ref().map(|family| {
                    (
                        font_edit,
                        json!({"art_id":node.id,"font":{"family":family}}),
                    )
                });
            }
            problems.push(json!({
                "requested":fonts.requested_family, "resolved":fonts.resolved_family,
                "substituted":fonts.substituted, "missing_glyphs":fonts.missing_glyphs,
                "missing_characters":fonts.missing_characters, "faces":fonts.faces
            }));
        }
        if !problems.is_empty() {
            self.report.push(
                FindingCode::Font,
                severity,
                target,
                json!({"font_uses":problems}),
                remedy,
            );
        }
        if layout.overset {
            let remedy = match (&node.kind, layout.required_box_height_pt) {
                (
                    ArtKind::Text {
                        frame:
                            TextFrame::Area {
                                w, inset, valign, ..
                            },
                        ..
                    },
                    Some(h),
                ) if !locked && h <= MAX_ART_EXTENT_PT => Some((
                    "art.text.set_frame",
                    json!({"art_id":node.id,"frame": TextFrame::Area{w:*w,h,inset:*inset,valign:*valign}}),
                )),
                _ => None,
            };
            let evidence = json!({
                "line_count":layout.line_count, "visible_lines":layout.visible_line_count,
                "glyph_count":layout.glyph_count, "visible_glyphs":layout.visible_glyph_count,
                "frame":layout.frame
            });
            self.report.push(
                FindingCode::Text,
                FindingSeverity::Warning,
                target,
                evidence,
                remedy,
            );
        }
        layout.ink_bounds_pt
    }
}
