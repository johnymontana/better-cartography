//! Dynamic legends on a page (#856): the entries a legend lists for the map
//! frame it is linked to, laid out in columns, each with a sample of its
//! rule's symbol drawn by the scene's own symbol drawer.
//!
//! # Entries
//!
//! The entries are read from the frame's project as the frame draws it
//! (`frame::frame_project`: its own CRS and layer overrides), in drawing
//! order, groups flattened, never stored:
//!
//! - [`LegendPolicy::AllRules`]: every rule of every vector layer, whatever
//!   its visibility and scale range, and every single-band raster's ramp;
//! - [`LegendPolicy::VisibleInFrame`]: the layers the frame's scene draws at
//!   its scale and visibility (`scene::drawn_layers` for the frame's
//!   viewport), and of those the rules whose scale range holds the frame's
//!   scale denominator. Whether a rule's filter matches a feature in view
//!   is not counted: a visible entry is one drawn at the frame's scale and
//!   visibility.
//!
//! A rule that draws nothing but labels has no sample and is not listed
//! (a diagnostic says so); its label is the rule's name, or the layer's when
//! the rule has none. Each entry is identified by its layer's id, the rule's
//! index and the rule's name ([`LegendEntryId`]).
//!
//! # Samples
//!
//! A sample is the rule's symbol drawn on a synthetic patch, line or point
//! (`crate::scene::legend_sample`). A colour given by SQL is not evaluated
//! here (DuckDB is the only expression language): a fill coloured by
//! `color_ramp('<name>', …)` is drawn with that ramp of the style library
//! left to right, as is a marker-only symbol whose fill is one (as a bar),
//! and a single-band raster's ramp; any other SQL colour takes the scene's
//! default and a diagnostic says so.
//!
//! # Layout
//!
//! `carto_core::art::legend::geometry` gives the sizes: entries flow
//! column-major, `ceil(n / columns)` to a column, each column at most
//! `max_height_pt` tall with the heading. What does not fit, and what is
//! past [`MAX_LEGEND_ENTRIES`], is listed in [`LegendLayout::overflow`] and
//! named in a page warning (`legend “<name>”: N of M entries do not fit`),
//! never dropped silently. A legend whose frame is not a map frame on its
//! page draws nothing and warns, as a scale bar does.

use std::borrow::Cow;

use carto_core::art::legend::{self as model, LegendGeometry, MAX_LEGEND_ENTRIES};
use carto_core::art::text::text_item;
use carto_core::art::{
    ArtKind, ArtNode, AttributionTextStyle, FontSpec, LegendEntryId, LegendPolicy, TextAlign,
};
use carto_core::display_list::{GradientStop, Group, Item, TextItem};
use carto_core::style::Color;
use carto_core::{
    Assets, BandStyle, Layer, LayerId, LayerKind, Project, RampSpec, Rule, Symbol, SymbolLayer,
};
use serde::Serialize;

use super::frame::{frame_project, frame_viewport};
use crate::scene::legend_sample::{self, SampleShape};

/// What an entry's sample shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SampleKind {
    /// A patch: the symbol has a fill, hatch or pattern.
    Fill,
    /// A line: the symbol strokes and has no fill.
    Line,
    /// A point: the symbol only has markers.
    Marker,
    /// A continuous colour ramp, drawn as a bar.
    Ramp,
}

/// One entry a legend draws, and where.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct LegendEntry {
    pub id: LegendEntryId,
    /// The layer's name.
    pub layer_name: String,
    /// What the entry reads: the rule's name, or the layer's.
    pub label: String,
    pub sample_kind: SampleKind,
    /// Zero-based column and row.
    pub column: usize,
    pub row: usize,
    /// `[min_x, min_y, max_x, max_y]` of the sample box in the legend's own
    /// space, points, y down.
    pub sample_box_pt: [f64; 4],
}

