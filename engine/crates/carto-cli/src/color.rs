//! `carto color swatch add|list|set|remove` (#854): the document's colour
//! swatches, through `Session::swatch_add`, `swatch_list`, `swatch_set` and
//! `swatch_remove`, and the paint syntax every `--fill` and `--stroke`
//! takes ([`parse_paint_ref`]).
//!
//! A colour is written `#rrggbb` (sRGB), `cmyk:c,m,y,k` (percent, with
//! `@<profile>` for a profile reference), `spot:<ink>@<alternate>[:<tint>]`
//! (the alternate a hex or `cmyk:…`, the tint in percent, 100 when
//! omitted) or `swatch:<id>`. A profile is only a name here, and CMYK and
//! spot inks are drawn by a naive conversion: nothing is colour-managed
//! until #860.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use carto_core::Color;
use carto_core::color::{ColorValue, PaintRef, Swatch, SwatchId};
use carto_session::{SwatchPatch, SwatchSpec};
use clap::{ArgGroup, Args, Subcommand};

use crate::{open_cli_session, save_cli_session};

#[derive(Subcommand, Debug)]
pub(crate) enum ColorAction {
    /// The document's swatches (#854).
    Swatch {
        #[command(subcommand)]
        action: SwatchAction,
    },
    /// The document's colour profiles (#860): show them, assign a working
    /// CMYK profile (values kept) or convert to one (values rewritten).
    Profile {
        #[command(subcommand)]
        action: crate::color_profile::ProfileAction,
    },
}

/// A swatch's colour: exactly one of --spot, --cmyk and --rgb.
#[derive(Args, Debug, Default)]
#[command(group(ArgGroup::new("model").args(["spot", "cmyk", "rgb"])))]
pub(crate) struct ValueArgs {
    /// A spot ink's name ("Reflex Blue"); needs --alt.
    #[arg(long, requires = "alt")]
    spot: Option<String>,
    /// The colour a spot ink is shown as: `#rrggbb` or `cmyk:c,m,y,k`.
    #[arg(long, requires = "spot")]
    alt: Option<String>,
    /// A spot ink's tint, in percent; 100 when omitted.
    #[arg(long, requires = "spot")]
    tint: Option<f64>,
    /// Process colour: `c,m,y,k`, each 0 to 100 percent.
    #[arg(long)]
    cmyk: Option<String>,
    /// sRGB: `#rrggbb` or `#rrggbbaa`.
    #[arg(long)]
    rgb: Option<String>,
    /// An ICC profile reference for --cmyk or --rgb (a name; #860 resolves
    /// it).
    #[arg(long, conflicts_with = "spot")]
    profile: Option<String>,
}

impl ValueArgs {
    /// The colour given, if any.
    fn value(&self) -> Result<Option<ColorValue>> {
        let with_profile = |value: ColorValue| match (&self.profile, value) {
            (None, value) => value,
            (Some(p), ColorValue::Rgb { color, .. }) => ColorValue::Rgb {
                color,
                profile: Some(p.clone()),
            },
            (Some(p), ColorValue::Cmyk { c, m, y, k, .. }) => ColorValue::Cmyk {
                c,
                m,
                y,
                k,
                profile: Some(p.clone()),
            },
            (Some(_), spot) => spot,
        };
        if let (Some(ink), Some(alt)) = (&self.spot, &self.alt) {
            let alternate = parse_process(alt).map_err(anyhow::Error::msg)?;
            return Ok(Some(ColorValue::spot(
                ink.trim(),
                self.tint.unwrap_or(100.0),
                alternate,
            )));
        }
        if let Some(cmyk) = &self.cmyk {
            let [c, m, y, k] = parse_cmyk_numbers(cmyk).map_err(anyhow::Error::msg)?;
            return Ok(Some(with_profile(ColorValue::cmyk(c, m, y, k))));
        }
        if let Some(hex) = &self.rgb {
            let color = Color::from_hex(hex.trim()).map_err(|e| anyhow::anyhow!("{e}"))?;
            return Ok(Some(with_profile(ColorValue::rgb(color))));
        }
        if self.profile.is_some() {
            bail!("--profile goes with --cmyk or --rgb");
        }
        Ok(None)
    }
}

