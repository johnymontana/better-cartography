//! Raster layer styling (PLAN §3.2): a single band through a colour ramp,
//! or three bands as red, green and blue with levels; the resampling a
//! read uses; whether the nodata value is transparent. Re-exported from
//! [`crate::style`].
//!
//! The JSON is what `carto style get|set` prints and takes for a raster
//! layer, e.g.
//! `{"bands": {"type": "single_band", "band": 1, "ramp": "hypsometric",
//! "min": 0, "max": 4000}}`; every field has a default, so a partial style
//! reads.

use serde::{Deserialize, Serialize};

use crate::library;
use crate::style::{Color, StyleError};

/// How a raster layer draws.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RasterStyle {
    /// Which bands draw, and how their values become colours.
    #[serde(default)]
    pub bands: BandStyle,
    /// How source pixels are resampled to the screen.
    #[serde(default)]
    pub resampling: Resampling,
    /// Pixels holding a band's nodata value are transparent. With `false`
    /// the nodata value is an ordinary value. Outside the raster is always
    /// transparent.
    #[serde(default = "default_true")]
    pub nodata_transparent: bool,
}

fn default_true() -> bool {
    true
}

impl Default for RasterStyle {
    fn default() -> Self {
        RasterStyle {
            bands: BandStyle::default(),
            resampling: Resampling::default(),
            nodata_transparent: true,
        }
    }
}

/// How source pixels are resampled when a raster is read for the view.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Resampling {
    Nearest,
    #[default]
    Bilinear,
    Cubic,
}

impl Resampling {
    pub fn as_str(self) -> &'static str {
        match self {
            Resampling::Nearest => "nearest",
            Resampling::Bilinear => "bilinear",
            Resampling::Cubic => "cubic",
        }
    }
}

/// The bands a raster layer draws.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum BandStyle {
    /// One band's values through a colour ramp: a named ramp stretched from
    /// `min` to `max`, or stops at data values.
    SingleBand {
        /// 1-based band number.
        #[serde(default = "default_band")]
        band: u32,
        #[serde(default)]
        ramp: RampSpec,
        /// The value at the ramp's first colour; `None`: the band's
        /// approximate minimum. Not used by a ramp of stops.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<f64>,
        /// The value at the ramp's last colour; `None`: the band's
        /// approximate maximum. Not used by a ramp of stops.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<f64>,
        /// Blend between the ramp's colours (`true`), or step: each value
        /// takes the colour of the class it falls in.
        #[serde(default = "default_true")]
        interpolate: bool,
    },
    /// Three bands as red, green and blue, with levels applied to each.
    Rgb {
        #[serde(default = "default_red")]
        red: u32,
        #[serde(default = "default_green")]
        green: u32,
        #[serde(default = "default_blue")]
        blue: u32,
        /// A band of opacity, 0 (transparent) to 255.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        alpha: Option<u32>,
        #[serde(default)]
        levels: Levels,
    },
}

fn default_band() -> u32 {
    1
}
fn default_red() -> u32 {
    1
}
fn default_green() -> u32 {
    2
}
fn default_blue() -> u32 {
    3
}

impl Default for BandStyle {
    fn default() -> Self {
        BandStyle::SingleBand {
            band: 1,
            ramp: RampSpec::default(),
            min: None,
            max: None,
            interpolate: true,
        }
    }
}

/// A single band's colour ramp: the name of a library ramp
/// ([`library::ramps`]), its colours evenly spaced from `min` to `max`, or
/// stops, each a data value and its colour, in ascending order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum RampSpec {
    Named(String),
    Stops(Vec<(f64, Color)>),
}

impl Default for RampSpec {
    fn default() -> Self {
        RampSpec::Named("viridis".into())
    }
}

/// Levels for an RGB raster, per channel: values from `black` to `white`
/// stretch to the full range, then `gamma` above 1 brightens the midtones
/// (`out = ((v - black) / (white - black)) ^ (1 / gamma)`, clamped).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Levels {
    #[serde(default)]
    pub black: f64,
    #[serde(default = "default_white")]
    pub white: f64,
    #[serde(default = "default_gamma")]
    pub gamma: f64,
}

fn default_white() -> f64 {
    255.0
}
fn default_gamma() -> f64 {
    1.0
}

impl Default for Levels {
    fn default() -> Self {
        Levels {
            black: 0.0,
            white: 255.0,
            gamma: 1.0,
        }
    }
}

impl RasterStyle {
    /// The style a raster gets on import: one or two bands draw the first
    /// through viridis, three or more draw as RGB, with `alpha_band` (the
    /// band GDAL calls alpha, if any) as the alpha.
    pub fn default_for(bands: u32, alpha_band: Option<u32>) -> Self {
        let bands = if bands >= 3 {
            BandStyle::Rgb {
                red: 1,
                green: 2,
                blue: 3,
                alpha: alpha_band.filter(|a| *a > 3 && *a <= bands),
                levels: Levels::default(),
            }
        } else {
            BandStyle::default()
        };
        RasterStyle {
            bands,
            ..RasterStyle::default()
        }
    }

