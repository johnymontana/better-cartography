//! `carto art effect get|add|set|remove` (#885): a node's drop shadows and
//! Gaussian blurs, in the order they apply, through
//! `Session::art_effect_get`, `art_effect_add`, `art_effect_set` and
//! `art_effect_remove`. Every edit that changes something is one undo step;
//! `--json` prints the engine's JSON exactly (`EffectRecord`, `Effect`), as
//! `Engine.art_effect_*` and the `art.effect.*` rows return it.
//!
//! Lengths are lengths (`2pt`, `1mm`, a bare number of points) on the
//! page; the softness σ is half of `--blur` and `--radius`. Colours take
//! the syntax of every `--fill` (`#rrggbb[aa]`, `cmyk:c,m,y,k`,
//! `spot:<ink>@<alternate>[:<tint>]`), but not a swatch. Values are not
//! checked here: the session refuses them, and the refusal is printed with
//! the argument it names (`/dx_pt`, `/opacity`, …).

use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};
use carto_core::art::{Effect, EffectKind};
use carto_core::color::{ColorValue, PaintRef};
use carto_core::display_list::BlendMode;
use carto_session::{EffectKindName, EffectPatch, EffectSpec, SessionError};
use clap::{ArgGroup, Args, Subcommand};

use crate::color::parse_paint_ref;
use crate::page::parse_length;
use crate::{open_cli_session, save_cli_session};

