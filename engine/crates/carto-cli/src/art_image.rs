//! `carto art add image`, `carto art crop` and the image lines of `art get`
//! (#874): placed images on a package's pages, through `Session::add_image`,
//! `image_get` and `set_image_crop`. An image's position and size are page
//! lengths, as for every artwork; its crop is four numbers of source
//! pixels, `x,y,w,h` from the image's top-left. The file is copied into
//! the package's `assets/` (identical bytes reuse their asset).

use std::path::PathBuf;

use anyhow::{Context, Result};
use carto_core::color::PaintRef;
use carto_session::{ArtRecord, ImagePatch, ImageRecord, ImageSpec, Session};
use clap::Args;

use crate::page::{mm, parse_length, parse_length_pair};

/// `carto art add image`'s options.
#[derive(Args, Debug)]
pub(crate) struct AddImage {
    /// A 1-based page number or a page id.
    #[arg(long)]
    pub page: String,
    /// The PNG, JPEG or TIFF file (8-bit, at most 16384 pixels a side).
    #[arg(long)]
    pub file: PathBuf,
    /// The top-left corner, `x,y`; the page's margin box's when omitted.
    #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
    pub at: Option<[f64; 2]>,
    /// The box's width; the height follows the crop's aspect unless
    /// --height is given too. Without either, the image is placed at the
    /// resolution it declares (72 ppi when none), shrunk to fit the
    /// margin box.
    #[arg(long, value_parser = parse_length)]
    pub width: Option<f64>,
    /// The box's height; see --width.
    #[arg(long, value_parser = parse_length)]
    pub height: Option<f64>,
    /// The source pixels shown, `x,y,w,h`; the whole image when omitted.
    #[arg(long, value_parser = parse_crop)]
    pub crop: Option<[f64; 4]>,
    /// The file's stem when omitted.
    #[arg(long)]
    pub name: Option<String>,
    /// Under transparent pixels: `#rrggbb[aa]`, `cmyk:c,m,y,k[@profile]`,
    /// `spot:<ink>@<alternate>[:<tint>]` or `swatch:<id>`.
    #[arg(long, value_parser = crate::color::parse_paint_ref)]
    pub fill: Option<PaintRef>,
    /// A border over the image.
    #[arg(long, value_parser = crate::color::parse_paint_ref)]
    pub stroke: Option<PaintRef>,
    /// 1 pt when --stroke is given without it.
    #[arg(long, value_parser = parse_length, requires = "stroke")]
    pub stroke_width: Option<f64>,
    /// Print the new node's `ArtRecord` JSON instead.
    #[arg(long)]
    pub json: bool,
}

/// `x,y,w,h`: four finite numbers.
pub(crate) fn parse_crop(text: &str) -> Result<[f64; 4], String> {
    let bad = || format!("{text:?} is not four numbers x,y,w,h separated by commas");
    let values: Vec<f64> = text
        .split(',')
        .map(|s| s.trim().parse::<f64>().ok().filter(|v| v.is_finite()))
        .collect::<Option<_>>()
        .ok_or_else(bad)?;
    values.try_into().map_err(|_| bad())
}

/// Put the image on `page` (a page id) as one undo step.
pub(crate) fn add(s: &mut Session, page: &str, add: AddImage) -> Result<ArtRecord> {
    let file = std::path::absolute(&add.file)
        .with_context(|| format!("resolving {}", add.file.display()))?;
    s.add_image(
        page,
        ImageSpec {
            path: file.to_string_lossy().into_owned(),
            name: add.name,
            at_pt: add.at,
            width_pt: add.width,
            height_pt: add.height,
            crop_px: add.crop,
            fill: add.fill,
            stroke: add.stroke,
            stroke_width_pt: add.stroke_width,
            index: None,
        },
    )
    .with_context(|| format!("placing {}", file.display()))
}

/// Crop the image `art_id` as one undo step; whether it changed.
pub(crate) fn crop(
    s: &mut Session,
    art_id: &str,
    crop_px: [f64; 4],
    stretch: bool,
) -> Result<bool> {
    s.set_image_crop(
        art_id,
        ImagePatch {
            crop_px,
            keep_scale: !stretch,
        },
    )
    .context("cropping the image")
}

/// A number to two decimals without trailing zeros.
fn num(v: f64) -> String {
    let text = format!("{v:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// An image's `art list` geometry:
/// `size <w>×<h> mm image “<asset>” <pw>×<ph> px crop <x>,<y>,<w>,<h>`.
pub(crate) fn geometry(w: f64, h: f64, asset: &str, px: [u32; 2], crop_px: [f64; 4]) -> String {
    let [x, y, cw, ch] = crop_px.map(num);
    format!(
        "size {}×{} mm image “{asset}” {}×{} px crop {x},{y},{cw},{ch}",
        mm(w),
        mm(h),
        px[0],
        px[1]
    )
}

/// `art get`'s extra line for an image:
/// `ppi <x>×<y> sha256 <hex> source “<file>”[ profile “<name>”][ missing]`.
pub(crate) fn image_line(r: &ImageRecord) -> String {
    let i = &r.image;
    let [x, y] = i.effective_ppi.map(|v| format!("{v:.0}"));
    let mut line = format!("ppi {x}×{y} sha256 {} source “{}”", i.sha256, i.source_name);
    if let Some(profile) = &i.profile {
        line.push_str(&format!(" profile “{profile}”"));
    }
    if !i.asset_present {
        line.push_str(" missing");
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crops_read_four_numbers() {
        assert_eq!(parse_crop("0, 10,945,630.5"), Ok([0.0, 10.0, 945.0, 630.5]));
        assert!(parse_crop("1,2,3").is_err());
        assert!(parse_crop("1,2,3,4,5").is_err());
        assert!(parse_crop("1,2,x,4").is_err());
        assert!(parse_crop("1,2,inf,4").is_err());
        assert_eq!(
            geometry(
                226.77,
                151.18,
                "a.jpg",
                [945, 630],
                [0.0, 0.0, 945.0, 630.0]
            ),
            "size 80×53.33 mm image “a.jpg” 945×630 px crop 0,0,945,630"
        );
    }
}