#[derive(Subcommand, Debug)]
pub(crate) enum SwatchAction {
    /// Add a swatch, as one undo step, and print
    /// `added swatch <id> “<name>” <value> global|local`. A spot swatch is
    /// always global and one ink has one swatch.
    Add {
        package: PathBuf,
        #[command(flatten)]
        value: ValueArgs,
        /// The swatch's name; the ink's name for a spot, the colour as
        /// written otherwise.
        #[arg(long)]
        name: Option<String>,
        /// A local swatch: a paint applied from it is a copy, not linked.
        #[arg(long)]
        local: bool,
        /// Print the new `Swatch` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// The document's swatches, one line each:
    /// `<id> “<name>” <value> global|local`.
    List {
        package: PathBuf,
        /// Print the `Swatch` array as JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Edit a swatch, as one undo step: every fill and stroke linked to it
    /// takes the new colour in the same step (or is unlinked, keeping its
    /// colour, with --local).
    #[command(group(ArgGroup::new("scope").args(["global", "local"])))]
    Set {
        package: PathBuf,
        /// The swatch's id, as `color swatch list` prints it.
        swatch_id: String,
        #[command(flatten)]
        value: ValueArgs,
        #[arg(long)]
        name: Option<String>,
        /// Link paints applied from it.
        #[arg(long)]
        global: bool,
        /// Unlink them; they keep their colour.
        #[arg(long)]
        local: bool,
    },
    /// Remove a swatch, as one undo step; paints linked to it keep their
    /// colour and are unlinked.
    Remove {
        package: PathBuf,
        /// The swatch's id, as `color swatch list` prints it.
        swatch_id: String,
    },
}

/// `c,m,y,k`: four finite numbers (range is the engine's to check).
fn parse_cmyk_numbers(text: &str) -> Result<[f64; 4], String> {
    let parts: Vec<&str> = text.split(',').map(str::trim).collect();
    let numbers: Result<Vec<f64>, _> = parts.iter().map(|p| p.parse::<f64>()).collect();
    match numbers {
        Ok(n) if n.len() == 4 && n.iter().all(|v| v.is_finite()) => Ok([n[0], n[1], n[2], n[3]]),
        _ => Err(format!(
            "{text:?} is not CMYK: give c,m,y,k in percent, e.g. 100,72,0,6"
        )),
    }
}

/// `#rrggbb[aa]` or `cmyk:c,m,y,k[@profile]`: a process colour (what a spot
/// ink's alternate may be).
fn parse_process(text: &str) -> Result<ColorValue, String> {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix("cmyk:") {
        let (numbers, profile) = match rest.split_once('@') {
            Some((n, p)) => (n, Some(p.trim().to_string())),
            None => (rest, None),
        };
        let [c, m, y, k] = parse_cmyk_numbers(numbers)?;
        return Ok(ColorValue::Cmyk {
            c,
            m,
            y,
            k,
            profile,
        });
    }
    Color::from_hex(text).map(ColorValue::rgb).map_err(|e| {
        format!(
            "{e}; a colour is #rrggbb, cmyk:c,m,y,k, spot:<ink>@<alternate>[:<tint>] or swatch:<id>"
        )
    })
}

/// A fill or stroke as `--fill` and `--stroke` take it: `#rrggbb[aa]`,
/// `cmyk:c,m,y,k[@profile]`, `spot:<ink>@<alternate>[:<tint>]` or
/// `swatch:<id>`.
pub(crate) fn parse_paint_ref(text: &str) -> Result<PaintRef, String> {
    let text = text.trim();
    if let Some(id) = text.strip_prefix("swatch:") {
        let id: SwatchId = id
            .trim()
            .parse()
            .map_err(|_| format!("{id:?} is not a swatch id (see `carto color swatch list`)"))?;
        return Ok(PaintRef::Swatch { swatch: id });
    }
    if let Some(rest) = text.strip_prefix("spot:") {
        let Some((ink, alternate)) = rest.split_once('@') else {
            return Err(format!(
                "{text:?}: a spot colour is spot:<ink>@<alternate>[:<tint>], e.g. spot:Reflex Blue@#001489"
            ));
        };
        // A trailing `:<number>` is the tint, unless it is a CMYK
        // alternate's own numbers.
        let (alternate, tint) = match alternate.rsplit_once(':') {
            Some((alt, tint)) if alt != "cmyk" => match tint.trim().parse::<f64>() {
                Ok(t) => (alt, t),
                Err(_) => (alternate, 100.0),
            },
            _ => (alternate, 100.0),
        };
        let alternate = parse_process(alternate)?;
        return Ok(PaintRef::Value(ColorValue::spot(
            ink.trim(),
            tint,
            alternate,
        )));
    }
    parse_process(text).map(PaintRef::Value)
}

fn swatch_line(s: &Swatch) -> String {
    format!(
        "{} “{}” {} {}",
        s.id,
        s.name,
        s.value,
        if s.global { "global" } else { "local" }
    )
}

pub(crate) fn run(action: ColorAction, events: bool) -> Result<()> {
    let action = match action {
        ColorAction::Swatch { action } => action,
        ColorAction::Profile { action } => return crate::color_profile::run(action, events),
    };
    match action {
        SwatchAction::Add {
            package,
            value,
            name,
            local,
            json,
        } => {
            let Some(value) = value.value()? else {
                bail!(
                    "give the colour: --spot <ink> --alt <colour>, --cmyk c,m,y,k or --rgb #rrggbb"
                );
            };
            let name = name.unwrap_or_else(|| match value.spot_name() {
                Some(ink) => ink.to_string(),
                None => value.to_string(),
            });
            let mut s = open_cli_session(&package)?;
            let swatch = s
                .swatch_add(SwatchSpec {
                    name,
                    value,
                    global: !local,
                })
                .context("adding the swatch")?;
            save_cli_session(&mut s, &package, events)?;
            if json {
                println!("{}", serde_json::to_string(&swatch)?);
            } else {
                println!("added swatch {}", swatch_line(&swatch));
            }
        }
        SwatchAction::List { package, json } => {
            let s = open_cli_session(&package)?;
            let swatches = s.swatch_list();
            if json {
                println!("{}", serde_json::to_string(&swatches)?);
            } else {
                for swatch in &swatches {
                    println!("{}", swatch_line(swatch));
                }
            }
        }
        SwatchAction::Set {
            package,
            swatch_id,
            value,
            name,
            global,
            local,
        } => {
            let patch = SwatchPatch {
                name,
                value: value.value()?,
                global: (global || local).then_some(global),
            };
            let mut s = open_cli_session(&package)?;
            let changed = s
                .swatch_set(&swatch_id, patch)
                .context("editing the swatch")?;
            let swatch = s
                .swatch_list()
                .into_iter()
                .find(|w| w.id.to_string() == swatch_id.trim())
                .context("reading the swatch")?;
            if changed {
                save_cli_session(&mut s, &package, events)?;
                println!("edited swatch {}", swatch_line(&swatch));
            } else {
                println!("unchanged swatch {}", swatch_line(&swatch));
            }
        }
        SwatchAction::Remove { package, swatch_id } => {
            let mut s = open_cli_session(&package)?;
            s.swatch_remove(&swatch_id).context("removing the swatch")?;
            save_cli_session(&mut s, &package, events)?;
            println!("removed swatch {}", swatch_id.trim());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paints_read_every_form() {
        assert_eq!(
            parse_paint_ref("#c33"),
            Ok(PaintRef::from(Color::rgb(0xcc, 0x33, 0x33)))
        );
        assert_eq!(
            parse_paint_ref("cmyk:100,72,0,6"),
            Ok(PaintRef::Value(ColorValue::cmyk(100.0, 72.0, 0.0, 6.0)))
        );
        assert_eq!(
            parse_paint_ref("cmyk: 100, 72, 0, 6@Coated FOGRA39"),
            Ok(PaintRef::Value(ColorValue::Cmyk {
                c: 100.0,
                m: 72.0,
                y: 0.0,
                k: 6.0,
                profile: Some("Coated FOGRA39".into()),
            }))
        );
        let blue = ColorValue::rgb(Color::rgb(0, 0x14, 0x89));
        assert_eq!(
            parse_paint_ref("spot:Reflex Blue@#001489"),
            Ok(PaintRef::Value(ColorValue::spot(
                "Reflex Blue",
                100.0,
                blue.clone()
            )))
        );
        assert_eq!(
            parse_paint_ref("spot:Reflex Blue@#001489:40"),
            Ok(PaintRef::Value(ColorValue::spot("Reflex Blue", 40.0, blue)))
        );
        assert_eq!(
            parse_paint_ref("spot:Black@cmyk:0,0,0,100"),
            Ok(PaintRef::Value(ColorValue::spot(
                "Black",
                100.0,
                ColorValue::cmyk(0.0, 0.0, 0.0, 100.0)
            )))
        );
        assert_eq!(
            parse_paint_ref("spot:Black@cmyk:0,0,0,100:25"),
            Ok(PaintRef::Value(ColorValue::spot(
                "Black",
                25.0,
                ColorValue::cmyk(0.0, 0.0, 0.0, 100.0)
            )))
        );
        let id = SwatchId::new();
        assert_eq!(
            parse_paint_ref(&format!("swatch:{id}")),
            Ok(PaintRef::Swatch { swatch: id })
        );
        for bad in [
            "red",
            "cmyk:1,2,3",
            "spot:Ink",
            "swatch:nope",
            "cmyk:a,b,c,d",
        ] {
            assert!(parse_paint_ref(bad).is_err(), "{bad}");
        }
    }
}