/// A legend as laid out now: its entries, what does not fit and what was
/// drawn differently from what was asked. Derived when asked, never stored.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct LegendLayout {
    /// The entries drawn, column by column.
    pub entries: Vec<LegendEntry>,
    /// How many entries the policy lists, drawn or not.
    pub entry_count: usize,
    /// The entries that do not fit, in order: not drawn, and named in a page
    /// warning.
    pub overflow: Vec<LegendEntryId>,
    /// Columns drawn, and rows in the fullest.
    pub columns_used: usize,
    pub rows_per_column: usize,
    /// `[min_x, min_y, max_x, max_y]` of what is laid out, in the legend's
    /// own space: what records, hit tests and selection use.
    pub local_bounds_pt: [f64; 4],
    /// What is drawn differently from what was asked (a colour given by
    /// SQL, a rule with nothing to sample, entries that do not fit), one
    /// line each, also a page warning when it is drawn.
    pub diagnostics: Vec<String>,
}

/// Why a legend has no entries to draw: its message names the legend and
/// what is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegendError(pub String);

impl std::fmt::Display for LegendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LegendError {}

/// What an entry's sample draws.
#[derive(Debug, Clone)]
enum Sample {
    /// The rule's symbol, with its `color_ramp` fills as these stops.
    Symbol(Symbol, Option<Vec<GradientStop>>),
    /// A linked circle uses the rule's paints and the saved physical size
    /// at the chosen value, bypassing SQL fallback on the synthetic point.
    Magnitude {
        symbol: Symbol,
        outside_pt: f64,
        source_label: String,
    },
    /// A class has a stable dataset key and a separate human-readable label.
    Class { color: Color, source_label: String },
    /// A ramp bar.
    Bar(Vec<GradientStop>),
}

/// An entry before layout.
#[derive(Debug, Clone)]
struct Candidate {
    id: LegendEntryId,
    layer_name: String,
    label: String,
    kind: SampleKind,
    sample: Sample,
}

/// Everything a legend draws: its node's fields, its candidates and their
/// places.
struct Plan<'a> {
    style: &'a AttributionTextStyle,
    heading: Option<&'a str>,
    g: LegendGeometry,
    candidates: Vec<Candidate>,
    /// Where the first `placed` candidates go: (column, row, x, y of the
    /// sample box's top-left).
    places: Vec<(usize, usize, f64, f64)>,
    /// The heading's anchor and the laid-out width.
    heading_anchor: [f64; 2],
    layout: LegendLayout,
}

fn ramp_stops(colors: &[Color]) -> Vec<GradientStop> {
    legend_sample::even_stops(colors)
}

/// A raster ramp's stops: a named ramp's colours spread evenly, or data
/// stops at their values' places between the first and the last.
fn raster_stops(ramp: &RampSpec) -> Result<Vec<GradientStop>, String> {
    match ramp {
        RampSpec::Named(name) => carto_core::library::ramp(name)
            .map(|r| ramp_stops(&r.stops))
            .ok_or_else(|| {
                format!("names the ramp “{name}”, which the style library does not have")
            }),
        RampSpec::Stops(stops) if stops.is_empty() => Err("has a ramp without stops".into()),
        RampSpec::Stops(stops) => {
            let (lo, hi) = (stops[0].0, stops[stops.len() - 1].0);
            let span = hi - lo;
            let last = (stops.len() - 1).max(1) as f64;
            Ok(stops
                .iter()
                .enumerate()
                .map(|(i, (v, c))| GradientStop {
                    offset: if span.is_finite() && span > 0.0 {
                        ((v - lo) / span).clamp(0.0, 1.0) as f32
                    } else {
                        (i as f64 / last) as f32
                    },
                    color: *c,
                })
                .collect())
        }
    }
}

