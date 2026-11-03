//! `carto art text-style add|list|set|remove|apply|range|reset` (#867): the
//! document's paragraph and character styles and the text that uses them,
//! through `Session::text_style_add`, `text_style_list`, `text_style_set`,
//! `text_style_remove`, `text_apply_style`, `text_set_range` and
//! `text_reset_override`. A style is named by its id or its name; a range
//! is `start,end` in bytes of the content's UTF-8, on character
//! boundaries. Lengths take `pt`, `mm` or `in` (`36pt`, a bare number is
//! points); colours are `--fill`'s syntax (`carto art set`).

use std::path::PathBuf;

use anyhow::{Context, Result};
use carto_core::art::{ArtKind, TextAlign, TextProp, TextStyleKind};
use carto_core::color::PaintRef;
use carto_session::{
    Session, TextRecord, TextStyleProps, TextStyleRecord, TextStyleSpec, TextStyleUpdate,
};
use clap::{Args, Subcommand};

use crate::art::{parse_align, pt};
use crate::color::parse_paint_ref;
use crate::page::parse_length;
use crate::{open_cli_session, save_cli_session};

/// The properties a style, a range or a whole text takes.
#[derive(Args, Debug, Default, Clone)]
pub(crate) struct PropArgs {
    /// The font family.
    #[arg(long)]
    font: Option<String>,
    /// The font size (`36pt`, `12mm`, a bare number of points).
    #[arg(long, value_parser = parse_length)]
    size: Option<f64>,
    /// CSS weight, 1–1000.
    #[arg(long)]
    weight: Option<u16>,
    #[arg(long, conflicts_with = "upright")]
    italic: bool,
    #[arg(long)]
    upright: bool,
    /// Extra advance after each character.
    #[arg(long, value_parser = parse_length, allow_hyphen_values = true)]
    tracking: Option<f64>,
    /// The glyphs' colour, as `art set --fill` takes it; a swatch is copied.
    #[arg(long, value_parser = parse_paint_ref)]
    fill: Option<PaintRef>,
    /// Paragraph: baseline to baseline.
    #[arg(long, value_parser = parse_length)]
    leading: Option<f64>,
    /// Paragraph: `left`, `center` or `right`.
    #[arg(long, value_parser = parse_align)]
    align: Option<TextAlign>,
    /// Paragraph: extra space above each paragraph after the first.
    #[arg(long, value_parser = parse_length)]
    space_before: Option<f64>,
    /// Paragraph: extra space below each paragraph before the last.
    #[arg(long, value_parser = parse_length)]
    space_after: Option<f64>,
    /// Paragraph: the left indent of every line.
    #[arg(long, value_parser = parse_length)]
    indent: Option<f64>,
}

impl PropArgs {
    fn props(&self) -> TextStyleProps {
        TextStyleProps {
            font: self.font.clone(),
            size_pt: self.size,
            weight: self.weight,
            italic: match (self.italic, self.upright) {
                (true, _) => Some(true),
                (_, true) => Some(false),
                _ => None,
            },
            tracking_pt: self.tracking,
            fill: self.fill.clone(),
            leading_pt: self.leading,
            align: self.align,
            space_before_pt: self.space_before,
            space_after_pt: self.space_after,
            indent_pt: self.indent,
        }
    }
}

