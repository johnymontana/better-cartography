//! Thin argument adapter for shared class-polygon preparation and publication.
use anyhow::{Context, Result};
use carto_session::terrain::TerrainReadControl;
use carto_session::{Session, derived_terrain::*};
use clap::{Args, ValueEnum};
use std::path::PathBuf;

#[derive(Clone, Copy, ValueEnum)]
enum Kind {
    Slope,
    Aspect,
}
#[derive(Args)]
pub struct ClassArgs {
    package: PathBuf,
    /// Prepared terrain layer, or retained physical input on a generated layer.
    source: String,
    #[arg(long, value_enum, default_value = "slope")]
    kind: Kind,
    /// Comma-separated ordered degree boundaries. Slope includes 0 and 90;
    /// aspect lists circular range starts in [0,360), with a separate flat class.
    #[arg(long, value_delimiter = ',', num_args = 1)]
    boundaries: Option<Vec<f64>>,
    /// Processing-grid cells column,row,width,height; default is the whole grid.
    #[arg(long,value_parser=super::contours::parse_aoi)]
    aoi: Option<GridWindow>,
    #[arg(long)]
    replace: Option<String>,
    #[arg(long)]
    parent: Option<String>,
    #[arg(long, default_value = "Terrain classes")]
    name: String,
}
pub fn run(args: ClassArgs) -> Result<()> {
    let mut session = Session::open_package(&args.package).context("opening terrain project")?;
    let mut settings = match args.kind {
        Kind::Slope => ClassSettings::slope(),
        Kind::Aspect => ClassSettings::aspect(),
    };
    if let Some(boundaries) = args.boundaries {
        settings.boundaries_deg = boundaries;
    }
    let spec = ClassSpec {
        source: args.source.parse()?,
        aoi: args.aoi,
        settings,
        parent: args.parent.as_deref().map(str::parse).transpose()?,
        replace: args.replace.as_deref().map(str::parse).transpose()?,
    };
    let prepared = session
        .snapshot_classes(spec, TerrainReadControl::new(256 * 1024 * 1024)?)?
        .prepare()
        .context("preparing full-AOI class polygons")?;
    let descriptor = prepared.descriptor().clone();
    let layer = session.commit_classes(prepared, &args.name)?;
    session.save_package(&args.package)?;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({"layer_id":layer.id,
        "feature_count":descriptor.feature_count,"fingerprint":descriptor.fingerprint,
        "content_revision":descriptor.content_revision}))?
    );
    Ok(())
}
