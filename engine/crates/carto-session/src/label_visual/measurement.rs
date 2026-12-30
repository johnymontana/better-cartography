use super::*;
use carto_core::display_list::{DisplayList, Group, Item};

pub(super) fn intersects(a: &[[f32; 2]; 4], b: &[[f32; 2]; 4]) -> bool {
    // Strict separating-axis test on convex glyph quads. Projection equality
    // means touching edges, not a positive-area collision.
    if a.iter().chain(b).flatten().any(|v| !v.is_finite()) {
        return false;
    }
    let area = |q: &[[f32; 2]; 4]| {
        (0..4)
            .map(|i| {
                let j = (i + 1) % 4;
                q[i][0] as f64 * q[j][1] as f64 - q[j][0] as f64 * q[i][1] as f64
            })
            .sum::<f64>()
            .abs()
    };
    if area(a) == 0. || area(b) == 0. {
        return false;
    }
    for q in [a, b] {
        for i in 0..4 {
            let j = (i + 1) % 4;
            let axis = [-(q[j][1] - q[i][1]) as f64, (q[j][0] - q[i][0]) as f64];
            if axis == [0., 0.] {
                continue;
            }
            let project = |r: &[[f32; 2]; 4]| {
                r.iter()
                    .map(|p| p[0] as f64 * axis[0] + p[1] as f64 * axis[1])
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                        (lo.min(v), hi.max(v))
                    })
            };
            let (a0, a1) = project(a);
            let (b0, b1) = project(b);
            if a1 <= b0 || b1 <= a0 {
                return false;
            }
        }
    }
    true
}
fn visible_intersection(a: &[[f32; 2]; 4], b: &[[f32; 2]; 4], view: [f32; 2]) -> bool {
    if !intersects(a, b) {
        return false;
    }
    let mut polygon: Vec<[f64; 2]> = a.iter().map(|p| [p[0] as f64, p[1] as f64]).collect();
    let frame = [[0., 0.], [view[0], 0.], [view[0], view[1]], [0., view[1]]];
    for clip in [b, &frame] {
        let orientation = (0..4)
            .map(|i| {
                let j = (i + 1) % 4;
                clip[i][0] as f64 * clip[j][1] as f64 - clip[j][0] as f64 * clip[i][1] as f64
            })
            .sum::<f64>()
            .signum();
        for i in 0..4 {
            if polygon.len() < 3 {
                return false;
            }
            let p = clip[i];
            let q = clip[(i + 1) % 4];
            let side = |r: [f64; 2]| {
                orientation
                    * ((q[0] - p[0]) as f64 * (r[1] - p[1] as f64)
                        - (q[1] - p[1]) as f64 * (r[0] - p[0] as f64))
            };
            let mut next = Vec::new();
            let mut previous = *polygon.last().expect("nonempty polygon");
            let mut previous_side = side(previous);
            for current in polygon {
                let current_side = side(current);
                if (previous_side >= 0.) != (current_side >= 0.) {
                    let t = previous_side / (previous_side - current_side);
                    next.push([
                        previous[0] + t * (current[0] - previous[0]),
                        previous[1] + t * (current[1] - previous[1]),
                    ]);
                }
                if current_side >= 0. {
                    next.push(current);
                }
                previous = current;
                previous_side = current_side;
            }
            polygon = next;
        }
    }
    polygon.len() >= 3
        && (0..polygon.len())
            .map(|i| {
                let j = (i + 1) % polygon.len();
                polygon[i][0] * polygon[j][1] - polygon[j][0] * polygon[i][1]
            })
            .sum::<f64>()
            .abs()
            > 0.
}
fn feature(label: &PlacedLabel) -> LabelRef {
    LabelRef {
        layer_id: label.layer_id.clone(),
        feature_id: label.feature_id,
    }
}
fn broad_intersection(a: &PlacedLabel, b: &PlacedLabel) -> bool {
    fn bounds(q: &[[f32; 2]; 4]) -> [f32; 4] {
        q.iter().fold(
            [
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ],
            |a, p| {
                [
                    a[0].min(p[0]),
                    a[1].min(p[1]),
                    a[2].max(p[0]),
                    a[3].max(p[1]),
                ]
            },
        )
    }
    let a = bounds(&a.quad);
    let b = bounds(&b.quad);
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}
pub(super) fn collisions(
    labels: &[PlacedLabel],
    glyphs: &[Vec<[[f32; 2]; 4]>],
    control: &MapExportControl,
    view: [f32; 2],
) -> Result<Vec<LabelCollision>, ProposalError> {
    let mut pairs = BTreeSet::new();
    for i in 0..labels.len() {
        control.terrain().check_cancelled()?;
        for j in i + 1..labels.len() {
            if !broad_intersection(&labels[i], &labels[j]) {
                continue;
            }
            let mut found = false;
            'glyphs: for a in &glyphs[i] {
                control.terrain().check_cancelled()?;
                for b in &glyphs[j] {
                    if visible_intersection(a, b, view) {
                        found = true;
                        break 'glyphs;
                    }
                }
            }
            if found {
                let a = feature(&labels[i]);
                let b = feature(&labels[j]);
                let pair = if a <= b {
                    LabelCollision { a, b }
                } else {
                    LabelCollision { a: b, b: a }
                };
                if !pairs.contains(&pair) && pairs.len() == MAX_PAIRS {
                    return Err(bound("more than 4096 collision pairs"));
                }
                pairs.insert(pair);
            }
        }
    }
    Ok(pairs.into_iter().collect())
}
type GlyphQuad = [[f32; 2]; 4];
type MeasuredGlyphs = Vec<Vec<GlyphQuad>>;
type Measurement = (Vec<PlacedLabel>, MeasuredGlyphs);

