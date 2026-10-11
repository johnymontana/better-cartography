//! Argument and output adapter for the shared read-only elevation provider.
use anyhow::{Context, Result, bail};
use carto_core::Crs;
use carto_core::terrain::{TerrainEncoding, TerrainLocation, VerticalUnit};
use carto_session::terrain::{
    StatsMode, TerrainReadControl, TerrainResolver, TerrainSourceInfo, TerrainSourceRequest,
    TerrainTileSelection, inspect_elevation_source,
};
use clap::{Args, Subcommand, ValueEnum};

#[derive(Subcommand)]
pub enum TerrainAction {
    /// Read elevation metadata and sampled heights; full statistics are opt-in.
    Info(InfoArgs),
}

#[derive(Args)]
pub struct InfoArgs {
    /// Local GeoTIFF/VRT, HTTPS COG, or a quoted HTTPS {z}/{x}/{y} PNG template.
    source: String,
    /// One-based numeric band. Packed RGB sources require band 1.
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..))]
    band: u32,
    /// Explicit assumption/override, recorded in the source provenance.
    #[arg(long, value_enum, conflicts_with = "encoding")]
    vertical_unit: Option<UnitArg>,
    /// Explicit horizontal CRS assumption/override, e.g. EPSG:2056.
    #[arg(long, conflicts_with = "encoding")]
    assume_crs: Option<String>,
    /// Decode PNG RGB into elevation; this is separate from visual tile import.
    #[arg(long, value_enum, requires_all = ["zoom", "tiles"])]
    encoding: Option<EncodingArg>,
    /// Tile zoom; explicit bounded coverage is required for inspection.
    #[arg(long, requires = "encoding", value_parser = clap::value_parser!(u8).range(0..=22))]
    zoom: Option<u8>,
    /// Inclusive XYZ rectangle: min_x,min_y,max_x,max_y.
    #[arg(long, requires = "encoding", value_parser = parse_tiles)]
    tiles: Option<[u32; 4]>,
    /// Declared PNG tile dimension (a power of two, at most 4096).
    #[arg(long, requires = "encoding", value_parser = clap::value_parser!(u32).range(1..=4096))]
    tile_size: Option<u32>,
    /// Source attribution retained in the inspection result.
    #[arg(long)]
    attribution: Option<String>,
    /// Full scans can read every source pixel and incur substantial remote I/O.
    #[arg(long, value_enum, default_value = "sampled")]
    stats: StatsArg,
    /// Maximum sampled native positions (default 1024); only for sampled stats.
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..=65536))]
    sample_count: Option<u32>,
    /// Emit structured metadata, assumptions, statistics mode and warnings.
    #[arg(long)]
    json: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum UnitArg {
    Metres,
    InternationalFeet,
    UsSurveyFeet,
}

#[derive(Clone, Copy, ValueEnum)]
enum EncodingArg {
    Terrarium,
    MapboxTerrainRgb,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum StatsArg {
    None,
    Sampled,
    Full,
}

fn parse_tiles(value: &str) -> Result<[u32; 4], String> {
    let numbers = value
        .split(',')
        .map(|part| part.trim().parse::<u32>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| "--tiles needs four nonnegative integers: min_x,min_y,max_x,max_y")?;
    let rectangle: [u32; 4] = numbers
        .try_into()
        .map_err(|_| "--tiles needs four nonnegative integers: min_x,min_y,max_x,max_y")?;
    if rectangle[0] > rectangle[2] || rectangle[1] > rectangle[3] {
        return Err("--tiles minimum coordinates must not exceed the maximum".into());
    }
    Ok(rectangle)
}

impl InfoArgs {
    fn request(&self) -> Result<(TerrainSourceRequest, StatsMode)> {
        if self.sample_count.is_some() && self.stats != StatsArg::Sampled {
            bail!("--sample-count applies only to --stats sampled");
        }
        let mut request = TerrainSourceRequest::linked(self.source.clone());
        request.band = self.band;
        if let Some(encoding) = self.encoding {
            if self.band != 1 {
                bail!("packed terrain RGB sources require --band 1");
            }
            let zoom = self.zoom.context("--encoding requires --zoom")?;
            let [min_x, min_y, max_x, max_y] = self.tiles.context("--encoding requires --tiles")?;
            request.location = TerrainLocation::TerrainTiles {
                template: self.source.clone(),
                encoding: match encoding {
                    EncodingArg::Terrarium => TerrainEncoding::Terrarium,
                    EncodingArg::MapboxTerrainRgb => TerrainEncoding::MapboxTerrainRgb,
                },
                min_zoom: zoom,
                max_zoom: zoom,
                tile_size: self.tile_size.unwrap_or(256),
            };
            request.tile_selection = Some(TerrainTileSelection {
                zoom,
                min_x,
                min_y,
                max_x,
                max_y,
            });
        } else if self.source.starts_with("https://") {
            request.location = TerrainLocation::Https {
                url: self.source.clone(),
            };
        } else if self.source.contains("://") {
            bail!("remote elevation sources require an explicit HTTPS URL");
        }
        request.horizontal_crs = self.assume_crs.as_deref().map(Crs::parse_auth_string);
        request.vertical_unit = self.vertical_unit.map(|unit| match unit {
            UnitArg::Metres => VerticalUnit::Metres,
            UnitArg::InternationalFeet => VerticalUnit::InternationalFeet,
            UnitArg::UsSurveyFeet => VerticalUnit::UsSurveyFeet,
        });
        request.provenance.attribution = self.attribution.clone().unwrap_or_default();
        let stats = match self.stats {
            StatsArg::None => StatsMode::None,
            StatsArg::Sampled => StatsMode::Sampled {
                max_samples: self.sample_count.unwrap_or(1024),
            },
            StatsArg::Full => StatsMode::Full,
        };
        Ok((request, stats))
    }
}

pub fn run(action: TerrainAction) -> Result<()> {
    let TerrainAction::Info(args) = action;
    let (request, stats) = args.request()?;
    // Inspection has a deliberately small job budget, including reserved native
    // raster scratch. This is not a total-process RSS limit.
    let control = TerrainReadControl::new(128 * 1024 * 1024)?;
    let info = inspect_elevation_source(&request, &TerrainResolver::default(), stats, &control)
        .context("inspecting physical elevation")?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&info)?);
    } else {
        print_info(&info);
    }
    Ok(())
}

