//! `carto color profile show|assign|convert` (#860): the document's colour
//! profiles, through `Session::color_profile_inspect`,
//! `color_profile_assign` and `color_profile_convert`.
//!
//! A profile is `asset:<name>.icc` (an ICC file added with `carto asset
//! add`), `builtin:srgb`, or here also the bare asset name `<name>.icc`.
//! `assign` keeps every value; `convert` rewrites the values read in the
//! working CMYK profile. `--preview` prints what either would do and saves
//! nothing; `--json` prints the engine's JSON exactly.

use std::path::PathBuf;

use anyhow::{Context, Result};
use carto_core::color::ColorValue;
use carto_core::color_profile::RenderingIntent;
use carto_session::{ProfileOperation, ProfileReport, ProfileRequest, ProfileState, ProfileStatus};
use clap::{Args, Subcommand};

use crate::{open_cli_session, save_cli_session};

#[derive(Subcommand, Debug)]
pub(crate) enum ProfileAction {
    /// The document's colour settings and whether each profile resolves:
    /// `rgb <ref> <state>`, `cmyk <ref> <state>` (or `cmyk none`), `intent
    /// <intent>`, the number of values read in the working CMYK profile,
    /// and one `asset [<space>] <ref> <state>` line per ICC asset.
    Show {
        package: PathBuf,
        /// Print the `ColorProfileInfo` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Assign the working CMYK profile, as one undo step: every value keeps
    /// its numbers, so CMYK displays (and will print) differently.
    Assign {
        package: PathBuf,
        #[command(flatten)]
        target: Target,
    },
    /// Convert to a CMYK profile, as one undo step: every value read in
    /// the working CMYK profile is rewritten so its colour stays the same,
    /// and the profile becomes the working one.
    Convert {
        package: PathBuf,
        #[command(flatten)]
        target: Target,
    },
}

#[derive(Args, Debug)]
pub(crate) struct Target {
    /// The CMYK profile: `asset:<name>.icc` or `<name>.icc` (an asset of
    /// the package); for assign also `none`.
    #[arg(long)]
    to: String,
    /// The rendering intent: perceptual, relative_colorimetric (the
    /// default), saturation or absolute_colorimetric; the document's when
    /// omitted.
    #[arg(long, value_parser = parse_intent)]
    intent: Option<RenderingIntent>,
    /// Print what it would do and change nothing.
    #[arg(long)]
    preview: bool,
    /// Print the `ProfileReport` JSON instead.
    #[arg(long)]
    json: bool,
}

fn parse_intent(text: &str) -> Result<RenderingIntent, String> {
    text.parse()
}

impl Target {
    /// The request, a bare `<name>.icc` read as `asset:<name>.icc`.
    fn request(&self) -> ProfileRequest {
        let to = self.to.trim();
        let lower = to.to_ascii_lowercase();
        let bare = !to.contains(':') && (lower.ends_with(".icc") || lower.ends_with(".icm"));
        ProfileRequest {
            to: if bare {
                format!("asset:{to}")
            } else {
                to.to_string()
            },
            intent: self.intent,
        }
    }
}

fn status_line(what: &str, s: &ProfileStatus) -> String {
    let state = match s.state {
        ProfileState::Ok => "ok".to_string(),
        _ => format!(
            "{}: {}",
            serde_json::to_value(s.state)
                .ok()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default(),
            s.message.as_deref().unwrap_or_default()
        ),
    };
    let mut line = format!("{what} {} {state}", s.profile);
    if let Some(d) = &s.description {
        line.push_str(&format!(" “{d}”"));
    }
    line
}

/// A value as `art list` writes it, a spot ink with its alternate, which
/// is what a profile reads.
fn value(v: &ColorValue) -> String {
    match v {
        ColorValue::Spot { alternate, .. } => format!("{v} alternate {alternate}"),
        _ => v.to_string(),
    }
}

fn print_report(r: &ProfileReport) {
    let profile =
        r.to.working_cmyk
            .as_ref()
            .map_or_else(|| "none".to_string(), ToString::to_string);
    let intent = r.to.intent.name();
    let head = match (r.operation, r.applied) {
        (ProfileOperation::Assign, true) => format!(
            "assigned {profile} ({intent}): {} value(s) keep their numbers",
            r.values.len()
        ),
        (ProfileOperation::Assign, false) => format!(
            "would assign {profile} ({intent}): {} value(s) would keep their numbers",
            r.values.len()
        ),
        (ProfileOperation::Convert, true) => format!(
            "converted to {profile} ({intent}): {} value(s) rewritten",
            r.values.len()
        ),
        (ProfileOperation::Convert, false) => format!(
            "would convert to {profile} ({intent}): {} value(s) would be rewritten",
            r.values.len()
        ),
    };
    println!("{head}, {} skipped", r.skipped.len());
    for v in &r.values {
        if v.before == v.after {
            println!("  {} “{}” {}", v.what, v.name, value(&v.before));
        } else {
            println!(
                "  {} “{}” {} → {}",
                v.what,
                v.name,
                value(&v.before),
                value(&v.after)
            );
        }
    }
    for s in &r.skipped {
        println!(
            "  skipped {} “{}” {}: {}",
            s.what,
            s.name,
            value(&s.value),
            s.reason
        );
    }
}

pub(crate) fn run(action: ProfileAction, events: bool) -> Result<()> {
    match action {
        ProfileAction::Show { package, json } => {
            let s = open_cli_session(&package)?;
            let info = s.color_profile_inspect();
            if json {
                println!("{}", serde_json::to_string(&info)?);
                return Ok(());
            }
            println!("{}", status_line("rgb", &info.working_rgb));
            match &info.working_cmyk {
                Some(cmyk) => println!("{}", status_line("cmyk", cmyk)),
                None => println!("cmyk none (CMYK is shown by the naive conversion)"),
            }
            println!("intent {}", info.color.intent.name());
            println!(
                "values {} read the working CMYK profile, {} name their own",
                info.working_cmyk_values, info.own_profile_values
            );
            for asset in &info.icc_assets {
                let what = match &asset.color_space {
                    Some(space) => format!("asset {space}"),
                    None => "asset".to_string(),
                };
                println!("{}", status_line(&what, asset));
            }
        }
        ProfileAction::Assign { package, target } => {
            let mut s = open_cli_session(&package)?;
            let report = s
                .color_profile_assign(target.request(), target.preview)
                .context("assigning the colour profile")?;
            finish(&mut s, &package, events, &target, &report)?;
        }
        ProfileAction::Convert { package, target } => {
            let mut s = open_cli_session(&package)?;
            let report = s
                .color_profile_convert(target.request(), target.preview)
                .context("converting to the colour profile")?;
            finish(&mut s, &package, events, &target, &report)?;
        }
    }
    Ok(())
}

/// Save what was applied, then print the report.
fn finish(
    s: &mut carto_session::Session,
    package: &std::path::Path,
    events: bool,
    target: &Target,
    report: &ProfileReport,
) -> Result<()> {
    if report.applied {
        save_cli_session(s, package, events)?;
    }
    if target.json {
        println!("{}", serde_json::to_string(report)?);
    } else {
        print_report(report);
    }
    Ok(())
}
