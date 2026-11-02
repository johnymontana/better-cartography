//! Explicitly preview or publish the same typed recipe as the native workspace.
use anyhow::Result;
use carto_core::TerrainSurfaceRecipe;
use carto_session::terrain::TerrainReadControl;
use clap::Args;
use std::path::PathBuf;

#[derive(Args)]
pub struct SurfaceArgs {
    package: PathBuf,
    /// Prepared local elevation layer.
    source: String,
    #[arg(long, default_value_t = 315.0)]
    azimuth_deg: f64,
    #[arg(long, default_value_t = 45.0)]
    altitude_deg: f64,
    #[arg(long, default_value_t = 1.0)]
    z_factor: f64,
    #[arg(long)]
    fill_small_voids: bool,
    #[arg(long, default_value_t = 100.0)]
    contour_interval_m: f64,
    #[arg(long, default_value = "Terrain surface")]
    name: String,
    /// Publish the relief and contours together and save the package.
    #[arg(long)]
    add_to_map: bool,
}
pub fn run(args: SurfaceArgs, events: bool) -> Result<()> {
    let mut session = crate::open_cli_session(&args.package)?;
    let recipe = TerrainSurfaceRecipe {
        source_layer: args.source.parse()?,
        azimuth_deg: args.azimuth_deg,
        altitude_deg: args.altitude_deg,
        z_factor: args.z_factor,
        fill_small_voids: args.fill_small_voids,
        contour_interval_m: args.contour_interval_m,
    };
    let prepared = session
        .snapshot_terrain_surface(recipe, TerrainReadControl::new(256 * 1024 * 1024)?)?
        .prepare()?;
    let mut report = serde_json::json!({"contour_count":prepared.contour_count(), "preview_width":prepared.preview_width,
        "preview_height":prepared.preview_height, "published":args.add_to_map});
    if args.add_to_map {
        let layer = session.commit_terrain_surface(prepared, &args.name)?;
        crate::save_cli_session(&mut session, &args.package, events)?;
        report["layer_id"] = layer.id.into();
    } else {
        prepared.finish_preview()?;
    }
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
