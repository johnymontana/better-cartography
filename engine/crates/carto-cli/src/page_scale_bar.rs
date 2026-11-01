//! `carto art add scale-bar` and the scale-bar options of `art get`, `art
//! set` and `art remove` (#853): frame-linked scale bars on a package's
//! pages, through `Session::add_scale_bar`, `scale_bar_get`,
//! `set_scale_bar` and `remove_art_with`. A bar names the map frame it
//! measures (`--frame <id>`, on the same page); its length is a maximum
//! (`--length 50mm`): the bar is the largest 1, 2 or 5 × 10ⁿ ground length
//! that fits, measured on the frame each time it is drawn or read. `art
//! get` prints what it measures:
//! `scale bar 0–1 km at 39.98 mm, projected k=0.9996, measured at frame centre`.

use anyhow::{Context, Result};
use carto_core::art::{FontSpec, ScaleBarStyle, ScaleUnits};
use carto_core::color::PaintRef;
use carto_core::command::FontPatch;
use carto_session::{
    LinkedArt, MeasureMethod, ScaleBarPatch, ScaleBarRecord, ScaleBarSpec, Session, SessionError,
};
use clap::Args;

use crate::page::{mm, parse_length, parse_length_pair};

/// `carto art add scale-bar`'s options.
#[derive(Args, Debug)]
pub(crate) struct AddScaleBar {
    /// A 1-based page number or a page id.
    #[arg(long)]
    pub page: String,
    /// The id of the map frame it measures, on the same page.
    #[arg(long)]
    pub frame: String,
    /// The bar's top-left corner (its labels' top), `x,y`.
    #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
    pub at: [f64; 2],
    /// The longest the bar may be (`50mm`); 50 mm when omitted.
    #[arg(long, value_parser = parse_length)]
    pub length: Option<f64>,
    /// 1 to 10 divisions; 4 when omitted.
    #[arg(long)]
    pub segments: Option<u8>,
    /// `metric` (when omitted) or `imperial`.
    #[arg(long, value_parser = parse_units)]
    pub units: Option<ScaleUnits>,
    /// `alternating` (when omitted) or `ticks`.
    #[arg(long, value_parser = parse_style)]
    pub style: Option<ScaleBarStyle>,
    /// The labels' font family; Helvetica when omitted.
    #[arg(long)]
    pub font: Option<String>,
    /// The labels' size (`8pt`); 8 pt when omitted.
    #[arg(long, value_parser = parse_length)]
    pub size: Option<f64>,
    /// Leave out the note saying where the bar measures.
    #[arg(long)]
    pub no_note: bool,
    /// "Scale bar <n>" when omitted.
    #[arg(long)]
    pub name: Option<String>,
    /// The ink (as `art add rect --fill`); black when omitted.
    #[arg(long, value_parser = crate::color::parse_paint_ref)]
    pub fill: Option<PaintRef>,
    /// Print the new bar's `ScaleBarRecord` JSON instead.
    #[arg(long)]
    pub json: bool,
}

/// `carto art set`'s scale-bar options: one more undo step, after the
/// other edits. A scale bar's label font is `art set`'s `--font`,
/// `--font-size`, `--weight` and `--italic`/`--upright`.
#[derive(Args, Debug, Default)]
pub(crate) struct SetScaleBar {
    /// Another map frame on the scale bar's (or north arrow's, #865) page to
    /// link to.
    #[arg(long = "frame")]
    pub linked_frame: Option<String>,
    /// A scale bar's units: `metric` or `imperial`.
    #[arg(long, value_parser = parse_units)]
    pub units: Option<ScaleUnits>,
    /// A scale bar's divisions, 1 to 10.
    #[arg(long)]
    pub segments: Option<u8>,
    /// The longest a scale bar may be (`50mm`).
    #[arg(long, value_parser = parse_length)]
    pub length: Option<f64>,
    /// A scale bar's style: `alternating` or `ticks`.
    #[arg(long, value_parser = parse_style)]
    pub style: Option<ScaleBarStyle>,
    /// Draw a scale bar's note.
    #[arg(long, conflicts_with = "no_note")]
    pub note: bool,
    /// Leave out a scale bar's note.
    #[arg(long)]
    pub no_note: bool,
}

/// `carto art remove`'s choice for scale bars (#853) and north arrows
/// (#865) linked to a removed frame.
#[derive(Args, Debug, Default)]
pub(crate) struct RemoveLinked {
    /// Remove the scale bars and north arrows linked to a removed map frame
    /// too.
    #[arg(long, conflicts_with = "retarget")]
    pub remove_linked: bool,
    /// Link the scale bars and north arrows of a removed map frame to this
    /// map frame on their page.
    #[arg(long)]
    pub retarget: Option<String>,
}

impl RemoveLinked {
    pub(crate) fn choice(&self) -> Option<LinkedArt> {
        match (&self.retarget, self.remove_linked) {
            (Some(frame), _) => Some(LinkedArt::Retarget(frame.clone())),
            (None, true) => Some(LinkedArt::Remove),
            (None, false) => None,
        }
    }
}