/// The feature labels of the display list's `labels` group, with their glyph
/// quads in preview pixels.
pub(super) fn measure(
    s: &Session,
    list: &DisplayList,
    control: &MapExportControl,
) -> Result<Measurement, ProposalError> {
    fn walk(
        s: &Session,
        g: &Group,
        labels: &mut Vec<PlacedLabel>,
        glyphs: &mut MeasuredGlyphs,
        control: &MapExportControl,
    ) -> Result<(), ProposalError> {
        if !g.opacity.is_finite() {
            return Err(bound("non-finite label-group opacity"));
        }
        if g.opacity <= 0. {
            return Ok(());
        }
        // An arbitrary path clip would hide glyph parts the measurement counts.
        if g.clip.is_some() {
            return Err(bound("clipped label groups cannot be measured exactly"));
        }
        // A mask (#882) fades glyph parts as a clip hides them.
        if g.mask.is_some() {
            return Err(bound("masked label groups cannot be measured exactly"));
        }
        for item in &g.items {
            control.terrain().check_cancelled()?;
            match item {
                Item::Group(group) => walk(s, group, labels, glyphs, control)?,
                Item::Text(text) if text.feature.is_some() => {
                    if text.paint.color.a == 0
                        && text.paint.gradient.is_none()
                        && text.paint.pattern.is_none()
                        && text.halo.as_ref().is_none_or(|halo| halo.color.a == 0)
                    {
                        continue;
                    }
                    if text.origin.iter().any(|v| !v.is_finite())
                        || !text.size.is_finite()
                        || !text.tracking.is_finite()
                    {
                        return Err(bound("non-finite text transform"));
                    }
                    if labels.len() == MAX_LABELS {
                        return Err(bound("more than 2048 placements"));
                    }
                    let quads = carto_render::text_quads(text);
                    if quads.iter().flatten().flatten().any(|v| !v.is_finite()) {
                        return Err(bound("non-finite glyph bounds"));
                    }
                    let Some(label) = crate::scene_label_from_quads(text, &quads) else {
                        continue;
                    };
                    if label
                        .quad
                        .iter()
                        .flatten()
                        .chain(label.anchor.iter())
                        .any(|v| !v.is_finite())
                        || !label.rotation_deg.is_finite()
                    {
                        return Err(bound("non-finite label bounds"));
                    }
                    let layer_id = label.feature.layer.to_string();
                    let overridden = s
                        .overrides_of(&layer_id)?
                        .contains_key(&label.feature.feature_id);
                    labels.push(PlacedLabel {
                        layer_id,
                        feature_id: label.feature.feature_id,
                        text: label.text,
                        // The offscreen preview must round-trip exactly through
                        // label.placed.list. Picking data belongs only to a live canvas.
                        source: None,
                        quad: label.quad,
                        anchor: label.anchor,
                        rotation_deg: label.rotation_deg,
                        overridden,
                    });
                    glyphs.push(quads);
                }
                _ => (),
            }
        }
        Ok(())
    }
    let mut labels = Vec::new();
    let mut glyphs = Vec::new();
    for group in carto_render::scene::placed_label_groups(&list.root) {
        walk(s, group, &mut labels, &mut glyphs, control)?;
    }
    Ok((labels, glyphs))
}
/// One display list is measured, then drawn by the CPU/Final renderer and
/// hashed; the PNG itself is not kept.
pub(super) fn render(
    s: &Session,
    options: &LabelPreviewOptions,
    control: &MapExportControl,
    id: &str,
    revision: u64,
) -> Result<Rendered, ProposalError> {
    let capture = s
        .capture_map_preview(options_map(options), control)?
        .with_url_resolver(crate::terrain::local_only_url_resolver());
    let job = s.finish_map_preview(capture.prepare()?)?;
    let layout = job.label_preview_layout();
    let (labels, glyphs) = measure(s, job.display_list(), control)?;
    let collisions = collisions(
        &labels,
        &glyphs,
        control,
        [layout.width as f32, layout.height as f32],
    )?;
    let placement = job
        .display_list()
        .root
        .label_diagnostics
        .as_deref()
        .cloned()
        .unwrap_or_default();
    let warnings = job.display_list().warnings.clone();
    let preview = job.render_preview()?;
    let png = preview
        .png()
        .ok_or_else(|| SessionError::Other("label preview requires PNG".into()))?;
    let record = LabelPreviewRecord {
        preview_id: id.into(),
        document_id: s.document_id().to_string(),
        revision,
        width: layout.width,
        height: layout.height,
        extent: layout.extent,
        crs: s.crs(),
        pixel_to_map: [
            layout.extent.width() / layout.width as f64,
            0.,
            0.,
            -layout.extent.height() / layout.height as f64,
            layout.extent.min_x,
            layout.extent.max_y,
        ],
        png_sha256: hash(png),
        placed_count: labels.len() as u32,
        collision_count: collisions.len() as u32,
        preserved_count: labels.iter().filter(|l| l.overridden).count() as u32,
        warnings,
    };
    Ok(Rendered {
        placement,
        record,
        labels,
        glyphs,
        collisions,
    })
}
