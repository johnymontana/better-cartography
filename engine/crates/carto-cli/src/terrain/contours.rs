//! Thin typed argument adapter for shared contour preparation/publication.
use anyhow::{Context, Result};
use carto_core::terrain::GridWindow;
use carto_session::terrain::TerrainReadControl;
use carto_session::{Session, derived_terrain::*};
use clap::{Args, ValueEnum};
use std::path::PathBuf;

#[derive(Clone, Copy, ValueEnum)]
enum Unit {
    Metres,
    Feet,
}
#[derive(Args)]
pub struct ContourArgs {
    package: PathBuf,
    /// Prepared terrain layer ID, or a generated layer's retained physical input.
    source: String,
    #[arg(long, default_value_t = 100.0)]
    interval: f64,
    #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
    base: f64,
    #[arg(long, value_enum, default_value = "metres")]
    units: Unit,
    #[arg(long, default_value_t = 5)]
    index_every: u32,
    #[arg(long, default_value_t = 0, allow_hyphen_values = true)]
    index_offset: i64,
    /// Global simplification tolerance in ground metres; unsafe candidates retain raw geometry.
    #[arg(long)]
    simplify_m: Option<f64>,
    /// Exact sample rectangle column,row,width,height. Default: entire processing grid.
    #[arg(long,value_parser=parse_aoi)]
    aoi: Option<GridWindow>,
    /// Replace this generated layer's data, preserving current styling and name.
    #[arg(long)]
    replace: Option<String>,
    #[arg(long)]
    parent: Option<String>,
    #[arg(long, default_value = "Contours")]
    name: String,
}
pub(super) fn parse_aoi(text: &str) -> std::result::Result<GridWindow, String> {
    let values = text
        .split(',')
        .map(str::parse::<i64>)
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|_| "AOI needs column,row,width,height".to_string())?;
    if values.len() != 4 {
        return Err("AOI needs column,row,width,height".into());
    }
    Ok(GridWindow {
        x: values[0],
        y: values[1],
        width: values[2].try_into().map_err(|_| "invalid AOI width")?,
        height: values[3].try_into().map_err(|_| "invalid AOI height")?,
    })
}
pub fn run(args: ContourArgs) -> Result<()> {
    let mut session = Session::open_package(&args.package).context("opening terrain project")?;
    let spec = ContourSpec {
        source: args.source.parse()?,
        aoi: args.aoi,
        parent: args.parent.as_deref().map(str::parse).transpose()?,
        replace: args.replace.as_deref().map(str::parse).transpose()?,
        settings: ContourSettings {
            interval: args.interval,
            base: args.base,
            unit: match args.units {
                Unit::Metres => ContourUnit::Metres,
                Unit::Feet => ContourUnit::InternationalFeet,
            },
            index_every: args.index_every,
            index_offset: args.index_offset,
            simplification: args
                .simplify_m
                .map(|tolerance_m| ContourSimplification::DouglasPeuckerV1 { tolerance_m })
                .unwrap_or(ContourSimplification::None),
        },
    };
    let prepared = session
        .snapshot_contours(spec, TerrainReadControl::new(256 * 1024 * 1024)?)?
        .prepare()
        .context("preparing full-AOI contours")?;
    let descriptor = prepared.descriptor().clone();
    let layer = session.commit_contours(prepared, &args.name)?;
    session.save_package(&args.package)?;
    println!(
        "{}",
        serde_json::to_string_pretty(
            &serde_json::json!({"layer_id":layer.id,"feature_count":descriptor.feature_count,"fingerprint":descriptor.fingerprint,"content_revision":descriptor.content_revision})
        )?
    );
    Ok(())
}
