//! `carto catalog 3dep query|add|cell` (#354): find USGS 3DEP elevation
//! products for a package's area in The National Map, and add the selection
//! as one terrain layer.
//!
//! `query` sends a products search and any required 1 m metadata checks
//! and prints `search <dataset> <tnm dataset> bbox <w,s,e,n> total <n>`,
//! one `candidate <sourceId> <publicationDate|undated> <bytes|unknown>
//! <selected|superseded by <id>|listed> <cell> <title>` per product, one
//! `excluded <sourceId|-> <title>: <reason>` per product not offered, one
//! `conflict <code> <blocking|warning> <accepted|not accepted>: <reason>`
//! per conflict and `selection <release id> <n> files` (or `selection none:
//! <why>`). `add` searches in the same process, then plans and runs the
//! acquisition job like `carto catalog add` and saves the package once, only
//! when the layer was added. The pinned benchmark `usgs.3dep-1as-tetons`
//! is added without a search. `--json` prints the engine's JSON exactly.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use carto_session::{
    AreaKind, Bbox, CredentialRef, ElevationProductQuery, ElevationProductSearch, PlanRequest,
    Session,
};
use clap::{Subcommand, ValueEnum};

/// The area of `--area` with `--place-bounds`.
#[derive(clap::Args, Debug, Clone)]
pub(crate) struct ThreeDepArgs {
    package: PathBuf,
    /// usgs.3dep-1as, usgs.3dep-13as, usgs.3dep-1m, usgs.3dep-s1m, or (add only) the
    /// pinned usgs.3dep-1as-tetons.
    #[arg(long)]
    dataset: String,
    #[arg(long, value_enum, default_value_t = ThreeDepArea::MapExtent)]
    area: ThreeDepArea,
    /// The area's bounds in lon/lat degrees (EPSG:4326),
    /// west,south,east,north, for --area place.
    #[arg(long, value_parser = crate::parse_extent, allow_hyphen_values = true)]
    place_bounds: Option<Bbox>,
    /// A blocking conflict to accept: metadata_missing or
    /// vertical_reference_outside_conus; repeatable.
    #[arg(long = "accept")]
    accept: Vec<String>,
    /// Select a 1 m survey by its exact project ID from query.
    #[arg(long)]
    project_id: Option<String>,
    /// The survey's NAD83 UTM zone, required for multi-zone projects.
    #[arg(long, requires = "project_id")]
    utm_zone: Option<u8>,
    #[arg(long)]
    json: bool,
    /// Search The National Map at `<url>/api/v1/products` and read files
    /// from `<url>`; for testing on loopback.
    #[arg(long, hide = true)]
    tnm_base_url: Option<String>,
}

