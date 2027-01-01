//! `carto catalog compare <PACKAGE> <ID> <ID> [<ID>]` (#779): two or three
//! catalog datasets side by side for the package's map extent, a view
//! snapshot, a typed place, or #778's typed bounds, route corridor or
//! selected polygon, offline. One line per field, the entries'
//! values joined by ` | ` in the order given: `title`, `provider`,
//! `native resolution`, `requested`, `delivered`, `observed`, `release`,
//! `licence`, `credentials`, `in area`, `download`, `project disk`,
//! `requests`, `blockers`; then `area <w,s,e,n> EPSG:4326 lon_lat, frozen
//! at revision <n>` and `nothing was sent`. Exits 0 whether or not the
//! datasets can be acquired; saves nothing. `--json` prints the engine's
//! `Comparison` exactly, as `Engine.catalog_compare` and
//! `catalog.comparison.get` return it.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use carto_session::{
    Bbox, CompareRequest, Comparison, ComparisonEntry, CredentialRef, Estimates, Release, Session,
};

use crate::catalog::{AreaChoiceArgs, PlanArea, plan_choice_area};

/// The arguments of `carto catalog compare`.
#[derive(clap::Args, Debug, Clone)]
pub(crate) struct CompareArgs {
    package: PathBuf,
    /// Two or three `<provider>.<product>` ids, in column order.
    #[arg(num_args = 2..=3, required = true)]
    dataset_ids: Vec<String>,
    #[arg(long, value_enum, default_value_t = PlanArea::MapExtent)]
    area: PlanArea,
    /// The current view's extent in map CRS units, for --area current-view.
    #[arg(long, value_parser = crate::parse_extent, allow_hyphen_values = true)]
    view_extent: Option<Bbox>,
    /// The place's name, for --area place (the CLI never looks it up).
    #[arg(long)]
    place_name: Option<String>,
    /// The place's bounds in lon/lat degrees (EPSG:4326),
    /// west,south,east,north, for --area place.
    #[arg(long, value_parser = crate::parse_extent, allow_hyphen_values = true)]
    place_bounds: Option<Bbox>,
    /// --bounds, --line, --feature and --distance (#778). Every dataset
    /// keeps intersecting features whole: --area-rule clip is refused.
    #[command(flatten)]
    choice: Box<AreaChoiceArgs>,
    #[arg(long)]
    json: bool,
}

pub(crate) fn lines(
    args: CompareArgs,
    open: impl Fn(&Path) -> Result<Session>,
) -> Result<Vec<String>> {
    if args.choice.rule() != carto_session::AreaRule::Intersect {
        bail!(
            "catalog compare keeps intersecting features whole; plan one dataset with \
             --area-rule clip"
        );
    }
    let area = plan_choice_area(
        args.area,
        args.view_extent,
        (args.place_name, args.place_bounds),
        &args.choice,
    )?;
    let session = open(&args.package)?;
    let comparison = session
        .catalog_compare(CompareRequest {
            dataset_ids: args.dataset_ids,
            area,
        })
        .context("comparing datasets")?;
    if args.json {
        return Ok(vec![serde_json::to_string(&comparison)?]);
    }
    Ok(compare_lines(&comparison))
}

/// `value`, `value (reason)` or `unknown: reason`.
fn text<T: std::fmt::Display>(value: Option<T>, reason: Option<&str>, unit: &str) -> String {
    match (value, reason) {
        (Some(v), Some(reason)) => format!("{v}{unit} ({reason})"),
        (Some(v), None) => format!("{v}{unit}"),
        (None, reason) => format!("unknown: {}", reason.unwrap_or("not given")),
    }
}

fn release(r: &Release) -> String {
    if !r.pinned {
        return format!("none fixed ({})", r.id);
    }
    match &r.verified_on {
        Some(day) => format!("{} (pinned, verified {day})", r.id),
        None => format!("{} (pinned, not verified live)", r.id),
    }
}

fn licence(e: &ComparisonEntry) -> String {
    let status = e.licence_status.as_str();
    let named = match &e.licence_name {
        Some(name) => format!("{status}: {name}"),
        None => status.to_string(),
    };
    match &e.licence_checked_on {
        Some(day) => format!("{named} (checked {day})"),
        None => format!("{named} (not checked live)"),
    }
}

fn credentials(c: &CredentialRef) -> String {
    match c {
        CredentialRef::None => "none".into(),
        CredentialRef::Required { provider_profile } => {
            format!("required: a {provider_profile} connection profile")
        }
        CredentialRef::Profile { profile_id } => format!("profile {profile_id} · key hidden"),
    }
}

