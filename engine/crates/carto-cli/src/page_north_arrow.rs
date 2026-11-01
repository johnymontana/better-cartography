//! `carto art add north-arrow` and the north-arrow options of `art get` and
//! `art set` (#865): frame-linked north arrows on a package's pages, through
//! `Session::add_north_arrow`, `north_arrow_get` and `set_north_arrow`. An
//! arrow names the map frame it points for (`--frame <id>`, on the same
//! page), shows true or grid north (`--mode`; never magnetic) and takes it
//! at the frame's centre or a point (`--reference 11,47@EPSG:4326`). `art
//! get` prints what it measures:
//! `north arrow true north at −1.463°, convergence +1.463° at 11° E 47° N (…)`.
//! Removing its frame is `art remove`'s `--remove-linked` or `--retarget`,
//! shared with scale bars.

use anyhow::{Context, Result};
use carto_core::art::{FontSpec, NorthArrowStyle, NorthMode, NorthReference};
use carto_core::color::PaintRef;
use carto_core::command::FontPatch;
use carto_session::{
    NorthArrowPatch, NorthArrowRecord, NorthArrowSpec, NorthReferenceSpec, Session,
};
use clap::Args;

use crate::page::{mm, parse_length, parse_length_pair};

/// `carto art add north-arrow`'s options.
#[derive(Args, Debug)]
pub(crate) struct AddNorthArrow {
    /// A 1-based page number or a page id.
    #[arg(long)]
    pub page: String,
    /// The id of the map frame it points for, on the same page.
    #[arg(long)]
    pub frame: String,
    /// The top-left corner of the square the arrow turns in, `x,y`.
    #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
    pub at: [f64; 2],
    /// `true` (when omitted) or `grid`. Magnetic north is not offered.
    #[arg(long, value_parser = parse_mode)]
    pub mode: Option<NorthMode>,
    /// Where north is taken: `centre` (the frame's, when omitted) or
    /// `x,y[@crs]`, a point in crs (the frame's CRS when omitted).
    #[arg(long, value_parser = parse_reference, allow_hyphen_values = true)]
    pub reference: Option<NorthReferenceSpec>,
    /// `arrow` (when omitted) or `split`.
    #[arg(long, value_parser = parse_style)]
    pub style: Option<NorthArrowStyle>,
    /// The side of the square it turns in (`15mm`); 15 mm when omitted.
    #[arg(long, value_parser = parse_length)]
    pub size: Option<f64>,
    /// The "N"'s font family; Helvetica when omitted.
    #[arg(long)]
    pub font: Option<String>,
    /// The "N"'s size (`10pt`); 10 pt when omitted, at most half --size.
    #[arg(long, value_parser = parse_length)]
    pub font_size: Option<f64>,
    /// "North arrow <n>" when omitted.
    #[arg(long)]
    pub name: Option<String>,
    /// The ink (as `art add rect --fill`); black when omitted.
    #[arg(long, value_parser = crate::color::parse_paint_ref)]
    pub fill: Option<PaintRef>,
    /// Print the new arrow's `NorthArrowRecord` JSON instead.
    #[arg(long)]
    pub json: bool,
}

/// `carto art set`'s north-arrow options: one more undo step, after the
/// other edits. A north arrow's frame is `art set`'s `--frame` and its
/// label font `--font`, `--font-size`, `--weight` and `--italic`/`--upright`.
#[derive(Args, Debug, Default)]
pub(crate) struct SetNorthArrow {
    /// A north arrow's north: `true` or `grid`.
    #[arg(long, value_parser = parse_mode)]
    pub mode: Option<NorthMode>,
    /// Where a north arrow takes north: `centre` or `x,y[@crs]`.
    #[arg(long, value_parser = parse_reference, allow_hyphen_values = true)]
    pub reference: Option<NorthReferenceSpec>,
    /// A north arrow's style: `arrow` or `split`.
    #[arg(long, value_parser = parse_style)]
    pub arrow_style: Option<NorthArrowStyle>,
    /// The side of the square a north arrow turns in (`15mm`).
    #[arg(long, value_parser = parse_length)]
    pub arrow_size: Option<f64>,
}

fn parse_mode(text: &str) -> Result<NorthMode, String> {
    text.parse()
}

fn parse_style(text: &str) -> Result<NorthArrowStyle, String> {
    text.parse()
}

/// `centre` (or `center`), or `x,y[@crs]`: plain numbers in the CRS.
fn parse_reference(text: &str) -> Result<NorthReferenceSpec, String> {
    let text = text.trim();
    if matches!(
        text.to_ascii_lowercase().as_str(),
        "centre" | "center" | "frame_centre"
    ) {
        return Ok(NorthReferenceSpec::FrameCentre);
    }
    let (point, crs) = match text.split_once('@') {
        Some((point, crs)) => (point, Some(crs.trim().to_string())),
        None => (text, None),
    };
    let number = |v: &str| {
        v.trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite())
            .ok_or_else(|| format!("{v:?} is not a number"))
    };
    match point.split(',').collect::<Vec<_>>().as_slice() {
        [x, y] => Ok(NorthReferenceSpec::Point {
            x: number(x)?,
            y: number(y)?,
            crs,
        }),
        _ => Err(format!(
            "{text:?} is not `centre` or `x,y[@crs]` (e.g. 11,47@EPSG:4326)"
        )),
    }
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

/// An angle with its sign: `+1.463°`, `0°`, `−1.463°`.
fn signed(deg: f64) -> String {
    let n = num(deg, 3);
    match n.strip_prefix('-') {
        Some(abs) => format!("−{abs}°"),
        None if n == "0" => "0°".into(),
        None => format!("+{n}°"),
    }
}