#[derive(Subcommand, Debug)]
pub(crate) enum ThreeDepAction {
    /// Search The National Map for the dataset's products over the
    /// package's area and print what it found and selected. Sends the
    /// search; saves nothing.
    Query {
        #[command(flatten)]
        args: ThreeDepArgs,
    },
    /// Read a saved S1M cell's source evidence offline. Supply the integral
    /// west and south cell edges in EPSG:6350 metres. Returns the exact
    /// centre, production version and any known source attributes as JSON.
    Cell {
        package: PathBuf,
        layer_id: String,
        #[arg(allow_negative_numbers = true)]
        easting: i32,
        northing: i32,
    },
    /// Search, then add the selection to the package as one terrain layer
    /// and save it once. Prints the search, the plan, `job <id>`, one
    /// `stage` line per stage and `added <layer_id>`.
    Add {
        #[command(flatten)]
        args: ThreeDepArgs,
        /// The new layer's name; default the dataset's title.
        #[arg(long)]
        name: Option<String>,
        /// Recheck this exact survey, area and paused job before reusing verified ranges.
        #[arg(long, conflicts_with = "restart")]
        resume: Option<String>,
        /// Discard this matching paused attempt and start with a fresh budget.
        #[arg(long)]
        restart: Option<String>,
    },
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ThreeDepArea {
    MapExtent,
    /// Typed lon/lat bounds (--place-bounds), recorded as the place
    /// "Typed bounds" from the provider `manual`.
    Place,
}

type Sink = Arc<dyn Fn(String) + Send + Sync>;

fn area(args: &ThreeDepArgs) -> Result<AreaKind> {
    Ok(match (args.area, args.place_bounds) {
        (ThreeDepArea::MapExtent, None) => AreaKind::MapExtent,
        (ThreeDepArea::MapExtent, Some(_)) => {
            bail!("--place-bounds is only read with --area place")
        }
        (ThreeDepArea::Place, Some(bounds)) => AreaKind::Place {
            name: "Typed bounds".into(),
            provider: "manual".into(),
            bounds: carto_session::GeographicBounds::from_bbox(bounds),
        },
        (ThreeDepArea::Place, None) => bail!("--area place needs --place-bounds w,s,e,n"),
    })
}

fn open_with(args: &ThreeDepArgs, open: &impl Fn(&Path) -> Result<Session>) -> Result<Session> {
    let mut session = open(&args.package)?;
    if let Some(url) = &args.tnm_base_url {
        session
            .set_catalog_usgs_base_url(Some(url))
            .context("rebasing The National Map")?;
    }
    Ok(session)
}

fn query(session: &mut Session, args: &ThreeDepArgs) -> Result<ElevationProductSearch> {
    session
        .catalog_query_elevation_products(ElevationProductQuery {
            dataset_id: args.dataset.clone(),
            area: area(args)?,
            accept: args.accept.clone(),
            project_id: args.project_id.clone(),
            utm_zone: args.utm_zone,
        })
        .context("searching The National Map")
}

/// What `query` prints.
pub(crate) fn search_lines(s: &ElevationProductSearch) -> Vec<String> {
    let b = &s.area.bounds;
    let mut out = vec![format!(
        "search {} “{}” bbox {},{},{},{} total {}",
        s.dataset_id, s.tnm_dataset, b.west, b.south, b.east, b.north, s.total
    )];
    for c in &s.candidates {
        let state = if c.selected {
            "selected".to_string()
        } else if let Some(by) = &c.superseded_by {
            format!("superseded by {by}")
        } else {
            "listed".to_string()
        };
        out.push(format!(
            "candidate {} {} {} {state} {} {}",
            c.source_id,
            c.publication_date.as_deref().unwrap_or("undated"),
            c.size_bytes
                .map_or_else(|| "unknown".to_string(), |n| format!("{n} bytes")),
            c.cell.as_deref().unwrap_or("-"),
            c.title
        ));
    }
    out.extend(s.seamless_evidence.iter().cloned());
    for survey in &s.surveys {
        out.push(format!(
            "survey --project-id {} --utm-zone {} {} {} {} {} to {}. {} {}",
            survey.project_id,
            survey.utm_zone,
            survey.horizontal_crs,
            survey.vertical_reference,
            survey.vertical_unit,
            survey.acquired_from,
            survey.acquired_through,
            survey.overlap_priority,
            survey
                .blocker
                .as_deref()
                .unwrap_or("Add checks actual pixel coverage.")
        ));
    }
    if let Some(other) = &s.coarser_alternative {
        out.push(format!(
            "coarser alternative --dataset {other} (separate search)"
        ));
    }
    for x in &s.excluded {
        out.push(format!(
            "excluded {} {}: {}",
            x.source_id.as_deref().unwrap_or("-"),
            x.title,
            x.reason
        ));
    }
    for c in &s.conflicts {
        out.push(format!(
            "conflict {} {} {}: {}",
            c.code,
            if c.blocking { "blocking" } else { "warning" },
            if c.accepted {
                "accepted"
            } else {
                "not accepted"
            },
            c.reason
        ));
    }
    out.push(match &s.selection {
        Some(sel) => format!(
            "selection {} {} files{}",
            sel.release.id,
            sel.assets.len(),
            if s.stored { "" } else { " (not stored)" }
        ),
        None if s.dataset_id == carto_catalog::SEAMLESS_1M => {
            "selection none: no verified S1M coverage for this area".into()
        }
        None if s.coarser_alternative.is_some() => {
            "selection none: choose a verified survey with --project-id and --utm-zone".into()
        }
        None if s.conflicts.iter().any(|c| c.blocking && !c.accepted) => {
            "selection none: a blocking conflict is not accepted".into()
        }
        None if s.candidates.is_empty() => "selection none: nothing covers the area".into(),
        None => "selection none: this product is listed only".into(),
    });
    out
}

/// Run `action`, sending each line to `sink`; packages opened by `open`.
pub(crate) fn run(
    action: ThreeDepAction,
    open: impl Fn(&Path) -> Result<Session>,
    events: bool,
    sink: Sink,
) -> Result<()> {
    match action {
        ThreeDepAction::Cell {
            package,
            layer_id,
            easting,
            northing,
        } => {
            let source = open(&package)?
                .layer_source(&layer_id)?
                .filter(|s| s.snapshot.dataset_id == carto_catalog::SEAMLESS_1M)
                .context("choose a USGS Seamless 1 m layer")?;
            let cell = source
                .snapshot
                .resolved_assets
                .iter()
                .find_map(|a| a.item.as_ref()?.seamless.as_ref()?.cell(easting, northing))
                .context("outside the saved S1M footprint window")?;
            sink(serde_json::to_string(&cell)?);
            Ok(())
        }
        ThreeDepAction::Query { args } => {
            let mut session = open_with(&args, &open)?;
            let found = query(&mut session, &args)?;
            if args.json {
                sink(serde_json::to_string(&found)?);
            } else {
                search_lines(&found).into_iter().for_each(|l| sink(l));
            }
            Ok(())
        }
        ThreeDepAction::Add {
            args,
            name,
            resume,
            restart,
        } => {
            let mut session = open_with(&args, &open)?;
            let pinned = session
                .catalog_describe(&args.dataset)
                .is_ok_and(|d| !d.pinned_assets.is_empty() && d.release.pinned);
            if !pinned {
                let found = query(&mut session, &args)?;
                if !args.json {
                    search_lines(&found).into_iter().for_each(|l| sink(l));
                }
                if !found.stored {
                    bail!("nothing to add: no selection was stored");
                }
            }
            let plan = session
                .catalog_plan(PlanRequest {
                    area_rule: Default::default(),
                    dataset_id: args.dataset.clone(),
                    area: area(&args)?,
                    clip: true,
                    layer_name: name,
                    credential: CredentialRef::None,
                    zoom: None,
                    service_options: None,
                    ogc_imagery: None,
                })
                .context("planning an acquisition")?;
            // The shared `catalog add` path runs the plan exactly, in this
            // process's session, so its stage lines and save are the same.
            if !args.json {
                for line in crate::catalog::plan_lines(&plan) {
                    sink(line);
                }
            }
            crate::catalog::add_session(
                session,
                &args.package,
                plan,
                args.json,
                events,
                sink,
                crate::catalog::AddReview::for_attempt(resume, restart, None)?,
            )
        }
    }
}

/// `carto catalog 3dep …` as `carto catalog`'s collected lines.
pub(crate) fn lines(
    action: ThreeDepAction,
    open: impl Fn(&Path) -> Result<Session>,
) -> Result<Vec<String>> {
    let collected = Arc::new(std::sync::Mutex::new(Vec::new()));
    let into = collected.clone();
    run(
        action,
        open,
        false,
        Arc::new(move |line| into.lock().unwrap().push(line)),
    )?;
    Ok(std::mem::take(&mut *collected.lock().unwrap()))
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::catalog::CatalogAction;
    use crate::{Cli, Command};

    fn action(args: &[&str]) -> ThreeDepAction {
        let mut command = vec!["carto", "catalog", "3dep"];
        command.extend_from_slice(args);
        match Cli::try_parse_from(command).unwrap().command {
            Command::Catalog {
                action: CatalogAction::ThreeDep { action },
            } => action,
            _ => panic!("expected carto catalog 3dep"),
        }
    }

    fn run_lines(args: &[&str]) -> Result<Vec<String>> {
        lines(action(args), |p| crate::open_cli_session_in(p, None))
    }

    /// `query` prints the search and saves nothing; `add` searches, plans,
    /// runs one job and saves the package once with one terrain layer;
    /// `--json` is the engine's search. All on loopback.
    #[test]
    fn catalog_cli_3dep_query_and_add_on_loopback() {
        use carto_testkit::catalog::fixtures::{read, service_document};
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        let base = server.base_url();
        let area = carto_session::GeographicBounds {
            west: -99.998,
            south: 40.4965,
            east: -99.996,
            north: 40.4995,
        };
        let one = "National Elevation Dataset (NED) 1 arc-second";
        let api = format!("{base}/api/v1/products");
        let page = |n: u32| service_document(&format!("tnm/products-1as-page-{n}.json"), &base);
        let route = |offset| {
            carto_session::tnm_products_url(&api, one, &area, offset)
                .strip_prefix(&base)
                .unwrap()
                .to_string()
        };
        let json = |b: Vec<u8>| Resource::new(b, "\"p\"", "application/json");
        server.set_resource(&route(0), json(page(1)));
        server.set_resource(&route(2), json(page(2)));
        let tile =
            "/StagedProducts/Elevation/1/TIFF/historical/n41w100/USGS_1_n41w100_20240101.tif";
        let dem = read("raster/dem-4269-1as.tif");
        let size = dem.len();
        server.set_resource(tile, Resource::new(dem, "\"dem\"", "image/tiff"));

        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("3dep.bcarto");
        let mut s = Session::new("3DEP");
        s.set_crs("EPSG:4326").unwrap();
        s.save_package(&package).unwrap();
        let p = package.to_str().unwrap();
        let bounds = "-99.998,40.4965,-99.996,40.4995";
        let common = [
            p,
            "--dataset",
            "usgs.3dep-1as",
            "--area",
            "place",
            "--place-bounds",
            bounds,
            "--tnm-base-url",
            &base,
        ];
        let saved = std::fs::read(package.join("project.json")).unwrap();
        let mut args = vec!["query"];
        args.extend_from_slice(&common);
        let out = run_lines(&args).unwrap();
        assert!(
            out[0].starts_with(
                "search usgs.3dep-1as “National Elevation Dataset (NED) 1 arc-second” bbox \
                 -99.998,40.4965,-99.996,40.4995 total 3"
            ),
            "{out:?}"
        );
        assert!(
            out.iter().any(|l| l.starts_with(&format!(
                "candidate fx1as0000000000000000002 2024-01-02 {size} bytes selected n41w100"
            ))),
            "{out:?}"
        );
        assert!(
            out.iter().any(
                |l| l.starts_with("candidate fx1as0000000000000000001 2020-01-02")
                    && l.contains("superseded by fx1as0000000000000000002")
            ),
            "{out:?}"
        );
        assert!(out.last().unwrap().starts_with("selection tnm-"), "{out:?}");
        assert_eq!(std::fs::read(package.join("project.json")).unwrap(), saved);

        let mut args = vec!["add"];
        args.extend_from_slice(&common);
        args.extend_from_slice(&["--name", "Prairie DEM"]);
        let out = run_lines(&args).unwrap();
        assert!(
            out.iter()
                .any(|l| l.starts_with("source USGS 3DEP 1 arc-second")),
            "{out:?}"
        );
        let job = out.iter().position(|l| l.starts_with("job ")).unwrap();
        assert_eq!(
            out[job + 1..job + 7],
            [
                "stage resolve_release".to_string(),
                "stage list_tiles 1/1 tiles".to_string(),
                format!("stage download {size}/{size} bytes"),
                "stage verify".to_string(),
                "stage clip_write".to_string(),
                "stage add_layer".to_string(),
            ],
            "{out:?}"
        );
        assert!(out[job + 7].starts_with("added "), "{out:?}");
        let reopened = crate::open_cli_session_in(&package, None).unwrap();
        let layers = reopened.list_layers();
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].name, "Prairie DEM");
        assert_eq!(layers[0].kind, "terrain");
        let source = reopened.layer_source(&layers[0].id).unwrap().unwrap();
        assert_eq!(source.snapshot.provider_id, "usgs");
        assert_eq!(
            source.snapshot.resolved_assets[0].item.as_ref().unwrap().id,
            "fx1as0000000000000000002"
        );

