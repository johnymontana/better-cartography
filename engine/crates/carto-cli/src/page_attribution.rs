//! `carto page attribution add|get|set|apply` (#884): attribution blocks on
//! a package's pages, through `Session::add_attribution`,
//! `attribution_get`, `set_attribution` and `regenerate_attribution`. A
//! block lists the credits of the sources its scope's map frames draw: the
//! page's every visible frame, or one frame (`--frame <art id>`). `apply`
//! regenerates the credits after the page's layers change. `--json` prints
//! the engine's JSON exactly (`ArtRecord`, `AttributionRecord`,
//! `AttributionRegeneration`), as `Engine.page_attribution_*` and the
//! `page.attribution.*` rows return it. Diagnostics (an unknown or
//! restricted licence, a missing credit) go to stderr as `warning: …`.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use carto_core::art::{ArtId, ArtKind, AttributionScope, FontSpec, TextAlign};
use carto_core::color::PaintRef;
use carto_core::command::FontPatch;
use carto_session::{AttributionDiagnostic, AttributionPatch, AttributionSpec};
use clap::{Args, Subcommand};

use crate::art::{art_line, parse_align, pt, text_lines};
use crate::page::{parse_length, parse_length_pair, resolve_page};
use crate::{open_cli_session, save_cli_session};

/// The options `add` and `set` share: typography and the manual text.
#[derive(Args, Debug, Default)]
pub(crate) struct BlockArgs {
    /// Which end of each line sits at the anchor: `left`, `center` or
    /// `right`.
    #[arg(long, value_parser = parse_align)]
    align: Option<TextAlign>,
    /// Extra advance after each character: a length.
    #[arg(long, value_parser = parse_length, allow_hyphen_values = true)]
    tracking: Option<f64>,
    /// What goes between two credits (`\n`, the default, is one a line;
    /// write a line break as the two characters `\n`).
    #[arg(long)]
    separator: Option<String>,
    /// Manual text before the credits ("Sources: "), kept on regeneration.
    #[arg(long, allow_hyphen_values = true)]
    prefix: Option<String>,
    /// Manual text after the credits, kept on regeneration.
    #[arg(long, allow_hyphen_values = true)]
    suffix: Option<String>,
}