    /// The band numbers the style reads, in the order a read returns them:
    /// the single band; or red, green, blue and the alpha band if any.
    pub fn bands_read(&self) -> Vec<u32> {
        match &self.bands {
            BandStyle::SingleBand { band, .. } => vec![*band],
            BandStyle::Rgb {
                red,
                green,
                blue,
                alpha,
                ..
            } => {
                let mut b = vec![*red, *green, *blue];
                b.extend(alpha);
                b
            }
        }
    }

    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(self)
    }

    /// Parse a raster style and [`validate`](Self::validate) it, without a
    /// band count.
    pub fn from_json(json: &str) -> Result<Self, StyleError> {
        let style: RasterStyle = serde_json::from_str(json)?;
        style.validate(None)?;
        Ok(style)
    }

    /// Checks serde cannot express: bands from 1 to `band_count` (when
    /// known), `min` below `max` when both are given, a known ramp name or
    /// at least one stop in ascending order, finite levels with `black`
    /// below `white` and a positive `gamma`.
    pub fn validate(&self, band_count: Option<u32>) -> Result<(), StyleError> {
        let invalid = |m: String| Err(StyleError::Invalid(format!("raster style: {m}")));
        for b in self.bands_read() {
            if b == 0 {
                return invalid("bands are numbered from 1".into());
            }
            if let Some(count) = band_count
                && b > count
            {
                return invalid(format!("band {b} does not exist: the raster has {count}"));
            }
        }
        match &self.bands {
            BandStyle::SingleBand { ramp, min, max, .. } => {
                if [min, max].into_iter().flatten().any(|v| !v.is_finite()) {
                    return invalid("min and max must be finite numbers".into());
                }
                if let (Some(min), Some(max)) = (min, max)
                    && min >= max
                {
                    return invalid(format!("min {min} must be below max {max}"));
                }
                match ramp {
                    RampSpec::Named(name) => {
                        if library::ramp(name).is_none() {
                            return invalid(format!(
                                "no colour ramp “{name}” (see `carto style ramps`)"
                            ));
                        }
                    }
                    RampSpec::Stops(stops) => {
                        if stops.is_empty() {
                            return invalid("a ramp needs at least one stop".into());
                        }
                        if stops.iter().any(|(v, _)| !v.is_finite()) {
                            return invalid("ramp stop values must be finite numbers".into());
                        }
                        if stops.windows(2).any(|w| w[0].0 > w[1].0) {
                            return invalid("ramp stops must be in ascending order".into());
                        }
                    }
                }
            }
            BandStyle::Rgb { levels, .. } => {
                let Levels {
                    black,
                    white,
                    gamma,
                } = *levels;
                if ![black, white, gamma].iter().all(|v| v.is_finite()) {
                    return invalid("levels must be finite numbers".into());
                }
                if black >= white {
                    return invalid(format!("levels: black {black} must be below white {white}"));
                }
                if gamma <= 0.0 {
                    return invalid(format!("levels: gamma must be above 0, got {gamma}"));
                }
            }
        }
        Ok(())
    }
}

