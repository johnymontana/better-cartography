//! `carto terrain source …` (#318): replace or relink a terrain layer's DEM,
//! list the conflicts a replacement would have, and prepare remote terrain
//! offline. Each runs the session call its capability row runs; the package
//! is saved once, and only when a change was committed.
use anyhow::{Context, Result, bail};
use carto_core::terrain::VerticalUnit;
use carto_session::terrain::{TerrainReadControl, TerrainSourceRequest};
use carto_session::{
    JobRequest, Session, Started, TerrainConflictCode, TerrainLinkMode, TerrainOfflineOptions,
    TerrainReplacementSpec, TerrainSourceConflicts, TerrainSourceOwnership,
};
use clap::{Args, Subcommand, ValueEnum};
use serde_json::json;
use std::path::{Path, PathBuf};

/// The CLI's read budget, as `carto terrain project add`'s.
const BUDGET: u64 = 128 * 1024 * 1024;

#[derive(Args)]
pub struct SourceArgs {
    #[command(subcommand)]
    action: SourceAction,
}

#[derive(Clone, Copy, ValueEnum)]
enum UnitArg {
    Metres,
    InternationalFeet,
    UsSurveyFeet,
}

impl From<UnitArg> for VerticalUnit {
    fn from(unit: UnitArg) -> Self {
        match unit {
            UnitArg::Metres => VerticalUnit::Metres,
            UnitArg::InternationalFeet => VerticalUnit::InternationalFeet,
            UnitArg::UsSurveyFeet => VerticalUnit::UsSurveyFeet,
        }
    }
}

#[derive(Subcommand)]
enum SourceAction {
    /// Replace the layer's DEM, keeping its pipeline, grid and settings.
    Set {
        /// The map package (`.bcarto`).
        package: PathBuf,
        layer: String,
        /// Local GeoTIFF/VRT files, mosaicked in order.
        #[arg(required_unless_present = "from_layer")]
        sources: Vec<PathBuf>,
        /// Copy the new sources into the map (the default).
        #[arg(long, conflicts_with = "link")]
        copy: bool,
        /// Keep the new sources as linked files.
        #[arg(long)]
        link: bool,
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..))]
        band: u32,
        /// Explicit horizontal CRS assumption, e.g. EPSG:2056.
        #[arg(long)]
        assume_crs: Option<String>,
        /// Explicit vertical unit assumption.
        #[arg(long, value_enum)]
        vertical_unit: Option<UnitArg>,
        /// A blocking conflict code to replace the DEM despite (repeatable).
        #[arg(long = "accept")]
        accept: Vec<String>,
        /// Take another terrain layer's sources (and source record).
        #[arg(long, conflicts_with = "sources")]
        from_layer: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Relink a moved source file (same bytes), or copy it into the map.
    Relink {
        /// The map package (`.bcarto`).
        package: PathBuf,
        layer: String,
        /// Copy the linked source into the map.
        #[arg(long, conflicts_with = "linked", required_unless_present = "linked")]
        managed: bool,
        /// The file to link; its SHA-256 must be the recorded one.
        #[arg(long)]
        linked: Option<PathBuf>,
        #[arg(long, default_value_t = 0)]
        source_index: usize,
    },
    /// What replacing the DEM with the given files would conflict with.
    Conflicts {
        /// The map package (`.bcarto`).
        package: PathBuf,
        layer: String,
        sources: Vec<PathBuf>,
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..))]
        band: u32,
        /// Explicit horizontal CRS assumption, as for `set`.
        #[arg(long)]
        assume_crs: Option<String>,
        /// Explicit vertical unit assumption, as for `set`.
        #[arg(long, value_enum)]
        vertical_unit: Option<UnitArg>,
        #[arg(long)]
        json: bool,
    },
    /// Download the remote DEM the layer's grid needs into the map.
    Offline {
        /// The map package (`.bcarto`).
        package: PathBuf,
        layer: String,
        #[arg(long)]
        json: bool,
    },
}

impl SourceAction {
    fn package(&self) -> &Path {
        match self {
            Self::Set { package, .. }
            | Self::Relink { package, .. }
            | Self::Conflicts { package, .. }
            | Self::Offline { package, .. } => package,
        }
    }
}

fn request(
    path: &Path,
    band: u32,
    crs: Option<&str>,
    unit: Option<UnitArg>,
) -> Result<TerrainSourceRequest> {
    let path = path
        .to_str()
        .context("the source path is not UTF-8")?
        .to_owned();
    let mut request = TerrainSourceRequest::linked(path);
    request.band = band;
    request.horizontal_crs = crs.map(carto_core::Crs::parse_auth_string);
    request.vertical_unit = unit.map(Into::into);
    Ok(request)
}

/// One line per conflict: `code[blocking]: reason`.
fn conflict_lines(report: &TerrainSourceConflicts, out: &mut dyn FnMut(String)) {
    for conflict in &report.conflicts {
        let tag = if conflict.blocking { "[blocking]" } else { "" };
        out(format!(
            "{}{tag}: {}",
            conflict.code.as_str(),
            conflict.reason
        ));
    }
    out(format!("retouch: {}", report.retouch));
}