        let mut args = vec!["query"];
        args.extend_from_slice(&common);
        args.push("--json");
        let out = run_lines(&args).unwrap();
        let found: carto_session::ElevationProductSearch = serde_json::from_str(&out[0]).unwrap();
        assert_eq!(found.total, 3);
    }
    #[test]
    fn catalog_cli_boulder_project_choice_and_refusal() {
        use carto_testkit::catalog::{server::FaultServer, usgs_project as fx};
        let server = FaultServer::start();
        let base = server.base_url();
        let [west, south, east, north] = fx::NEAR;
        let bounds = format!("{west},{south},{east},{north}");
        let area = carto_session::GeographicBounds {
            west,
            south,
            east,
            north,
        };
        let path = carto_session::tnm_products_url("/api/v1/products", fx::TNM, &area, 0);
        fx::serve(&server, &path, true, false);
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("Boulder.bcarto");
        let mut s = Session::new("Boulder");
        s.set_crs("EPSG:4326").unwrap();
        s.save_package(&package).unwrap();
        let mut args = vec![
            "query",
            package.to_str().unwrap(),
            "--dataset",
            fx::DATASET,
            "--area",
            "place",
            "--place-bounds",
            bounds.as_str(),
            "--tnm-base-url",
            &base,
        ];
        let options = run_lines(&args).unwrap().join("\n");
        assert!(
            options.contains(fx::PROJECT)
                && options.contains(fx::OTHER)
                && options.contains("NAVD88")
        );
        args[0] = "add";
        assert!(run_lines(&args).is_err());
        assert!(server.requests().iter().all(|r| !r.route.ends_with(".tif")));
        server.set_resource(&fx::route(443, fx::PROJECT, false), fx::tile(443));
        args.extend(["--project-id", fx::PROJECT, "--utm-zone", "13"]);
        let added = run_lines(&args).unwrap();
        assert!(added.iter().any(|l| l.starts_with("added ")));
        drop(server);
        let reopened = Session::open_package(&package).unwrap();
        let source = reopened
            .layer_source(&reopened.list_layers()[0].id)
            .unwrap()
            .unwrap();
        let tile = source.snapshot.resolved_assets[0]
            .item
            .as_ref()
            .unwrap()
            .survey
            .as_ref()
            .unwrap();
        assert_eq!(tile.footprint.project_id, fx::PROJECT);
        assert_eq!(tile.acquired_from, "2023-07-26");
    }

    #[test]
    fn catalog_cli_s1m_seam_and_refusal() {
        use carto_testkit::catalog::{server::FaultServer, usgs_seamless as fx};
        let server = FaultServer::start();
        let base = server.base_url();
        let [west, south, east, north] = fx::AREA;
        let area = carto_session::GeographicBounds {
            west,
            south,
            east,
            north,
        };
        let path = carto_session::tnm_products_url("/api/v1/products", fx::TNM, &area, 0);
        fx::serve(&server, &path, true);
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("Florida.bcarto");
        let mut s = Session::new("Florida");
        s.set_crs("EPSG:4326").unwrap();
        s.save_package(&package).unwrap();
        let file = package.to_str().unwrap();
        let mut args = vec![
            "query",
            file,
            "--dataset",
            fx::DATASET,
            "--area",
            "place",
            "--place-bounds",
            "-80.89748,25.96560,-80.89726,25.96577",
            "--tnm-base-url",
            &base,
            "--project-id",
            "NotASeamlessTile",
        ];
        assert!(run_lines(&args).is_err());
        assert!(server.requests().is_empty());
        args.truncate(args.len() - 2);
        let options = run_lines(&args).unwrap().join("\n");
        for label in [
            "survey (lidar)",
            "blend",
            "coarser backfill",
            "interpolated fill",
            "unknown",
            "EPSG:6350",
        ] {
            assert!(options.contains(label), "{options}");
        }
        args[0] = "add";
        let added = run_lines(&args).unwrap();
        let id = added.iter().find_map(|l| l.strip_prefix("added ")).unwrap();
        drop(server);
        let inspect = |x: &str| run_lines(&["cell", file, id, x, "445000"]);
        for (x, kind) in [
            ("1519999", "blend"),
            ("1520000", "backfill"),
            ("1520009", "unknown"),
        ] {
            let cell: serde_json::Value = serde_json::from_str(&inspect(x).unwrap()[0]).unwrap();
            assert_eq!(cell["kind"], kind);
            assert_eq!(cell["centre"][1], 445000.5);
        }
        assert!(inspect("1000000").is_err());
    }
}