/// The SQL colours of a symbol layer: (what, SQL).
fn sql_colors<'a>(layer: &'a SymbolLayer) -> Vec<(&'static str, &'a str)> {
    let mut out: Vec<(&'static str, &'a str)> = Vec::new();
    let mut push = |what: &'static str, e: Option<&'a str>| {
        out.extend(e.map(|sql| (what, sql)));
    };
    match layer {
        SymbolLayer::Fill(f) => {
            push("fill", f.color.sql());
            for stop in f.gradient.iter().flat_map(|g| &g.stops) {
                push("fill gradient", stop.color.sql());
            }
        }
        SymbolLayer::Hatch(h) => {
            push("hatch", h.color.sql());
            push(
                "hatch background",
                h.background.as_ref().and_then(|e| e.sql()),
            );
        }
        SymbolLayer::Stroke(s) => {
            push("stroke", s.color.sql());
            for stop in s.gradient.iter().flat_map(|g| &g.stops) {
                push("stroke gradient", stop.color.sql());
            }
        }
        SymbolLayer::Marker(m) => {
            push("marker fill", m.fill.sql());
            push(
                "marker outline",
                m.stroke.as_ref().and_then(|s| s.color.sql()),
            );
        }
        SymbolLayer::SvgMarker(m) => {
            push("SVG marker fill", m.fill.as_ref().and_then(|e| e.sql()));
            push(
                "SVG marker outline",
                m.stroke.as_ref().and_then(|e| e.sql()),
            );
        }
        SymbolLayer::Knockout(_) | SymbolLayer::Pattern(_) | SymbolLayer::Label(_) => {}
    }
    out
}

/// The candidate of `rule` (index `index`) of vector layer `layer`, and
/// what it says about its sample; `None` when it draws only labels.
fn rule_candidate(
    legend: &str,
    layer: &Layer,
    index: usize,
    rule: &Rule,
    diagnostics: &mut Vec<String>,
) -> Option<Candidate> {
    let id = LegendEntryId {
        layer_id: layer.id,
        rule_index: index,
        rule_name: rule.name.clone(),
    };
    let label = match rule.name.trim() {
        "" => layer.name.clone(),
        _ => rule.name.clone(),
    };
    let who = format!(
        "legend “{legend}”: rule “{}” of layer “{}”",
        rule.name, layer.name
    );
    if let Some(report) = layer.thematic.as_ref().and_then(|b| b.sizes.as_ref()) {
        let Some(entry) = report.entries.get(index) else {
            diagnostics.push(format!(
                "{who} has a stale magnitude sample. Review this classification."
            ));
            return None;
        };
        let mut symbol = rule.symbol.clone();
        let Ok(marker) = carto_core::thematic::magnitude::circle(&mut symbol) else {
            diagnostics.push(format!(
                "{who} no longer has a compatible point symbol. Review its magnitude sample."
            ));
            return None;
        };
        marker.size = entry.diameter_pt.into();
        let outline = marker
            .stroke
            .as_ref()
            .and_then(|s| s.width.constant())
            .copied()
            .unwrap_or_default();
        let outside_pt = if entry.diameter_pt == 0. {
            0.
        } else {
            entry.diameter_pt + outline
        };
        return Some(Candidate {
            id,
            layer_name: layer.name.clone(),
            label: entry.label.clone(),
            kind: SampleKind::Marker,
            sample: Sample::Magnitude {
                symbol,
                outside_pt,
                source_label: entry.label.clone(),
            },
        });
    }
    let Some(shape) = legend_sample::shape_of(&rule.symbol) else {
        diagnostics.push(format!(
            "{who} draws only labels; it has no sample and is not listed"
        ));
        return None;
    };
    let mut ramp: Option<Vec<GradientStop>> = None;
    let mut bar = false;
    let mut fallback = Vec::new();
    for layer in &rule.symbol.layers {
        for (what, sql) in sql_colors(layer) {
            let ramp_of = legend_sample::ramp_name(sql);
            let rampable = match (layer, what) {
                (SymbolLayer::Fill(_), "fill") => true,
                (SymbolLayer::Marker(_), "marker fill") => shape == SampleShape::Point,
                _ => false,
            };
            match (rampable, ramp_of.map(|n| (n, carto_core::library::ramp(n)))) {
                (true, Some((_, Some(r)))) => {
                    ramp.get_or_insert_with(|| ramp_stops(&r.stops));
                    bar |= matches!(layer, SymbolLayer::Marker(_));
                }
                (true, Some((name, None))) => diagnostics.push(format!(
                    "{who} colours its {what} with the ramp “{name}”, which the style library \
                     does not have; its sample shows the default colour"
                )),
                _ => fallback.push(what),
            }
        }
    }
    if !fallback.is_empty() {
        fallback.dedup();
        diagnostics.push(format!(
            "{who} colours its {} by SQL, which a sample does not evaluate; its sample shows \
             the default colour",
            fallback.join(", ")
        ));
    }
    let kind = match (&ramp, shape) {
        (Some(_), _) => SampleKind::Ramp,
        (None, SampleShape::Patch) => SampleKind::Fill,
        (None, SampleShape::Line) => SampleKind::Line,
        (None, SampleShape::Point) => SampleKind::Marker,
    };
    let sample = match ramp {
        Some(stops) if bar => Sample::Bar(stops),
        ramp => Sample::Symbol(rule.symbol.clone(), ramp),
    };
    Some(Candidate {
        id,
        layer_name: layer.name.clone(),
        label,
        kind,
        sample,
    })
}