fn control() -> Result<TerrainReadControl> {
    Ok(TerrainReadControl::new(BUDGET)?)
}

fn job_of<T>(started: Started<T>) -> Result<T> {
    match started {
        Started::New(value) => Ok(value),
        Started::Existing(record) => {
            bail!("job {} is already {}", record.id, record.state.as_str())
        }
    }
}

pub fn run(args: SourceArgs, events: bool) -> Result<()> {
    run_in(args, events, crate::open_cli_session, &mut |line| {
        println!("{line}")
    })
}

/// [`run`] with the session opened by `open` and lines written to `out`.
pub(crate) fn run_in(
    args: SourceArgs,
    events: bool,
    open: impl FnOnce(&Path) -> Result<Session>,
    out: &mut dyn FnMut(String),
) -> Result<()> {
    let package = args.action.package().to_owned();
    let mut s = open(&package)?;
    let changed = match args.action {
        SourceAction::Conflicts {
            package: _,
            layer,
            sources,
            band,
            assume_crs,
            vertical_unit,
            json,
        } => {
            let candidate = sources
                .iter()
                .map(|p| request(p, band, assume_crs.as_deref(), vertical_unit))
                .collect::<Result<Vec<_>>>()?;
            let candidate = (!candidate.is_empty()).then_some(candidate);
            let report = s.terrain_source_conflicts(&layer, candidate.as_deref(), &control()?)?;
            if json {
                out(serde_json::to_string_pretty(&report)?);
            } else {
                conflict_lines(&report, out);
            }
            false
        }
        SourceAction::Set {
            package: _,
            layer,
            sources,
            copy: _,
            link,
            band,
            assume_crs,
            vertical_unit,
            accept,
            from_layer,
            json,
        } => {
            let accept = accept
                .iter()
                .map(|code| {
                    TerrainConflictCode::parse(code)
                        .filter(|c| c.blocking())
                        .with_context(|| format!("{code:?} is not a blocking conflict code"))
                })
                .collect::<Result<Vec<_>>>()?;
            let spec = TerrainReplacementSpec {
                sources: sources
                    .iter()
                    .map(|p| request(p, band, assume_crs.as_deref(), vertical_unit))
                    .collect::<Result<_>>()?,
                from_layer_id: from_layer,
                ownership: if link {
                    TerrainSourceOwnership::Linked
                } else {
                    TerrainSourceOwnership::ManagedCopy
                },
                accept,
            };
            let outcome = job_of(s.run_terrain_source_replacement(
                &layer,
                spec,
                control()?,
                JobRequest::default(),
            )?)?;
            if json {
                let count = s.terrain_document(&layer)?.sources.len();
                out(serde_json::to_string_pretty(&json!({
                    "job_id": outcome.job_id.as_str(),
                    "layer": outcome.layer,
                    "warnings": outcome.warnings,
                    "conflicts": outcome.conflicts,
                    "source_count": count,
                }))?);
            } else {
                out(format!("job {}", outcome.job_id));
                conflict_lines(&outcome.conflicts, out);
                for warning in &outcome.warnings {
                    out(format!("warning: {warning}"));
                }
                out(format!(
                    "replaced the DEM of “{}” ({})",
                    outcome.layer.name, outcome.layer.id
                ));
            }
            true
        }
        SourceAction::Relink {
            package: _,
            layer,
            managed,
            linked,
            source_index,
        } => {
            let mode = match (managed, linked) {
                (true, _) => TerrainLinkMode::Managed,
                (false, Some(path)) => TerrainLinkMode::Linked {
                    path: path.to_str().context("the path is not UTF-8")?.to_owned(),
                },
                (false, None) => bail!("give --managed or --linked <path>"),
            };
            let outcome = job_of(s.run_terrain_relink(
                &layer,
                mode,
                source_index,
                control()?,
                JobRequest::default(),
            )?)?;
            out(format!("job {}", outcome.job_id));
            out(format!(
                "{} ({})",
                s.undo_label().unwrap_or_default(),
                outcome.layer.id
            ));
            true
        }
        SourceAction::Offline {
            package: _,
            layer,
            json,
        } => {
            let outcome = job_of(s.run_terrain_offline(
                &layer,
                JobRequest::default(),
                TerrainOfflineOptions::default(),
            )?)?;
            if json {
                out(serde_json::to_string_pretty(&outcome)?);
            } else {
                out(format!("job {}", outcome.job_id));
                for file in &outcome.materialised {
                    out(format!(
                        "copied {} -> {} ({} bytes)",
                        file.location, file.path, file.bytes
                    ));
                }
                let c = outcome.covered_area;
                out(format!(
                    "covers {:.5},{:.5} to {:.5},{:.5}; {} bytes downloaded",
                    c.west, c.south, c.east, c.north, outcome.bytes
                ));
            }
            true
        }
    };
    if changed {
        crate::save_cli_session(&mut s, &package, events)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        args: SourceArgs,
    }

    fn gradient(path: &Path, factor: f32) {
        carto_data::raster::test_rasters::write_lv95_gradient(path, factor);
    }

    fn lines(argv: &[&str]) -> Result<Vec<String>> {
        let cli = Cli::try_parse_from(std::iter::once("source").chain(argv.iter().copied()))?;
        let mut out = Vec::new();
        run_in(
            cli.args,
            false,
            |p| crate::open_cli_session_in(p, None),
            &mut |l| out.push(l),
        )?;
        Ok(out)
    }

    /// Conflicts print one line per conflict and change nothing; set and
    /// relink save once; a refusal exits 1 and saves nothing.
    #[test]
    fn terrain_cli_source_set_conflicts_and_relink_save_once() {
        let dir = tempfile::tempdir().unwrap();
        let dem = dir.path().join("dem.tif");
        gradient(&dem, 1.0);
        let package = dir.path().join("relief.bcarto");
        let mut s = Session::new("Relief");
        let mut source = TerrainSourceRequest::linked(dem.to_str().unwrap());
        source.vertical_unit = Some(VerticalUnit::Metres);
        let spec = carto_session::terrain::TerrainImportSpec {
            sources: vec![source],
            ownership: TerrainSourceOwnership::Linked,
            processing: carto_session::terrain::TerrainGridRequest::SourceExtent {
                crs: carto_core::Crs::Epsg { code: 2056 },
                resolution_m: 10.,
            },
            preprocessing: carto_session::terrain::initial_preprocessing(),
            map_scale_denominator: 25_000.,
            pipeline: None,
            parent: None,
            index: None,
        };
        let prepared = s
            .snapshot_terrain_import(spec, control().unwrap())
            .unwrap()
            .prepare()
            .unwrap();
        let layer = s.commit_terrain_import(prepared, "Relief").unwrap().id;
        s.save_package(&package).unwrap();
        let p = package.to_str().unwrap();
        let project = || std::fs::read(package.join("project.json")).unwrap();
        let before = project();

        let steeper = dir.path().join("steeper.tif");
        gradient(&steeper, 2.0);
        let out = lines(&[
            "conflicts",
            p,
            &layer,
            steeper.to_str().unwrap(),
            "--vertical-unit",
            "metres",
        ])
        .unwrap();
        assert_eq!(out.last().unwrap(), "retouch: none in this build (#317)");
        assert!(out.iter().all(|l| !l.contains("[blocking]")), "{out:?}");
        assert_eq!(project(), before);

        // A CRS conflict refuses the replacement and saves nothing.
        let lonlat = dir.path().join("lonlat.tif");
        carto_data::raster::test_rasters::write_gradient(&lonlat);
        let out = lines(&[
            "conflicts",
            p,
            &layer,
            lonlat.to_str().unwrap(),
            "--vertical-unit",
            "metres",
        ])
        .unwrap();
        assert!(
            out.iter().any(|l| l.starts_with("crs_differs[blocking]: ")),
            "{out:?}"
        );
        let error = lines(&[
            "set",
            p,
            &layer,
            lonlat.to_str().unwrap(),
            "--vertical-unit",
            "metres",
        ])
        .unwrap_err();
        assert!(format!("{error:#}").contains("crs_differs"), "{error:#}");
        assert_eq!(project(), before);

        // Replace (copied into the map), saved once.
        let out = lines(&[
            "set",
            p,
            &layer,
            steeper.to_str().unwrap(),
            "--copy",
            "--vertical-unit",
            "metres",
        ])
        .unwrap();
        assert!(out[0].starts_with("job "), "{out:?}");
        assert!(
            out.last()
                .unwrap()
                .starts_with("replaced the DEM of “Relief”")
        );
        let reopened = crate::open_cli_session_in(&package, None).unwrap();
        let document = reopened.terrain_document(&layer).unwrap();
        assert!(matches!(
            document.sources[0].location,
            carto_core::terrain::TerrainLocation::Managed { .. }
        ));
        drop(reopened);

        // Back to a linked file (the steeper bytes), then the JSON forms.
        let out = lines(&["relink", p, &layer, "--linked", steeper.to_str().unwrap()]).unwrap();
        assert!(out[1].starts_with("Relink DEM of “Relief”"), "{out:?}");
        let error = lines(&["relink", p, &layer, "--linked", dem.to_str().unwrap()]).unwrap_err();
        assert!(
            format!("{error:#}").contains("terrain.source.set"),
            "{error:#}"
        );
        // The package follows the verb, as the contract's form; the
        // package-first order does not parse.
        assert!(lines(&[p, "conflicts", &layer]).is_err());
        let out = lines(&["conflicts", p, &layer, "--json"]).unwrap();
        let report: serde_json::Value = serde_json::from_str(&out.join("\n")).unwrap();
        assert_eq!(report["layer_id"], layer.as_str());
        // A local layer has nothing to prepare offline.
        let error = lines(&["offline", p, &layer]).unwrap_err();
        assert!(
            format!("{error:#}").contains("no remote source"),
            "{error:#}"
        );
    }
}