#[derive(Subcommand, Debug)]
pub(crate) enum EffectAction {
    /// A node's effects, in the order they apply, one line each:
    /// `<i> <effect_id> drop_shadow dx <x> pt dy <y> pt blur <b> pt color <c> opacity <o>`
    /// or `<i> <effect_id> blur radius <r> pt`, then ` disabled` when
    /// disabled; `<i>` counts from 0.
    Get {
        package: PathBuf,
        art_id: String,
        /// Print the `EffectRecord` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Add a drop shadow or a blur, as one undo step, after the others
    /// unless --index puts it earlier; print `added effect <its get line>`.
    Add {
        package: PathBuf,
        art_id: String,
        #[command(subcommand)]
        kind: AddKind,
    },
    /// Edit one effect, as one undo step; print `edited effect <effect_id>`,
    /// or `unchanged` when nothing changes. A drop shadow's options are
    /// refused for a blur and --radius for a drop shadow.
    #[command(group(ArgGroup::new("on_off").args(["enable", "disable"])))]
    Set {
        package: PathBuf,
        art_id: String,
        /// The effect's id, as `art effect get` prints it.
        effect_id: String,
        #[arg(long, value_parser = parse_length, allow_hyphen_values = true)]
        dx: Option<f64>,
        #[arg(long, value_parser = parse_length, allow_hyphen_values = true)]
        dy: Option<f64>,
        #[arg(long, value_parser = parse_length)]
        blur: Option<f64>,
        #[arg(long, value_parser = parse_color)]
        color: Option<ColorValue>,
        #[arg(long)]
        opacity: Option<f64>,
        #[arg(long, value_parser = parse_length)]
        radius: Option<f64>,
        #[arg(long, value_parser = parse_length)]
        size: Option<f64>,
        #[arg(long)]
        choke: Option<f64>,
        #[arg(long)]
        blend: Option<BlendMode>,
        /// Switch the effect on.
        #[arg(long)]
        enable: bool,
        /// Switch the effect off: kept, but drawing nothing.
        #[arg(long)]
        disable: bool,
    },
    /// Remove one effect, as one undo step; print `removed effect <effect_id>`.
    Remove {
        package: PathBuf,
        art_id: String,
        effect_id: String,
    },
}

/// What `art effect add` adds.
#[derive(Subcommand, Debug)]
pub(crate) enum AddKind {
    /// A drop shadow under the node's drawing.
    Shadow {
        /// Offset to the right (`2pt`); 2 pt when omitted.
        #[arg(long, value_parser = parse_length, allow_hyphen_values = true)]
        dx: Option<f64>,
        /// Offset down (`2pt`); 2 pt when omitted.
        #[arg(long, value_parser = parse_length, allow_hyphen_values = true)]
        dy: Option<f64>,
        /// Softness: the edge fades over this width (`4pt`; σ is half of
        /// it); 4 pt when omitted.
        #[arg(long, value_parser = parse_length)]
        blur: Option<f64>,
        /// Black when omitted.
        #[arg(long, value_parser = parse_color)]
        color: Option<ColorValue>,
        /// 0 to 1; 0.5 when omitted.
        #[arg(long)]
        opacity: Option<f64>,
        #[command(flatten)]
        common: AddCommon,
    },
    InnerShadow(EdgeOptions),
    InnerGlow(EdgeOptions),
    OuterGlow(EdgeOptions),
    /// A Gaussian blur of the node's drawing.
    Blur {
        /// Softness: an edge fades over this width (`3pt`; σ is half of
        /// it); 4 pt when omitted.
        #[arg(long, value_parser = parse_length)]
        radius: Option<f64>,
        #[command(flatten)]
        common: AddCommon,
    },
}

#[derive(Args, Debug)]
pub(crate) struct EdgeOptions {
    #[arg(long, value_parser = parse_length)]
    size: Option<f64>,
    #[arg(long)]
    choke: Option<f64>,
    #[arg(long, value_parser = parse_color)]
    color: Option<ColorValue>,
    #[arg(long)]
    opacity: Option<f64>,
    #[arg(long)]
    blend: Option<BlendMode>,
    #[arg(long, value_parser = parse_length, allow_hyphen_values = true)]
    dx: Option<f64>,
    #[arg(long, value_parser = parse_length, allow_hyphen_values = true)]
    dy: Option<f64>,
    #[command(flatten)]
    common: AddCommon,
}

impl EdgeOptions {
    fn spec(self, kind: EffectKindName) -> (EffectSpec, AddCommon) {
        (
            EffectSpec {
                size_pt: self.size,
                choke: self.choke,
                color: self.color,
                opacity: self.opacity,
                blend: self.blend,
                dx_pt: self.dx,
                dy_pt: self.dy,
                ..EffectSpec::new(kind)
            },
            self.common,
        )
    }
}

#[derive(Args, Debug)]
pub(crate) struct AddCommon {
    /// Add the effect switched off: kept, but drawing nothing.
    #[arg(long)]
    disabled: bool,
    /// Its zero-based position, in the order effects apply; last when
    /// omitted.
    #[arg(long)]
    index: Option<usize>,
    /// Print the new `Effect` JSON instead.
    #[arg(long)]
    json: bool,
}

/// A colour value: the `--fill` syntax, without swatches.
fn parse_color(text: &str) -> Result<ColorValue, String> {
    match parse_paint_ref(text)? {
        PaintRef::Value(value) => Ok(value),
        PaintRef::Swatch { .. } => Err(format!(
            "{text:?}: an effect's colour is a value (#rrggbb, cmyk:…, spot:…), not a swatch"
        )),
    }
}

/// Points to two decimals, without trailing zeros.
fn pt(v: f64) -> String {
    let text = format!("{v:.2}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// An effect as `art effect get` prints it, without its index.
fn effect_line(effect: &Effect) -> String {
    let mut line = match effect.kind() {
        EffectKind::DropShadow {
            dx_pt,
            dy_pt,
            blur_pt,
            color,
            opacity,
        } => format!(
            "{} drop_shadow dx {} pt dy {} pt blur {} pt color {color} opacity {}",
            effect.id(),
            pt(*dx_pt),
            pt(*dy_pt),
            pt(*blur_pt),
            pt(*opacity),
        ),
        EffectKind::InnerShadow { light, .. }
        | EffectKind::InnerGlow(light)
        | EffectKind::OuterGlow(light) => {
            let mut text = format!(
                "{} {} size {} pt choke {} color {} opacity {} blend {}",
                effect.id(),
                effect.kind().name(),
                pt(light.size_pt),
                pt(light.choke),
                light.color,
                pt(light.opacity),
                light.blend
            );
            if let EffectKind::InnerShadow { dx_pt, dy_pt, .. } = effect.kind() {
                text.push_str(&format!(" dx {} pt dy {} pt", pt(*dx_pt), pt(*dy_pt)));
            }
            text
        }
        EffectKind::Blur { radius_pt } => {
            format!("{} blur radius {} pt", effect.id(), pt(*radius_pt))
        }
    };
    if !effect.enabled() {
        line.push_str(" disabled");
    }
    line
}

/// A session refusal with the argument each problem names, as
/// `<path>: <message> (<code>)`.
fn refusal(e: SessionError) -> anyhow::Error {
    match e {
        SessionError::Validation(problems) => anyhow!(
            "{}",
            problems
                .iter()
                .map(|p| format!("{}: {} ({})", p.path, p.message, p.code))
                .collect::<Vec<_>>()
                .join("; ")
        ),
        e => e.into(),
    }
}

pub(crate) fn run(action: EffectAction, events: bool) -> Result<()> {
    match action {
        EffectAction::Get {
            package,
            art_id,
            json,
        } => {
            let s = open_cli_session(&package)?;
            let record = s.art_effect_get(&art_id).map_err(refusal)?;
            if json {
                println!("{}", serde_json::to_string(&record)?);
            } else {
                for (i, effect) in record.effects.iter().enumerate() {
                    println!("{i} {}", effect_line(effect));
                }
            }
        }
        EffectAction::Add {
            package,
            art_id,
            kind,
        } => {
            let (spec, common) = match kind {
                AddKind::Shadow {
                    dx,
                    dy,
                    blur,
                    color,
                    opacity,
                    common,
                } => (
                    EffectSpec {
                        dx_pt: dx,
                        dy_pt: dy,
                        blur_pt: blur,
                        color,
                        opacity,
                        ..EffectSpec::new(EffectKindName::DropShadow)
                    },
                    common,
                ),
                AddKind::InnerShadow(args) => args.spec(EffectKindName::InnerShadow),
                AddKind::InnerGlow(args) => args.spec(EffectKindName::InnerGlow),
                AddKind::OuterGlow(args) => args.spec(EffectKindName::OuterGlow),
                AddKind::Blur { radius, common } => (
                    EffectSpec {
                        radius_pt: radius,
                        ..EffectSpec::new(EffectKindName::Blur)
                    },
                    common,
                ),
            };
            let spec = EffectSpec {
                enabled: common.disabled.then_some(false),
                index: common.index,
                ..spec
            };
            let mut s = open_cli_session(&package)?;
            let effect = s
                .art_effect_add(&art_id, spec)
                .map_err(refusal)
                .context("adding the effect")?;
            save_cli_session(&mut s, &package, events)?;
            if common.json {
                println!("{}", serde_json::to_string(&effect)?);
            } else {
                println!("added effect {}", effect_line(&effect));
            }
        }
        EffectAction::Set {
            package,
            art_id,
            effect_id,
            dx,
            dy,
            blur,
            color,
            opacity,
            radius,
            size,
            choke,
            blend,
            enable,
            disable,
        } => {
            let patch = EffectPatch {
                dx_pt: dx,
                dy_pt: dy,
                blur_pt: blur,
                color,
                opacity,
                radius_pt: radius,
                size_pt: size,
                choke,
                blend,
                enabled: (enable || disable).then_some(enable),
            };
            let mut s = open_cli_session(&package)?;
            let changed = s
                .art_effect_set(&art_id, &effect_id, patch)
                .map_err(refusal)
                .context("editing the effect")?;
            if changed {
                save_cli_session(&mut s, &package, events)?;
                println!("edited effect {}", effect_id.trim());
            } else {
                println!("unchanged");
            }
        }
        EffectAction::Remove {
            package,
            art_id,
            effect_id,
        } => {
            let mut s = open_cli_session(&package)?;
            s.art_effect_remove(&art_id, &effect_id)
                .map_err(refusal)
                .context("removing the effect")?;
            save_cli_session(&mut s, &package, events)?;
            println!("removed effect {}", effect_id.trim());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::style::Color;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        command: EffectAction,
    }

    #[test]
    fn a_shadow_takes_lengths_a_colour_and_negative_offsets() {
        let cli = Cli::try_parse_from([
            "carto",
            "add",
            "a.bcarto",
            "id",
            "shadow",
            "--dx",
            "-2pt",
            "--dy",
            "1mm",
            "--blur",
            "4",
            "--color",
            "#000",
            "--opacity",
            "0.6",
            "--index",
            "0",
        ])
        .unwrap();
        let EffectAction::Add {
            kind:
                AddKind::Shadow {
                    dx,
                    dy,
                    blur,
                    color,
                    opacity,
                    common,
                },
            ..
        } = cli.command
        else {
            panic!("not a shadow");
        };
        assert_eq!((dx, blur, opacity), (Some(-2.0), Some(4.0), Some(0.6)));
        assert!((dy.unwrap() - 72.0 / 25.4).abs() < 1e-9);
        assert_eq!(color, Some(ColorValue::rgb(Color::BLACK)));
        assert_eq!(common.index, Some(0));
        assert!(parse_color("swatch:00000000-0000-0000-0000-000000000000").is_err());
        let cli = Cli::try_parse_from([
            "carto",
            "set",
            "a.bcarto",
            "id",
            "effect",
            "--enable",
            "--disable",
        ]);
        assert!(cli.is_err(), "--enable and --disable together");
    }

    #[test]
    fn lines_read_as_get_prints_them() {
        let shadow = Effect::new(EffectKind::drop_shadow(
            2.0,
            -1.5,
            4.0,
            ColorValue::rgb(Color::BLACK),
            0.6,
        ));
        assert_eq!(
            effect_line(&shadow),
            format!(
                "{} drop_shadow dx 2 pt dy -1.5 pt blur 4 pt color #000000 opacity 0.6",
                shadow.id()
            )
        );
        let blur = Effect::new(EffectKind::blur(3.0)).with_enabled(false);
        assert_eq!(
            effect_line(&blur),
            format!("{} blur radius 3 pt disabled", blur.id())
        );
    }
}