/// `art list`'s geometry for a north arrow: `frame <id> <mode> north at
/// centre|<x>,<y> <crs> <style> size <s> mm font “<family>” <size> pt`.
pub(crate) fn geometry(kind: &carto_core::ArtKind) -> String {
    let carto_core::ArtKind::NorthArrow {
        frame,
        mode,
        reference,
        style,
        size_pt,
        font,
    } = kind
    else {
        return String::new();
    };
    let at = match reference {
        NorthReference::FrameCentre => "centre".to_string(),
        NorthReference::Point(p) => {
            format!("{},{} {}", num(p.x, 6), num(p.y, 6), p.crs.to_auth_string())
        }
    };
    format!(
        "frame {frame} {mode} north at {at} {style} size {} mm font “{}” {} pt",
        mm(*size_pt),
        font.family,
        num(font.size_pt, 2)
    )
}

/// `art get`'s second line for a north arrow: `north arrow <mode> north at
/// <drawn>°, convergence <γ>° at <lon>° E <lat>° N (<x>, <y> in <crs>),
/// grid north <g>°, true north <t>°`, or `north arrow not drawn: <why>`.
pub(crate) fn measure_line(arrow: &NorthArrowRecord) -> String {
    let Some(m) = &arrow.measured else {
        return format!(
            "north arrow not drawn: {}",
            arrow.warning.as_deref().unwrap_or("it has no measurement")
        );
    };
    let [lon, lat] = m.measure.reference_lonlat;
    let [x, y] = m.measure.reference_xy;
    format!(
        "north arrow {} north at {}, convergence {} at {}° {} {}° {} ({}, {} in {}), grid north \
         {}, true north {}",
        m.mode,
        signed(m.drawn_deg),
        signed(m.measure.convergence_deg),
        num(lon.abs(), 4),
        if lon < 0.0 { "W" } else { "E" },
        num(lat.abs(), 4),
        if lat < 0.0 { "S" } else { "N" },
        num(x, 3),
        num(y, 3),
        m.measure.crs,
        signed(m.grid_north_deg),
        signed(m.true_north_deg)
    )
}

/// Add the north arrow `add` describes on page `page` (an id).
pub(crate) fn add(s: &mut Session, page: &str, add: AddNorthArrow) -> Result<NorthArrowRecord> {
    use carto_core::art::north_arrow::{
        DEFAULT_NORTH_ARROW_FONT, DEFAULT_NORTH_ARROW_FONT_SIZE_PT,
    };
    let font = match (add.font, add.font_size) {
        (None, None) => None,
        (family, size) => Some(FontSpec::new(
            family.unwrap_or_else(|| DEFAULT_NORTH_ARROW_FONT.into()),
            size.unwrap_or(DEFAULT_NORTH_ARROW_FONT_SIZE_PT),
        )),
    };
    s.add_north_arrow(
        page,
        NorthArrowSpec {
            name: add.name,
            frame: add.frame,
            at_pt: add.at,
            mode: add.mode,
            reference: add.reference,
            style: add.style,
            size_pt: add.size,
            font,
            fill: add.fill,
            index: None,
        },
    )
    .context("adding the north arrow")
}

/// Apply `set`'s north-arrow options, `frame` and `font` to `art_id`;
/// `true` when that changed it. No options, no call: a node of another
/// kind is refused only when a north-arrow option is given.
pub(crate) fn set(
    s: &mut Session,
    art_id: &str,
    set: &SetNorthArrow,
    frame: Option<String>,
    font: Option<FontPatch>,
) -> Result<bool> {
    let patch = NorthArrowPatch {
        frame,
        mode: set.mode,
        reference: set.reference.clone(),
        style: set.arrow_style,
        size_pt: set.arrow_size,
        font,
    };
    if patch == NorthArrowPatch::default() {
        return Ok(false);
    }
    s.set_north_arrow(art_id, patch)
        .context("changing the north arrow")
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::Crs;
    use carto_core::art::{ArtId, GeoPoint};

    #[test]
    fn geometry_and_options_name_the_arrow() {
        let frame = ArtId::new();
        let kind = carto_core::ArtKind::NorthArrow {
            frame,
            mode: NorthMode::Grid,
            reference: NorthReference::Point(GeoPoint {
                crs: Crs::WGS84,
                x: 11.0,
                y: 47.0,
            }),
            style: NorthArrowStyle::Split,
            size_pt: 15.0 * carto_core::art::PT_PER_MM,
            font: FontSpec::new("Helvetica", 10.0),
        };
        assert_eq!(
            geometry(&kind),
            format!(
                "frame {frame} grid north at 11,47 EPSG:4326 split size 15 mm font “Helvetica” \
                 10 pt"
            )
        );
        assert_eq!(parse_mode("True"), Ok(NorthMode::True));
        assert!(parse_mode("magnetic").is_err());
        assert!(parse_style("compass").is_err());
        assert_eq!(
            parse_reference("centre"),
            Ok(NorthReferenceSpec::FrameCentre)
        );
        assert_eq!(
            parse_reference("11,47@EPSG:4326"),
            Ok(NorthReferenceSpec::Point {
                x: 11.0,
                y: 47.0,
                crs: Some("EPSG:4326".into())
            })
        );
        assert_eq!(
            parse_reference("-500.5, 5200000"),
            Ok(NorthReferenceSpec::Point {
                x: -500.5,
                y: 5_200_000.0,
                crs: None
            })
        );
        assert!(parse_reference("11").is_err());
        assert!(parse_reference("a,b").is_err());
        assert_eq!(signed(1.46312), "+1.463°");
        assert_eq!(signed(-0.0001), "0°");
        assert_eq!(signed(-1.5), "−1.5°");
    }
}