/// The candidates of `layers` (drawing order, groups flattened) under
/// `policy`, at scale denominator `scale`; `drawn` the layers the frame's
/// scene draws.
fn candidates(
    legend: &str,
    layers: &[Layer],
    policy: LegendPolicy,
    scale: f64,
    drawn: &[LayerId],
    out: &mut Vec<Candidate>,
    diagnostics: &mut Vec<String>,
) {
    for layer in layers {
        let shown = policy == LegendPolicy::AllRules || drawn.contains(&layer.id);
        match &layer.kind {
            LayerKind::Group { children } => {
                candidates(legend, children, policy, scale, drawn, out, diagnostics)
            }
            LayerKind::Vector { style, .. } if shown => {
                if let Some(report) = layer.thematic.as_ref().and_then(|b| b.sizes.as_ref()) {
                    diagnostics.extend(report.warnings.iter().map(|warning| {
                        format!("Legend “{legend}”, layer “{}”: {warning}", layer.name)
                    }));
                }
                for (index, rule) in style.rules.iter().enumerate() {
                    if policy == LegendPolicy::VisibleInFrame && !rule.applies_at(scale) {
                        continue;
                    }
                    out.extend(rule_candidate(legend, layer, index, rule, diagnostics));
                }
            }
            LayerKind::Raster { style, .. } if shown => match &style.bands {
                BandStyle::SingleBand {
                    band: 1,
                    ramp: RampSpec::Stops(stops),
                    interpolate: false,
                    ..
                } if carto_core::raster_style::class_legend(layer).is_some() => {
                    let Some(legend_data) = carto_core::raster_style::class_legend(layer) else {
                        continue;
                    };
                    if stops.len() != legend_data.classes.len()
                        || !stops
                            .iter()
                            .zip(&legend_data.classes)
                            .all(|((v, _), (n, _, _))| *v == f64::from(*n))
                    {
                        diagnostics.push(format!(
                            "Legend “{legend}”: review the edited class breaks for “{}”.",
                            layer.name
                        ));
                        continue;
                    }
                    for (index, ((n, _, name), (_, color))) in
                        legend_data.classes.iter().zip(stops).enumerate()
                    {
                        let source_label = format!("{n} · {name}");
                        out.push(Candidate {
                            id: LegendEntryId {
                                layer_id: layer.id,
                                rule_index: index,
                                rule_name: format!("{}-{n}", legend_data.dataset_id),
                            },
                            layer_name: layer.name.clone(),
                            label: source_label.clone(),
                            kind: SampleKind::Fill,
                            sample: Sample::Class {
                                color: *color,
                                source_label,
                            },
                        });
                    }
                }
                BandStyle::SingleBand { ramp, .. } => match raster_stops(ramp) {
                    Ok(stops) => out.push(Candidate {
                        id: LegendEntryId {
                            layer_id: layer.id,
                            rule_index: 0,
                            rule_name: layer.name.clone(),
                        },
                        layer_name: layer.name.clone(),
                        label: layer.name.clone(),
                        kind: SampleKind::Ramp,
                        sample: Sample::Bar(stops),
                    }),
                    Err(why) => diagnostics.push(format!(
                        "legend “{legend}”: raster layer “{}” {why}; it is not listed",
                        layer.name
                    )),
                },
                _ => diagnostics.push(format!(
                    "legend “{legend}”: raster layer “{}” draws its bands as red, green and \
                     blue, which have no legend entry",
                    layer.name
                )),
            },
            _ => {}
        }
    }
}

