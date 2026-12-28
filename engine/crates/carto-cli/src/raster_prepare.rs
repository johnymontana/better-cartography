//! Bounded JSON recipes and receipts share the session schemas. All
//! successful responses are JSON so the next command reads the same values.
use crate::{
    art_frame_override::resolve_layer, derived::cancellable, interrupt, open_cli_session,
    save_cli_session,
};
use anyhow::{Result, ensure};
use clap::Subcommand;
use std::{
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Debug, Subcommand)]
pub(crate) enum Action {
    /// Show band numbers, nodata, scale/offset and native grid.
    Info { package: PathBuf, layer: String },
    /// Inspect all saved preparations and detect stale inputs.
    List { package: PathBuf },
    /// Check a RasterRequest JSON file and report the disk estimate.
    Estimate {
        package: PathBuf,
        #[arg(long)]
        request: PathBuf,
    },
    /// Produce a RasterReport JSON receipt without modifying the map.
    Preview {
        package: PathBuf,
        #[arg(long)]
        request: PathBuf,
    },
    /// Rebuild and check a reviewed RasterReport. Save one new layer.
    Apply {
        package: PathBuf,
        #[arg(long)]
        report: PathBuf,
    },
    /// Export a prepared layer to a new local GeoTIFF.
    Export {
        package: PathBuf,
        layer: String,
        #[arg(long)]
        path: PathBuf,
    },
}

fn read(path: &Path) -> Result<Vec<u8>> {
    const LIMIT: u64 = 2 << 20;
    ensure!(path.is_file(), "Choose a regular JSON file");
    let mut data = vec![];
    std::fs::File::open(path)?
        .take(LIMIT + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= LIMIT, "JSON exceeds 2 MiB");
    Ok(data)
}

pub(crate) fn run(action: Action, events: bool) -> Result<()> {
    let _signals = interrupt::SignalGuard::install()?;
    let value = match action {
        Action::List { package } => {
            let review = open_cli_session(&package)?.raster_review();
            serde_json::to_string(&cancellable(|token| Ok(review.inspect(&token)?))?)?
        }
        Action::Info { package, layer } => {
            let s = open_cli_session(&package)?;
            let id = resolve_layer(&s, &layer)?.parse()?;
            serde_json::to_string(&s.raster_input(id)?)?
        }
        Action::Estimate { package, request } => {
            let r = serde_json::from_slice(&read(&request)?)?;
            serde_json::to_string(&open_cli_session(&package)?.raster_estimate(r)?)?
        }
        Action::Preview { package, request } => {
            let s = open_cli_session(&package)?;
            let r = serde_json::from_slice(&read(&request)?)?;
            serde_json::to_string(&cancellable(|token| Ok(s.raster_preview(r, token)?))?)?
        }
        Action::Apply { package, report } => {
            let mut s = open_cli_session(&package)?;
            let report = serde_json::from_slice(&read(&report)?)?;
            let id = cancellable(|token| Ok(s.raster_apply(report, token)?))?;
            save_cli_session(&mut s, &package, events)?;
            serde_json::to_string(&id)?
        }
        Action::Export {
            package,
            layer,
            path,
        } => {
            let mut s = open_cli_session(&package)?;
            let id = resolve_layer(&s, &layer)?.parse()?;
            serde_json::to_string(&s.export_prepared_raster(id, &std::path::absolute(path)?)?)?
        }
    };
    println!("{value}");
    Ok(())
}