fn print_info(info: &TerrainSourceInfo) {
    let source = &info.source;
    println!("driver: {}", info.driver);
    if let Some([width, height]) = source.size {
        println!("source grid: {width} × {height}");
    }
    println!(
        "horizontal CRS: {}",
        source
            .horizontal_crs
            .as_ref()
            .map(Crs::to_auth_string)
            .unwrap_or_else(
                || "unknown (an explicit assumption is needed before processing)".into()
            )
    );
    if let Some(transform) = source.geo_transform {
        println!("pixel-corner affine: {transform:?}");
    }
    println!(
        "band: {} ({})",
        source.band.band,
        source
            .band
            .sample_type
            .map(|sample_type| format!("{sample_type:?}"))
            .unwrap_or_else(|| "unresolved sample type".into())
    );
    println!(
        "raw unit: {:?}; vertical unit: {:?}",
        info.raw_unit, source.band.vertical_unit
    );
    println!(
        "scale: {}; offset: {}; nodata: {:?}",
        source.band.scale, source.band.offset, source.band.nodata
    );
    println!("vertical reference: {:?}", source.band.vertical_reference);
    if let Some(revision) = &source.revision {
        println!("source revision: {revision:?}");
    } else {
        println!(
            "source revision: not prepared (inspection does not fingerprint the entire source)"
        );
    }
    for assumption in &source.provenance.assumptions {
        println!(
            "assumption: {} = {} ({})",
            assumption.field, assumption.value, assumption.reason
        );
    }
    if !source.provenance.attribution.is_empty() {
        println!("attribution: {}", source.provenance.attribution);
    }
    if let Some(stats) = &info.statistics {
        println!(
            "statistics: {:?}; {} valid / {} visited native positions",
            stats.mode, stats.valid_samples, stats.sampled_positions
        );
        if let (Some(minimum), Some(maximum), Some(mean)) = (
            stats.minimum_metres,
            stats.maximum_metres,
            stats.mean_metres,
        ) {
            println!("heights (metres): min={minimum}, max={maximum}, mean={mean}");
        }
    } else {
        println!("statistics: not computed");
    }
    for warning in &info.warnings {
        println!("warning: {warning}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Command};
    use clap::Parser;

    fn info(arguments: &[&str]) -> InfoArgs {
        let mut command = vec!["carto", "terrain", "info"];
        command.extend_from_slice(arguments);
        match Cli::try_parse_from(command).unwrap().command {
            Command::Terrain {
                action: TerrainAction::Info(args),
            } => args,
            _ => panic!("expected terrain info"),
        }
    }

    #[test]
    fn default_inspection_does_not_assume_units_or_request_a_full_scan() {
        let (request, mode) = info(&["local.tif"]).request().unwrap();
        assert!(request.horizontal_crs.is_none());
        assert!(request.vertical_unit.is_none());
        assert_eq!(mode, StatsMode::Sampled { max_samples: 1024 });
        assert!(matches!(
            request.location,
            TerrainLocation::LinkedFile { .. }
        ));
        assert!(info(&["http://example.test/dem.tif"]).request().is_err());
    }

    #[test]
    fn assumptions_and_explicit_full_scan_reach_the_shared_provider() {
        let (request, mode) = info(&[
            "https://example.test/dem.tif",
            "--vertical-unit",
            "us-survey-feet",
            "--assume-crs",
            "EPSG:2056",
            "--stats",
            "full",
        ])
        .request()
        .unwrap();
        assert_eq!(request.vertical_unit, Some(VerticalUnit::UsSurveyFeet));
        assert_eq!(request.horizontal_crs, Some(Crs::Epsg { code: 2056 }));
        assert_eq!(mode, StatsMode::Full);
        assert!(matches!(request.location, TerrainLocation::Https { .. }));
        assert!(
            info(&["local.tif", "--stats", "full", "--sample-count", "20"])
                .request()
                .is_err()
        );
    }

    #[test]
    fn packed_sources_require_explicit_coverage_and_cannot_select_a_color_band() {
        let url = "https://example.test/{z}/{x}/{y}.png";
        assert!(
            Cli::try_parse_from(["carto", "terrain", "info", url, "--encoding", "terrarium"])
                .is_err()
        );
        let args = [
            url,
            "--encoding",
            "terrarium",
            "--zoom",
            "12",
            "--tiles",
            "2133,1454,2134,1454",
        ];
        let (request, _) = info(&args).request().unwrap();
        assert_eq!(
            request.tile_selection.unwrap(),
            TerrainTileSelection {
                zoom: 12,
                min_x: 2133,
                min_y: 1454,
                max_x: 2134,
                max_y: 1454,
            }
        );
        let mut invalid = args.to_vec();
        invalid.extend_from_slice(&["--band", "2"]);
        assert!(info(&invalid).request().is_err());
        assert!(parse_tiles("2,1,1,3").is_err());
        assert!(parse_tiles("0,0,1").is_err());
    }
}