/// The text a label or heading is set as.
fn label_item(text: &str, font: &FontSpec, style: &AttributionTextStyle, at: [f64; 2]) -> TextItem {
    text_item(
        text,
        font,
        TextAlign::Left,
        style.tracking_pt,
        at,
        Color::BLACK,
    )
}

/// `[min_x, min_y, max_x, max_y]` of `item` set at the origin; `None` when
/// nothing would be drawn.
fn measured(item: &TextItem) -> Option<[f64; 4]> {
    crate::text::measure(item).map(|b| b.map(f64::from))
}

/// The heading's font: the labels' at 1.2 × and bold.
fn heading_font(font: &FontSpec, g: &LegendGeometry) -> FontSpec {
    FontSpec {
        size_pt: g.heading_size,
        weight: font.weight.max(700),
        ..font.clone()
    }
}

/// Lay a legend out (see the module documentation): `None` for another
/// kind, an error when its frame is not a map frame on its page.
fn source_candidates(
    project: &Project,
    node: &ArtNode,
    items: &[ArtNode],
    frame_id: &carto_core::ArtId,
    policy: LegendPolicy,
) -> Result<(Vec<Candidate>, Vec<String>), LegendError> {
    let refuse = |why: String| {
        Err(LegendError(format!(
            "legend “{}” ({}) {why}; nothing is drawn",
            node.name, node.id
        )))
    };
    let Some((linked, _)) = carto_core::art::group::find_placed(items, *frame_id) else {
        return refuse(format!(
            "lists the map frame {frame_id}, which is not on its page"
        ));
    };
    let ArtKind::Frame { w, h, view, .. } = &linked.kind else {
        return refuse(format!(
            "lists “{}” ({frame_id}), which is a {}, not a map frame",
            linked.name,
            linked.kind.noun()
        ));
    };
    let (framed, _) = frame_project(project, view);
    let framed: &Project = match &framed {
        Cow::Borrowed(p) => p,
        Cow::Owned(p) => p,
    };
    let degrees = carto_data::geographic_degrees_per_unit(&framed.crs.to_auth_string());
    let vp = frame_viewport(view, *w, *h, degrees);
    let scale = crate::map_scale_denominator(framed, &vp);
    let drawn: Vec<LayerId> = crate::scene::drawn_layers(framed, &vp)
        .into_iter()
        .map(|l| l.id)
        .collect();
    let mut diagnostics = Vec::new();
    let mut all = Vec::new();
    candidates(
        &node.name,
        &framed.layers,
        policy,
        scale,
        &drawn,
        &mut all,
        &mut diagnostics,
    );
    Ok((all, diagnostics))
}

#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct LegendSourceRow {
    pub entry_id: LegendEntryId,
    pub source_label: String,
    pub label: String,
    pub layer_name: String,
    pub sample_kind: SampleKind,
    pub hidden: bool,
    pub override_id: Option<model::LegendOverrideId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct LegendOverrideList {
    pub entries: Vec<LegendSourceRow>,
    pub orphans: model::LegendOverrides,
}

fn apply_overrides(
    all: Vec<Candidate>,
    overrides: &model::LegendOverrides,
    include_hidden: bool,
) -> Vec<(Candidate, Option<model::LegendOverrideId>, bool)> {
    let active: std::collections::BTreeMap<_, _> = overrides
        .iter()
        .filter(|(_, edit)| !edit.detached)
        .map(|(id, edit)| (&edit.entry, (id, edit)))
        .collect();
    let mut sorted: Vec<_> = all
        .into_iter()
        .filter_map(|mut candidate| {
            let linked = active.get(&candidate.id).copied().or_else(|| {
                // A single-band raster has exactly one entry regardless of its display name.
                if matches!(candidate.sample, Sample::Bar(_)) {
                    active
                        .values()
                        .find(|(_, e)| e.entry.layer_id == candidate.id.layer_id)
                        .copied()
                } else {
                    None
                }
            });
            let edit = linked.map(|(_, edit)| edit);
            let hidden = edit.is_some_and(|e| e.hidden);
            if hidden && !include_hidden {
                return None;
            }
            if let Some(label) = edit.and_then(|e| e.label.as_ref()) {
                candidate.label.clone_from(label);
            }
            Some((
                edit.and_then(|e| e.order).unwrap_or(u32::MAX),
                candidate,
                linked.map(|(id, _)| *id),
                hidden,
            ))
        })
        .collect();
    sorted.sort_by_key(|(order, ..)| *order);
    sorted.into_iter().map(|(_, c, id, h)| (c, id, h)).collect()
}

