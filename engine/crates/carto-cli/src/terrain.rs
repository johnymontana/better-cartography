//! Argument and output adapter for the shared read-only elevation provider.
use anyhow::{Context, Result, bail};
use carto_core::Crs;
use carto_core::terrain::{TerrainEncoding, TerrainLocation, VerticalUnit};
use carto_session::terrain::{
    StatsMode, TerrainReadControl, TerrainResolver, TerrainSourceInfo, TerrainSourceRequest,
    TerrainTileSelection, inspect_elevation_source,
};
use clap::{Args, Subcommand, ValueEnum};
mod authoring;
mod classes;
mod contours;

#[derive(Subcommand)]
pub enum TerrainAction {
    /// Read elevation metadata and sampled heights; full statistics are opt-in.
    Info(InfoArgs),
    /// Generate ordinary contour vectors from a prepared terrain layer.
    Contours(contours::ContourArgs),
    /// Generate physical slope/aspect class polygons with exact cell boundaries.
    Classes(classes::ClassArgs),
    /// Stream a typed terrain graph from a prepared DEM, without document edits.
    Run(RunArgs),
    /// Stream a procedural 100M-cell classic workload and report stage timings.
    Benchmark(BenchmarkArgs),
    /// Verify the compiled kernel embedded in this executable (no GPU required).
    KernelInfo,
    /// Emit the six versioned Classic/Swiss generalization starter presets.
    Presets,
    /// Edit a terrain document through shared commands; successful edits save once.
    Project(authoring::ProjectArgs),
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
    let args = match action {
        TerrainAction::Info(args) => args,
        TerrainAction::Contours(args) => return contours::run(args),
        TerrainAction::Classes(args) => return classes::run(args),
        TerrainAction::Run(args) => return run_classic(args),
        TerrainAction::Benchmark(args) => return run_benchmark(args),
        TerrainAction::KernelInfo => {
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &carto_session::terrain_execution::compiled_kernel_info()
                )?
            );
            return Ok(());
        }
        TerrainAction::Presets => {
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &carto_session::terrain::builtin_generalization_presets()?
                )?
            );
            return Ok(());
        }
        TerrainAction::Project(args) => return authoring::run(args),
    };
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