/// A `linked` refusal with the options that answer it here: the engine's
/// message names the `linked` argument the capability row and the FFI
/// take.
pub(crate) fn linked_hint(e: SessionError) -> anyhow::Error {
    let linked = matches!(&e, SessionError::Validation(problems)
        if problems.iter().any(|p| p.code == "linked"));
    if linked {
        anyhow::Error::new(e).context(
            "give --remove-linked to remove the linked scale bars and north arrows too, or \
             --retarget <frame id> to link them to another map frame on their page",
        )
    } else {
        anyhow::Error::new(e)
    }
}

fn parse_units(text: &str) -> Result<ScaleUnits, String> {
    text.parse()
}

fn parse_style(text: &str) -> Result<ScaleBarStyle, String> {
    text.parse()
}

/// `art list`'s geometry for a scale bar: `frame <id> <units> <n> segments
/// <style> length ≤<l> mm font “<family>” <size> pt[ no note]`.
pub(crate) fn geometry(kind: &carto_core::ArtKind) -> String {
    let carto_core::ArtKind::ScaleBar {
        frame,
        units,
        segments,
        length_hint_pt,
        style,
        label_format,
    } = kind
    else {
        return String::new();
    };
    let size = format!("{:.2}", label_format.font.size_pt);
    let size = size.trim_end_matches('0').trim_end_matches('.');
    let mut g = format!(
        "frame {frame} {units} {segments} segments {style} length ≤{} mm font “{}” {size} pt",
        mm(*length_hint_pt),
        label_format.font.family
    );
    if !label_format.show_note {
        g.push_str(" no note");
    }
    g
}

/// `v` to `places` decimals, without trailing zeros.
fn num(v: f64, places: usize) -> String {
    let text = format!("{v:.places$}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// `art get`'s second line for a scale bar: `scale bar 0–<n> <unit> at <l>
/// mm, projected k=<k>|geodesic, <note>`, or `scale bar not drawn: <why>`.
pub(crate) fn measure_line(bar: &ScaleBarRecord) -> String {
    let Some(m) = &bar.measured else {
        return format!(
            "scale bar not drawn: {}",
            bar.warning.as_deref().unwrap_or("it has no measurement")
        );
    };
    let last = m.labels.last().map_or("0", String::as_str);
    let method = match (m.measure.method, m.measure.scale_factor) {
        (MeasureMethod::Projected, Some(k)) => format!("projected k={}", num(k, 4)),
        (method, _) => method.name().to_string(),
    };
    format!(
        "scale bar 0–{last} {} at {} mm, {method}, {}",
        m.unit,
        mm(m.length_pt),
        m.note
    )
}

/// Add the scale bar `add` describes on page `page` (an id).
pub(crate) fn add(s: &mut Session, page: &str, add: AddScaleBar) -> Result<ScaleBarRecord> {
    let font = match (add.font, add.size) {
        (None, None) => None,
        (family, size) => Some(FontSpec::new(
            family.unwrap_or_else(|| carto_core::art::furniture::DEFAULT_SCALE_BAR_FONT.into()),
            size.unwrap_or(carto_core::art::furniture::DEFAULT_SCALE_BAR_FONT_SIZE_PT),
        )),
    };
    s.add_scale_bar(
        page,
        ScaleBarSpec {
            name: add.name,
            frame: add.frame,
            at_pt: add.at,
            length_hint_pt: add.length,
            units: add.units,
            segments: add.segments,
            style: add.style,
            font,
            show_note: add.no_note.then_some(false),
            fill: add.fill,
            index: None,
        },
    )
    .context("adding the scale bar")
}

/// Apply `set`'s scale-bar options and `font` to `art_id`; `true` when
/// that changed it. No options, no call: a node of another kind is refused
/// only when a scale-bar option is given.
pub(crate) fn set(
    s: &mut Session,
    art_id: &str,
    set: &SetScaleBar,
    font: Option<FontPatch>,
) -> Result<bool> {
    let patch = ScaleBarPatch {
        frame: set.linked_frame.clone(),
        units: set.units,
        segments: set.segments,
        length_hint_pt: set.length,
        style: set.style,
        font,
        show_note: if set.note {
            Some(true)
        } else {
            set.no_note.then_some(false)
        },
    };
    if patch == ScaleBarPatch::default() {
        return Ok(false);
    }
    s.set_scale_bar(art_id, patch)
        .context("changing the scale bar")
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::art::{ArtId, ScaleLabelFormat};

    #[test]
    fn geometry_names_the_bar() {
        let frame = ArtId::new();
        let kind = carto_core::ArtKind::ScaleBar {
            frame,
            units: ScaleUnits::Metric,
            segments: 4,
            length_hint_pt: 50.0 * carto_core::art::PT_PER_MM,
            style: ScaleBarStyle::Alternating,
            label_format: ScaleLabelFormat {
                font: FontSpec::new("Helvetica", 8.0),
                show_note: false,
            },
        };
        assert_eq!(
            geometry(&kind),
            format!(
                "frame {frame} metric 4 segments alternating length ≤50 mm font “Helvetica” 8 pt \
                 no note"
            )
        );
        assert_eq!(parse_units("Imperial"), Ok(ScaleUnits::Imperial));
        assert!(parse_style("checker").is_err());
        assert_eq!(num(0.999_600_01, 4), "0.9996");
        let none = RemoveLinked::default();
        assert_eq!(none.choice(), None);
        let remove = RemoveLinked {
            remove_linked: true,
            retarget: None,
        };
        assert_eq!(remove.choice(), Some(LinkedArt::Remove));
    }
}