/// All configured samples, including hidden, scale-filtered and overflow rows.
/// A visibility policy must not turn a temporarily filtered rule into an orphan.
pub fn override_list(
    project: &Project,
    node: &ArtNode,
    items: &[ArtNode],
) -> Result<LegendOverrideList, LegendError> {
    let ArtKind::Legend {
        frame, overrides, ..
    } = &node.kind
    else {
        return Err(LegendError("expected a legend".into()));
    };
    let (candidates, _) = source_candidates(project, node, items, frame, LegendPolicy::AllRules)?;
    let mut orphans = overrides.clone();
    let entries = apply_overrides(candidates, overrides, true)
        .into_iter()
        .map(|(c, id, hidden)| {
            if let Some(key) = id {
                orphans.remove(&key);
            }
            let source_label = if let Sample::Magnitude { source_label, .. }
            | Sample::Class { source_label, .. } = &c.sample
            {
                source_label.clone()
            } else if c.id.rule_name.trim().is_empty() {
                c.layer_name.clone()
            } else {
                c.id.rule_name.clone()
            };
            LegendSourceRow {
                entry_id: c.id,
                source_label,
                label: c.label,
                layer_name: c.layer_name,
                sample_kind: c.kind,
                hidden,
                override_id: id,
            }
        })
        .collect();
    Ok(LegendOverrideList { entries, orphans })
}

fn plan<'a>(
    project: &Project,
    node: &'a ArtNode,
    items: &[ArtNode],
) -> Option<Result<Plan<'a>, LegendError>> {
    let ArtKind::Legend {
        frame,
        entries_policy,
        overrides,
        columns,
        max_height_pt,
        heading,
        text_style,
    } = &node.kind
    else {
        return None;
    };
    let (mut all, diagnostics) =
        match source_candidates(project, node, items, frame, *entries_policy) {
            Ok(result) => result,
            Err(error) => return Some(Err(error)),
        };
    if !overrides.is_empty() {
        all = apply_overrides(all, overrides, false)
            .into_iter()
            .map(|(c, _, _)| c)
            .collect();
    }
    Some(Ok(lay_out(
        node,
        all,
        diagnostics,
        u8_columns(*columns),
        *max_height_pt,
        heading.as_deref(),
        text_style,
    )))
}

fn u8_columns(columns: u8) -> usize {
    usize::from(columns.max(1))
}

