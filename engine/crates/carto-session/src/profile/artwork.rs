//! Render ordinary M5 marks once. Refresh owns their geometry and the text
//! strings, while manual paint, object names and group placement survive.
use super::*;
use carto_core::{
    Color,
    art::{Appearance, ArtKind, FontSpec, Paint, PathNode, Stroke, Subpath, TextAlign, TextFrame},
};

fn color([r, g, b]: [u8; 3]) -> Color {
    Color::rgb(r, g, b)
}
fn line(chart: &ProfileChart) -> Appearance {
    Appearance::none().with_stroke(Some(Stroke::solid(
        color(chart.stroke_rgb),
        chart.stroke_pt,
    )))
}
fn fill(chart: &ProfileChart) -> Appearance {
    Appearance::fill(Paint::solid(color(chart.fill_rgb)))
}

fn label(name: &str, text: String, anchor: [f64; 2], align: TextAlign, size: f64) -> ArtNode {
    let mut n = ArtNode::new(
        name,
        ArtKind::Text {
            content: text,
            anchor,
            align,
            font: FontSpec::new("Helvetica Neue", size),
            tracking_pt: 0.,
            frame: TextFrame::Point,
            paragraph_style: None,
            overrides: vec![],
            runs: vec![],
            leading_pt: None,
            space_before_pt: 0.,
            space_after_pt: 0.,
            indent_pt: 0.,
        },
    );
    n.appearance = Appearance::fill(Paint::solid(Color::rgb(32, 59, 63)));
    n
}

fn path(name: &str, points: Vec<Vec<[f64; 2]>>, closed: bool, appearance: Appearance) -> ArtNode {
    let mut id = 0;
    let subpaths = points
        .into_iter()
        .map(|path| Subpath {
            closed,
            nodes: path
                .into_iter()
                .map(|p| {
                    id += 1;
                    PathNode::corner(id, p)
                })
                .collect(),
        })
        .collect();
    let mut n = ArtNode::new(
        name,
        ArtKind::Path {
            subpaths,
            fill_rule: Default::default(),
        },
    );
    n.appearance = appearance;
    n
}

fn marks(profile: &RouteProfile) -> Vec<ArtNode> {
    let metrics = &profile.metrics;
    let chart = &profile.chart;
    let [w, h] = chart.size_pt;
    let (x0, x1, y0, y1) = (55., w - 9., 29., h - 31.);
    let range = metrics.max_m - metrics.min_m;
    let (low, high) = if range < 1e-6 {
        (metrics.min_m - 1., metrics.max_m + 1.)
    } else {
        (metrics.min_m, metrics.max_m)
    };
    let mut runs = vec![];
    let mut run = vec![];
    let mut part = 0;
    for p in &profile.positions {
        if p.segment != part || p.elevation_m.is_none() {
            if run.len() >= 2 {
                runs.push(std::mem::take(&mut run));
            }
            run.clear();
        }
        part = p.segment;
        if let Some(v) = p.elevation_m {
            run.push([
                x0 + (x1 - x0) * p.distance_m / metrics.length_m,
                y1 - (y1 - y0) * (v - low) / (high - low),
            ]);
        }
    }
    if run.len() >= 2 {
        runs.push(run);
    }
    let areas = runs
        .iter()
        .map(|r| {
            let mut points = r.clone();
            points.extend([[r[r.len() - 1][0], y1], [r[0][0], y1]]);
            points
        })
        .collect();
    let mut area = path("Elevation fill", areas, true, fill(chart));
    area.visible = chart.show_fill;
    let trace = path("Elevation line", runs, false, line(chart));
    let axes = path(
        "Profile axes",
        vec![
            vec![[x0, y0], [x0, y1], [x1, y1]],
            vec![[x0 - 3., y0], [x0, y0]],
            vec![[x1, y1], [x1, y1 + 3.]],
        ],
        false,
        Appearance::none().with_stroke(Some(Stroke::solid(Color::rgb(68, 85, 90), 0.65))),
    );
    let (scale, unit, distance) = match chart.units {
        ProfileUnits::Metric => (
            1.,
            "m",
            if metrics.length_m < 1000. {
                format!("{:.1} m", metrics.length_m)
            } else {
                format!("{:.2} km", metrics.length_m / 1000.)
            },
        ),
        ProfileUnits::Imperial => (
            1. / 0.3048,
            "ft",
            if metrics.length_m < 1609.344 {
                format!("{:.1} ft", metrics.length_m / 0.3048)
            } else {
                format!("{:.2} mi", metrics.length_m / 1609.344)
            },
        ),
    };
    let caption = if let (Some(up), Some(down)) = (metrics.ascent_m, metrics.descent_m) {
        format!("Raw · +{:.1} / −{:.1} {unit}", up * scale, down * scale)
    } else {
        format!("Raw · {:.1} m interval", profile.source.interval_m)
    };
    vec![
        area,
        trace,
        axes,
        label(
            "Profile title",
            chart.title.clone(),
            [x0, 14.],
            TextAlign::Left,
            12.,
        ),
        label(
            "Upper height",
            format!("{:.1} {unit}", high * scale),
            [x0 - 6., y0 + 3.],
            TextAlign::Right,
            8.,
        ),
        label(
            "Lower height",
            format!("{:.1} {unit}", low * scale),
            [x0 - 6., y1 + 3.],
            TextAlign::Right,
            8.,
        ),
        label("Start", "0".into(), [x0, y1 + 12.], TextAlign::Center, 8.),
        label("Distance", distance, [x1, y1 + 12.], TextAlign::Right, 8.),
        label("Sampling", caption, [x0, h - 4.], TextAlign::Left, 8.),
    ]
}