/// Tiles for a tiled family, else features.
fn in_area(e: &Estimates) -> String {
    match &e.tiles {
        Some(t) => text(t.value, t.reason.as_deref(), " tiles"),
        None => text(e.features.value, e.features.reason.as_deref(), " features"),
    }
}

fn blockers(e: &ComparisonEntry) -> String {
    if e.blockers.is_empty() {
        return "none".into();
    }
    e.blockers
        .iter()
        .map(|b| b.reason())
        .collect::<Vec<_>>()
        .join("; ")
}

/// The rows of a comparison, in the field order the module doc names.
pub(crate) fn compare_lines(c: &Comparison) -> Vec<String> {
    type Field = fn(&ComparisonEntry) -> String;
    let fields: [(&str, Field); 14] = [
        ("title", |e| e.title.clone()),
        ("provider", |e| e.provider_name.clone()),
        ("native resolution", |e| {
            let n = &e.native_resolution;
            text(n.value.as_deref(), n.reason.as_deref(), "")
        }),
        ("requested", |e| {
            e.requested_detail
                .clone()
                .unwrap_or_else(|| "unknown: the plan states none".into())
        }),
        ("delivered", |e| {
            text(
                e.delivery.value.as_deref(),
                e.delivery.reason.as_deref(),
                "",
            )
        }),
        ("observed", |e| {
            text(
                e.observed.value.as_deref(),
                e.observed.reason.as_deref(),
                "",
            )
        }),
        ("release", |e| release(&e.release)),
        ("licence", licence),
        ("credentials", |e| credentials(&e.credential)),
        ("in area", |e| in_area(&e.estimates)),
        ("download", |e| {
            let d = &e.estimates.download_bytes;
            text(d.value, d.reason.as_deref(), " bytes")
        }),
        ("project disk", |e| {
            let d = &e.estimates.disk_bytes;
            text(d.value, d.reason.as_deref(), " bytes")
        }),
        ("requests", |e| {
            let r = &e.estimates.requests;
            text(r.value, r.reason.as_deref(), "")
        }),
        ("blockers", blockers),
    ];
    let mut out: Vec<String> = fields
        .iter()
        .map(|(name, field)| {
            let values: Vec<String> = c.entries.iter().map(field).collect();
            format!("{name} {}", values.join(" | "))
        })
        .collect();
    if c.entries.iter().any(|e| e.boundary.is_some()) {
        for entry in &c.entries {
            if let Some(b) = &entry.boundary {
                out.push(format!(
                    "{}  {}  {}  build {}  ID {}  parent {}  credit {}",
                    entry.dataset_id,
                    b.source,
                    b.detail(),
                    b.build_date.as_deref().unwrap_or("unknown"),
                    b.identity,
                    b.parent,
                    b.credit.as_deref().unwrap_or("unverified")
                ));
            }
        }
    }
    let b = &c.area.bounds;
    out.push(format!(
        "area {:.6},{:.6},{:.6},{:.6} {} {}, frozen at revision {}",
        b.west, b.south, b.east, b.north, c.area.crs, c.area.axis_order, c.area.frozen_at_revision
    ));
    out.push("nothing was sent".into());
    out
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use crate::catalog::CatalogAction;
    use crate::{Cli, Command};

    fn run_lines(args: &[&str]) -> anyhow::Result<Vec<String>> {
        let mut command = vec!["carto", "catalog", "compare"];
        command.extend_from_slice(args);
        match Cli::try_parse_from(command)?.command {
            Command::Catalog {
                action: CatalogAction::Compare { args },
            } => super::lines(args, |p| crate::open_cli_session_in(p, None)),
            _ => panic!("expected carto catalog compare"),
        }
    }

    #[test]
    fn gbopen_cli_compares_build_dates_credit_and_refusal() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("m.bcarto");
        carto_session::Session::new("Compare")
            .save_package(&package)
            .unwrap();
        let request: carto_session::CompareRequest = serde_json::from_str(include_str!(
            "../../../../testdata/boundary-examples/usa-adm1.json"
        ))
        .unwrap();
        let mut args = vec![package.to_str().unwrap()];
        args.extend(request.dataset_ids.iter().map(String::as_str));
        let text = run_lines(&args).unwrap().join("\n");
        for word in [
            "2018",
            "2026-11-06",
            "Census Bureau",
            "shapeID",
            "geoBoundaries",
            "permission",
        ] {
            assert!(text.contains(word), "{word}");
        }
        args.push("--json");
        let json: serde_json::Value = serde_json::from_str(&run_lines(&args).unwrap()[0]).unwrap();
        assert_eq!(json["entries"][1]["boundary"]["geometry"], "simplified");
        assert_eq!(json["entries"][2]["acquirable"], false);
    }

    #[test]
    fn catalog_cli_compare_prints_side_by_side_rows() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("m.bcarto");
        carto_session::Session::new("Compare")
            .save_package(&package)
            .unwrap();
        let before = std::fs::read(package.join("project.json")).unwrap();
        let p = package.to_str().unwrap();
        let out = run_lines(&[p, "copernicus.glo-30", "aws.terrain-tiles"]).unwrap();
        let keys = [
            "title ",
            "provider ",
            "native resolution ",
            "requested ",
            "delivered ",
            "observed ",
            "release ",
            "licence ",
            "credentials ",
            "in area ",
            "download ",
            "project disk ",
            "requests ",
            "blockers ",
            "area ",
            "nothing was sent",
        ];
        assert_eq!(out.len(), keys.len(), "{out:#?}");
        for (line, key) in out.iter().zip(keys) {
            assert!(line.starts_with(key), "{line:?} is not {key:?}");
        }
        assert_eq!(out[0], "title Copernicus DEM GLO-30 | AWS Terrain Tiles");
        assert!(
            out[2].starts_with("native resolution 30 m | unknown: no single native resolution"),
            "{}",
            out[2]
        );
        assert!(
            out[3].starts_with("requested 30 m (1 arc-second) | z13 ·"),
            "{}",
            out[3]
        );
        assert!(out[4].matches("not resampled").count() == 2, "{}", out[4]);
        assert_eq!(
            out[5],
            "observed unknown: not in the bundled descriptor | unknown: not in the bundled descriptor"
        );
        assert!(
            out[6].starts_with("release 2021 (pinned, verified ")
                && out[6].ends_with(" | none fixed (unpinned)"),
            "{}",
            out[6]
        );
        assert_eq!(out[8], "credentials none | none");
        assert!(
            out[14].ends_with("EPSG:4326 lon_lat, frozen at revision 0"),
            "{}",
            out[14]
        );
        // Comparing saves nothing.
        assert_eq!(std::fs::read(package.join("project.json")).unwrap(), before);

        // --json is the engine's Comparison.
        let json = run_lines(&[p, "copernicus.glo-30", "aws.terrain-tiles", "--json"]).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json[0]).unwrap();
        assert_eq!(value["entries"].as_array().unwrap().len(), 2);

        // One id, or four, is refused by the parser; a repeated one by the engine.
        assert!(run_lines(&[p, "copernicus.glo-30"]).is_err());
        assert!(
            run_lines(&[
                p,
                "copernicus.glo-30",
                "aws.terrain-tiles",
                "usgs.3dep-1as",
                "overture.places"
            ])
            .is_err()
        );
        let twice = run_lines(&[p, "copernicus.glo-30", "copernicus.glo-30"]).unwrap_err();
        assert!(
            format!("{twice:#}").contains("already in the comparison"),
            "{twice:#}"
        );

        // #778's areas: typed bounds and a route corridor plan every entry
        // for the one area; the cutting rule is refused.
        let bounds = run_lines(&[
            p,
            "copernicus.glo-30",
            "aws.terrain-tiles",
            "--area",
            "typed-bounds",
            "--bounds",
            "7.52,46.10,7.62,46.22",
        ])
        .unwrap();
        assert!(
            bounds[14].starts_with("area 7.520000,46.100000,7.620000,46.220000 "),
            "{}",
            bounds[14]
        );
        let corridor = run_lines(&[
            p,
            "copernicus.glo-30",
            "aws.terrain-tiles",
            "--area",
            "route-corridor",
            "--line",
            "7.55,46.12;7.60,46.20",
            "--distance",
            "1000",
        ])
        .unwrap();
        assert_eq!(corridor.len(), keys.len(), "{corridor:#?}");
        let clip = run_lines(&[
            p,
            "copernicus.glo-30",
            "aws.terrain-tiles",
            "--area-rule",
            "clip",
        ])
        .unwrap_err();
        assert!(format!("{clip:#}").contains("--area-rule clip"), "{clip:#}");
        assert!(
            run_lines(&[
                p,
                "copernicus.glo-30",
                "aws.terrain-tiles",
                "--bounds",
                "7.52,46.10,7.62,46.22",
            ])
            .is_err()
        );
    }
}