/// Place `all` (see the module documentation).
fn lay_out<'a>(
    node: &ArtNode,
    all: Vec<Candidate>,
    mut diagnostics: Vec<String>,
    columns: usize,
    max_height_pt: Option<f64>,
    heading: Option<&'a str>,
    style: &'a AttributionTextStyle,
) -> Plan<'a> {
    let font = &style.font;
    let mut g = model::geometry(font.size_pt);
    // Reserve room for the true diameter plus stroke. Never shrink a large
    // sample to the font's swatch box. Overflow remains a layout warning.
    let old_height = g.sample_h;
    for candidate in &all {
        if let Sample::Magnitude {
            outside_pt,
            source_label,
            ..
        } = &candidate.sample
        {
            g.sample_w = g.sample_w.max(*outside_pt);
            g.sample_h = g.sample_h.max(*outside_pt);
            if source_label != &candidate.label {
                diagnostics.push(format!("Manual label “{}” retained for magnitude sample “{source_label}”. Check its value and units.",candidate.label));
            }
        }
    }
    g.row_pitch += g.sample_h - old_height;
    g.label_baseline += (g.sample_h - old_height) * 0.5;
    // The heading's block: its first line's top at 0.
    let (heading_anchor_y, heading_w, top) = match heading {
        Some(text) => {
            let hf = heading_font(font, &g);
            let item = label_item(text, &hf, style, [0.0, 0.0]);
            let lines = text.lines().count().max(1) as f64;
            let [x0, y0, x1, y1] = measured(&item).unwrap_or([
                0.0,
                -g.heading_size,
                0.0,
                (lines - 1.0) * 1.2 * g.heading_size,
            ]);
            (-y0, x1 - x0, y1 - y0 + g.heading_gap)
        }
        None => (0.0, 0.0, 0.0),
    };
    let entry_count = all.len();
    let listed = entry_count.min(MAX_LEGEND_ENTRIES);
    let per_column = listed.div_ceil(columns);
    let fit = match max_height_pt {
        Some(max) if max - top >= g.sample_h => {
            ((max - top - g.sample_h) / g.row_pitch).floor() as usize + 1
        }
        Some(_) => 0,
        None => usize::MAX,
    };
    let rows = per_column.min(fit);
    let placed = listed.min(rows.saturating_mul(columns));
    let columns_used = if rows == 0 { 0 } else { placed.div_ceil(rows) };
    // Each column's widest label.
    let mut widths = vec![0.0_f64; columns_used];
    for (k, c) in all.iter().take(placed).enumerate() {
        let item = label_item(&c.label, font, style, [0.0, 0.0]);
        let w = measured(&item).map_or(0.0, |b| b[2].max(0.0));
        let col = k / rows;
        widths[col] = widths[col].max(w);
    }
    let mut xs = Vec::with_capacity(columns_used);
    let mut x = 0.0;
    for (i, w) in widths.iter().enumerate() {
        if i > 0 {
            x += g.column_gap;
        }
        xs.push(x);
        x += g.sample_w + g.label_gap + w;
    }
    let entries_w = x;
    let places: Vec<(usize, usize, f64, f64)> = (0..placed)
        .map(|k| {
            let (col, row) = (k / rows, k % rows);
            (col, row, xs[col], top + row as f64 * g.row_pitch)
        })
        .collect();
    let entries: Vec<LegendEntry> = all
        .iter()
        .zip(&places)
        .map(|(c, &(column, row, x, y))| LegendEntry {
            id: c.id.clone(),
            layer_name: c.layer_name.clone(),
            label: c.label.clone(),
            sample_kind: c.kind,
            column,
            row,
            sample_box_pt: [x, y, x + g.sample_w, y + g.sample_h],
        })
        .collect();
    let overflow: Vec<LegendEntryId> = all[placed..].iter().map(|c| c.id.clone()).collect();
    if !overflow.is_empty() {
        let why = if entry_count > MAX_LEGEND_ENTRIES && placed == listed {
            format!("a legend draws at most {MAX_LEGEND_ENTRIES}")
        } else {
            "give it more columns or a taller maximum height".to_string()
        };
        diagnostics.push(format!(
            "legend “{}”: {} of {entry_count} entries do not fit ({why}); they are not drawn",
            node.name,
            overflow.len()
        ));
    }
    let width = entries_w.max(heading_w);
    let rows_used = rows.min(placed);
    let bottom = if rows_used > 0 {
        top + (rows_used - 1) as f64 * g.row_pitch + g.sample_h
    } else if heading.is_some() {
        top - g.heading_gap
    } else {
        0.0
    };
    let heading_x = match style.align {
        TextAlign::Left => 0.0,
        TextAlign::Center => width / 2.0,
        TextAlign::Right => width,
    };
    Plan {
        style,
        heading,
        g,
        candidates: all,
        places,
        heading_anchor: [heading_x, heading_anchor_y],
        layout: LegendLayout {
            entries,
            entry_count,
            overflow,
            columns_used,
            rows_per_column: rows_used,
            local_bounds_pt: [0.0, 0.0, width, bottom],
            diagnostics,
        },
    }
}

/// The legend `node` among its page's `items`, laid out for its linked
/// frame in `project`; `None` for another kind. An error names the legend
/// and why it has nothing to list: its frame is not a map frame on its
/// page.
pub fn layout(
    project: &Project,
    node: &ArtNode,
    items: &[ArtNode],
) -> Option<Result<LegendLayout, LegendError>> {
    plan(project, node, items).map(|p| p.map(|p| p.layout))
}