/// Class identity travels with the raw first band. Style changes may update
/// the displayed swatches but never change these source values or labels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClassLegend {
    pub dataset_id: String,
    pub classes: Vec<(u16, String, String)>,
}
impl ClassLegend {
    /// Render the raw band without interpolating or rescaling category IDs.
    pub fn style(&self) -> Option<RasterStyle> {
        if !self.valid() {
            return None;
        }
        let stops = self
            .classes
            .iter()
            .map(|(n, hex, _)| {
                Color::from_hex(hex)
                    .ok()
                    .map(|color| (f64::from(*n), color))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(RasterStyle {
            bands: BandStyle::SingleBand {
                band: 1,
                ramp: RampSpec::Stops(stops),
                min: None,
                max: None,
                interpolate: false,
            },
            resampling: Resampling::Nearest,
            nodata_transparent: true,
        })
    }
    pub fn valid(&self) -> bool {
        !self.dataset_id.is_empty()
            && self.dataset_id.len() <= 128
            && (2..=256).contains(&self.classes.len())
            && self.classes.windows(2).all(|w| w[0].0 < w[1].0)
            && self.classes.iter().all(|(_, hex, label)| {
                hex.len() == 7
                    && hex.starts_with('#')
                    && Color::from_hex(hex).is_ok()
                    && !label.trim().is_empty()
                    && label.len() <= 180
                    && !label.chars().any(char::is_control)
            })
    }
}

pub fn class_legend(layer: &crate::Layer) -> Option<ClassLegend> {
    let legend = match layer.source.as_ref()? {
        crate::LayerSource::Catalog { snapshot } => {
            let value = snapshot.get("class_legend")?;
            if value.get("classes")?.as_array()?.len() > 256 {
                return None;
            }
            let legend: ClassLegend = serde_json::from_value(value.clone()).ok()?;
            if snapshot.get("dataset_id")?.as_str()? != legend.dataset_id {
                return None;
            }
            legend
        }
        crate::LayerSource::RasterPreparationV1 { recipe, .. } => recipe.class_legend.clone()?,
        _ => return None,
    };
    legend.valid().then_some(legend)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_round_trip() {
        let style = RasterStyle::default();
        assert_eq!(style.resampling, Resampling::Bilinear);
        assert!(style.nodata_transparent);
        assert_eq!(style.bands_read(), [1]);
        let json = style.to_json().unwrap();
        assert!(json.contains(r#""type": "single_band""#), "{json}");
        assert!(json.contains(r#""ramp": "viridis""#), "{json}");
        assert_eq!(RasterStyle::from_json(&json).unwrap(), style);
        assert_eq!(RasterStyle::from_json("{}").unwrap(), style);

        let rgb = RasterStyle::default_for(4, Some(4));
        assert_eq!(rgb.bands_read(), [1, 2, 3, 4]);
        assert_eq!(RasterStyle::default_for(3, None).bands_read(), [1, 2, 3]);
        assert_eq!(RasterStyle::default_for(2, None), RasterStyle::default());
        assert_eq!(RasterStyle::default_for(1, None), RasterStyle::default());
        let json = rgb.to_json().unwrap();
        assert_eq!(RasterStyle::from_json(&json).unwrap(), rgb);
    }

    /// The forms `carto style set` takes: a partial style, a named ramp, a
    /// ramp of stops, stepped, levels.
    #[test]
    fn partial_json_reads_with_defaults() {
        let s = RasterStyle::from_json(
            r#"{"bands":{"type":"single_band","band":1,"ramp":"hypsometric","min":0,"max":4000}}"#,
        )
        .unwrap();
        assert_eq!(
            s.bands,
            BandStyle::SingleBand {
                band: 1,
                ramp: RampSpec::Named("hypsometric".into()),
                min: Some(0.0),
                max: Some(4000.0),
                interpolate: true,
            }
        );
        assert_eq!(s.resampling, Resampling::Bilinear);
        let s = RasterStyle::from_json(
            r##"{"bands":{"type":"single_band","ramp":[[0,"#000000"],[10,"#ffffff"]],
                "interpolate":false},"resampling":"nearest","nodata_transparent":false}"##,
        )
        .unwrap();
        let BandStyle::SingleBand {
            ramp: RampSpec::Stops(stops),
            interpolate: false,
            ..
        } = &s.bands
        else {
            panic!("{s:?}")
        };
        assert_eq!(stops[1], (10.0, Color::WHITE));
        assert!(!s.nodata_transparent);
        let s =
            RasterStyle::from_json(r#"{"bands":{"type":"rgb","levels":{"gamma":2.2}}}"#).unwrap();
        assert_eq!(s.bands_read(), [1, 2, 3]);
        let BandStyle::Rgb { levels, .. } = s.bands else {
            panic!()
        };
        assert_eq!(
            (levels.black, levels.white, levels.gamma),
            (0.0, 255.0, 2.2)
        );
    }

    #[test]
    fn validation() {
        let bad = |json: &str| RasterStyle::from_json(json).unwrap_err().to_string();
        assert!(bad(r#"{"bands":{"type":"hillshade"}}"#).starts_with("invalid style JSON"));
        // A vector style, or a misspelt field, is not a raster style.
        assert!(bad(r#"{"rules":[]}"#).starts_with("invalid style JSON"));
        assert!(bad(r#"{"bands":{"type":"rgb","gama":2}}"#).starts_with("invalid style JSON"));
        assert!(bad(r#"{"bands":{"type":"single_band","band":0}}"#).contains("from 1"));
        assert!(bad(r#"{"bands":{"type":"single_band","min":5,"max":5}}"#).contains("below max"));
        assert!(bad(r#"{"bands":{"type":"single_band","ramp":"nope"}}"#).contains("“nope”"));
        assert!(bad(r#"{"bands":{"type":"single_band","ramp":[]}}"#).contains("one stop"));
        assert!(
            bad(r##"{"bands":{"type":"single_band","ramp":[[5,"#000"],[1,"#fff"]]}}"##)
                .contains("ascending")
        );
        assert!(bad(r#"{"bands":{"type":"rgb","levels":{"gamma":0}}}"#).contains("gamma"));
        assert!(
            bad(r#"{"bands":{"type":"rgb","levels":{"black":200,"white":100}}}"#).contains("black")
        );
        // The ramp name matches ignoring case, as `color_ramp` does.
        RasterStyle::from_json(r#"{"bands":{"type":"single_band","ramp":"VIRIDIS"}}"#).unwrap();

        let rgb = RasterStyle::default_for(4, Some(4));
        rgb.validate(Some(4)).unwrap();
        let err = rgb.validate(Some(3)).unwrap_err().to_string();
        assert!(
            err.contains("band 4 does not exist: the raster has 3"),
            "{err}"
        );
    }
}
