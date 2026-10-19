//! `carto catalog search|describe|plan` (#51, ADR 0014): the data catalog
//! over the descriptors bundled with the engine. Every command is an offline
//! inspection: nothing is sent, nothing is saved, and `plan` exits 0 whether
//! or not the plan can be acquired. `--json` prints the engine's JSON
//! exactly, as `Engine.catalog_*` and the `catalog.*` capability rows return
//! it (CAT-07).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use carto_session::{
    AcquisitionPlan, AreaKind, Bbox, CatalogSearchPage, CatalogSearchRequest, DatasetDescriptor,
    Licence, PlanRequest, Release, Session,
};
use clap::{Subcommand, ValueEnum};

#[derive(Subcommand, Debug)]
pub(crate) enum CatalogAction {
    /// Search the bundled descriptors, offline. One hit per line:
    /// `<dataset_id>  <title>  <provider>  <geometry>  licence <status[: name]>
    /// features <n|unknown>  matched <field:term,...>`, then
    /// `descriptors cached <date>`. No words lists every dataset.
    Search {
        words: Vec<String>,
        /// A package whose map extent estimates are for (with --area).
        #[arg(long)]
        package: Option<PathBuf>,
        /// The area estimates are for; needs --package. Without it every
        /// estimate is unknown ("no area").
        #[arg(long, value_enum, requires = "package")]
        area: Option<SearchArea>,
        /// Hits to print, 1 to 50.
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u32).range(1..=50))]
        limit: u32,
        #[arg(long)]
        json: bool,
    },
    /// One bundled descriptor: provider, release, licence, columns, sample
    /// rows, elevation facts and what acquiring it would send where.
    Describe {
        dataset_id: String,
        #[arg(long)]
        json: bool,
    },
    /// The acquisition plan for a dataset and the package's map extent or a
    /// view snapshot, without acquiring: source, release, area (lon/lat and
    /// the map CRS), destination, what is sent, credentials, estimates,
    /// licence, attribution, stages and whether it can be acquired. Saves
    /// nothing; exits 0 either way.
    Plan {
        package: PathBuf,
        dataset_id: String,
        #[arg(long, value_enum, default_value_t = PlanArea::MapExtent)]
        area: PlanArea,
        /// The current view's extent in map CRS units, for
        /// --area current-view.
        #[arg(long, value_parser = crate::parse_extent, allow_hyphen_values = true)]
        view_extent: Option<Bbox>,
        /// Keep the whole delivered data instead of clipping to the area.
        #[arg(long)]
        no_clip: bool,
        /// The new layer's name; default the dataset's title.
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SearchArea {
    MapExtent,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PlanArea {
    MapExtent,
    CurrentView,
}

pub(crate) fn run(action: CatalogAction) -> Result<()> {
    for line in lines(action, crate::open_cli_session)? {
        println!("{line}");
    }
    Ok(())
}

/// What `run` prints, with packages opened by `open`.
pub(crate) fn lines(
    action: CatalogAction,
    open: impl Fn(&Path) -> Result<Session>,
) -> Result<Vec<String>> {
    match action {
        CatalogAction::Search {
            words,
            package,
            area,
            limit,
            json,
        } => {
            let session = match &package {
                Some(p) => open(p)?,
                None => Session::new("Catalog"),
            };
            let page = session
                .catalog_search(CatalogSearchRequest {
                    text: words.join(" "),
                    area: area.map(|SearchArea::MapExtent| AreaKind::MapExtent),
                    limit,
                    offset: 0,
                })
                .context("searching the catalog")?;
            if json {
                return Ok(vec![serde_json::to_string(&page)?]);
            }
            Ok(search_lines(&page))
        }
        CatalogAction::Describe { dataset_id, json } => {
            let descriptor = Session::new("Catalog")
                .catalog_describe(&dataset_id)
                .context("describing a catalog dataset")?;
            if json {
                return Ok(vec![serde_json::to_string(&descriptor)?]);
            }
            Ok(describe_lines(&descriptor))
        }
        CatalogAction::Plan {
            package,
            dataset_id,
            area,
            view_extent,
            no_clip,
            name,
            json,
        } => {
            let area = match (area, view_extent) {
                (PlanArea::CurrentView, Some(extent)) => AreaKind::CurrentView { extent },
                (PlanArea::CurrentView, None) => {
                    bail!("--area current-view needs --view-extent minx,miny,maxx,maxy")
                }
                (PlanArea::MapExtent, Some(_)) => {
                    bail!("--view-extent is only read with --area current-view")
                }
                (PlanArea::MapExtent, None) => AreaKind::MapExtent,
            };
            let session = open(&package)?;
            let plan = session
                .catalog_plan(PlanRequest {
                    dataset_id,
                    area,
                    clip: !no_clip,
                    layer_name: name,
                    credential: Default::default(),
                })
                .context("planning an acquisition")?;
            if json {
                return Ok(vec![serde_json::to_string(&plan)?]);
            }
            Ok(plan_lines(&plan))
        }
    }
}

/// A known estimate (`12`, `4096 bytes`) with its qualifier when it has
/// one (`4096 bytes (the whole pinned file, measured)`), or
/// `unknown: <reason>`.
fn estimate(value: Option<u64>, reason: Option<&str>, unit: &str) -> String {
    match (value, reason) {
        (Some(n), Some(reason)) => format!("{n}{unit} ({reason})"),
        (Some(n), None) => format!("{n}{unit}"),
        (None, reason) => format!("unknown: {}", reason.unwrap_or("not given")),
    }
}

/// `2025-01-22.0 (pinned, not verified live)`: whether a live check has
/// confirmed the release.
fn release_text(r: &Release) -> String {
    let pinned = if r.pinned { "pinned" } else { "not pinned" };
    match &r.verified_on {
        Some(day) => format!("{} ({pinned}, verified {day})", r.id),
        None => format!("{} ({pinned}, not verified live)", r.id),
    }
}

/// `known: ODbL-1.0 (not checked live)`: whether the terms were checked
/// against the provider's live text.
fn licence_checked_text(l: &Licence) -> String {
    let text = licence_text(l.status, l.name.as_deref());
    match &l.checked_on {
        Some(day) => format!("{text} (checked {day})"),
        None => format!("{text} (not checked live)"),
    }
}

fn licence_text(status: carto_session::LicenceStatus, name: Option<&str>) -> String {
    match name {
        Some(name) => format!("{}: {name}", status.as_str()),
        None => status.as_str().to_string(),
    }
}

fn search_lines(page: &CatalogSearchPage) -> Vec<String> {
    let mut out: Vec<String> = page
        .hits
        .iter()
        .map(|h| {
            let features = match h.estimates.features.value {
                Some(n) => n.to_string(),
                None => "unknown".into(),
            };
            let matched: Vec<String> = h
                .matched
                .iter()
                .map(|m| format!("{}:{}", m.field, m.term))
                .collect();
            format!(
                "{}  {}  {}  {}  licence {}  features {}  matched {}",
                h.dataset_id,
                h.title,
                h.provider_name,
                h.geometry.word(),
                licence_text(h.licence_status, h.licence_name.as_deref()),
                features,
                if matched.is_empty() {
                    "-".to_string()
                } else {
                    matched.join(",")
                }
            )
        })
        .collect();
    if page.hits.is_empty() {
        out.push("no matching datasets".into());
    }
    out.push(format!("descriptors cached {}", page.cached_on));
    out
}

fn describe_lines(d: &DatasetDescriptor) -> Vec<String> {
    let mut out = vec![
        format!("{}  {}", d.id, d.title),
        format!("provider {}", d.provider_name),
        format!("summary {}", d.summary),
        format!("geometry {}", d.geometry.word()),
        format!("release {}", release_text(&d.release)),
        format!("detail {}", d.detail.as_deref().unwrap_or("unknown")),
        format!("licence {}", licence_checked_text(&d.licence)),
        format!(
            "attribution {}",
            d.licence.attribution.as_deref().unwrap_or("none given")
        ),
        format!("source {}", d.source_location),
        format!("destination {}", d.network.destination_host),
        format!("sends {}", d.network.sends),
    ];
    if let Some(e) = &d.elevation {
        out.push(format!(
            "elevation {:?} {} {}",
            e.surface, e.vertical_unit, e.vertical_reference
        ));
    }
    for c in &d.columns {
        out.push(format!("column {} {}", c.name, c.data_type));
    }
    out.push(format!("estimates {}", d.estimate_basis));
    out
}

fn plan_lines(p: &AcquisitionPlan) -> Vec<String> {
    let b = &p.area.bounds;
    let e = &p.estimates;
    let credentials = match &p.credential {
        carto_session::CredentialRef::None => "none".to_string(),
        carto_session::CredentialRef::Required { provider_profile } => {
            format!("required: a {provider_profile} connection profile")
        }
        carto_session::CredentialRef::Profile { profile_id } => format!("profile {profile_id}"),
    };
    let stages: Vec<&str> = p.stages.iter().map(|s| s.as_str()).collect();
    let mut out = vec![
        format!("source {} ({})", p.title, p.dataset_id),
        format!("release {}", release_text(&p.release)),
        format!(
            "area {} {:.6},{:.6},{:.6},{:.6} {} {}, read in {} at revision {}",
            p.area.kind.name(),
            b.west,
            b.south,
            b.east,
            b.north,
            p.area.crs,
            p.area.axis_order,
            p.area.source_crs,
            p.area.frozen_at_revision
        ),
        format!(
            "destination {}{}",
            p.destination.destination_host,
            if p.destination.can_reveal_area {
                " (requests can reveal the area)"
            } else {
                ""
            }
        ),
        format!("sends {}", p.destination.sends),
        format!("credentials {credentials}"),
        format!(
            "features {}",
            estimate(e.features.value, e.features.reason.as_deref(), "")
        ),
        format!(
            "requests {}",
            estimate(e.requests.value, e.requests.reason.as_deref(), "")
        ),
        format!(
            "download {}",
            estimate(
                e.download_bytes.value,
                e.download_bytes.reason.as_deref(),
                " bytes"
            )
        ),
        format!(
            "project disk {}",
            estimate(e.disk_bytes.value, e.disk_bytes.reason.as_deref(), " bytes")
        ),
        format!("licence {}", licence_checked_text(&p.licence)),
        format!(
            "attribution {}",
            p.attribution.as_deref().unwrap_or("none given")
        ),
        format!("stages {}", stages.join(", ")),
    ];
    // No blockers is not an acquisition: running a plan is #336's job,
    // which this build does not have.
    out.push(if p.acquirable {
        "acquirable yes: no blockers; running it needs the acquisition job (#336), not in this \
         build"
            .into()
    } else {
        let reasons: Vec<String> = p.blockers.iter().map(|b| b.reason()).collect();
        format!("acquirable no: {}", reasons.join("; "))
    });
    out
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use serde_json::json;

    use super::*;
    use crate::{Cli, Command};

    fn action(args: &[&str]) -> CatalogAction {
        let mut command = vec!["carto", "catalog"];
        command.extend_from_slice(args);
        match Cli::try_parse_from(command).unwrap().command {
            Command::Catalog { action } => action,
            _ => panic!("expected carto catalog"),
        }
    }

    fn run_lines(args: &[&str]) -> Vec<String> {
        lines(action(args), |p| crate::open_cli_session_in(p, None)).unwrap()
    }

    #[test]
    fn catalog_cli_parses_and_prints_plan_fields() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("m.bcarto");
        Session::new("Catalog").save_package(&package).unwrap();
        let before = std::fs::read(package.join("project.json")).unwrap();
        let p = package.to_str().unwrap();

        // Search: the Overture Buildings line carries licence and estimate.
        let out = run_lines(&["search", "buildings"]);
        assert!(
            out[0].starts_with("overture.buildings  Buildings  Overture Maps Foundation  polygons  licence known: ODbL-1.0  features unknown  matched "),
            "{out:?}"
        );
        assert!(out[0].contains("title:buildings"));
        assert!(out.last().unwrap().starts_with("descriptors cached "));
        let with_area = run_lines(&[
            "search",
            "countries",
            "--package",
            p,
            "--area",
            "map-extent",
        ]);
        assert!(with_area[0].starts_with("natural-earth."), "{with_area:?}");
        assert!(
            Cli::try_parse_from(["carto", "catalog", "search", "x", "--area", "map-extent"])
                .is_err()
        );

        // Plan: every field, one per line, and the verdict last.
        let out = run_lines(&["plan", p, "overture.buildings"]);
        let keys = [
            "source ",
            "release ",
            "area ",
            "destination ",
            "sends ",
            "credentials ",
            "features ",
            "requests ",
            "download ",
            "project disk ",
            "licence ",
            "attribution ",
            "stages ",
            "acquirable ",
        ];
        assert_eq!(out.len(), keys.len(), "{out:?}");
        for (line, key) in out.iter().zip(keys) {
            assert!(line.starts_with(key), "{line:?} is not {key:?}");
        }
        assert!(
            out[2].contains("EPSG:4326 lon_lat, read in EPSG:3857 at revision 0"),
            "{}",
            out[2]
        );
        assert_eq!(out[5], "credentials none");
        assert!(out[6].starts_with("features unknown: Overture publishes no per-area counts"));
        assert!(out[9].starts_with("project disk unknown: "));
        assert!(
            out[1].starts_with("release 2025-01-22.0 (pinned, not verified live)"),
            "{}",
            out[1]
        );
        assert_eq!(out[10], "licence known: ODbL-1.0 (not checked live)");
        assert!(
            out.last()
                .unwrap()
                .starts_with("acquirable yes: no blockers; running it needs"),
            "{out:?}"
        );
        // A known estimate keeps its qualifier.
        let ne = run_lines(&["plan", p, "natural-earth.ne_110m_admin_0_countries"]);
        assert!(
            ne[8].starts_with("download ")
                && ne[8].ends_with(
                    " bytes (the whole pinned file, measured; downloaded whatever the area)"
                ),
            "{}",
            ne[8]
        );
        let land = run_lines(&["plan", p, "overture.land_cover"]);
        assert!(
            land.last()
                .unwrap()
                .starts_with("acquirable no: licence to check"),
            "{land:?}"
        );

        // --json is the engine's JSON, byte for byte the invoke result (CAT-07).
        let view = "-1000000,-1000000,1000000,1000000";
        let json_out = run_lines(&[
            "plan",
            p,
            "copernicus.glo-30",
            "--area",
            "current-view",
            "--view-extent",
            view,
            "--no-clip",
            "--name",
            "DEM",
            "--json",
        ]);
        let mut s = crate::open_cli_session_in(&package, None).unwrap();
        let outcome = s.invoke(carto_session::InvokeRequest::new(
            "catalog.acquisition.preview",
            json!({"dataset_id":"copernicus.glo-30","area":"current_view",
                   "view_extent":{"min_x":-1e6,"min_y":-1e6,"max_x":1e6,"max_y":1e6},
                   "clip":false,"layer_name":"DEM"}),
        ));
        let carto_session::Outcome::Success { result, .. } = outcome else {
            panic!("{}", outcome.to_json());
        };
        assert_eq!(json_out, [serde_json::to_string(&result).unwrap()]);
        assert!(
            lines(
                action(&["plan", p, "overture.places", "--area", "current-view"]),
                |p| { crate::open_cli_session_in(p, None) }
            )
            .is_err()
        );
        assert!(
            lines(action(&["plan", p, "nope.none"]), |p| {
                crate::open_cli_session_in(p, None)
            })
            .is_err()
        );

        // Describe.
        let out = run_lines(&["describe", "copernicus.glo-30"]);
        assert!(
            out.iter().any(|l| l == "elevation Dsm metres EGM2008"),
            "{out:?}"
        );
        let json_out = run_lines(&["describe", "copernicus.glo-30", "--json"]);
        let d: DatasetDescriptor = serde_json::from_str(&json_out[0]).unwrap();
        assert_eq!(d.id, "copernicus.glo-30");

        // Nothing was written to the package.
        assert_eq!(std::fs::read(package.join("project.json")).unwrap(), before);
    }
}
