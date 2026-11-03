//! `carto feature override set|get|remove|list` (#876): per-feature fill,
//! stroke, hidden and offset overrides of a vector layer, layer-wide or in
//! one map frame (`--frame <art-id>`), through `Session::feature_override_*`.
//! A key is the value of the layer's catalog feature key column (`NE_ID`
//! for Natural Earth) or, for a layer without one, its `rowid`; `carto sql`
//! finds it. Overrides apply after rule resolution; the source rows and
//! their geometry are never changed.
//!
//! `carto feature override conflicts|resolve` (#883) list the overrides a
//! `carto catalog refresh` held back (orphaned or ambiguous) and keep,
//! relink or reset one, as one undo step.

use std::path::PathBuf;

use anyhow::{Context, Result};
use carto_core::Color;
use carto_session::{
    FeatureOverride, FeatureOverrideConflictList, FeatureOverrideEdit, FeatureOverrideField,
    FeatureOverridePatch, FeatureOverrideReport, FeatureOverrideResolution,
    FeatureOverrideResolveEdit,
};
use clap::{ArgGroup, Args, Subcommand, ValueEnum};

use crate::{open_cli_session, save_cli_session};

#[derive(Subcommand, Debug)]
pub(crate) enum FeatureAction {
    /// Inspect or edit representation anchors in map or frame coordinates.
    Anchor {
        #[command(subcommand)]
        action: AnchorCommand,
    },
    /// One feature's representation overrides (#876).
    Override {
        #[command(subcommand)]
        action: OverrideAction,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum AnchorCommand {
    /// Return the feature and its source/drawn anchors or null for a miss.
    Inspect {
        package: PathBuf,
        #[arg(long)]
        request: String,
    },
    /// Apply one revision- and source-guarded anchor move or Reset to Source.
    Edit {
        package: PathBuf,
        #[arg(long)]
        request: String,
    },
}
fn anchors(action: AnchorCommand, events: bool) -> Result<()> {
    match action {
        AnchorCommand::Inspect { package, request } => {
            let s = open_cli_session(&package)?;
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &s.feature_anchor_inspect(serde_json::from_str(&request)?)?
                )?
            );
        }
        AnchorCommand::Edit { package, request } => {
            let mut s = open_cli_session(&package)?;
            let edited = s.feature_anchor_edit(serde_json::from_str(&request)?)?;
            if edited.changed {
                save_cli_session(&mut s, &package, events)?;
            }
            println!("{}", serde_json::to_string_pretty(&edited)?);
        }
    }
    Ok(())
}

/// The feature an override is for.
#[derive(Args, Debug)]
pub(crate) struct Target {
    package: PathBuf,
    /// Layer id, as printed by `carto layers`.
    layer: String,
    /// The feature's key: its value of the layer's feature key column (as
    /// `get` prints `key_column`), or its rowid when the layer has none.
    #[arg(long, allow_hyphen_values = true)]
    key: String,
    /// A map frame's artwork id: the override applies in that frame only,
    /// over the layer-wide one.
    #[arg(long)]
    frame: Option<String>,
}

/// A field `--clear` puts back to the rule's value.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClearField {
    Fill,
    Stroke,
    Hidden,
    Offset,
}

impl From<ClearField> for FeatureOverrideField {
    fn from(f: ClearField) -> Self {
        match f {
            ClearField::Fill => FeatureOverrideField::Fill,
            ClearField::Stroke => FeatureOverrideField::Stroke,
            ClearField::Hidden => FeatureOverrideField::Hidden,
            ClearField::Offset => FeatureOverrideField::OffsetPt,
        }
    }
}