/// A sample group placed at `(x, y)`.
fn placed(mut group: Group, x: f64, y: f64) -> Group {
    group.transform = [1.0, 0.0, 0.0, 1.0, x as f32, y as f32];
    group
}

/// The group that draws the legend `node` among its page's `items` under
/// its transform: the heading and labels in its fill, each sample in its
/// symbol's paints from `assets`. `None` when it has no fill or its frame
/// is not a map frame on its page, which `warnings` then says, as it says
/// what does not fit, what is drawn differently and a font that is not
/// installed.
pub(super) fn legend_group(
    project: &Project,
    node: &ArtNode,
    items: &[ArtNode],
    assets: &Assets,
    warnings: &mut Vec<String>,
) -> Option<Group> {
    let plan = match plan(project, node, items)? {
        Ok(plan) => plan,
        Err(e) => {
            warnings.push(e.0);
            return None;
        }
    };
    warnings.extend(plan.layout.diagnostics.iter().cloned());
    let ink = node.appearance.fill_paint()?.color();
    let Plan {
        style,
        heading,
        g,
        candidates,
        places,
        heading_anchor,
        ..
    } = &plan;
    let font = &style.font;
    let mut drawn = Vec::new();
    let mut first_text: Option<TextItem> = None;
    if let Some(text) = heading {
        let item = text_item(
            text,
            &heading_font(font, g),
            style.align,
            style.tracking_pt,
            *heading_anchor,
            ink,
        );
        first_text.get_or_insert_with(|| item.clone());
        drawn.push(Item::Text(item));
    }
    for (c, &(_, _, x, y)) in candidates.iter().zip(places) {
        let sample = match &c.sample {
            Sample::Symbol(symbol, ramp) => legend_sample::sample_items(
                symbol,
                assets,
                g.sample_w,
                g.sample_h,
                c.id.layer_id,
                ramp.as_deref(),
            ),
            Sample::Magnitude {
                symbol, outside_pt, ..
            } => {
                if *outside_pt == 0. {
                    Group::default()
                } else {
                    legend_sample::sample_items(
                        symbol,
                        assets,
                        g.sample_w,
                        g.sample_h,
                        c.id.layer_id,
                        None,
                    )
                }
            }
            Sample::Class { color, .. } => legend_sample::ramp_bar(
                &ramp_stops(&[*color, *color]),
                g.sample_w,
                g.sample_h,
                c.id.layer_id,
            ),
            Sample::Bar(stops) => {
                legend_sample::ramp_bar(stops, g.sample_w, g.sample_h, c.id.layer_id)
            }
        };
        let mut sample = placed(sample, x, y);
        sample.name = Some(c.label.clone());
        drawn.push(Item::Group(sample));
        let label = text_item(
            &c.label,
            font,
            TextAlign::Left,
            style.tracking_pt,
            [x + g.sample_w + g.label_gap, y + g.label_baseline],
            ink,
        );
        first_text.get_or_insert_with(|| label.clone());
        drawn.push(Item::Text(label));
    }
    if let Some(item) = &first_text
        && let Some(w) = substitution(node, item, &font.family)
    {
        warnings.push(w);
    }
    Some(Group {
        name: Some(node.name.clone()),
        transform: node.transform.map(|v| v as f32),
        items: drawn,
        ..Group::default()
    })
}

/// A warning when `item` is set in another family than `family`, as point
/// text's (`crate::art_text::substitution_warning`).
fn substitution(node: &ArtNode, item: &TextItem, family: &str) -> Option<String> {
    let resolved = crate::text::family(item);
    if resolved
        .as_deref()
        .is_some_and(|r| r.eq_ignore_ascii_case(family.trim()))
    {
        return None;
    }
    let instead = match resolved {
        Some(r) => format!("its labels are set in “{r}” instead"),
        None => "no installed face can set its labels".to_string(),
    };
    Some(format!(
        "artwork “{}” ({}) asks for the font “{family}”, which is not installed; {instead}",
        node.name, node.id
    ))
}

#[cfg(test)]
mod tests;