#[derive(Clone, Copy, ValueEnum)]
enum ExecutionBackend {
    Cpu,
    Auto,
    Metal,
}
impl ExecutionBackend {
    fn backend(self) -> carto_session::terrain_execution::Backend {
        use carto_session::terrain_execution::Backend;
        match self {
            Self::Cpu => Backend::Cpu,
            Self::Auto => Backend::Auto,
            Self::Metal => Backend::RequireMetal,
        }
    }
}
#[derive(Args)]
pub struct BenchmarkArgs {
    #[arg(long, default_value_t = 10000)]
    width: u64,
    #[arg(long, default_value_t = 10000)]
    height: u64,
    #[arg(long, default_value_t = 512)]
    tile_size: u32,
    #[arg(long, value_enum, default_value = "auto")]
    backend: ExecutionBackend,
    #[arg(long, default_value_t = 256)]
    budget_mib: u64,
}
fn run_benchmark(a: BenchmarkArgs) -> Result<()> {
    let bytes = a
        .budget_mib
        .checked_mul(1024 * 1024)
        .context("budget overflow")?;
    let report = carto_session::terrain_execution::benchmark(
        a.width,
        a.height,
        a.tile_size,
        a.backend.backend(),
        bytes,
        carto_session::terrain_execution::physical_memory_bytes()?,
    )?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
#[derive(Args)]
pub struct RunArgs {
    /// Typed TerrainPipeline JSON with a Color output. Omit to retain legacy classic.
    #[arg(long)]
    pipeline: Option<std::path::PathBuf>,
    source: String,
    /// Stored cartographic scale denominator; independent of cell size/zoom/DPI.
    #[arg(long, default_value_t = 25000.0)]
    map_scale: f64,
    #[arg(long, value_enum)]
    vertical_unit: UnitArg,
    #[arg(long)]
    processing_crs: String,
    #[arg(long, allow_hyphen_values = true)]
    origin_x: f64,
    #[arg(long, allow_hyphen_values = true)]
    origin_y: f64,
    #[arg(long)]
    resolution: f64,
    #[arg(long)]
    width: u64,
    #[arg(long)]
    height: u64,
    #[arg(long, default_value_t = 512)]
    tile_size: u32,
    #[arg(long, value_enum, default_value = "auto")]
    backend: ExecutionBackend,
    #[arg(long, default_value_t = 256)]
    budget_mib: u64,
}
fn read_pipeline(path: &std::path::Path) -> Result<carto_core::terrain::TerrainPipeline> {
    use std::io::Read;
    const MAX_BYTES: u64 = 16 * 1024 * 1024;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .context("open terrain pipeline")?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .context("read terrain pipeline")?;
    if bytes.len() as u64 > MAX_BYTES {
        bail!("terrain pipeline JSON exceeds 16 MiB");
    }
    let pipeline: carto_core::terrain::TerrainPipeline =
        serde_json::from_slice(&bytes).context("decode typed terrain pipeline")?;
    pipeline
        .validate()
        .map_err(|errors| anyhow::anyhow!("invalid terrain pipeline: {errors:?}"))?;
    Ok(pipeline)
}

fn run_classic(a: RunArgs) -> Result<()> {
    use carto_core::terrain::{
        FootprintCubicV1, ProcessingGrid, TerrainPreprocessing, TerrainResampling, TerrainValues,
    };
    use carto_session::terrain::{TerrainPrepareRequest, prepare_elevation_sources};
    // Fail malformed graphs/parameters before source inspection or network I/O.
    let pipeline = a.pipeline.as_deref().map(read_pipeline).transpose()?;
    if !a.map_scale.is_finite() || a.map_scale <= 0.0 {
        bail!("map scale must be positive and finite");
    }
    let mut source = TerrainSourceRequest::linked(a.source.clone());
    if a.source.starts_with("https://") {
        source.location = TerrainLocation::Https { url: a.source };
    }
    source.vertical_unit = Some(match a.vertical_unit {
        UnitArg::Metres => VerticalUnit::Metres,
        UnitArg::InternationalFeet => VerticalUnit::InternationalFeet,
        UnitArg::UsSurveyFeet => VerticalUnit::UsSurveyFeet,
    });
    let budget = carto_session::terrain_execution::TerrainMemoryBudget::new(
        a.budget_mib
            .checked_mul(1024 * 1024)
            .context("budget overflow")?,
        carto_session::terrain_execution::physical_memory_bytes()?,
    )?;
    let control = budget.control();
    let request = TerrainPrepareRequest {
        sources: vec![source],
        grid: ProcessingGrid {
            crs: Crs::parse_auth_string(&a.processing_crs),
            origin: [a.origin_x, a.origin_y],
            resolution_m: a.resolution,
            width: a.width,
            height: a.height,
        },
        preprocessing: TerrainPreprocessing {
            resampling: TerrainResampling::FootprintCubicV1(FootprintCubicV1 {
                max_axis_samples: 256,
                max_contributors: 65536,
                max_stencil_residual_px: 0.01,
            }),
            void_fill: None,
        },
    };
    let started = std::time::Instant::now();
    let prepared = prepare_elevation_sources(&request, &TerrainResolver::default(), &control)?;
    let preparation_ns = started.elapsed().as_nanos();
    let mut checksum = 0.0f64;
    let mut cells = 0u64;
    let mut tiles = 0u64;
    let mut source_ns = 0u64;
    let mut gpu_ns = 0u64;
    let mut fallbacks = Vec::new();
    let sink = |result: carto_session::terrain_execution::TerrainExecution| {
        tiles += 1;
        source_ns += result.stats.source_ns;
        for node in result.stats.nodes {
            gpu_ns += node.gpu_ns;
            if let Some(reason) = node.fallback
                && !fallbacks.contains(&reason)
            {
                fallbacks.push(reason);
            }
        }
        if let TerrainValues::Color(values) = &result.tile.values {
            for (value, valid) in values.iter().zip(&result.tile.valid) {
                if *valid {
                    cells += 1;
                    checksum += value[0] as f64;
                }
            }
        }
        Ok(())
    };
    if let Some(pipeline) = pipeline {
        carto_session::terrain_execution::execute_prepared_pipeline_with_options(
            &prepared,
            pipeline,
            a.tile_size,
            a.backend.backend(),
            carto_session::terrain_execution::TerrainExecutionOptions {
                map_scale_denominator: a.map_scale,
                quality: carto_core::terrain::TerrainQuality::Final,
            },
            &control,
            sink,
        )?;
    } else {
        carto_session::terrain_execution::execute_prepared_classic(
            &prepared,
            a.tile_size,
            a.backend.backend(),
            &control,
            sink,
        )?;
    }
    println!(
        "{}",
        serde_json::to_string_pretty(
            &serde_json::json!({"map_scale_denominator":a.map_scale,"quality":"final","tiles":tiles,"valid_cells":cells,"checksum":checksum,"preparation_ns":preparation_ns,"source_read_warp_ns":source_ns,"gpu_ns":gpu_ns,"peak_terrain_bytes":control.peak_bytes(),"budget_bytes":budget.limit(),"fallbacks":fallbacks,"kernel_identity":carto_session::terrain_execution::compiled_kernel_identity()})
        )?
    );
    Ok(())
}

#[cfg(test)]
mod pipeline_run_tests {
    use super::*;
    use crate::{Cli, Command};
    use clap::Parser;
    #[test]
    fn run_accepts_an_explicit_typed_graph_without_changing_legacy_default() {
        let args = [
            "carto",
            "terrain",
            "run",
            "dem.tif",
            "--vertical-unit",
            "metres",
            "--processing-crs",
            "EPSG:2056",
            "--origin-x",
            "0",
            "--origin-y",
            "0",
            "--resolution",
            "30",
            "--width",
            "10",
            "--height",
            "10",
        ];
        let c = Cli::try_parse_from(args).unwrap();
        let Command::Terrain {
            action: TerrainAction::Run(a),
        } = c.command
        else {
            panic!()
        };
        assert!(a.pipeline.is_none());
        let c = Cli::try_parse_from(args.into_iter().chain(["--pipeline", "mark.json"])).unwrap();
        let Command::Terrain {
            action: TerrainAction::Run(a),
        } = c.command
        else {
            panic!()
        };
        assert_eq!(a.pipeline.unwrap(), std::path::PathBuf::from("mark.json"));
    }
}
