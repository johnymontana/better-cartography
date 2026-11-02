//! `carto art add legend` and the legend options of `art get` and `art set`
//! (#856): dynamic legends on a package's pages, through
//! `Session::add_legend`, `legend_get` and `set_legend`. A legend names the
//! map frame it lists (`--frame <id>`, on the same page); its entries are
//! the style rules of the frame's layers, read each time it is drawn or
//! read. `art get` prints them:
//! `legend 3 of 3 entries in 1 column` and one
//! `entry 1,1 fill “Small” layer “countries” rule 0` line each.

use anyhow::{Context, Result};
use carto_core::art::legend::{DEFAULT_LEGEND_FONT, DEFAULT_LEGEND_FONT_SIZE_PT};
use carto_core::art::{FontSpec, LegendPolicy, TextAlign};
use carto_core::color::PaintRef;
use carto_core::command::FontPatch;
use carto_session::{LegendPatch, LegendRecord, LegendSpec, SampleKind, Session};
use clap::Args;

use crate::page::{mm, parse_length, parse_length_pair};

/// `carto art add legend`'s options.
#[derive(Args, Debug)]
pub(crate) struct AddLegend {
    /// A 1-based page number or a page id.
    #[arg(long)]
    pub page: String,
    /// The id of the map frame it lists, on the same page.
    #[arg(long)]
    pub frame: String,
    /// The legend's top-left corner, `x,y`.
    #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
    pub at: [f64; 2],
    /// `all` (every rule, when omitted) or `visible` (what the frame draws
    /// at its scale and visibility).
    #[arg(long, value_parser = parse_policy)]
    pub policy: Option<LegendPolicy>,
    /// 1 to 6 columns; 1 when omitted.
    #[arg(long)]
    pub columns: Option<u8>,
    /// The tallest a column may be (`60mm`), heading included; no limit
    /// when omitted.
    #[arg(long, value_parser = parse_length)]
    pub max_height: Option<f64>,
    /// The heading over the entries (`\n` starts a line); none when omitted.
    #[arg(long)]
    pub heading: Option<String>,
    /// The labels' font family; Helvetica when omitted.
    #[arg(long)]
    pub font: Option<String>,
    /// The labels' size (`8pt`); 8 pt when omitted.
    #[arg(long, value_parser = parse_length)]
    pub size: Option<f64>,
    /// Where the heading sits: `left` (when omitted), `center` or `right`.
    #[arg(long, value_parser = crate::art::parse_align)]
    pub align: Option<TextAlign>,
    /// Extra advance after each character.
    #[arg(long, value_parser = parse_length, allow_hyphen_values = true)]
    pub tracking: Option<f64>,
    /// "Legend <n>" when omitted.
    #[arg(long)]
    pub name: Option<String>,
    /// The ink of labels and heading (as `art add rect --fill`); black when
    /// omitted.
    #[arg(long, value_parser = crate::color::parse_paint_ref)]
    pub fill: Option<PaintRef>,
    /// Print the new legend's `LegendRecord` JSON instead.
    #[arg(long)]
    pub json: bool,
}

/// `carto art set`'s legend options: one more undo step, after the other
/// edits. A legend's font is `art set`'s `--font`, `--font-size`,
/// `--weight` and `--italic`/`--upright`, its heading's alignment `--align`
/// and its tracking `--tracking`; another frame is `--frame`.
#[derive(Args, Debug, Default)]
pub(crate) struct SetLegend {
    /// A legend's entries: `all` or `visible`.
    #[arg(long, value_parser = parse_policy)]
    pub policy: Option<LegendPolicy>,
    /// A legend's columns, 1 to 6.
    #[arg(long)]
    pub columns: Option<u8>,
    /// The tallest a legend's column may be (`60mm`), or `none`.
    #[arg(long, value_parser = parse_length_or_none)]
    pub max_height: Option<LengthOrNone>,
    /// A legend's heading; an empty one removes it.
    #[arg(long)]
    pub heading: Option<String>,
}

/// A length, or `none` to remove it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LengthOrNone(Option<f64>);

fn parse_length_or_none(text: &str) -> Result<LengthOrNone, String> {
    if text.trim().eq_ignore_ascii_case("none") {
        Ok(LengthOrNone(None))
    } else {
        parse_length(text).map(|v| LengthOrNone(Some(v)))
    }
}

fn parse_policy(text: &str) -> Result<LegendPolicy, String> {
    text.parse()
}

/// `art list`'s geometry for a legend: `frame <id> <policy> <n> column(s)[
/// max <h> mm] font “<family>” <size> pt[ heading “<first line>”]`.
pub(crate) fn geometry(kind: &carto_core::ArtKind) -> String {
    let carto_core::ArtKind::Legend {
        frame,
        entries_policy,
        columns,
        max_height_pt,
        heading,
        text_style,
        ..
    } = kind
    else {
        return String::new();
    };
    let size = crate::art::pt(text_style.font.size_pt);
    let plural = if *columns == 1 { "column" } else { "columns" };
    let mut g = format!("frame {frame} {entries_policy} {columns} {plural}");
    if let Some(h) = max_height_pt {
        g.push_str(&format!(" max {} mm", mm(*h)));
    }
    g.push_str(&format!(" font “{}” {size} pt", text_style.font.family));
    if let Some(h) = heading {
        g.push_str(&format!(" heading “{}”", h.lines().next().unwrap_or("")));
    }
    g
}