#[derive(Subcommand, Debug)]
pub(crate) enum AttributionAction {
    /// Put an attribution block on a page, its credits generated from its
    /// scope, as one undo step, and print it as `art list` does.
    Add {
        package: PathBuf,
        /// A 1-based page number or a page id.
        #[arg(long)]
        page: String,
        /// The anchor, `x,y` from the trim box's top-left: the first
        /// line's baseline at the end `--align` names.
        #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
        at: [f64; 2],
        /// The font family as the system names it ("Helvetica").
        #[arg(long)]
        font: String,
        /// The font size: `7pt`, `2.5mm`, a bare number of points.
        #[arg(long, value_parser = parse_length)]
        size: f64,
        /// CSS weight, 1–1000; 400 when omitted.
        #[arg(long)]
        weight: Option<u16>,
        #[arg(long)]
        italic: bool,
        /// Credit one map frame's layers (its art id) instead of every
        /// visible frame's on the page.
        #[arg(long)]
        frame: Option<String>,
        #[command(flatten)]
        block: BlockArgs,
        /// "Attribution <n>" when omitted.
        #[arg(long)]
        name: Option<String>,
        /// The glyphs' colour (`#rrggbb[aa]`, `cmyk:…`, `spot:…` or
        /// `swatch:<id>`); black when omitted.
        #[arg(long, value_parser = crate::color::parse_paint_ref)]
        fill: Option<PaintRef>,
        /// Print the new node's `ArtRecord` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// A block as `art list` prints it, then its stored credits, whether
    /// they are stale, the credits its scope gives now with their layers,
    /// and its diagnostics.
    Get {
        package: PathBuf,
        art_id: String,
        /// Print the `AttributionRecord` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Change a block's scope, font, alignment, tracking, separator,
    /// prefix or suffix, as one undo step; a new scope regenerates its
    /// credits in the same step.
    Set {
        package: PathBuf,
        art_id: String,
        /// Credit this map frame's layers (its art id).
        #[arg(long, conflicts_with = "page_scope")]
        frame: Option<String>,
        /// Credit every visible map frame's layers on the page.
        #[arg(long)]
        page_scope: bool,
        /// The font family.
        #[arg(long)]
        font: Option<String>,
        /// The font size: a length.
        #[arg(long, value_parser = parse_length)]
        font_size: Option<f64>,
        #[arg(long)]
        weight: Option<u16>,
        #[arg(long, conflicts_with = "upright")]
        italic: bool,
        #[arg(long)]
        upright: bool,
        #[command(flatten)]
        block: BlockArgs,
    },
    /// Regenerate a block's credits from the sources its scope draws now,
    /// as one undo step (none when they are current), keeping its font,
    /// position, prefix and suffix. Prints the credits before and after.
    Apply {
        package: PathBuf,
        art_id: String,
        /// Print the `AttributionRegeneration` JSON instead.
        #[arg(long)]
        json: bool,
    },
}

/// `\n` and `\t` written as two characters, as a shell passes them.
fn unescape(text: String) -> String {
    text.replace("\\n", "\n").replace("\\t", "\t")
}

fn frame_scope(id: &str) -> Result<AttributionScope> {
    let id: ArtId = id
        .trim()
        .parse()
        .with_context(|| format!("--frame {id:?} is not an artwork id"))?;
    Ok(AttributionScope::Frame { id })
}

/// `art list`'s geometry for a block: its scope, font and credit count.
pub(crate) fn geometry(kind: &ArtKind) -> String {
    let ArtKind::Attribution {
        scope,
        text_style,
        credits,
        ..
    } = kind
    else {
        return String::new();
    };
    let scope = match scope {
        AttributionScope::Page => "page".to_string(),
        AttributionScope::Frame { id } => format!("frame {id}"),
    };
    format!(
        "scope {scope} font “{}” {} pt {} credits {}",
        text_style.font.family,
        pt(text_style.font.size_pt),
        text_style.align,
        credits.len()
    )
}

fn warn(diagnostics: &[AttributionDiagnostic]) {
    for d in diagnostics {
        let code = serde_json::to_value(d.code).unwrap_or_default();
        eprintln!("warning: {} {}", code.as_str().unwrap_or("?"), d.message);
    }
}

pub(crate) fn run(action: AttributionAction, events: bool) -> Result<()> {
    match action {
        AttributionAction::Add {
            package,
            page,
            at,
            font,
            size,
            weight,
            italic,
            frame,
            block,
            name,
            fill,
            json,
        } => {
            let mut s = open_cli_session(&package)?;
            let page = resolve_page(&s, &page)?;
            let mut font = FontSpec::new(font, size);
            if let Some(weight) = weight {
                font.weight = weight;
            }
            font.italic = italic;
            let spec = AttributionSpec {
                name,
                at_pt: at,
                scope: frame.as_deref().map(frame_scope).transpose()?,
                font,
                align: block.align,
                tracking_pt: block.tracking,
                separator: block.separator.map(unescape),
                prefix: block.prefix.map(unescape),
                suffix: block.suffix.map(unescape),
                fill,
                index: None,
            };
            let added = s
                .add_attribution(&page, spec)
                .context("adding the attribution block")?;
            save_cli_session(&mut s, &package, events)?;
            let id = added.node.id.to_string();
            warn(&s.attribution_get(&id)?.diagnostics);
            if json {
                println!("{}", serde_json::to_string(&added)?);
            } else {
                println!("added {}", art_line(&added));
            }
        }
        AttributionAction::Get {
            package,
            art_id,
            json,
        } => {
            let s = open_cli_session(&package)?;
            let block = s
                .attribution_get(&art_id)
                .context("reading the attribution block")?;
            if json {
                println!("{}", serde_json::to_string(&block)?);
                return Ok(());
            }
            println!("{}", art_line(&block.record));
            if let ArtKind::Attribution { credits, .. } = &block.record.node.kind {
                for credit in credits {
                    println!("credit “{credit}”");
                }
            }
            if block.stale {
                println!("stale: `page attribution apply` would list:");
                for credit in &block.current {
                    println!("current “{credit}”");
                }
            }
            for source in &block.sources {
                let origin = serde_json::to_value(source.origin).unwrap_or_default();
                println!(
                    "source layer “{}” {} {} “{}”",
                    source.layer_name,
                    origin.as_str().unwrap_or("?"),
                    source.dataset_id.as_deref().unwrap_or("-"),
                    source.credit
                );
            }
            if let Some(layout) = &block.layout {
                for line in text_lines(layout) {
                    println!("{line}");
                }
            }
            warn(&block.diagnostics);
        }
        AttributionAction::Set {
            package,
            art_id,
            frame,
            page_scope,
            font,
            font_size,
            weight,
            italic,
            upright,
            block,
        } => {
            let scope = match (frame, page_scope) {
                (Some(id), _) => Some(frame_scope(&id)?),
                (None, true) => Some(AttributionScope::Page),
                (None, false) => None,
            };
            let font = FontPatch {
                family: font,
                size_pt: font_size,
                weight,
                italic: (italic || upright).then_some(italic),
            };
            let patch = AttributionPatch {
                scope,
                font: (!font.is_empty()).then_some(font),
                align: block.align,
                tracking_pt: block.tracking,
                separator: block.separator.map(unescape),
                prefix: block.prefix.map(unescape),
                suffix: block.suffix.map(unescape),
            };
            if patch == AttributionPatch::default() {
                bail!(
                    "nothing to change: give --frame, --page-scope, --font, --font-size, \
                     --weight, --italic, --upright, --align, --tracking, --separator, --prefix \
                     or --suffix"
                );
            }
            let mut s = open_cli_session(&package)?;
            if s.set_attribution(&art_id, patch)
                .context("editing the attribution block")?
            {
                save_cli_session(&mut s, &package, events)?;
                let record = s.art_get(&art_id)?;
                println!("attribution edited {}", art_line(&record));
            } else {
                println!("attribution {art_id} is unchanged");
            }
        }
        AttributionAction::Apply {
            package,
            art_id,
            json,
        } => {
            let mut s = open_cli_session(&package)?;
            let done = s
                .regenerate_attribution(&art_id)
                .context("regenerating the credits")?;
            if done.changed {
                save_cli_session(&mut s, &package, events)?;
            }
            warn(&done.diagnostics);
            if json {
                println!("{}", serde_json::to_string(&done)?);
            } else if done.changed {
                println!(
                    "regenerated {} credit(s), was {}",
                    done.after.len(),
                    done.before.len()
                );
                for credit in &done.after {
                    println!("credit “{credit}”");
                }
            } else {
                println!("credits are current ({})", done.after.len());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_and_frame_ids_parse() {
        assert_eq!(unescape("a\\nb\\tc".into()), "a\nb\tc");
        assert_eq!(unescape(" · ".into()), " · ");
        let id = ArtId::new();
        assert_eq!(
            frame_scope(&id.to_string()).unwrap(),
            AttributionScope::Frame { id }
        );
        assert!(frame_scope("main").is_err());
    }
}
