//! `carto art import-svg` (#907, #909) imports editable SVG artwork and assets
//! onto a package's page as one group, one undo step, through
//! `Session::import_svg`, and print the compatibility report: what was
//! imported as it draws, what was simplified or left out, and the
//! references outside the file, which are never read. `--dry-run` prints
//! the report (`Session::svg_import_preview`) and leaves the package as it
//! is; `--json` prints `SvgImportResult`, or `SvgImportReport` for a dry
//! run, exactly as `Engine.art_svg_import` and `art_svg_preview` and the
//! `art.svg.*` rows return them. The imported paths are edited with
//! `carto art set --svg-d` like any other.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use carto_session::{SvgImportReport, SvgImportSpec, SvgReportEntry, SvgStatus};
use clap::Args;

use crate::page::{parse_length_pair, resolve_page};
use crate::{open_cli_session, save_cli_session};

/// `carto art import-svg`'s arguments.
#[derive(Args, Debug)]
pub(crate) struct ImportSvg {
    pub package: PathBuf,
    /// The SVG file (at most 16 MiB, not SVGZ).
    pub file: PathBuf,
    /// A 1-based page number or a page id; optional with --dry-run.
    #[arg(long, required_unless_present = "dry_run")]
    pub page: Option<String>,
    /// Where the SVG's top-left corner goes, `x,y` from the trim box's
    /// top-left; `0,0` when omitted.
    #[arg(long, value_parser = parse_length_pair, allow_hyphen_values = true)]
    pub at: Option<[f64; 2]>,
    /// The group's name; the file's stem when omitted.
    #[arg(long)]
    pub name: Option<String>,
    /// Print the report only; the package is not changed.
    #[arg(long)]
    pub dry_run: bool,
    /// Print the `SvgImportResult` JSON (`SvgImportReport` with --dry-run)
    /// instead.
    #[arg(long)]
    pub json: bool,
}

fn status(s: SvgStatus) -> &'static str {
    match s {
        SvgStatus::Editable => "editable",
        SvgStatus::Partial => "partial",
        SvgStatus::Skipped => "skipped",
    }
}

/// One report line: `  <status> <code> <tag>[ #id][ line n]: <message>[ (#owner)]`.
fn entry_line(e: &SvgReportEntry) -> String {
    let mut line = format!("  {} {} <{}>", status(e.status), e.code, e.tag);
    if let Some(id) = &e.svg_id {
        line.push_str(&format!(" #{id}"));
    }
    if let Some(n) = e.line {
        line.push_str(&format!(" line {n}"));
    }
    line.push_str(": ");
    line.push_str(&e.message);
    if let Some(owner) = &e.owner {
        line.push_str(&format!(" ({owner})"));
    }
    line
}

/// The report as lines: a summary, then every entry and reference.
pub(crate) fn report_lines(r: &SvgImportReport) -> Vec<String> {
    let num = crate::page::mm;
    let mut lines = vec![format!(
        "“{}” {}×{} mm, {} art node(s), {} path node(s); {} imported, {} left out or simplified, \
         {} external reference(s) not read",
        r.file_name,
        num(r.size_pt[0]),
        num(r.size_pt[1]),
        r.art_nodes,
        r.path_nodes,
        r.supported.len(),
        r.unsupported.len(),
        r.external_refs.len()
    )];
    lines.extend(r.supported.iter().map(entry_line));
    lines.extend(r.unsupported.iter().map(entry_line));
    for x in &r.external_refs {
        let at = x.line.map_or(String::new(), |n| format!(" line {n}"));
        lines.push(format!(
            "  external <{}> {}{at}: {} (not read)",
            x.tag, x.attribute, x.href
        ));
    }
    lines
}

pub(crate) fn run(a: ImportSvg, events: bool) -> Result<()> {
    let file =
        std::path::absolute(&a.file).with_context(|| format!("resolving {}", a.file.display()))?;
    let mut s = open_cli_session(&a.package)?;
    let page = a.page.as_deref().map(|p| resolve_page(&s, p)).transpose()?;
    let path = file.to_string_lossy().into_owned();
    if a.dry_run {
        let report = s
            .svg_import_preview(&path)
            .with_context(|| format!("reading {}", file.display()))?;
        if a.json {
            println!("{}", serde_json::to_string(&report)?);
        } else {
            println!("would import {}", report_lines(&report).join("\n"));
        }
        return Ok(());
    }
    let Some(page) = page else {
        bail!("--page is required unless --dry-run is given");
    };
    let result = s
        .import_svg(
            &page,
            SvgImportSpec {
                path,
                at_pt: a.at,
                name: a.name,
                index: None,
            },
        )
        .with_context(|| format!("importing {}; the package is unchanged", file.display()))?;
    save_cli_session(&mut s, &a.package, events)?;
    if a.json {
        println!("{}", serde_json::to_string(&result)?);
    } else {
        println!(
            "imported {} {}",
            result.art_id,
            report_lines(&result.report).join("\n")
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_lines_name_status_code_element_and_owner() {
        let e = SvgReportEntry {
            tag: "text".into(),
            svg_id: Some("title".into()),
            line: Some(9),
            status: SvgStatus::Partial,
            code: "path_style".into(),
            message: "path text uses the first span's style".into(),
            owner: Some("#731".into()),
            converted_from: None,
        };
        assert_eq!(
            entry_line(&e),
            "  partial path_style <text> #title line 9: path text uses the first span's style (#731)"
        );
    }
}