#[derive(Subcommand, Debug)]
pub(crate) enum TextStyleAction {
    /// Add a paragraph (or, with --character, character) style, as one
    /// undo step, and print its `text-style list` line.
    Add {
        package: PathBuf,
        /// The style's name, unique in the document ignoring case.
        #[arg(long)]
        name: String,
        /// A character style: applied to ranges, character values only.
        #[arg(long)]
        character: bool,
        /// The style (id or name) of the same kind it takes the properties
        /// it does not set from.
        #[arg(long)]
        based_on: Option<String>,
        #[command(flatten)]
        props: PropArgs,
        /// Print the new `TextStyleRecord` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// The document's text styles, one line each:
    /// `<id> “<name>” paragraph|character[ based on “<name>”] <values> texts <n> runs <m>`,
    /// the values being what the style sets with its chain (`size 36 pt`,
    /// `weight 700`, `leading 40 pt`, …).
    List {
        package: PathBuf,
        /// Print the `TextStyleRecord` array as JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Edit a style, as one undo step: every text using it takes the new
    /// values in the same step, but for its overrides. Prints `edited text
    /// style “<name>”` or `unchanged`.
    Set {
        package: PathBuf,
        /// The style's id or name.
        style: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        based_on: Option<String>,
        #[command(flatten)]
        props: PropArgs,
        /// Properties the style no longer sets, comma-separated (`leading,
        /// size`; `based_on` for none).
        #[arg(long, value_delimiter = ',')]
        unset: Vec<String>,
    },
    /// Remove a style, as one undo step; the texts using it keep their
    /// values.
    Remove {
        package: PathBuf,
        /// The style's id or name.
        style: String,
        /// Reassign direct users and derived styles to this replacement first.
        #[arg(long)]
        replacement: Option<String>,
        /// Refuse to unlink a style with users.
        #[arg(long, conflicts_with = "replacement")]
        only_if_unused: bool,
    },
    /// Apply a style to a text (a paragraph style) or to --range of it (a
    /// character style), as one undo step, and print the text's style
    /// line: `text “<name>” style “<style>”|none size <s> pt[ overrides
    /// <p,…>][ runs <n>]`. Without a style, unlink.
    Apply {
        package: PathBuf,
        /// The text's id.
        art_id: String,
        /// The style's id or name; omitted to unlink.
        style: Option<String>,
        /// Retain local run properties and existing style overrides.
        #[arg(long)]
        keep_overrides: bool,
        /// `start,end` in bytes of the content.
        #[arg(long, value_parser = parse_range)]
        range: Option<[usize; 2]>,
    },
    /// Set values on --range of a text (character values), or on the whole
    /// text, as one undo step, and print the text's style line.
    Range {
        package: PathBuf,
        /// The text's id.
        art_id: String,
        /// `start,end` in bytes of the content.
        #[arg(long, value_parser = parse_range)]
        range: Option<[usize; 2]>,
        #[command(flatten)]
        props: PropArgs,
    },
    /// Reset a property's override so the style's value applies again, as
    /// one undo step, and print the text's style line.
    Reset {
        package: PathBuf,
        /// The text's id.
        art_id: String,
        /// The property: font, size, weight, italic, tracking, fill,
        /// leading, align, space_before, space_after or indent.
        #[arg(value_parser = parse_prop)]
        property: TextProp,
        /// `start,end` in bytes of the content: the runs there.
        #[arg(long, value_parser = parse_range)]
        range: Option<[usize; 2]>,
    },
}

pub(crate) fn parse_range(text: &str) -> Result<[usize; 2], String> {
    let parts: Vec<&str> = text.split([',', '-']).map(str::trim).collect();
    match parts.as_slice() {
        [a, b] => Ok([
            a.parse()
                .map_err(|_| format!("{a:?} is not a byte offset"))?,
            b.parse()
                .map_err(|_| format!("{b:?} is not a byte offset"))?,
        ]),
        _ => Err(format!("{text:?} is not a range: start,end in bytes")),
    }
}

fn parse_prop(text: &str) -> Result<TextProp, String> {
    text.parse()
}

/// What a style sets with its chain, as a list line shows it.
fn values(r: &TextStyleRecord) -> String {
    let v = &r.resolved;
    let mut out = Vec::new();
    if let Some(f) = &v.char.font {
        out.push(format!("font “{f}”"));
    }
    if let Some(s) = v.char.size_pt {
        out.push(format!("size {} pt", pt(s)));
    }
    if let Some(w) = v.char.weight {
        out.push(format!("weight {w}"));
    }
    if let Some(i) = v.char.italic {
        out.push(if i { "italic" } else { "upright" }.into());
    }
    if let Some(t) = v.char.tracking_pt {
        out.push(format!("tracking {} pt", pt(t)));
    }
    if let Some(f) = &v.char.fill {
        out.push(format!("fill {f}"));
    }
    if let Some(l) = v.leading_pt {
        out.push(format!("leading {} pt", pt(l)));
    }
    if let Some(a) = v.align {
        out.push(format!("align {a}"));
    }
    if let Some(s) = v.space_before_pt {
        out.push(format!("space-before {} pt", pt(s)));
    }
    if let Some(s) = v.space_after_pt {
        out.push(format!("space-after {} pt", pt(s)));
    }
    if let Some(i) = v.indent_pt {
        out.push(format!("indent {} pt", pt(i)));
    }
    if out.is_empty() {
        "sets nothing".into()
    } else {
        out.join(" ")
    }
}

pub(crate) fn style_line(s: &Session, r: &TextStyleRecord) -> String {
    let based = r.style.based_on.and_then(|id| {
        s.text_style_list()
            .into_iter()
            .find(|x| x.style.id == id)
            .map(|x| format!(" based on “{}”", x.style.name))
    });
    format!(
        "{} “{}” {}{} {} texts {} runs {}",
        r.style.id,
        r.style.name,
        r.style.kind,
        based.unwrap_or_default(),
        values(r),
        r.text_count,
        r.run_count
    )
}

/// A text's style line (see `Apply`).
fn text_line(t: &TextRecord) -> String {
    let ArtKind::Text { font, .. } = &t.record.node.kind else {
        return String::new();
    };
    let style = match &t.paragraph_style {
        Some(link) => format!("style “{}”", link.name),
        None => "style none".into(),
    };
    let mut line = format!(
        "text “{}” {style} size {} pt",
        t.record.node.name,
        pt(font.size_pt)
    );
    if !t.overrides.is_empty() {
        let names: Vec<&str> = t.overrides.iter().map(|p| p.name()).collect();
        line.push_str(&format!(" overrides {}", names.join(",")));
    }
    if !t.runs.is_empty() {
        line.push_str(&format!(" runs {}", t.runs.len()));
    }
    line
}

/// Whether `--unset` names `field` (`size` is `size_pt`).
fn unset_field(unset: &[String], field: &str) -> bool {
    unset.iter().any(|u| {
        let u = u.trim().replace('-', "_");
        u == field || u.parse::<TextProp>().is_ok_and(|p| p.name() == field)
    })
}

fn pick<T>(given: Option<T>, unset: bool) -> Option<Option<T>> {
    match (given, unset) {
        (Some(v), _) => Some(Some(v)),
        (None, true) => Some(None),
        (None, false) => None,
    }
}

pub(crate) fn run(action: TextStyleAction, events: bool) -> Result<()> {
    match action {
        TextStyleAction::Add {
            package,
            name,
            character,
            based_on,
            props,
            json,
        } => {
            let mut s = open_cli_session(&package)?;
            let p = props.props();
            let record = s
                .text_style_add(TextStyleSpec {
                    name,
                    kind: Some(if character {
                        TextStyleKind::Character
                    } else {
                        TextStyleKind::Paragraph
                    }),
                    based_on,
                    font: p.font,
                    size_pt: p.size_pt,
                    weight: p.weight,
                    italic: p.italic,
                    tracking_pt: p.tracking_pt,
                    fill: p.fill,
                    leading_pt: p.leading_pt,
                    align: p.align,
                    space_before_pt: p.space_before_pt,
                    space_after_pt: p.space_after_pt,
                    indent_pt: p.indent_pt,
                })
                .context("adding the text style")?;
            save_cli_session(&mut s, &package, events)?;
            if json {
                println!("{}", serde_json::to_string(&record)?);
            } else {
                println!("added text style {}", style_line(&s, &record));
            }
        }
        TextStyleAction::List { package, json } => {
            let s = open_cli_session(&package)?;
            let styles = s.text_style_list();
            if json {
                println!("{}", serde_json::to_string(&styles)?);
            } else {
                for r in &styles {
                    println!("{}", style_line(&s, r));
                }
            }
        }
        TextStyleAction::Set {
            package,
            style,
            name,
            based_on,
            props,
            unset,
        } => {
            for u in &unset {
                if u.trim().replace('-', "_") != "based_on" {
                    u.parse::<TextProp>().map_err(anyhow::Error::msg)?;
                }
            }
            let mut s = open_cli_session(&package)?;
            let p = props.props();
            let u = |field: &str| unset_field(&unset, field);
            let update = TextStyleUpdate {
                name,
                based_on: pick(based_on, u("based_on")),
                font: pick(p.font, u("font")),
                size_pt: pick(p.size_pt, u("size_pt")),
                weight: pick(p.weight, u("weight")),
                italic: pick(p.italic, u("italic")),
                tracking_pt: pick(p.tracking_pt, u("tracking_pt")),
                fill: pick(p.fill, u("fill")),
                leading_pt: pick(p.leading_pt, u("leading_pt")),
                align: pick(p.align, u("align")),
                space_before_pt: pick(p.space_before_pt, u("space_before_pt")),
                space_after_pt: pick(p.space_after_pt, u("space_after_pt")),
                indent_pt: pick(p.indent_pt, u("indent_pt")),
            };
            let changed = s
                .text_style_set(&style, update)
                .context("editing the text style")?;
            save_cli_session(&mut s, &package, events)?;
            if changed {
                let name = s
                    .text_style_list()
                    .into_iter()
                    .find(|r| {
                        r.style.id.to_string() == style.trim()
                            || r.style.name.eq_ignore_ascii_case(style.trim())
                    })
                    .map_or(style, |r| r.style.name);
                println!("edited text style “{name}”");
            } else {
                println!("unchanged");
            }
        }
        TextStyleAction::Remove {
            package,
            style,
            replacement,
            only_if_unused,
        } => {
            let mut s = open_cli_session(&package)?;
            match replacement {
                Some(to) => s.text_style_replace(&style, &to),
                None if only_if_unused => s.text_style_delete(&style, None),
                None => s.text_style_remove(&style),
            }
            .context("removing the text style")?;
            save_cli_session(&mut s, &package, events)?;
            println!("removed text style {style}");
        }
        TextStyleAction::Apply {
            package,
            art_id,
            style,
            keep_overrides,
            range,
        } => {
            let mut s = open_cli_session(&package)?;
            s.text_apply_style_with_overrides(&art_id, style.as_deref(), range, keep_overrides)
                .context("applying the text style")?;
            save_cli_session(&mut s, &package, events)?;
            println!("{}", text_line(&s.text_get(&art_id)?));
        }
        TextStyleAction::Range {
            package,
            art_id,
            range,
            props,
        } => {
            let mut s = open_cli_session(&package)?;
            s.text_set_range(&art_id, range, props.props())
                .context("setting the text's values")?;
            save_cli_session(&mut s, &package, events)?;
            println!("{}", text_line(&s.text_get(&art_id)?));
        }
        TextStyleAction::Reset {
            package,
            art_id,
            property,
            range,
        } => {
            let mut s = open_cli_session(&package)?;
            s.text_reset_override(&art_id, property, range)
                .context("resetting the override")?;
            save_cli_session(&mut s, &package, events)?;
            println!("{}", text_line(&s.text_get(&art_id)?));
        }
    }
    Ok(())
}