fn kind_name(kind: SampleKind) -> &'static str {
    match kind {
        SampleKind::Fill => "fill",
        SampleKind::Line => "line",
        SampleKind::Marker => "marker",
        SampleKind::Ramp => "ramp",
    }
}

/// `art get`'s lines after the node's for a legend: `legend <n> of <m>
/// entries in <c> column(s)[, <k> do not fit]` (or `legend not drawn:
/// <why>`), one `entry <column>,<row> <sample> “<label>” layer “<layer>”
/// rule <index>` per entry drawn, one `over “<rule>” layer <id> rule
/// <index>` per entry that does not fit, and one `note <diagnostic>` per
/// diagnostic.
pub(crate) fn entry_lines(legend: &LegendRecord) -> Vec<String> {
    let Some(laid) = &legend.layout else {
        return vec![format!(
            "legend not drawn: {}",
            legend.warning.as_deref().unwrap_or("it has no frame")
        )];
    };
    let plural = if laid.columns_used == 1 {
        "column"
    } else {
        "columns"
    };
    let mut head = format!(
        "legend {} of {} entries in {} {plural}",
        laid.entries.len(),
        laid.entry_count,
        laid.columns_used
    );
    if !laid.overflow.is_empty() {
        head.push_str(&format!(", {} do not fit", laid.overflow.len()));
    }
    let mut out = vec![head];
    for e in &laid.entries {
        out.push(format!(
            "entry {},{} {} “{}” layer “{}” rule {}",
            e.column + 1,
            e.row + 1,
            kind_name(e.sample_kind),
            e.label,
            e.layer_name,
            e.id.rule_index
        ));
    }
    for id in &laid.overflow {
        out.push(format!(
            "over “{}” layer {} rule {}",
            id.rule_name, id.layer_id, id.rule_index
        ));
    }
    for d in &laid.diagnostics {
        out.push(format!("note {d}"));
    }
    out
}

/// Add the legend `add` describes on page `page` (an id).
pub(crate) fn add(s: &mut Session, page: &str, add: AddLegend) -> Result<LegendRecord> {
    let font = match (add.font, add.size) {
        (None, None) => None,
        (family, size) => Some(FontSpec::new(
            family.unwrap_or_else(|| DEFAULT_LEGEND_FONT.into()),
            size.unwrap_or(DEFAULT_LEGEND_FONT_SIZE_PT),
        )),
    };
    s.add_legend(
        page,
        LegendSpec {
            name: add.name,
            frame: add.frame,
            at_pt: add.at,
            entries_policy: add.policy,
            columns: add.columns,
            max_height_pt: add.max_height,
            heading: add.heading.map(|h| h.replace("\\n", "\n")),
            font,
            align: add.align,
            tracking_pt: add.tracking,
            fill: add.fill,
            index: None,
        },
    )
    .context("adding the legend")
}

/// What `art set` gives a legend besides its own options: another frame,
/// its font, its heading's alignment and its tracking.
#[derive(Debug, Default)]
pub(crate) struct LegendShared {
    pub frame: Option<String>,
    pub font: Option<FontPatch>,
    pub align: Option<TextAlign>,
    pub tracking_pt: Option<f64>,
}

/// Apply `set`'s legend options and `shared` to `art_id`; `true` when that
/// changed it. No options, no call.
pub(crate) fn set(
    s: &mut Session,
    art_id: &str,
    set: &SetLegend,
    shared: LegendShared,
) -> Result<bool> {
    let patch = LegendPatch {
        frame: shared.frame,
        entries_policy: set.policy,
        columns: set.columns,
        max_height_pt: set.max_height.map(|l| l.0),
        heading: set
            .heading
            .as_ref()
            .map(|h| Some(h.replace("\\n", "\n")).filter(|h| !h.trim().is_empty())),
        font: shared.font,
        align: shared.align,
        tracking_pt: shared.tracking_pt,
    };
    if patch == LegendPatch::default() {
        return Ok(false);
    }
    s.set_legend(art_id, patch).context("changing the legend")
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::art::{ArtId, AttributionTextStyle};

    #[test]
    fn geometry_names_the_legend() {
        let frame = ArtId::new();
        let kind = carto_core::ArtKind::Legend {
            overrides: Default::default(),
            frame,
            entries_policy: LegendPolicy::VisibleInFrame,
            columns: 2,
            max_height_pt: Some(60.0 * carto_core::art::PT_PER_MM),
            heading: Some("Population\n2026".into()),
            text_style: AttributionTextStyle {
                font: FontSpec::new("Helvetica", 8.0),
                align: TextAlign::Left,
                tracking_pt: 0.0,
            },
        };
        assert_eq!(
            geometry(&kind),
            format!(
                "frame {frame} visible_in_frame 2 columns max 60 mm font “Helvetica” 8 pt \
                 heading “Population”"
            )
        );
        assert_eq!(parse_policy("visible"), Ok(LegendPolicy::VisibleInFrame));
        assert!(parse_policy("some").is_err());
        assert_eq!(parse_length_or_none("None"), Ok(LengthOrNone(None)));
        assert_eq!(parse_length_or_none("10pt"), Ok(LengthOrNone(Some(10.0))));
    }
}