#[derive(Subcommand, Debug)]
pub(crate) enum OverrideAction {
    /// Inspect, edit or reset the source-linked nodes of a single representation.
    Geometry {
        #[command(subcommand)]
        action: GeometryAction,
    },
    /// Set fields of one feature's override, as one undo step, and save
    /// the package. Fields not given keep their value. Prints
    /// `overrode <key> in <scope>: <fields>` (or `unchanged`), then any
    /// warning, such as a key that is a rowid.
    #[command(group(
        ArgGroup::new("change")
            .required(true)
            .multiple(true)
            .args(["fill", "stroke", "hidden", "shown", "offset", "clear"])
    ))]
    Set {
        #[command(flatten)]
        target: Target,
        /// The colour of its fills, hatches and marker fills: #rgb,
        /// #rrggbb or #rrggbbaa.
        #[arg(long, value_parser = parse_color)]
        fill: Option<Color>,
        /// The colour of its strokes and marker outlines.
        #[arg(long, value_parser = parse_color)]
        stroke: Option<Color>,
        /// Draw neither its symbol nor its label.
        #[arg(long, conflicts_with = "shown")]
        hidden: bool,
        /// Draw it again after --hidden.
        #[arg(long)]
        shown: bool,
        /// Move its symbol (not its label) by DX,DY points, x right and y
        /// down (e.g. --offset=4,-2).
        #[arg(long, value_parser = parse_offset, allow_hyphen_values = true)]
        offset: Option<[f64; 2]>,
        /// Put a field back to the rule's value (repeatable).
        #[arg(long, value_enum)]
        clear: Vec<ClearField>,
        /// Print the `FeatureOverrideEdit` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// One feature's effective fill, stroke, hidden and offset, each with
    /// its origin (frame, layer or rule), one per line, then its key
    /// column, rowid, rule and warnings.
    Get {
        #[command(flatten)]
        target: Target,
        /// Print the `FeatureOverrideReport` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Remove one feature's override in the scope, as one undo step, and
    /// save the package: it draws as its rule says again.
    Remove {
        #[command(flatten)]
        target: Target,
        /// Print the `FeatureOverrideEdit` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// A layer's stored overrides, one per line: `<scope> <key> <fields>`.
    List {
        package: PathBuf,
        /// Layer id, as printed by `carto layers`.
        layer: String,
        /// Print the `FeatureOverrideList` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// The overrides a source refresh held back (#883), one per line:
    /// `<scope> <key> <orphaned|ambiguous> from <release> <fields>`, with
    /// ` kept` once kept. They draw nothing until relinked.
    Conflicts {
        package: PathBuf,
        /// Layer id, as printed by `carto layers`.
        layer: String,
        /// Print the `FeatureOverrideConflictList` JSON instead.
        #[arg(long)]
        json: bool,
    },
    /// Resolve one held-back override as one undo step, and save the
    /// package: `keep` leaves it inactive and records the decision,
    /// `relink --to <key>` makes it the override of that feature in its
    /// scope, `reset` deletes it.
    Resolve {
        #[command(flatten)]
        target: Target,
        #[arg(value_enum)]
        action: ResolveAction,
        /// For relink: the key of the feature it applies to now.
        #[arg(long, allow_hyphen_values = true)]
        to: Option<String>,
        /// Print the `FeatureOverrideResolveEdit` JSON instead.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Debug)]
pub(crate) enum GeometryAction {
    /// Print source, effective and held paths, the CRS, hash and document revision as JSON.
    Get {
        #[command(flatten)]
        target: Target,
    },
    /// Apply a 2D GeoJSON path expressed in the source CRS.
    Set {
        #[command(flatten)]
        target: Target,
        #[command(flatten)]
        guard: GeometryGuard,
        #[arg(long)]
        path: String,
    },
    /// Remove the edited geometry alone (one undo step).
    Reset {
        #[command(flatten)]
        target: Target,
        #[command(flatten)]
        guard: GeometryGuard,
    },
}

#[derive(Args, Debug)]
pub(crate) struct GeometryGuard {
    /// The document_id returned by geometry get for this package.
    #[arg(long)]
    document_id: String,
    /// SHA-256 of the inspected source feature's WKB.
    #[arg(long)]
    base_hash: String,
    /// The revision returned by the same inspection.
    #[arg(long)]
    revision: u64,
}

fn geometry(action: GeometryAction, events: bool) -> Result<()> {
    let (target, guard, path) = match action {
        GeometryAction::Get { target } => {
            let s = open_cli_session(&target.package)?;
            let result =
                s.feature_geometry_get(&target.layer, &target.key, target.frame.as_deref())?;
            println!("{}", serde_json::to_string_pretty(&result)?);
            return Ok(());
        }
        GeometryAction::Set {
            target,
            guard,
            path,
        } => (
            target,
            guard,
            Some(serde_json::from_str(&path).context("decoding the source-CRS path")?),
        ),
        GeometryAction::Reset { target, guard } => (target, guard, None),
    };
    let mut s = open_cli_session(&target.package)?;
    let edit = carto_session::FeatureGeometryEdit {
        document_id: guard.document_id,
        revision: guard.revision,
        base_hash: guard.base_hash,
        path,
    };
    let result =
        s.feature_geometry_edit(&target.layer, &target.key, target.frame.as_deref(), edit)?;
    if result.changed {
        save_cli_session(&mut s, &target.package, events)?;
    }
    print_edit(&result, "edited geometry of", true)
}

/// What `resolve` does with a held-back override.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResolveAction {
    Keep,
    Relink,
    Reset,
}

fn parse_color(s: &str) -> Result<Color, String> {
    Color::from_hex(s).map_err(|e| e.to_string())
}

fn parse_offset(s: &str) -> Result<[f64; 2], String> {
    let parts: Vec<&str> = s.split(',').map(str::trim).collect();
    let [dx, dy] = parts.as_slice() else {
        return Err(format!("expected DX,DY in points, got “{s}”"));
    };
    let number = |v: &str| {
        v.parse::<f64>()
            .map_err(|_| format!("“{v}” is not a number"))
    };
    Ok([number(dx)?, number(dy)?])
}

/// `fill=#cc0000 stroke=#000000 hidden offset=4,-2`, or `none`.
fn fields(o: Option<&FeatureOverride>) -> String {
    let Some(o) = o else {
        return "none".into();
    };
    let mut out = Vec::new();
    if let Some(c) = o.fill {
        out.push(format!("fill={c}"));
    }
    if let Some(c) = o.stroke {
        out.push(format!("stroke={c}"));
    }
    if let Some(g) = &o.geometry {
        out.push(format!("{} nodes={}", g.path.kind(), g.path.vertex_count()));
    }
    if o.hidden {
        out.push("hidden".into());
    }
    if let Some([dx, dy]) = o.offset_pt {
        out.push(format!("offset={dx},{dy}"));
    }
    out.join(" ")
}

fn print_edit(edit: &FeatureOverrideEdit, verb: &str, json: bool) -> Result<()> {
    if json {
        println!("{}", serde_json::to_string_pretty(edit)?);
    } else if edit.changed {
        println!(
            "{verb} {} in {}: {}",
            edit.key,
            edit.scope,
            fields(edit.feature_override.as_ref())
        );
    } else {
        println!("unchanged {} in {}", edit.key, edit.scope);
    }
    for w in &edit.warnings {
        eprintln!("warning: {w}");
    }
    Ok(())
}

fn report_lines(r: &FeatureOverrideReport) -> Vec<String> {
    let origin = |o: carto_session::FeatureOverrideOrigin| {
        serde_json::to_value(o)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default()
    };
    let color = |c: Option<Color>| c.map_or_else(|| "none".to_string(), |c| c.to_string());
    let f = &r.fields;
    let [dx, dy] = f.offset_pt.value;
    vec![
        format!("fill {} ({})", color(f.fill.value), origin(f.fill.origin)),
        format!(
            "stroke {} ({})",
            color(f.stroke.value),
            origin(f.stroke.origin)
        ),
        format!("hidden {} ({})", f.hidden.value, origin(f.hidden.origin)),
        format!("offset_pt {dx},{dy} ({})", origin(f.offset_pt.origin)),
        format!(
            "key {} key_column {} scope {}",
            r.key,
            r.key_column.as_deref().unwrap_or("rowid"),
            r.scope
        ),
        format!(
            "rowid {} rule {} at 1:{}",
            r.rowid.map_or_else(|| "-".to_string(), |id| id.to_string()),
            r.rule.as_deref().unwrap_or("-"),
            r.scale_denominator.round()
        ),
    ]
}

/// `<scope> <key> <reason> from <release> <fields>[ kept]`, one per
/// held-back override.
pub(crate) fn conflict_lines(list: &FeatureOverrideConflictList) -> Vec<String> {
    list.conflicts
        .iter()
        .map(|c| {
            let reason = serde_json::to_value(c.reason)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            format!(
                "{} {} {reason} from {} {}{}",
                c.scope,
                c.key,
                c.from_release,
                fields(Some(&c.feature_override)),
                if c.kept { " kept" } else { "" }
            )
        })
        .collect()
}

/// What a resolve did, as one line.
pub(crate) fn resolve_line(edit: &FeatureOverrideResolveEdit) -> String {
    match (edit.changed, edit.relinked_to.as_deref()) {
        (false, _) => format!("unchanged {} in {} (already kept)", edit.key, edit.scope),
        (true, Some(to)) => format!(
            "relinked {} in {} to {to}: {}",
            edit.key,
            edit.scope,
            fields(edit.feature_override.as_ref())
        ),
        (true, None) if edit.action == "keep" => {
            format!("kept {} in {} (inactive)", edit.key, edit.scope)
        }
        (true, None) => format!("reset {} in {}", edit.key, edit.scope),
    }
}

/// `conflicts` and `resolve`: their lines, the package saved after a
/// resolve that changed it.
pub(crate) fn conflict_command_lines(action: OverrideAction, events: bool) -> Result<Vec<String>> {
    match action {
        OverrideAction::Conflicts {
            package,
            layer,
            json,
        } => {
            let s = open_cli_session(&package)?;
            let list = s
                .feature_override_conflicts(&layer)
                .context("reading the held-back feature overrides")?;
            if json {
                return Ok(vec![serde_json::to_string_pretty(&list)?]);
            }
            Ok(conflict_lines(&list))
        }
        OverrideAction::Resolve {
            target,
            action,
            to,
            json,
        } => {
            let resolution = match (action, to) {
                (ResolveAction::Relink, Some(to)) => FeatureOverrideResolution::Relink { to },
                (ResolveAction::Relink, None) => anyhow::bail!("relink needs --to <key>"),
                (_, Some(_)) => anyhow::bail!("only relink takes --to"),
                (ResolveAction::Keep, None) => FeatureOverrideResolution::Keep,
                (ResolveAction::Reset, None) => FeatureOverrideResolution::Reset,
            };
            let mut s = open_cli_session(&target.package)?;
            let edit = s
                .feature_override_resolve(
                    &target.layer,
                    &target.key,
                    target.frame.as_deref(),
                    resolution,
                )
                .context("resolving the held-back feature override")?;
            if edit.changed {
                save_cli_session(&mut s, &target.package, events)?;
            }
            for w in &edit.warnings {
                eprintln!("warning: {w}");
            }
            if json {
                return Ok(vec![serde_json::to_string_pretty(&edit)?]);
            }
            Ok(vec![resolve_line(&edit)])
        }
        _ => anyhow::bail!("not a conflicts or resolve command"),
    }
}

pub(crate) fn run(action: FeatureAction, events: bool) -> Result<()> {
    let action = match action {
        FeatureAction::Anchor { action } => return anchors(action, events),
        FeatureAction::Override { action } => action,
    };
    match action {
        OverrideAction::Geometry { action } => geometry(action, events),
        action @ (OverrideAction::Conflicts { .. } | OverrideAction::Resolve { .. }) => {
            for line in conflict_command_lines(action, events)? {
                println!("{line}");
            }
            Ok(())
        }
        OverrideAction::Set {
            target,
            fill,
            stroke,
            hidden,
            shown,
            offset,
            clear,
            json,
        } => {
            let mut s = open_cli_session(&target.package)?;
            let patch = FeatureOverridePatch {
                fill,
                stroke,
                hidden: (hidden || shown).then_some(hidden),
                offset_pt: offset,
                clear: clear.into_iter().map(Into::into).collect(),
            };
            let edit = s
                .feature_override_set(&target.layer, &target.key, target.frame.as_deref(), patch)
                .context("setting the feature override")?;
            if edit.changed {
                save_cli_session(&mut s, &target.package, events)?;
            }
            print_edit(&edit, "overrode", json)
        }
        OverrideAction::Get { target, json } => {
            let s = open_cli_session(&target.package)?;
            let report = s
                .feature_override_get(&target.layer, &target.key, target.frame.as_deref())
                .context("reading the feature override")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                for line in report_lines(&report) {
                    println!("{line}");
                }
            }
            for w in &report.warnings {
                eprintln!("warning: {w}");
            }
            Ok(())
        }
        OverrideAction::Remove { target, json } => {
            let mut s = open_cli_session(&target.package)?;
            let edit = s
                .feature_override_remove(&target.layer, &target.key, target.frame.as_deref())
                .context("removing the feature override")?;
            if edit.changed {
                save_cli_session(&mut s, &target.package, events)?;
            }
            print_edit(&edit, "removed the override of", json)
        }
        OverrideAction::List {
            package,
            layer,
            json,
        } => {
            let s = open_cli_session(&package)?;
            let list = s
                .feature_override_list(&layer)
                .context("reading the feature overrides")?;
            if json {
                println!("{}", serde_json::to_string_pretty(&list)?);
            } else {
                for e in &list.overrides {
                    println!(
                        "{} {} {}",
                        e.scope,
                        e.key,
                        fields(Some(&e.feature_override))
                    );
                }
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_and_colours_parse() {
        assert_eq!(parse_offset("4,-2.5"), Ok([4.0, -2.5]));
        assert!(parse_offset("4").is_err());
        assert!(parse_offset("a,1").is_err());
        assert_eq!(parse_color("#c00"), Ok(Color::rgb(0xcc, 0, 0)));
        assert!(parse_color("red").is_err());
        let o = FeatureOverride {
            fill: Some(Color::rgb(0xcc, 0, 0)),
            hidden: true,
            offset_pt: Some([4.0, -2.0]),
            ..FeatureOverride::default()
        };
        assert_eq!(fields(Some(&o)), "fill=#cc0000 hidden offset=4,-2");
        assert_eq!(fields(None), "none");
    }
}
