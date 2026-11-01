//! `carto fonts report|replace` and `carto art outline` (#862): which fonts
//! a package's text asks for and is set in, replacing a family, and turning
//! text into outlines, through `Session::font_report`, `replace_font` and
//! `outline_text`. `--json` prints the engine's JSON exactly
//! (`FontReport`, `FontReplacement`, `TextOutlines`, as the
//! `art.font_report.get`, `art.text.set_family` and `art.text_outline.add`
//! rows return them).

use std::path::PathBuf;

use anyhow::{Context, Result};
use carto_session::{FaceRole, FontReplaceSpec, FontStatus, FontUse};
use clap::Subcommand;

use crate::page::resolve_page;
use crate::{open_cli_session, save_cli_session};

#[derive(Subcommand, Debug)]
pub(crate) enum FontsAction {
    /// The fonts of the package's drawn text, worst first, one line each:
    /// `<status> “<family>” <weight>[ italic] in <n> text(s): set in “<face>” (<PostScript>)[, fallback “<face>” (<PostScript>) for “<characters>”…][; <n> missing glyph(s) “<characters>”][; not embeddable]`
    /// then `  <id>` per text node, the status being `substituted` (the
    /// family is not installed), `missing-glyphs` (characters no installed
    /// font has), `fallback` (characters the family lacks set in another
    /// installed face, not a substitution) or `ok`.
    Report {
        package: PathBuf,
        /// Print the `FontReport` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Set every unlocked text in one family in another, as one undo step.
    /// Prints `<n> text(s) set in “<to>” instead of “<from>”` (with
    /// --preview `would be`, changing nothing) and one line per text:
    /// `<id> “<name>” set in “<face>”[ (not installed: substituted)]`.
    Replace {
        package: PathBuf,
        /// The family to replace (case and surrounding spaces ignored).
        #[arg(long)]
        from: String,
        /// The family to set instead.
        #[arg(long)]
        to: String,
        /// Only one page's texts: a 1-based page number or a page id.
        #[arg(long)]
        page: Option<String>,
        /// Report what would change; change and save nothing.
        #[arg(long)]
        preview: bool,
        /// Print the `FontReplacement` JSON instead.
        #[arg(long)]
        json: bool,
    },
}

fn status_name(status: FontStatus) -> &'static str {
    match status {
        FontStatus::Substituted => "substituted",
        FontStatus::MissingGlyphs => "missing-glyphs",
        FontStatus::Fallback => "fallback",
        FontStatus::Ok => "ok",
    }
}

/// `carto fonts report`'s line for `font` (see [`FontsAction::Report`]).
fn report_line(font: &FontUse) -> String {
    let requested = &font.requested;
    let mut line = format!(
        "{} “{}” {}{} in {} text(s): ",
        status_name(font.status),
        requested.family,
        requested.weight,
        if requested.italic { " italic" } else { "" },
        font.objects.len() + font.truncated_objects
    );
    let faces: Vec<String> = (font.resolved.iter())
        .map(|f| {
            let what = match f.role {
                FaceRole::Requested | FaceRole::Substitute => "set in",
                FaceRole::Fallback => "fallback",
                FaceRole::LastResort => "last resort",
            };
            let chars = match f.role {
                FaceRole::Requested | FaceRole::Substitute => String::new(),
                FaceRole::Fallback | FaceRole::LastResort => format!(" for “{}”", f.characters),
            };
            format!("{what} “{}” ({}){chars}", f.family, f.postscript_name)
        })
        .collect();
    if faces.is_empty() {
        match &font.resolved_family {
            Some(family) => line.push_str(&format!("set in “{family}”")),
            None => line.push_str("no installed face"),
        }
    } else {
        line.push_str(&faces.join(", "));
    }
    if font.missing_glyphs > 0 {
        line.push_str(&format!(
            "; {} missing glyph(s) “{}”",
            font.missing_glyphs, font.missing_characters
        ));
    }
    if !font.embeddable {
        line.push_str("; not embeddable");
    }
    line
}

pub(crate) fn run(action: FontsAction, events: bool) -> Result<()> {
    match action {
        FontsAction::Report { package, json } => {
            let s = open_cli_session(&package)?;
            let report = s.font_report();
            if json {
                println!("{}", serde_json::to_string(&report)?);
                return Ok(());
            }
            if report.fonts.is_empty() {
                println!("no drawn text");
            }
            for font in &report.fonts {
                println!("{}", report_line(font));
                for id in &font.objects {
                    println!("  {id}");
                }
                if font.truncated_objects > 0 {
                    println!("  … {} more", font.truncated_objects);
                }
            }
            if report.truncated_fonts > 0 {
                println!("… {} more font(s)", report.truncated_fonts);
            }
        }
        FontsAction::Replace {
            package,
            from,
            to,
            page,
            preview,
            json,
        } => {
            let mut s = open_cli_session(&package)?;
            let page_id = page.map(|p| resolve_page(&s, &p)).transpose()?;
            let done = s
                .replace_font(&FontReplaceSpec {
                    from_family: from,
                    to_family: to,
                    page_id,
                    preview,
                })
                .context("replacing the font")?;
            if done.committed {
                save_cli_session(&mut s, &package, events)?;
            }
            if json {
                println!("{}", serde_json::to_string(&done)?);
                return Ok(());
            }
            let n = done.texts.len() + done.truncated_texts;
            let verb = if done.preview { "would be set" } else { "set" };
            println!(
                "{n} text(s) {verb} in “{}” instead of “{}”",
                done.to_family, done.from_family
            );
            for text in &done.texts {
                let face = text
                    .resolved_family
                    .as_deref()
                    .unwrap_or("no installed face");
                let note = if text.substituted {
                    " (not installed: substituted)"
                } else {
                    ""
                };
                println!("{} “{}” set in “{face}”{note}", text.art_id, text.name);
            }
            if done.truncated_texts > 0 {
                println!("… {} more text(s)", done.truncated_texts);
            }
            for id in &done.locked {
                println!("{id} locked, left as it is");
            }
            if done.truncated_locked > 0 {
                println!("… {} more locked text(s)", done.truncated_locked);
            }
        }
    }
    Ok(())
}

/// `carto art outline <package> <id>...`: prints
/// `outlined <text id> as <path id> (<n> subpaths, <m> nodes); the text is hidden`
/// per text, or the `TextOutlines` JSON with --json.
pub(crate) fn outline(
    package: PathBuf,
    art_ids: Vec<String>,
    json: bool,
    events: bool,
) -> Result<()> {
    let mut s = open_cli_session(&package)?;
    let ids: Vec<&str> = art_ids.iter().map(String::as_str).collect();
    let done = s.outline_text(&ids).context("outlining text")?;
    save_cli_session(&mut s, &package, events)?;
    if json {
        println!("{}", serde_json::to_string(&done)?);
        return Ok(());
    }
    for o in &done.outlined {
        println!(
            "outlined {} as {} ({} subpaths, {} nodes); the text is hidden",
            o.text_id, o.outline_id, o.subpath_count, o.node_count
        );
    }
    Ok(())
}