fn content_hash(children: &[ArtNode]) -> Result<String, SessionError> {
    let mut h = Sha256::new();
    for child in children {
        let record = match &child.kind {
            ArtKind::Text {
                content,
                anchor,
                frame: TextFrame::Point,
                runs,
                ..
            } if runs.is_empty() => serde_json::to_vec(&(content, anchor)),
            _ => serde_json::to_vec(&(&child.kind, child.transform)),
        };
        h.update(record.map_err(invalid)?);
    }
    Ok(format!("{:x}", h.finalize()))
}

pub(super) fn changed(node: &ArtNode, profile: &RouteProfile) -> Result<bool, SessionError> {
    let ArtKind::Group {
        children,
        clip: None,
        mask: None,
    } = &node.kind
    else {
        return Ok(true);
    };
    Ok(children.len() != 9 || content_hash(children)? != profile.content_sha256)
}

fn update(
    children: &mut [ArtNode],
    before: &ArtNode,
    chart: &ProfileChart,
) -> Result<(), SessionError> {
    let ArtKind::Group { children: old, .. } = &before.kind else {
        return Err(invalid("Expected a profile group"));
    };
    let profile = before
        .route_profile
        .as_deref()
        .ok_or_else(|| invalid("The profile was detached"))?;
    if changed(before, profile)? {
        return Err(invalid(
            "Generated paths or text were edited. Detach to keep this artwork, or undo the edits before refreshing.",
        ));
    }
    for (i, (new, existing)) in children.iter_mut().zip(old).enumerate() {
        let paint_changed = match i {
            0 => profile.chart.fill_rgb != chart.fill_rgb,
            1 => {
                profile.chart.stroke_rgb != chart.stroke_rgb
                    || profile.chart.stroke_pt != chart.stroke_pt
            }
            _ => false,
        };
        if paint_changed {
            let default = if i == 0 {
                fill(&profile.chart)
            } else {
                line(&profile.chart)
            };
            if existing.graphic_style.is_some() || existing.appearance != default {
                return Err(invalid(
                    "Keep the previous profile colours and stroke width to preserve manual appearance overrides.",
                ));
            }
        } else {
            new.appearance = existing.appearance.clone();
            new.graphic_style = existing.graphic_style;
        }
        new.id = existing.id;
        new.name = existing.name.clone();
        if i != 0 || profile.chart.show_fill == chart.show_fill {
            new.visible = existing.visible;
        }
        new.transform = existing.transform;
        if let ArtKind::Text {
            content, anchor, ..
        } = &new.kind
        {
            let mut style = existing.kind.clone();
            if let ArtKind::Text {
                content: old_text,
                anchor: old_anchor,
                ..
            } = &mut style
            {
                old_text.clone_from(content);
                *old_anchor = *anchor;
                new.kind = style;
            }
        }
    }
    Ok(())
}

pub(super) fn group(
    mut profile: RouteProfile,
    at: [f64; 2],
    previous: Option<&ArtNode>,
) -> Result<ArtNode, SessionError> {
    let mut children = marks(&profile);
    if let Some(node) = previous {
        update(&mut children, node, &profile.chart)?;
    }
    profile.content_sha256 = content_hash(&children)?;
    let kind = ArtKind::Group {
        children,
        clip: None,
        mask: None,
    };
    let mut node = if let Some(old) = previous {
        let mut group = old.clone();
        group.kind = kind;
        group
    } else {
        let mut group = ArtNode::new("Route profile", kind);
        group.transform[4] = at[0];
        group.transform[5] = at[1];
        group
    };
    node.route_profile = Some(Box::new(profile));
    node.validate().map_err(invalid)?;
    Ok(node)
}
