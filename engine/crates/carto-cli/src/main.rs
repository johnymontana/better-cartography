//! `carto`: headless access to the engine for CI, docs, batch export and
//! agent evals. Every subcommand maps onto `carto-session` or `carto-data`.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use carto_session::{
    Bbox, Color, ExportSize, RasterExportOptions, RasterFormat, SimpleLabel, SimpleStyle,
    SvgExportOptions, SvgUnit, TiffCompression,
};
use carto_session::{
    CellValue, LayerSchema, LayerSummary, MAX_PAGE_ROWS, Session, SortSpec, StyleSqlKind,
    TablePage, TableQuery,
};
use clap::{ArgGroup, Args, Parser, Subcommand, ValueEnum};

mod art;
mod art_appearance;
mod art_frame;
mod art_frame_override;
mod art_terrain_frame;
mod visibility;
// `carto art grid` (#872).
mod art_frame_grid;
mod art_image;
mod art_text;
mod image_links;
// `carto art text-style` (#867).
mod art_text_style;
mod art_transform;
// `carto art group|ungroup|reparent` (#855).
mod art_group;
// Clipping groups of page artwork (#879).
mod art_clip;
// Opacity and luminance masks of page artwork (#882).
mod art_mask;
// Compound paths and path booleans (#873).
mod art_boolean;
// `carto art node …` and `carto art path …`: node editing (#861).
mod art_path_edit;
// Drop shadows and blurs of page artwork (#885).
mod art_effect;
// Editable SVG import with a compatibility report (#907).
mod art_svg;
mod derived;
mod freeze;
mod raster_prepare;
// Offset path and outline stroke (#889).
mod art_offset;
mod capability;
mod catalog;
mod catalog_3dep;
mod catalog_compare;
mod catalog_natural_earth;
mod catalog_propose;
mod catalog_recipe;
mod changeset;
mod color;
mod color_profile;
mod eval;
mod feature;
mod fonts;
mod interrupt;
mod jobs;
mod label_tidy;
mod page;
mod page_attribution;
mod page_legend;
mod page_north_arrow;
mod page_scale_bar;
mod print_delivery;
mod proposal;
mod publish;
mod scene;
mod scene_compat;
mod scene_feature;
mod scene_handoff;
mod scene_links;
mod scene_profile;
mod scene_repair;
mod scene_transfer;
mod scene_view;
mod terrain;

#[derive(Parser)]
#[command(name = "carto", version, about = "Better Cartography engine CLI")]
struct Cli {
    /// Print each change a mutating command commits as one JSON line on
    /// stdout (`{"revision":…,"origin":"cli",…}`), just before the package
    /// is saved: after what the command prints before saving, before the
    /// line it prints once the save succeeded. `export` prints each job
    /// event (`{"sequence":…,"id":…,"state":…}`) as one JSON line as well.
    #[arg(long, global = true)]
    events: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Manage Reader publish profiles, check a project or inspect published maps.
    Publish {
        #[command(subcommand)]
        action: publish::PublishAction,
    },
    /// Describe and generate field return files.
    Field {
        #[command(subcommand)]
        action: publish::FieldAction,
    },
    /// Inspect print findings at one package revision.
    Preflight {
        package: PathBuf,
        #[arg(long, default_value="pdfx4", value_parser=["pdfx4","proof"])]
        profile: String,
        /// One page's UUID or 1-based number. Omit to inspect all pages.
        #[arg(long)]
        page: Option<String>,
        /// PDF/X output profile. Defaults to the document's working CMYK profile.
        #[arg(long)]
        output_intent: Option<String>,
        /// Physical sampling resolution for PDF effect regions.
        #[arg(long)]
        effect_dpi: Option<f64>,
        /// Analyze PDF effect regions in the media box including bleed.
        #[arg(long)]
        include_bleed: bool,
        #[arg(long)]
        json: bool,
    },
    /// List, create or rename 3D terrain scenes independently of page layouts.
    Scene {
        #[command(subcommand)]
        action: scene::SceneAction,
    },
    /// Inspect physical elevation sources without changing a project.
    Terrain {
        #[command(subcommand)]
        action: terrain::TerrainAction,
    },
    /// Create an empty .bcarto package.
    New {
        package: PathBuf,
        #[arg(long, default_value = "Untitled Map")]
        name: String,
        /// Map CRS, e.g. EPSG:3857 (default), EPSG:8857 (Equal Earth) or a PROJ string.
        #[arg(long)]
        crs: Option<String>,
    },
    /// Inspect a package without opening it.
    Package {
        #[command(subcommand)]
        action: PackageAction,
    },
    /// Add a layer to a package: a vector file is imported into it, a GDAL
    /// raster (a GeoTIFF, or an http(s):// URL of a cloud-optimized one) is
    /// read in place, by its absolute path.
    Add {
        package: PathBuf,
        #[arg(required_unless_present_any = ["xyz", "mvt", "pmtiles"], conflicts_with_all = ["xyz", "mvt", "pmtiles", "all_layers", "source_layer", "min_zoom", "max_zoom", "tile_size", "subdomains", "attribution"])]
        file: Option<PathBuf>,
        #[arg(long, conflicts_with_all = ["file", "mvt", "pmtiles"], group = "tile_source")]
        xyz: Option<String>,
        /// MVT template; properties are available to style SQL as properties->>'key'.
        #[arg(long, conflicts_with_all = ["file", "xyz", "pmtiles"], requires = "source_layer", group = "tile_source")]
        mvt: Option<String>,
        /// Local or remote PMTiles v3 archive; its header determines vector/raster.
        #[arg(long, conflicts_with_all = ["file", "xyz", "mvt"], group = "tile_source")]
        pmtiles: Option<String>,
        #[arg(long, requires = "tile_source", conflicts_with_all = ["xyz", "all_layers"])]
        source_layer: Option<String>,
        #[arg(long, requires = "pmtiles", conflicts_with = "source_layer")]
        all_layers: bool,
        #[arg(long)]
        name: Option<String>,
        #[arg(long, requires = "tile_source")]
        min_zoom: Option<u8>,
        #[arg(long, requires = "tile_source")]
        max_zoom: Option<u8>,
        #[arg(long, requires = "xyz", conflicts_with_all = ["mvt", "pmtiles"])]
        tile_size: Option<u32>,
        #[arg(long, requires = "xyz", conflicts_with_all = ["mvt", "pmtiles"], value_delimiter = ',')]
        subdomains: Vec<String>,
        #[arg(long, requires = "tile_source")]
        attribution: Option<String>,
    },
    /// Inspect a PMTiles archive's header and declared vector layers.
    Tiles {
        #[command(subcommand)]
        action: TilesAction,
    },
    /// List the layer tree of a package in drawing order (first drawn first,
    /// at the bottom), groups indented, with opacity, blend mode, lock,
    /// protection from the assistant and scale range where they are not the
    /// defaults.
    Layers { package: PathBuf },
    /// Without a layer: the document's identity and revisions
    /// (`document_id`, `parent_document_id`, `revision`, `schema_version`,
    /// `name`, `crs`, then `layer <id> revision <n> <name>` per layer, in
    /// drawing order). With a layer: its columns with their DuckDB types
    /// (the names style SQL can use), the geometry column marked, then its
    /// row count and CRS.
    Describe {
        package: PathBuf,
        /// Layer id, as printed by `carto layers`.
        layer: Option<String>,
        /// Print the document card as one JSON object (without a layer).
        #[arg(long)]
        json: bool,
    },
    /// Print a page of a vector layer's attribute table: the feature id and
    /// every column but the geometry, sorted and filtered, with a footer
    /// `rows 1–20 of 177`. The filter is checked as style SQL is and nothing
    /// is written.
    Table {
        package: PathBuf,
        /// Layer id, as printed by `carto layers`.
        layer: String,
        /// Rows to print, 1 to 1000.
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u32).range(1..=i64::from(MAX_PAGE_ROWS)))]
        limit: u32,
        /// Rows to skip first.
        #[arg(long, default_value_t = 0)]
        offset: u64,
        /// Column to sort by, `NULL`s last; `COL:desc` sorts descending.
        #[arg(long, value_parser = parse_sort)]
        sort: Option<SortSpec>,
        /// SQL condition on the layer's columns, e.g. "CONTINENT = 'Africa'".
        #[arg(long)]
        filter: Option<String>,
        /// Print one JSON object per row instead, as `carto sql` does.
        #[arg(long)]
        json: bool,
    },
    /// Print a package's map CRS, or change it and zoom to the data
    /// (`carto crs <package> [crs]`); or search the CRS catalog, suggest
    /// projections for a package's data, or preview one.
    Crs(CrsArgs),
    /// Render a package's current view to PNG. Visible terrain requires
    /// `carto export`, which prepares the complete Final relief scene.
    Render {
        package: PathBuf,
        #[arg(long, short)]
        out: PathBuf,
        #[arg(long, default_value_t = 1600)]
        width: u32,
        #[arg(long, default_value_t = 1000)]
        height: u32,
        /// Draw with the GPU (Skia's Metal backend, the app canvas's path)
        /// into an offscreen texture and read it back, instead of the CPU
        /// raster. Needs a Metal device. Visible terrain requires `carto export`.
        #[arg(long)]
        gpu: bool,
        /// Render this extent instead of the package's view, in map CRS
        /// units: minx,miny,maxx,maxy (e.g. --extent=-2e6,4e6,3e6,7e6 in Web
        /// Mercator). It is widened to the image's aspect ratio; the package
        /// is not changed.
        #[arg(long, value_parser = parse_extent, allow_hyphen_values = true)]
        extent: Option<Bbox>,
    },
    /// Describe a raster or vector file through GDAL.
    Info { file: PathBuf },
    /// Import a vector file into a standalone DuckDB database.
    Import {
        file: PathBuf,
        #[arg(long)]
        db: PathBuf,
        #[arg(long)]
        table: Option<String>,
    },
    /// Run one guarded SELECT and print bounded JSON lines (1000 rows/256 KiB).
    /// Truncation is reported as structured metadata on stderr; use narrower
    /// SELECT projections/filters or explicit SQL pagination to retrieve more.
    Sql {
        #[arg(long)]
        db: PathBuf,
        query: String,
    },
    /// Print or change a vector layer's style.
    Style {
        #[command(subcommand)]
        action: StyleAction,
    },
    /// List, set or clear a vector layer's label overrides: labels placed,
    /// turned, hidden or reworded by hand, per feature.
    Label {
        #[command(subcommand)]
        action: LabelAction,
    },
    /// Add a file to a package's assets (`assets/`), such as an SVG for an
    /// SVG marker, or list them.
    Asset {
        #[command(subcommand)]
        action: AssetAction,
    },
    /// Join columns from a CSV, Parquet or OGR table file into a layer by key.
    Join {
        package: PathBuf,
        layer: String,
        file: PathBuf,
        /// Layer key, optionally followed by =FILEKEY (otherwise the same name).
        #[arg(long, value_parser = parse_join_keys)]
        on: (String, String),
        /// Comma-separated source columns; by default every non-key column.
        #[arg(long, value_delimiter = ',')]
        columns: Option<Vec<String>>,
        /// Prefix for every added column; default prefixes only name collisions.
        #[arg(long)]
        prefix: Option<String>,
    },
    /// Field calculator: add, recompute or drop a column of a vector
    /// layer's table with a SQL expression, and save the package.
    Column {
        #[command(subcommand)]
        action: ColumnAction,
    },
    /// Change a layer (`carto layer <package> <layer> --opacity 0.5 …`), or
    /// move, group or ungroup layers, and save the package.
    Layer(LayerArgs),
    /// Export a package's current view (or --extent) to SVG (one group per
    /// layer, feature ids, real text), PNG, GeoTIFF (8 or 16 bits) or JPEG.
    /// Relief is streamed in bounded tiles. Export refuses requests exceeding
    /// the shared memory/work limits (e.g. --page 594x841 --dpi 300 for A1).
    Export {
        package: PathBuf,
        #[arg(long, short)]
        out: PathBuf,
        /// Output format; by default taken from the extension of --out.
        #[arg(long, value_enum)]
        format: Option<ExportFormat>,
        /// Page width in scene units: pixels for PNG, TIFF and JPEG, points (or CSS pixels)
        /// for SVG. The engine refuses a zero width or height, as `Engine.export_svg`
        /// does, so the rule is not repeated here.
        #[arg(long, default_value_t = 1600, conflicts_with = "page")]
        width: u32,
        #[arg(long, default_value_t = 1000, conflicts_with = "page")]
        height: u32,
        /// Export this extent instead of the package's view: `all` for every
        /// layer (the extent Zoom to All shows), or minx,miny,maxx,maxy in
        /// map CRS units. It is widened to the page's aspect ratio, never
        /// cropped; the package is not changed.
        #[arg(long, value_parser = parse_export_extent, allow_hyphen_values = true)]
        extent: Option<ExportExtent>,
        /// Export only this terrain layer UUID as color relief at opacity 1,
        /// without map overlays or inherited group effects.
        #[arg(long)]
        terrain_layer: Option<String>,
        /// Emit bounded shared-export phase timings as one JSON stderr row.
        /// Includes partial spans on failure. Does not enable the legacy M1 path.
        #[arg(long)]
        timings: bool,
        /// The export job's idempotency key (#497): a second export of the same
        /// document with the key starts nothing, from this or any other process
        /// (the app's included) that journals its jobs (#538). It prints
        /// `existing job <id> <state>` and `wrote <path>` per published output;
        /// exit 1, with the job's diagnostic, when that job failed, was
        /// cancelled or ended with an unknown effect. Two processes racing the
        /// same new key both run.
        #[arg(long)]
        idempotency_key: Option<String>,
        #[command(flatten)]
        svg: SvgArgs,
        #[command(flatten)]
        raster: RasterArgs,
    },
    /// Check eval tasks and fixture recipes, and generate fixture packages
    /// (#498); `carto eval run` is the headless runner's (#331).
    Eval {
        #[command(subcommand)]
        action: eval::EvalAction,
    },
    /// List and describe the operations of the capability manifest, or run
    /// one on a package by id with JSON arguments (`carto capability invoke
    /// m.bcarto layer.tree.list`), printing its outcome.
    Capability {
        #[command(subcommand)]
        action: capability::CapabilityAction,
    },
    /// Agent change-sets (#44): `carto changeset apply` prepares a set of
    /// edits and commits them as one undo step after checking that they
    /// still apply.
    /// Stage, compare and explicitly apply/discard a proposal in one process.
    Proposal(proposal::ProposalArgs),
    Changeset {
        #[command(subcommand)]
        action: changeset::ChangesetAction,
    },
    /// The jobs of a package's document (#497): `carto job list|cancel`.
    /// Every process's jobs are read from the job journal (#538,
    /// `$CARTO_JOB_JOURNAL_DIR`, default `~/Library/Application
    /// Support/Better Cartography/Jobs`); a job of a process that is gone
    /// before it reported an end lists `unknown_effect`. The explicit CLI
    /// cancel command reaches an exact live owner through an authenticated
    /// local socket; acknowledgement and physical teardown are separate.
    Job {
        #[command(subcommand)]
        action: jobs::JobAction,
    },
    /// Search, describe and plan acquisitions from the data catalog bundled
    /// with the engine (#51): offline inspections that send nothing and save
    /// nothing. `--json` prints the engine's JSON exactly.
    Catalog {
        #[command(subcommand)]
        action: catalog::CatalogAction,
    },
    /// The pages of a package (#837): `carto page add|list|set`, and
    /// `carto page export` to PNG or SVG (#840). Lengths are
    /// `<number>(mm|in|pt)`, a bare number meaning points; `--json` prints
    /// the engine's JSON exactly.
    Page {
        #[command(subcommand)]
        action: page::PageAction,
    },
    /// Artwork on a package's pages (#837, #842, #845): `carto art add rect|path|text`, `list`, `get`, `set`, `remove`,
    /// in page lengths from the trim box's top-left corner, y down.
    Art {
        #[command(subcommand)]
        action: art::ArtAction,
    },
    /// Prepare, apply or cancel a snapshot of live layers as editable page art.
    Freeze {
        #[command(subcommand)]
        action: freeze::Action,
    },
    /// Crop, mask or reproject a local GeoTIFF and review the result (#450).
    RasterPrepare {
        #[command(subcommand)]
        action: raster_prepare::Action,
    },
    /// Check geometry and preview or publish a vector process, extract or repair.
    Derived {
        #[command(subcommand)]
        action: derived::Action,
    },
    /// Tagged colour (#854): `carto color swatch add|list|set|remove`, the
    /// document's sRGB, CMYK and spot-ink swatches; `carto color profile
    /// show|assign|convert`, its ICC colour profiles (#860).
    Color {
        #[command(subcommand)]
        action: color::ColorAction,
    },
    /// Inspect or edit the document's planned visibility analysis (#990).
    Visibility {
        #[command(subcommand)]
        action: visibility::VisibilityAction,
    },
    /// Per-feature overrides (#876): `carto feature override
    /// set|get|remove|list`, one feature recoloured, hidden or its symbol
    /// moved, layer-wide or in one map frame, its geometry unchanged.
    Feature {
        #[command(subcommand)]
        action: feature::FeatureAction,
    },
    /// Fonts (#862): `carto fonts report` (what a package's text asks for
    /// and is set in: substituted families, fallback runs, missing glyphs)
    /// and `carto fonts replace` (one family set in another).
    Fonts {
        #[command(subcommand)]
        action: fonts::FontsAction,
    },
}

/// `carto export`'s SVG options. Those with a default are `Option`s so that
/// giving them with PNG or TIFF is refused rather than silently ignored.
#[derive(Args, Debug, Clone, PartialEq)]
struct SvgArgs {
    /// SVG: decimal places of coordinates, 0 to 6 (default 2); the engine
    /// (`SvgOptions::MAX_PRECISION`) refuses more.
    #[arg(long)]
    precision: Option<u8>,
    /// SVG: unit of the page size (default px); the viewBox stays in scene
    /// units.
    #[arg(long, value_enum)]
    unit: Option<Unit>,
    /// SVG: Illustrator profile (ids named after layers, and
    /// `<layer>.<feature id>`, which Illustrator shows in its Layers panel).
    #[arg(long)]
    illustrator: bool,
    /// SVG: write images as PNG files next to the SVG and link them,
    /// instead of embedding them.
    #[arg(long)]
    link_images: bool,
    /// SVG: write text as glyph outlines instead of `<text>`, for a file
    /// that must look the same without the fonts (the text can then no
    /// longer be edited as text).
    #[arg(long)]
    outline_text: bool,
}

impl SvgArgs {
    const DEFAULT_PRECISION: u8 = 2;

    /// The flags given that only SVG takes, for refusing them with rasters.
    fn given(&self) -> Vec<&'static str> {
        let flags = [
            ("--precision", self.precision.is_some()),
            ("--unit", self.unit.is_some()),
            ("--illustrator", self.illustrator),
            ("--link-images", self.link_images),
            ("--outline-text", self.outline_text),
        ];
        flags.iter().filter(|f| f.1).map(|f| f.0).collect()
    }

    fn options(&self, extent: Option<Bbox>) -> SvgExportOptions {
        SvgExportOptions {
            precision: self.precision.unwrap_or(Self::DEFAULT_PRECISION).into(),
            unit: self.unit.unwrap_or(Unit::Px).into(),
            illustrator: self.illustrator,
            link_images: self.link_images,
            outline_text: self.outline_text,
            extent,
        }
    }
}

/// Refuses the flags that an export to `format` would ignore, naming them.
fn check_export_flags(format: ExportFormat, svg: &SvgArgs, raster: &RasterArgs) -> Result<()> {
    let (ignored, applies_to) = match format {
        ExportFormat::Svg => (
            raster
                .given()
                .into_iter()
                .filter(|flag| !["--dpi", "--page", "--progress"].contains(flag))
                .collect(),
            "PNG, TIFF and JPEG",
        ),
        ExportFormat::Png | ExportFormat::Tiff | ExportFormat::Jpeg => (svg.given(), "SVG"),
    };
    match ignored.as_slice() {
        [] => Ok(()),
        [flag] => bail!("{flag} applies to {applies_to} only"),
        flags => bail!("{} apply to {applies_to} only", flags.join(", ")),
    }
}

/// `carto export`'s PNG, TIFF and JPEG options.
#[derive(Args, Debug, Clone, PartialEq)]
struct RasterArgs {
    /// Raster resolution, or SVG embedded-relief resolution, in dots per inch (default 72). With --width and
    /// --height the page is width × 72 / dpi points; style lengths are in
    /// points, so a higher dpi draws the same map with more pixels.
    #[arg(long)]
    dpi: Option<f64>,
    /// Page size in millimetres, WxH (e.g. 594x841 for A1), instead
    /// of --width and --height; needs --dpi.
    #[arg(long, value_parser = parse_page, requires = "dpi", value_name = "WxH")]
    page: Option<(f64, f64)>,
    /// PNG/TIFF: transparent instead of white paper (an alpha channel). A
    /// JPEG has no alpha channel and refuses it.
    #[arg(long)]
    transparent: bool,
    /// PNG/TIFF: also write a world file (<stem>.pgw or .tfw) and <stem>.prj.
    /// A JPEG always gets <stem>.jgw and <stem>.prj.
    #[arg(long, visible_alias = "tfw")]
    world_file: bool,
    /// TIFF: compression (default lzw; lzw and deflate use PREDICTOR=2).
    #[arg(long, value_enum)]
    compress: Option<Compress>,
    /// TIFF: bits per sample, 8 or 16 (default 8). 16 draws the map at 16
    /// bits and writes UInt16 bands.
    #[arg(long, value_parser = parse_bits)]
    bits: Option<u8>,
    /// JPEG: quality, 1 to 100 (default 85).
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=100))]
    quality: Option<u8>,
    /// Print completed strip/terrain-row progress on stderr.
    #[arg(long)]
    progress: bool,
}

impl RasterArgs {
    const DEFAULT_QUALITY: u8 = 85;

    /// The flags given that only rasters take, for refusing them with SVG.
    fn given(&self) -> Vec<&'static str> {
        let flags = [
            ("--dpi", self.dpi.is_some()),
            ("--page", self.page.is_some()),
            ("--transparent", self.transparent),
            ("--world-file", self.world_file),
            ("--compress", self.compress.is_some()),
            ("--bits", self.bits.is_some()),
            ("--quality", self.quality.is_some()),
            ("--progress", self.progress),
        ];
        flags.iter().filter(|f| f.1).map(|f| f.0).collect()
    }

    fn options(
        &self,
        format: ExportFormat,
        width: u32,
        height: u32,
        extent: Option<Bbox>,
    ) -> Result<RasterExportOptions> {
        if self.compress.is_some() && format != ExportFormat::Tiff {
            bail!("--compress applies to TIFF only");
        }
        if self.bits.is_some_and(|b| b != 8) && format != ExportFormat::Tiff {
            bail!("--bits 16 applies to TIFF only");
        }
        if self.quality.is_some() && format != ExportFormat::Jpeg {
            bail!("--quality applies to JPEG only");
        }
        let format = match format {
            ExportFormat::Png => RasterFormat::Png,
            ExportFormat::Tiff => RasterFormat::Tiff {
                compression: self.compress.unwrap_or(Compress::Lzw).into(),
            },
            ExportFormat::Jpeg => RasterFormat::Jpeg {
                quality: self.quality.unwrap_or(Self::DEFAULT_QUALITY),
            },
            ExportFormat::Svg => bail!("SVG is not a raster format"),
        };
        let dpi = self.dpi.unwrap_or(72.0);
        let size = match self.page {
            Some((width_mm, height_mm)) => ExportSize::Page {
                width_mm,
                height_mm,
                dpi,
            },
            None => ExportSize::Pixels { width, height, dpi },
        };
        Ok(RasterExportOptions {
            format,
            size,
            bits: self.bits.unwrap_or(8),
            background: (!self.transparent).then_some(Color::WHITE),
            world_file: self.world_file,
            extent,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Compress {
    Lzw,
    Deflate,
    None,
}

impl From<Compress> for TiffCompression {
    fn from(c: Compress) -> Self {
        match c {
            Compress::Lzw => TiffCompression::Lzw,
            Compress::Deflate => TiffCompression::Deflate,
            Compress::None => TiffCompression::None,
        }
    }
}

/// `--bits`: 8 or 16.
fn parse_bits(s: &str) -> Result<u8, String> {
    match s {
        "8" => Ok(8),
        "16" => Ok(16),
        _ => Err(format!("expected 8 or 16 bits a sample, got {s:?}")),
    }
}

/// `WxH` in millimetres, e.g. `594x841`.
fn parse_page(s: &str) -> Result<(f64, f64), String> {
    let (w, h) = s
        .split_once(['x', 'X', '×'])
        .ok_or_else(|| format!("expected WxH in millimetres, e.g. 594x841, got {s:?}"))?;
    let mm = |v: &str| -> Result<f64, String> {
        let v: f64 = v
            .trim()
            .parse()
            .map_err(|e| format!("expected WxH in millimetres: {e}"))?;
        if v.is_finite() && v > 0.0 {
            Ok(v)
        } else {
            Err("the page sides must be positive".into())
        }
    };
    Ok((mm(w)?, mm(h)?))
}

#[derive(Args)]
#[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
struct CrsArgs {
    #[command(subcommand)]
    action: Option<CrsAction>,
    #[command(flatten)]
    show: CrsShow,
}

/// `carto crs <package> [crs]`.
#[derive(Args)]
struct CrsShow {
    #[arg(required = true)]
    package: Option<PathBuf>,
    /// New CRS, e.g. EPSG:8857 (Equal Earth), ESRI:54030 (Robinson) or a PROJ string.
    crs: Option<String>,
}

#[derive(Subcommand)]
enum PackageAction {
    /// Check the minimum reader, consistency stamp and required files.
    Check {
        package: PathBuf,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum AssetAction {
    /// Copy a file into the package's assets under its file name, made
    /// unique (`pin-2.svg`) when one has that name, and print the name
    /// styles refer to it by: `{"type": "svg_marker", "asset": "pin.svg",
    /// "size": 14}`.
    Add { package: PathBuf, file: PathBuf },
    /// List the package's assets: name, kind and size in bytes.
    List { package: PathBuf },
    /// Inspect and manage user-authorized image links.
    Link {
        #[command(subcommand)]
        action: image_links::LinkAction,
    },
    /// Save a verified offline copy to a new package.
    Portable {
        package: PathBuf,
        destination: PathBuf,
        #[arg(long = "source")]
        sources: Vec<String>,
    },
}

#[derive(Subcommand)]
enum CrsAction {
    /// Search the CRSs of the PROJ database by code (2056, EPSG:2056) or by
    /// words of the name or area of use, best first.
    Search {
        #[arg(required = true, num_args = 1..)]
        query: Vec<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Suggest projections for a package's data, best first.
    Suggest { package: PathBuf },
    /// Render a package's data in a CRS to PNG without changing the package.
    Preview {
        package: PathBuf,
        /// E.g. EPSG:3031 or "+proj=laea +lat_0=45 +lon_0=10".
        crs: String,
        #[arg(long, short)]
        out: PathBuf,
        #[arg(long, default_value_t = 480)]
        width: u32,
        #[arg(long, default_value_t = 300)]
        height: u32,
    },
}

/// One line of `carto crs search`: the code, name, kind, then the area of
/// use, two spaces apart.
fn crs_line(e: &carto_session::CrsEntry) -> String {
    let mut line = format!("{}  {}  {}", e.crs, e.name, e.kind.as_str());
    if e.deprecated {
        line.push_str(" (deprecated)");
    }
    if let Some(area) = &e.area {
        line.push_str("  ");
        line.push_str(area);
    }
    line
}

fn crs_action(action: CrsAction) -> Result<()> {
    match action {
        CrsAction::Search { query, limit } => {
            let hits = carto_session::search_crs(&query.join(" "), limit);
            if hits.is_empty() {
                bail!("no CRS matches “{}”", query.join(" "));
            }
            for e in hits {
                println!("{}", crs_line(&e));
            }
        }
        CrsAction::Suggest { package } => {
            let s = open_cli_session(&package)?;
            for suggestion in s.suggest_crs().context("suggesting projections")? {
                println!(
                    "{}  {}  {}",
                    suggestion.crs, suggestion.name, suggestion.reason
                );
            }
        }
        CrsAction::Preview {
            package,
            crs,
            out,
            width,
            height,
        } => {
            let s = open_cli_session(&package)?;
            let png = s
                .preview_in_crs(&crs, width, height)
                .context("rendering the preview")?;
            std::fs::write(&out, png).with_context(|| format!("writing {}", out.display()))?;
            println!("wrote {} ({width}×{height})", out.display());
        }
    }
    Ok(())
}

#[derive(Args)]
#[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
struct LayerArgs {
    #[command(subcommand)]
    action: Option<LayerAction>,
    #[command(flatten)]
    edit: LayerEdit,
}

/// `carto layer <package> <layer> [changes]`. A locked layer (or one in a
/// locked group) takes only `--unlock`, which applies first; `--lock`
/// applies last. `--protect-from-assistant` and `--allow-assistant` work on
/// locked layers too: protection is a permission, not an edit.
#[derive(Args)]
#[command(group(
    ArgGroup::new("change")
        .required(true)
        .multiple(true)
        .args([
            "name", "show", "hide", "opacity", "blend", "lock", "unlock", "min_scale", "max_scale",
            "protect_from_assistant", "allow_assistant"
        ])
))]
struct LayerEdit {
    #[arg(required = true)]
    package: Option<PathBuf>,
    /// Layer id, as printed by `carto layers`.
    #[arg(required = true)]
    layer: Option<String>,
    /// Rename the layer.
    #[arg(long)]
    name: Option<String>,
    /// Show the layer (works on locked layers too).
    #[arg(long, conflicts_with = "hide")]
    show: bool,
    /// Hide the layer (works on locked layers too).
    #[arg(long)]
    hide: bool,
    /// Opacity from 0 (transparent) to 1; a group's applies to the group
    /// drawn as a whole.
    #[arg(long)]
    opacity: Option<f32>,
    /// Blend mode: normal, multiply, screen, overlay, darken, lighten,
    /// soft_light or hard_light.
    #[arg(long)]
    blend: Option<String>,
    /// Lock the layer: it can then only be shown, hidden and unlocked.
    #[arg(long, conflicts_with = "unlock")]
    lock: bool,
    /// Unlock the layer before making the other changes.
    #[arg(long)]
    unlock: bool,
    /// Protect the layer from the assistant: it asks before changing it.
    /// Your own edits are unaffected.
    #[arg(long, conflicts_with = "allow_assistant")]
    protect_from_assistant: bool,
    /// Allow the assistant to change the layer without asking again.
    #[arg(long)]
    allow_assistant: bool,
    /// Hide the layer when zoomed in beyond 1 : N (N or 1:N; `none` clears it).
    #[arg(long, value_name = "N", value_parser = parse_scale)]
    min_scale: Option<ScaleArg>,
    /// Hide the layer when zoomed out beyond 1 : N (N or 1:N; `none` clears it).
    #[arg(long, value_name = "N", value_parser = parse_scale)]
    max_scale: Option<ScaleArg>,
}

#[derive(Subcommand)]
enum LayerAction {
    /// Inspect a layer's effect stack or apply one revision-bound edit.
    Effects {
        package: PathBuf,
        layer: String,
        /// A typed add, set or remove operation, as in art.schema.json.
        #[arg(long, requires = "revision")]
        edit: Option<String>,
        #[arg(long, requires = "edit")]
        revision: Option<u64>,
    },
    /// Move a layer to a position at the top level or in a group.
    Move {
        package: PathBuf,
        /// Layer id, as printed by `carto layers`.
        layer: String,
        /// The group to move into (a layer id); the top level when left out.
        #[arg(long)]
        parent: Option<String>,
        /// Where the layer ends up among its new siblings: 0 is drawn first
        /// (at the bottom); past the end is the end.
        #[arg(long)]
        index: usize,
    },
    /// Put layers into a new group, at the place of the first of them in
    /// drawing order.
    Group {
        package: PathBuf,
        /// Layer ids, as printed by `carto layers`.
        #[arg(required = true)]
        layers: Vec<String>,
        #[arg(long, default_value = "Group")]
        name: String,
    },
    /// Replace a group by its children, in its place.
    Ungroup {
        package: PathBuf,
        /// The group's id, as printed by `carto layers`.
        layer: String,
    },
    /// Remove layers (a group with what is in it), as one undo step.
    Remove {
        package: PathBuf,
        /// Layer ids, as printed by `carto layers`.
        #[arg(required = true)]
        layers: Vec<String>,
    },
}

/// A scale denominator for `--min-scale`/`--max-scale`; `None` clears it.
#[derive(Debug, Clone, Copy)]
struct ScaleArg(Option<f64>);

/// `250000`, `1:250000`, `1:250_000`, `2.5e5` or `none`.
fn parse_scale(s: &str) -> Result<ScaleArg, String> {
    let trimmed = s.trim();
    if trimmed.eq_ignore_ascii_case("none") {
        return Ok(ScaleArg(None));
    }
    let n = trimmed.strip_prefix("1:").unwrap_or(trimmed).trim();
    n.replace(['_', ','], "")
        .parse::<f64>()
        .map(|v| ScaleArg(Some(v)))
        .map_err(|_| format!("expected N or 1:N (e.g. 250000 or 1:250000) or none, not “{s}”"))
}

/// A scale denominator without float noise: `250000`, `2500.5`.
fn scale_text(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{n:.0}")
    } else {
        n.to_string()
    }
}

/// One `carto layers` line: indent, visibility, name, kind, id, then the
/// properties that differ from the defaults.
fn layer_line(l: &LayerSummary) -> String {
    let indent = "  ".repeat(l.depth as usize);
    let vis = if l.visible { "●" } else { "○" };
    let mut line = format!("{indent}{vis} {} [{}] {}", l.name, l.kind, l.id);
    if let Some(attribution) = &l.attribution {
        line += &format!(" attribution={attribution:?}");
    }
    if l.opacity != 1.0 {
        line += &format!(" opacity={}", l.opacity);
    }
    if l.blend != "normal" {
        line += &format!(" blend={}", l.blend);
    }
    if l.locked {
        line += " locked";
    }
    if l.assistant_protected {
        line += " protected";
    }
    if l.min_scale.is_some() || l.max_scale.is_some() {
        line += &format!(" scale={}", scale_range_text(l.min_scale, l.max_scale));
    }
    line
}

/// `1:250000..1:5000000`, an open end left empty; `none` for no range.
fn scale_range_text(min: Option<f64>, max: Option<f64>) -> String {
    if min.is_none() && max.is_none() {
        return "none".into();
    }
    let end = |s: Option<f64>| {
        s.map(|n| format!("1:{}", scale_text(n)))
            .unwrap_or_default()
    };
    format!("{}..{}", end(min), end(max))
}

/// `carto layer <package> <layer> [changes]`: each change is one engine
/// step; the package is saved once, only when all of them succeeded and
/// something changed.
fn edit_layer(edit: LayerEdit, events: bool) -> Result<()> {
    let (Some(package), Some(layer)) = (edit.package, edit.layer) else {
        anyhow::bail!("give a package and a layer id");
    };
    let mut s = open_cli_session(&package)?;
    let mut changes = Vec::new();
    if edit.unlock && s.set_layer_locked(&layer, false).context("unlocking")? {
        changes.push("unlocked".to_string());
    }
    if edit.allow_assistant
        && s.set_layer_assistant_protected(&layer, false)
            .context("allowing assistant changes")?
    {
        changes.push("allowed assistant changes".to_string());
    }
    if let Some(name) = &edit.name
        && s.rename_layer(&layer, name).context("renaming")?
    {
        changes.push(format!("renamed to “{}”", name.trim()));
    }
    if (edit.show || edit.hide) && s.layer(&layer)?.visible != edit.show {
        s.set_layer_visibility(&layer, edit.show)
            .context("changing the visibility")?;
        changes.push(if edit.show { "shown" } else { "hidden" }.to_string());
    }
    if let Some(opacity) = edit.opacity
        && s.set_layer_opacity(&layer, opacity)
            .context("setting the opacity")?
    {
        changes.push(format!("opacity {opacity}"));
    }
    if let Some(blend) = &edit.blend
        && s.set_layer_blend(&layer, blend)
            .context("setting the blend mode")?
    {
        changes.push(format!("blend mode {}", s.layer(&layer)?.blend));
    }
    if edit.min_scale.is_some() || edit.max_scale.is_some() {
        let current = s.layer(&layer)?;
        let min = edit.min_scale.map_or(current.min_scale, |arg| arg.0);
        let max = edit.max_scale.map_or(current.max_scale, |arg| arg.0);
        if s.set_layer_scale_range(&layer, min, max)
            .context("setting the scale range")?
        {
            changes.push(format!("scale range {}", scale_range_text(min, max)));
        }
    }
    if edit.protect_from_assistant
        && s.set_layer_assistant_protected(&layer, true)
            .context("protecting from the assistant")?
    {
        changes.push("protected from assistant".to_string());
    }
    if edit.lock && s.set_layer_locked(&layer, true).context("locking")? {
        changes.push("locked".to_string());
    }
    let name = s.layer(&layer)?.name;
    if changes.is_empty() {
        println!("layer “{name}” is unchanged");
    } else {
        save_cli_session(&mut s, &package, events)?;
        println!("updated layer “{name}”: {}", changes.join(", "));
    }
    Ok(())
}

fn layer_action(action: LayerAction, events: bool) -> Result<()> {
    match action {
        LayerAction::Effects {
            package,
            layer,
            edit,
            revision,
        } => {
            let mut s = open_cli_session(&package)?;
            if let (Some(edit), Some(revision)) = (edit, revision) {
                let edit = serde_json::from_str(&edit)?;
                if s.layer_effect_edit(&layer, revision, edit)? {
                    save_cli_session(&mut s, &package, events)?;
                }
            }
            println!("{}", serde_json::to_string(&s.layer_effect_get(&layer)?)?);
        }
        LayerAction::Move {
            package,
            layer,
            parent,
            index,
        } => {
            let mut s = open_cli_session(&package)?;
            let name = s.layer(&layer)?.name;
            if s.move_layer(&layer, parent.as_deref(), index)
                .context("moving the layer")?
            {
                save_cli_session(&mut s, &package, events)?;
                println!("moved layer “{name}”");
            } else {
                println!("layer “{name}” is already there");
            }
        }
        LayerAction::Group {
            package,
            layers,
            name,
        } => {
            let mut s = open_cli_session(&package)?;
            let group = s.group_layers(&layers, &name).context("grouping")?;
            save_cli_session(&mut s, &package, events)?;
            println!("added group “{}” id={}", group.name, group.id);
        }
        LayerAction::Ungroup { package, layer } => {
            let mut s = open_cli_session(&package)?;
            let name = s.layer(&layer)?.name;
            s.ungroup_layer(&layer).context("ungrouping")?;
            save_cli_session(&mut s, &package, events)?;
            println!("ungrouped “{name}”");
        }
        LayerAction::Remove { package, layers } => {
            let mut s = open_cli_session(&package)?;
            let n = s.remove_layers(&layers).context("removing")?;
            save_cli_session(&mut s, &package, events)?;
            println!("removed {n} layer{}", if n == 1 { "" } else { "s" });
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ExportFormat {
    Svg,
    Png,
    Tiff,
    Jpeg,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum Unit {
    Px,
    Pt,
    Mm,
}

impl From<Unit> for SvgUnit {
    fn from(unit: Unit) -> Self {
        match unit {
            Unit::Px => SvgUnit::Px,
            Unit::Pt => SvgUnit::Pt,
            Unit::Mm => SvgUnit::Mm,
        }
    }
}

/// `--format`, or the format the output's extension names.
fn export_format(format: Option<ExportFormat>, out: &std::path::Path) -> Result<ExportFormat> {
    if let Some(format) = format {
        return Ok(format);
    }
    let ext = out
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase());
    match ext.as_deref() {
        Some("svg") => Ok(ExportFormat::Svg),
        Some("png") => Ok(ExportFormat::Png),
        Some("tif" | "tiff") => Ok(ExportFormat::Tiff),
        Some("jpg" | "jpeg") => Ok(ExportFormat::Jpeg),
        _ => bail!(
            "cannot tell the format of {} from its extension; pass --format svg, png, tiff or jpeg",
            out.display()
        ),
    }
}

#[derive(Subcommand)]
enum StyleAction {
    /// Print a layer's style as JSON.
    Get {
        package: PathBuf,
        /// Layer id, as printed by `carto layers`.
        layer: String,
    },
    /// Change a layer's style and save the package: replace it with JSON, or
    /// set the fill colour, stroke colour and stroke width of its first rule.
    #[command(group(
        ArgGroup::new("change")
            .required(true)
            .multiple(true)
            .args(["json", "fill", "stroke", "width"])
    ))]
    Set {
        package: PathBuf,
        /// Layer id, as printed by `carto layers`.
        layer: String,
        /// Replace the whole style with JSON: inline (starting with `{`), or
        /// read from this file (`-` for stdin). A raster layer takes a raster
        /// style, e.g. '{"bands":{"type":"single_band","ramp":"hypsometric"}}'.
        #[arg(long, conflicts_with_all = ["fill", "stroke", "width"])]
        json: Option<PathBuf>,
        /// Fill colour: ff0000, '#ff0000' or '#ff000080' (quote a leading #).
        #[arg(long, value_parser = parse_color)]
        fill: Option<Color>,
        /// Stroke colour, in the same forms as --fill.
        #[arg(long, value_parser = parse_color)]
        stroke: Option<Color>,
        /// Stroke width in points.
        #[arg(long)]
        width: Option<f64>,
    },
    /// Check style SQL against a layer's table without running it: print
    /// `ok`, or DuckDB's objection on stderr and exit 1.
    Check(StyleCheck),
    /// List the style library's presets: id, geometry, name, description.
    Presets,
    /// Give a layer the style of a preset and save the package.
    Apply {
        package: PathBuf,
        /// Layer id, as printed by `carto layers`.
        layer: String,
        /// Preset id, as printed by `carto style presets`.
        preset: String,
    },
    /// List the colour ramps `color_ramp(name, t)` takes: name, kind,
    /// source and number of stops.
    Ramps {
        /// Print each ramp's stops as hex colours too.
        #[arg(long)]
        stops: bool,
    },
    /// List the swatch palette: group, name, colour.
    Swatches,
}

#[derive(Subcommand, Debug, PartialEq)]
enum LabelAction {
    /// Inspect the labels and explanations for a bounded preview as JSON.
    Inspect(label_tidy::InspectArgs),
    /// Measure and stage a bounded label repair in one Session.
    Tidy(label_tidy::LabelTidyArgs),
    /// Print a layer's label overrides, one feature per line: its id, then
    /// the fields it sets.
    List {
        package: PathBuf,
        /// Layer id, as printed by `carto layers`.
        layer: String,
    },
    /// Override one feature's label and save the package. Fields not given
    /// keep their value.
    #[command(group(
        ArgGroup::new("change")
            .required(true)
            .multiple(true)
            .args(["position", "rotation", "hide", "show", "text"])
    ))]
    Set {
        package: PathBuf,
        /// Layer id, as printed by `carto layers`.
        layer: String,
        /// Feature id: the row's `rowid` in the layer's table.
        #[arg(allow_hyphen_values = true)]
        feature: i64,
        /// Where the label's anchor (the centre of its first baseline) goes,
        /// in the layer's CRS: LON,LAT for a geographic layer (e.g.
        /// --position=-5,45.5). The label is placed there whatever is in the
        /// way, with a leader to its feature when it is off it.
        #[arg(long, value_parser = parse_point, allow_hyphen_values = true)]
        position: Option<[f64; 2]>,
        /// Degrees clockwise from horizontal.
        #[arg(long, allow_hyphen_values = true)]
        rotation: Option<f64>,
        /// Draw no label for the feature.
        #[arg(long, conflicts_with = "show")]
        hide: bool,
        /// Draw the feature's label again after --hide.
        #[arg(long)]
        show: bool,
        /// Replace the label's text.
        #[arg(long)]
        text: Option<String>,
    },
    /// Change a layer's label size, colour or halo width (its first rule's
    /// first label layer) and save the package; values not given are kept.
    #[command(group(
        ArgGroup::new("label_style")
            .required(true)
            .multiple(true)
            .args(["size", "color", "halo_width"])
    ))]
    Style {
        package: PathBuf,
        /// Layer id, as printed by `carto layers`.
        layer: String,
        /// Font size in points, above 0.
        #[arg(long, value_parser = parse_positive_points)]
        size: Option<f64>,
        /// Text colour, in the same forms as `carto style set --fill`.
        #[arg(long, value_parser = parse_color)]
        color: Option<Color>,
        /// Halo width in points, 0 or more; a label without a halo gets a
        /// white one.
        #[arg(long, value_parser = parse_non_negative_points)]
        halo_width: Option<f64>,
    },
    /// Put a feature's label (or every label of the layer, without a
    /// feature id) back to automatic placement and save the package.
    Clear {
        package: PathBuf,
        /// Layer id, as printed by `carto layers`.
        layer: String,
        /// Feature id; every feature of the layer when left out.
        #[arg(allow_hyphen_values = true)]
        feature: Option<i64>,
    },
}

/// A finite number of points above 0.
fn parse_positive_points(s: &str) -> Result<f64, String> {
    let v: f64 = s.trim().parse().map_err(|e| format!("{s:?}: {e}"))?;
    if v.is_finite() && v > 0.0 {
        Ok(v)
    } else {
        Err(format!("{v} is not a size in points above 0"))
    }
}

/// A finite number of points, 0 or more.
fn parse_non_negative_points(s: &str) -> Result<f64, String> {
    let v: f64 = s.trim().parse().map_err(|e| format!("{s:?}: {e}"))?;
    if v.is_finite() && v >= 0.0 {
        Ok(v)
    } else {
        Err(format!("{v} is not a width in points, 0 or more"))
    }
}

/// `x,y`: two finite numbers.
fn parse_point(s: &str) -> Result<[f64; 2], String> {
    let v: Vec<f64> = s
        .split(',')
        .map(|p| p.trim().parse::<f64>().map_err(|e| format!("{p:?}: {e}")))
        .collect::<Result<_, _>>()?;
    match v[..] {
        [x, y] if x.is_finite() && y.is_finite() => Ok([x, y]),
        _ => Err(format!(
            "expected two finite numbers x,y (e.g. -5,45.5), got {s:?}"
        )),
    }
}

/// One line of `carto label list`: the feature id, then each field set.
fn label_override_line(fid: i64, o: &carto_session::LabelOverride) -> String {
    let mut line = fid.to_string();
    if let Some([x, y]) = o.position {
        line.push_str(&format!("\tposition={x},{y}"));
    }
    if let Some(r) = o.rotation_deg {
        line.push_str(&format!("\trotation={r}"));
    }
    if o.hidden {
        line.push_str("\thidden");
    }
    if let Some(t) = &o.text {
        line.push_str(&format!("\ttext={t:?}"));
    }
    line
}

#[derive(Subcommand, Debug, PartialEq)]
enum ColumnAction {
    /// Add a column computed for every feature, e.g. `density --expr
    /// "POP_EST / ST_Area(geom)"`.
    Add {
        package: PathBuf,
        /// Layer id, as printed by `carto layers`.
        layer: String,
        /// The new column's name: letters, digits, _ and spaces, not rowid.
        name: String,
        /// A SQL expression over the table's columns and DuckDB's functions.
        #[arg(long, allow_hyphen_values = true)]
        expr: String,
        /// The column's DuckDB type (DOUBLE, BIGINT, VARCHAR, …); by default
        /// the expression's.
        #[arg(long = "type")]
        data_type: Option<String>,
    },
    /// Recompute an existing column from an expression.
    Set {
        package: PathBuf,
        /// Layer id, as printed by `carto layers`.
        layer: String,
        name: String,
        /// A SQL expression over the table's columns and DuckDB's functions.
        #[arg(long, allow_hyphen_values = true)]
        expr: String,
    },
    /// Drop a column (not the geometry).
    Drop {
        package: PathBuf,
        /// Layer id, as printed by `carto layers`.
        layer: String,
        name: String,
    },
}

/// `carto style check <package> <layer> (--filter|--color|--number|--text) SQL`.
#[derive(Args)]
#[command(group(
    ArgGroup::new("sql")
        .required(true)
        .args(["filter", "color", "number", "text"])
))]
struct StyleCheck {
    package: PathBuf,
    /// Layer id, as printed by `carto layers`.
    layer: String,
    /// A rule filter (a SQL `WHERE` fragment).
    #[arg(long)]
    filter: Option<String>,
    /// An expression giving a colour, e.g. "color_ramp('viridis', POP_EST / 1e9)".
    #[arg(long)]
    color: Option<String>,
    /// An expression giving a number: a width, a size, a priority.
    #[arg(long)]
    number: Option<String>,
    /// An expression giving a label's text.
    #[arg(long)]
    text: Option<String>,
}

impl StyleCheck {
    /// What the SQL is, and the SQL.
    fn sql(&self) -> (StyleSqlKind, &str) {
        let given = [
            (StyleSqlKind::Filter, &self.filter),
            (StyleSqlKind::Color, &self.color),
            (StyleSqlKind::Number, &self.number),
            (StyleSqlKind::Text, &self.text),
        ];
        given
            .into_iter()
            .find_map(|(kind, sql)| sql.as_deref().map(|sql| (kind, sql)))
            .expect("clap requires one of them")
    }
}

/// `carto describe`'s lines: one per column, `NAME  VARCHAR` with the names
/// padded to one width and the geometry column marked, then the row count
/// and the CRS.
fn describe_lines(schema: &LayerSchema) -> Vec<String> {
    let width = schema
        .columns
        .iter()
        .map(|c| c.name.chars().count())
        .max()
        .unwrap_or(0);
    let mut lines: Vec<String> = schema
        .columns
        .iter()
        .map(|c| {
            let line = format!("{:width$}  {}", c.name, c.data_type);
            if c.name == schema.geometry_column {
                let kind = schema.geometry_type.as_deref().unwrap_or("no features");
                format!("{line}  (geometry, {kind})")
            } else {
                line
            }
        })
        .collect();
    for property in &schema.json_properties {
        lines.push(format!(
            "{}  JSON  (properties->>'{}')",
            property.name,
            property.name.replace('\'', "''")
        ));
    }
    lines.push(format!(
        "{} {} in {}, CRS {}",
        schema.row_count,
        if schema.row_count == 1 { "row" } else { "rows" },
        schema.table,
        schema.crs
    ));
    lines
}

/// `COL`, `COL:asc` or `COL:desc`. A column whose name holds a colon is
/// written with its direction: `a:b:asc`.
fn parse_sort(s: &str) -> Result<SortSpec, String> {
    let (column, descending) = match s.rsplit_once(':') {
        Some((column, direction)) if direction.eq_ignore_ascii_case("desc") => (column, true),
        Some((column, direction)) if direction.eq_ignore_ascii_case("asc") => (column, false),
        _ => (s, false),
    };
    if column.is_empty() {
        return Err("expected a column name, e.g. POP_EST or POP_EST:desc".into());
    }
    Ok(SortSpec {
        column: column.to_string(),
        descending,
    })
}

/// Longest text `carto table` prints in a cell, in characters.
const MAX_CELL_CHARS: usize = 40;

/// A cell as `carto table` prints it: `NULL` as `∅`, text on one line and
/// cut to [`MAX_CELL_CHARS`] with an ellipsis.
fn cell_text(cell: &CellValue) -> String {
    let text = match cell {
        CellValue::Null => return "∅".into(),
        CellValue::Boolean(b) => b.to_string(),
        CellValue::Integer(i) => i.to_string(),
        CellValue::Real(r) => r.to_string(),
        CellValue::Text(s) | CellValue::Other(s) => s.replace(['\n', '\r', '\t'], " "),
    };
    if text.chars().count() > MAX_CELL_CHARS {
        let cut: String = text.chars().take(MAX_CELL_CHARS - 1).collect();
        format!("{cut}…")
    } else {
        text
    }
}

/// `carto table`'s lines: a header of `feature_id` and the column names,
/// one line per row with each column padded to its widest cell, then
/// `rows 1–20 of 177` (`no rows of 177` past the end).
fn table_lines(page: &TablePage, offset: u64) -> Vec<String> {
    let mut grid: Vec<Vec<String>> = Vec::with_capacity(page.rows.len() + 1);
    grid.push(
        std::iter::once("feature_id".to_string())
            .chain(page.columns.iter().map(|c| c.name.clone()))
            .collect(),
    );
    for row in &page.rows {
        grid.push(
            std::iter::once(row.feature_id.to_string())
                .chain(row.cells.iter().map(cell_text))
                .collect(),
        );
    }
    let widths: Vec<usize> = (0..grid[0].len())
        .map(|i| grid.iter().map(|r| r[i].chars().count()).max().unwrap_or(0))
        .collect();
    let mut lines: Vec<String> = grid
        .iter()
        .map(|r| {
            let cells: Vec<String> = r
                .iter()
                .zip(&widths)
                .map(|(cell, &width)| format!("{cell:width$}"))
                .collect();
            cells.join("  ").trim_end().to_string()
        })
        .collect();
    lines.push(if page.rows.is_empty() {
        format!("no rows of {}", page.total)
    } else {
        format!(
            "rows {}–{} of {}",
            offset + 1,
            offset + page.rows.len() as u64,
            page.total
        )
    });
    lines
}

/// `carto table --json`'s lines: one object per row, `feature_id` then the
/// columns in table order, as `carto sql` prints rows.
fn table_json_lines(page: &TablePage) -> Vec<String> {
    let key = |name: &str| serde_json::Value::from(name).to_string();
    page.rows
        .iter()
        .map(|row| {
            let mut fields = vec![format!("\"feature_id\":{}", row.feature_id)];
            for (column, cell) in page.columns.iter().zip(&row.cells) {
                let value = match cell {
                    CellValue::Null => serde_json::Value::Null,
                    CellValue::Boolean(b) => (*b).into(),
                    CellValue::Integer(i) => (*i).into(),
                    CellValue::Real(r) => serde_json::Number::from_f64(*r)
                        .map_or(serde_json::Value::Null, serde_json::Value::Number),
                    CellValue::Text(s) | CellValue::Other(s) => s.as_str().into(),
                };
                fields.push(format!("{}:{value}", key(&column.name)));
            }
            format!("{{{}}}", fields.join(","))
        })
        .collect()
}

/// A hex colour with or without the leading `#`, which shells read as the
/// start of a comment when it is not quoted.
fn parse_color(s: &str) -> Result<Color, String> {
    let hex = if s.starts_with('#') {
        s.to_string()
    } else {
        format!("#{s}")
    };
    Color::from_hex(&hex).map_err(|e| e.to_string())
}

/// What `carto export --extent` exports.
#[derive(Debug, Clone, Copy, PartialEq)]
enum ExportExtent {
    /// Every layer: [`Session::data_extent`].
    All,
    Bbox(Bbox),
}

impl ExportExtent {
    /// The extent in map CRS units.
    fn resolve(self, s: &Session) -> Result<Bbox> {
        match self {
            ExportExtent::Bbox(b) => Ok(b),
            ExportExtent::All => s
                .data_extent()
                .context("computing the extent of all layers")?
                .context("--extent all: the package has no layer data to frame"),
        }
    }
}

/// `all`, or `minx,miny,maxx,maxy` as [`parse_extent`] reads it.
fn parse_export_extent(s: &str) -> Result<ExportExtent, String> {
    if s.trim().eq_ignore_ascii_case("all") {
        Ok(ExportExtent::All)
    } else {
        parse_extent(s)
            .map(ExportExtent::Bbox)
            .map_err(|e| format!("{e} (or `all`)"))
    }
}

/// `minx,miny,maxx,maxy`: four finite numbers, each maximum above its minimum.
fn parse_extent(s: &str) -> Result<Bbox, String> {
    let numbers = s
        .split(',')
        .map(|v| v.trim().parse::<f64>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("expected minx,miny,maxx,maxy: {e}"))?;
    let [min_x, min_y, max_x, max_y] = numbers[..] else {
        return Err(format!(
            "expected four numbers, minx,miny,maxx,maxy, got {}",
            numbers.len()
        ));
    };
    if numbers.iter().any(|v| !v.is_finite()) {
        return Err("the extent must be finite".into());
    }
    if min_x >= max_x || min_y >= max_y {
        return Err("each maximum must be larger than its minimum".into());
    }
    Ok(Bbox::new(min_x, min_y, max_x, max_y))
}

fn parse_join_keys(text: &str) -> Result<(String, String), String> {
    let (key, other) = text.split_once('=').unwrap_or((text, text));
    let (key, other) = (key.trim(), other.trim());
    if key.is_empty() || other.is_empty() || other.contains('=') {
        return Err("--on takes KEY or KEY=FILEKEY".into());
    }
    Ok((key.to_owned(), other.to_owned()))
}

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    let events = cli.events;
    match cli.command {
        Command::Publish { action } => publish::run(action, events)?,
        Command::Field { action } => publish::run_field(action)?,
        Command::Terrain { action } => terrain::run(action, events)?,
        Command::Package {
            action: PackageAction::Check { package, json },
        } => {
            let report = carto_session::Session::package_compatibility(&package)?;
            if json {
                println!("{}", serde_json::to_string(&report)?);
            } else {
                println!("{}", serde_json::to_string_pretty(&report)?);
            }
        }
        Command::New { package, name, crs } => {
            let mut s = new_cli_session(name);
            if let Some(crs) = crs {
                s.set_crs(&crs).context("setting the CRS")?;
            }
            save_cli_session(&mut s, &package, events)?;
            println!("created {}", package.display());
        }
        Command::Add {
            package,
            file,
            xyz,
            mvt,
            pmtiles,
            source_layer,
            all_layers,
            name,
            min_zoom,
            max_zoom,
            tile_size,
            subdomains,
            attribution,
        } => {
            let mut s = open_cli_session(&package)?;
            let mut import_warnings = Vec::new();
            let layer = if let Some(path_or_url) = pmtiles {
                s.add_pmtiles(
                    &path_or_url,
                    carto_session::PmtilesSpec {
                        name: name.unwrap_or_default(),
                        source_layer,
                        all_layers,
                        min_zoom,
                        max_zoom,
                        attribution,
                    },
                )
                .context("adding PMTiles archive")?
            } else if let Some(url) = mvt {
                let source_layer = source_layer.context("--mvt requires --source-layer")?;
                s.add_vector_tile_layer(carto_session::VectorTileSpec {
                    name: name.unwrap_or_else(|| source_layer.clone()),
                    url: carto_core::TileUrl::Xyz(url),
                    source_layer,
                    min_zoom: min_zoom.unwrap_or(0),
                    max_zoom: max_zoom.unwrap_or(14),
                    attribution,
                })
                .context("adding vector tile layer")?
            } else if let Some(url) = xyz {
                s.add_tile_layer(carto_session::TileLayerSpec {
                    name: name.unwrap_or_else(|| "Tile basemap".into()),
                    url,
                    min_zoom: min_zoom.unwrap_or(0),
                    max_zoom: max_zoom.unwrap_or(19),
                    tile_size: tile_size.unwrap_or(256),
                    subdomains,
                    attribution,
                })
                .context("adding tile layer")?
            } else {
                let imported = s
                    .import_file_diagnosed_job(
                        &file.context("a file, --xyz, --mvt or --pmtiles is required")?,
                        name.as_deref(),
                        carto_session::JobRequest::default(),
                    )
                    .context("importing")?
                    .into_new()
                    .context("importing")?;
                if let Some(diagnostics) = imported.import_diagnostics {
                    import_warnings = diagnostics.warnings;
                }
                imported.layer
            };
            save_cli_session(&mut s, &package, events)?;
            for warning in import_warnings {
                eprintln!("warning: {}", serde_json::to_string(&warning)?);
            }
            println!(
                "added layer “{}” ({}) id={}",
                layer.name, layer.kind, layer.id
            );
        }
        Command::Tiles {
            action: TilesAction::Info { path_or_url },
        } => {
            let info =
                carto_session::tiles_info(&path_or_url).context("reading PMTiles metadata")?;
            println!(
                "PMTiles v3\ntile type: {:?}\nzoom: {}–{}",
                info.tile_type, info.min_zoom, info.max_zoom
            );
            println!(
                "bounds: {},{},{},{}",
                info.bounds.min_x, info.bounds.min_y, info.bounds.max_x, info.bounds.max_y
            );
            println!(
                "center: {},{},{}",
                info.center[0], info.center[1], info.center[2]
            );
            if let Some(attribution) = info.attribution {
                println!("attribution: {attribution}");
            }
            for layer in info.vector_layers {
                println!(
                    "layer {} (zoom {}–{})",
                    layer.id,
                    layer.min_zoom.unwrap_or(info.min_zoom),
                    layer.max_zoom.unwrap_or(info.max_zoom)
                );
                for (field, kind) in layer.fields {
                    println!("  {field}: {kind}");
                }
            }
        }
        Command::Tiles {
            action:
                TilesAction::Status {
                    package,
                    layer,
                    json,
                },
        } => {
            let s = open_cli_session(&package)?;
            for line in tile_status_lines(&s, &layer, json)? {
                println!("{line}");
            }
        }
        Command::Tiles {
            action:
                TilesAction::Table {
                    package,
                    layer,
                    zoom,
                    bbox,
                    snapshot,
                    limit,
                    offset,
                    sort,
                    filter,
                    json,
                },
        } => {
            let s = open_cli_session(&package)?;
            let args = TilesTableArgs {
                zoom,
                bbox,
                snapshot,
                limit,
                offset,
                sort,
                filter,
                json,
            };
            for line in tiles_table_lines(&s, &layer, args)? {
                println!("{line}");
            }
        }
        Command::Tiles {
            action:
                TilesAction::Select {
                    package,
                    layer,
                    snapshot,
                    fids,
                    json,
                },
        } => {
            let s = open_cli_session(&package)?;
            for line in tiles_select_lines(&s, &layer, &snapshot, &fids, json)? {
                println!("{line}");
            }
        }
        Command::Layers { package } => {
            let s = open_cli_session(&package)?;
            for l in s.list_layers() {
                println!("{}", layer_line(&l));
            }
        }
        Command::Describe {
            package,
            layer,
            json,
        } => {
            let s = open_cli_session(&package)?;
            match layer {
                Some(layer) => {
                    if json {
                        bail!("--json describes the document; leave out the layer");
                    }
                    let schema = s.describe_layer(&layer).context("describing the layer")?;
                    for line in describe_lines(&schema) {
                        println!("{line}");
                    }
                }
                None if json => println!("{}", serde_json::to_string(&s.document_info())?),
                None => {
                    for line in document_lines(&s) {
                        println!("{line}");
                    }
                }
            }
        }
        Command::Table {
            package,
            layer,
            limit,
            offset,
            sort,
            filter,
            json,
        } => {
            let s = open_cli_session(&package)?;
            let query = TableQuery {
                offset,
                limit,
                sort,
                filter,
            };
            let page = s.query_table(&layer, &query).context("reading the table")?;
            let lines = if json {
                table_json_lines(&page)
            } else {
                table_lines(&page, offset)
            };
            for line in lines {
                println!("{line}");
            }
        }
        Command::Crs(CrsArgs {
            action: Some(action),
            ..
        }) => crs_action(action)?,
        Command::Crs(CrsArgs {
            action: None,
            show: CrsShow { package, crs },
        }) => {
            let package = package.context("a package is required")?;
            let mut s = open_cli_session(&package)?;
            match crs {
                None => println!("{}", s.crs()),
                Some(crs) => {
                    if s.set_crs(&crs).context("setting the CRS")? {
                        save_cli_session(&mut s, &package, events)?;
                        println!("changed the map CRS to {}", s.crs());
                    } else {
                        println!("the map CRS is already {}", s.crs());
                    }
                }
            }
        }
        Command::Render {
            package,
            out,
            width,
            height,
            gpu,
            extent,
        } => {
            let mut s = open_cli_session(&package)?;
            if let Some(extent) = extent {
                // Only this render's view: the package is not saved.
                s.set_view_extent(extent).context("setting the extent")?;
            }
            let png = if gpu {
                s.render_png_gpu(width, height)
                    .context("rendering with the GPU")?
            } else {
                s.render_png(width, height).context("rendering")?
            };
            std::fs::write(&out, png).with_context(|| format!("writing {}", out.display()))?;
            for warning in s.last_render_warnings() {
                eprintln!("warning: {warning}");
            }
            println!("wrote {} ({width}×{height})", out.display());
        }
        Command::Info { file } => {
            match carto_data::raster_info(&file) {
                Ok(r) if r.bands > 0 => {
                    println!(
                        "raster  driver={} size={}×{} bands={} type={}",
                        r.driver,
                        r.width,
                        r.height,
                        r.bands,
                        r.band_type.as_deref().unwrap_or("?")
                    );
                    if let Some(gt) = r.geo_transform {
                        println!(
                            "origin  ({}, {}) pixel=({}, {})",
                            gt[0], gt[3], gt[1], gt[5]
                        );
                    }
                    if let Some(wkt) = r.crs_wkt {
                        println!("crs     {}", wkt.lines().next().unwrap_or(""));
                    }
                    return Ok(());
                }
                _ => {}
            }
            let v = carto_data::vector_info(&file).context("opening with GDAL")?;
            println!("vector  driver={}", v.driver);
            for l in v.layers {
                let crs = l
                    .crs
                    .map(|c| c.to_auth_string())
                    .unwrap_or_else(|| "unknown".into());
                println!(
                    "layer   {} features={} crs={}",
                    l.name, l.feature_count, crs
                );
            }
        }
        Command::Import { file, db, table } => {
            let s = carto_session::import_into_database(&file, &db, table.as_deref())
                .context("importing")?;
            println!(
                "imported {} rows into {} (geometry: {}, type: {})",
                s.rows,
                s.table,
                s.geometry_column.as_deref().unwrap_or("none"),
                s.geometry_type.as_deref().unwrap_or("none")
            );
            for warning in s.diagnostics.warnings {
                eprintln!("warning: {}", serde_json::to_string(&warning)?);
            }
        }
        Command::Sql { db, query } => {
            let result = carto_session::query_database(&db, &query).context("running query")?;
            for row in &result.rows {
                println!("{}", serde_json::to_string(row)?);
            }
            if result.truncated {
                eprintln!(
                    "warning: {}",
                    serde_json::json!({"code":"query_truncated", "returned_rows":result.returned_rows,"truncation_reason":result.truncation_reason,"result_bytes":result.result_bytes,"limits":result.limits})
                );
            }
        }
        Command::Join {
            package,
            layer,
            file,
            on: (key, other_key),
            columns,
            prefix,
        } => {
            let mut session = open_cli_session(&package)?;
            let summary = session
                .join_table(
                    &layer,
                    &file,
                    &key,
                    &other_key,
                    columns.as_deref(),
                    prefix.as_deref(),
                )
                .context("joining table")?;
            save_cli_session(&mut session, &package, events)?;
            println!(
                "matched {}, unmatched layer rows {}, unmatched file rows {}",
                summary.matched, summary.unmatched_layer_rows, summary.unmatched_other_rows
            );
            if summary.unconvertible_keys > 0 {
                println!(
                    "{} file keys could not be converted to the layer key type",
                    summary.unconvertible_keys
                );
            }
        }
        Command::Column { action } => {
            let (mut s, package, done) = match action {
                ColumnAction::Add {
                    package,
                    layer,
                    name,
                    expr,
                    data_type,
                } => {
                    let mut s = open_cli_session(&package)?;
                    s.add_column(&layer, &name, data_type.as_deref(), &expr)
                        .context("adding the column")?;
                    (
                        s,
                        package,
                        format!("added column “{name}” to layer {layer}"),
                    )
                }
                ColumnAction::Set {
                    package,
                    layer,
                    name,
                    expr,
                } => {
                    let mut s = open_cli_session(&package)?;
                    s.set_column(&layer, &name, &expr)
                        .context("recomputing the column")?;
                    (
                        s,
                        package,
                        format!("recomputed column “{name}” of layer {layer}"),
                    )
                }
                ColumnAction::Drop {
                    package,
                    layer,
                    name,
                } => {
                    let mut s = open_cli_session(&package)?;
                    s.drop_column(&layer, &name)
                        .context("dropping the column")?;
                    (
                        s,
                        package,
                        format!("dropped column “{name}” of layer {layer}"),
                    )
                }
            };
            save_cli_session(&mut s, &package, events)?;
            println!("{done}");
        }
        Command::Style {
            action: StyleAction::Get { package, layer },
        } => {
            let s = open_cli_session(&package)?;
            println!("{}", s.style_json(&layer).context("reading style")?);
        }
        Command::Style {
            action:
                StyleAction::Set {
                    package,
                    layer,
                    json,
                    fill,
                    stroke,
                    width,
                },
        } => {
            let mut s = open_cli_session(&package)?;
            let changed = match json {
                Some(path) => {
                    let inline = path.to_str().filter(|t| t.trim_start().starts_with('{'));
                    let text = if let Some(json) = inline {
                        json.to_string()
                    } else if path.as_os_str() == "-" {
                        std::io::read_to_string(std::io::stdin()).context("reading stdin")?
                    } else {
                        std::fs::read_to_string(&path)
                            .with_context(|| format!("reading {}", path.display()))?
                    };
                    s.set_style_json(&layer, &text)
                }
                None => s.set_simple_style(
                    &layer,
                    &SimpleStyle {
                        fill,
                        stroke,
                        stroke_width: width,
                    },
                ),
            }
            .context("setting style")?;
            if changed {
                save_cli_session(&mut s, &package, events)?;
                println!("updated the style of layer {layer}");
            } else {
                println!("the style of layer {layer} is unchanged");
            }
        }
        Command::Label {
            action: LabelAction::Inspect(args),
        } => label_tidy::inspect(args)?,
        Command::Label {
            action: LabelAction::Tidy(args),
        } => label_tidy::run(args, events)?,
        Command::Label {
            action:
                LabelAction::Style {
                    package,
                    layer,
                    size,
                    color,
                    halo_width,
                },
        } => {
            let mut s = open_cli_session(&package)?;
            let changed = s
                .set_simple_label(
                    &layer,
                    &SimpleLabel {
                        size,
                        color,
                        halo_width,
                    },
                )
                .context("setting label style")?;
            if changed {
                save_cli_session(&mut s, &package, events)?;
                println!("updated the labels of layer {layer}");
            } else {
                println!("the labels of layer {layer} are unchanged");
            }
        }
        Command::Label {
            action: LabelAction::List { package, layer },
        } => {
            let s = open_cli_session(&package)?;
            for (fid, o) in s
                .label_overrides(&layer)
                .context("reading label overrides")?
            {
                println!("{}", label_override_line(fid, &o));
            }
        }
        Command::Label {
            action:
                LabelAction::Set {
                    package,
                    layer,
                    feature,
                    position,
                    rotation,
                    hide,
                    show,
                    text,
                },
        } => {
            let mut s = open_cli_session(&package)?;
            let mut o = s
                .label_overrides(&layer)
                .context("reading label overrides")?
                .into_iter()
                .find_map(|(fid, o)| (fid == feature).then_some(o))
                .unwrap_or_default();
            if position.is_some() {
                o.position = position;
            }
            if rotation.is_some() {
                o.rotation_deg = rotation;
            }
            if hide || show {
                o.hidden = hide;
            }
            if text.is_some() {
                o.text = text;
            }
            let changed = s
                .set_label_override(&layer, feature, o)
                .context("setting the label override")?;
            if changed {
                save_cli_session(&mut s, &package, events)?;
                println!("updated the label of feature {feature} of layer {layer}");
            } else {
                println!("the label of feature {feature} of layer {layer} is unchanged");
            }
        }
        Command::Label {
            action:
                LabelAction::Clear {
                    package,
                    layer,
                    feature,
                },
        } => {
            let mut s = open_cli_session(&package)?;
            let changed = match feature {
                Some(fid) => s.clear_label_override(&layer, fid),
                None => s.clear_label_overrides(&layer),
            }
            .context("clearing label overrides")?;
            let which = match feature {
                Some(fid) => format!("the label of feature {fid}"),
                None => "every label".to_string(),
            };
            if changed {
                save_cli_session(&mut s, &package, events)?;
                println!("{which} of layer {layer} is placed automatically again");
            } else {
                println!("{which} of layer {layer} had no override");
            }
        }
        Command::Style {
            action: StyleAction::Check(check),
        } => {
            let s = open_cli_session(&check.package)?;
            let (kind, sql) = check.sql();
            match s
                .check_style_sql(&check.layer, kind, sql)
                .context("checking style SQL")?
            {
                None => println!("ok"),
                Some(message) => {
                    eprintln!("{message}");
                    std::process::exit(1);
                }
            }
        }
        Command::Style {
            action: StyleAction::Presets,
        } => {
            for p in Session::new("presets").list_style_presets() {
                println!("{}\t{}\t{}\t{}", p.id, p.geometry, p.name, p.description);
            }
        }
        Command::Style {
            action:
                StyleAction::Apply {
                    package,
                    layer,
                    preset,
                },
        } => {
            let mut s = open_cli_session(&package)?;
            let changed = s
                .apply_style_preset(&layer, &preset)
                .context("applying style preset")?;
            if changed {
                save_cli_session(&mut s, &package, events)?;
                println!("applied the {preset} preset to layer {layer}");
            } else {
                println!("the style of layer {layer} is unchanged");
            }
        }
        Command::Style {
            action: StyleAction::Ramps { stops },
        } => {
            for r in Session::new("ramps").color_ramps() {
                let mut line = format!(
                    "{}\t{}\t{}\t{}",
                    r.name,
                    r.kind.as_str(),
                    r.source,
                    r.stops.len()
                );
                if stops {
                    let hex: Vec<String> = r.stops.iter().map(Color::to_hex).collect();
                    line.push('\t');
                    line.push_str(&hex.join(" "));
                }
                println!("{line}");
            }
        }
        Command::Style {
            action: StyleAction::Swatches,
        } => {
            for w in Session::new("swatches").swatches() {
                println!("{}\t{}\t{}", w.group, w.name, w.color);
            }
        }
        Command::Layer(LayerArgs {
            action: Some(action),
            ..
        }) => layer_action(action, events)?,
        Command::Layer(LayerArgs { action: None, edit }) => edit_layer(edit, events)?,
        Command::Asset {
            action: AssetAction::Link { action },
        } => image_links::run(action)?,
        Command::Asset {
            action:
                AssetAction::Portable {
                    package,
                    destination,
                    sources,
                },
        } => image_links::portable(package, destination, sources)?,
        Command::Asset {
            action: AssetAction::Add { package, file },
        } => {
            let mut s = open_cli_session(&package)?;
            let name = s.import_asset(&file).context("adding the asset")?;
            println!("{name}");
        }
        Command::Asset {
            action: AssetAction::List { package },
        } => {
            let s = open_cli_session(&package)?;
            for a in s.list_assets() {
                println!("{}\t{}\t{} bytes", a.name, a.kind, a.bytes);
            }
        }
        Command::Export {
            package,
            out,
            format,
            width,
            height,
            extent,
            terrain_layer,
            timings,
            idempotency_key,
            svg,
            raster,
        } => {
            use carto_session::map_export::{
                ExportCommitState, MapExportControl, MapExportFormat, MapExportOptions,
            };
            let format = export_format(format, &out)?;
            check_export_flags(format, &svg, &raster)?;
            let s = open_cli_session(&package)?;
            jobs::print_events(&s, events);
            let request = carto_session::JobRequest {
                idempotency_key,
                label: Some(format!(
                    "Export {}",
                    out.file_name()
                        .map_or_else(|| out.display().to_string(), |n| n.to_string_lossy().into())
                )),
            };
            let extent = extent.map(|e| e.resolve(&s)).transpose()?;
            // Terrain-free maps preserve the accepted M1 asset and vector-tile
            // path. Explicit physical SVG page/DPI is an opt-in new capability.
            if terrain_layer.is_none()
                && !s.has_terrain_layers()
                && !(format == ExportFormat::Svg && (raster.page.is_some() || raster.dpi.is_some()))
            {
                if timings {
                    bail!("--timings requires the shared terrain/physical-page export path");
                }
                return export_legacy(
                    &s,
                    &out,
                    format,
                    (width, height),
                    extent,
                    (&svg, &raster),
                    request,
                );
            }
            let mut options = match format {
                ExportFormat::Png | ExportFormat::Tiff | ExportFormat::Jpeg => {
                    MapExportOptions::from(raster.options(format, width, height, extent)?)
                }
                ExportFormat::Svg => {
                    let dpi = raster.dpi.unwrap_or(72.);
                    let size = match raster.page {
                        Some((width_mm, height_mm)) => ExportSize::Page {
                            width_mm,
                            height_mm,
                            dpi,
                        },
                        None => MapExportOptions::svg_scene_size(
                            width,
                            height,
                            dpi,
                            svg.options(extent).unit,
                        ),
                    };
                    MapExportOptions {
                        size,
                        extent,
                        format: MapExportFormat::Svg(svg.options(extent)),
                        terrain_layer: None,
                    }
                }
            };
            options.terrain_layer = terrain_layer
                .map(|id| id.parse().context("invalid terrain layer UUID"))
                .transpose()?;
            let control = MapExportControl::new().context("admitting export")?;
            if timings {
                control
                    .enable_timings()
                    .context("admitting export timings")?;
            }
            // `Existing`: the job of an earlier export with the same key,
            // from this or another process (#538); nothing was started.
            let attempted = (|| -> Result<carto_session::Started<_>> {
                let capture = match s
                    .capture_map_export_job(options, &control, request)
                    .context("capturing durable map")?
                {
                    carto_session::Started::New(capture) => capture,
                    carto_session::Started::Existing(record) => {
                        return Ok(carto_session::Started::Existing(record));
                    }
                };
                let prepared = capture.prepare().context("preparing map export")?;
                let job = s
                    .finish_map_export(prepared)
                    .context("publishing map snapshot")?;
                Ok(carto_session::Started::New(job.run(&out, &mut |p| {
                    if raster.progress {
                        eprintln!("completed {}/{} export rows", p.done_rows, p.total_rows);
                    }
                    true
                })))
            })();
            if let Some(report) = control.timings() {
                eprintln!("terrain-export-timings {}", serde_json::to_string(&report)?);
            }
            let written = match attempted? {
                carto_session::Started::New(written) => written,
                carto_session::Started::Existing(record) => return jobs::existing_export(&record),
            };
            for warning in written.warnings {
                eprintln!("warning: {warning}");
            }
            match written.publication.state {
                ExportCommitState::Committed => {
                    println!(
                        "wrote {} ({}×{} raster pixels at {} DPI)",
                        out.display(),
                        written.layout.width,
                        written.layout.height,
                        written.layout.dpi
                    );
                    for file in written.publication.files.iter().skip(1) {
                        println!("wrote {}", file.display());
                    }
                }
                ExportCommitState::Uncommitted => bail!(
                    "export was not committed: {}",
                    written
                        .publication
                        .diagnostic
                        .unwrap_or_else(|| "cancelled".into())
                ),
                ExportCommitState::RecoveryRequired => bail!(
                    "export requires companion recovery: {}; recovery files: {}; affected targets: {}",
                    written.publication.diagnostic.unwrap_or_default(),
                    written
                        .publication
                        .recovery_directory
                        .map(|p| p.display().to_string())
                        .unwrap_or_default(),
                    written
                        .publication
                        .files
                        .iter()
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            }
        }
        Command::Eval { action } => eval::run(action)?,
        Command::Capability { action } => capability::run(action, events)?,
        Command::Changeset { action } => changeset::run(action, events)?,
        Command::Proposal(args) => proposal::run(args, events)?,
        Command::Job { action } => jobs::run(action)?,
        Command::Catalog { action } => catalog::run(action, events)?,
        Command::Page { action } => page::run(action, events)?,
        Command::Art { action } => art::run(action, events)?,
        Command::Freeze { action } => freeze::run(action, events)?,
        Command::Derived { action } => derived::run(action, events)?,
        Command::RasterPrepare { action } => raster_prepare::run(action, events)?,
        Command::Color { action } => color::run(action, events)?,
        Command::Scene { action } => scene::run(action, events)?,
        Command::Visibility { action } => visibility::run(action, events)?,
        Command::Feature { action } => feature::run(action, events)?,
        Command::Preflight {
            package,
            profile,
            page,
            output_intent,
            effect_dpi,
            include_bleed,
            json,
        } => {
            use carto_session::{PreflightProfile, PreflightRequest, PreflightScope};
            let s = open_cli_session(&package)?;
            let scope = match page {
                Some(p) => PreflightScope::Page {
                    page_id: page::resolve_page(&s, &p)?.parse()?,
                },
                None => PreflightScope::Document,
            };
            let profile = if profile == "pdfx4" {
                PreflightProfile::Pdfx4
            } else {
                PreflightProfile::Proof
            };
            let report = s.preflight_run(&PreflightRequest {
                profile,
                scope,
                output_intent,
                effect_dpi,
                include_bleed,
            })?;
            if json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!(
                    "{} preflight finding(s) at revision {}",
                    report.findings.len(),
                    report.revision
                );
                for f in report.findings {
                    println!(
                        "{} {:?} {} {}",
                        serde_json::to_value(f.code)?.as_str().unwrap_or_default(),
                        f.severity,
                        serde_json::to_string(&f.target)?,
                        f.evidence
                    );
                }
            }
        }
        Command::Fonts { action } => fonts::run(action, events)?,
    }
    Ok(())
}

// Preserve existing M1 export capabilities and file behavior for terrain-free
// maps. The shared Session entry points remain the sole implementation.
fn export_legacy(
    session: &Session,
    out: &std::path::Path,
    format: ExportFormat,
    size: (u32, u32),
    extent: Option<Bbox>,
    (svg, raster): (&SvgArgs, &RasterArgs),
    request: carto_session::JobRequest,
) -> Result<()> {
    let (width, height) = size;
    // The export is a job of the session (#497), registered as in the app.
    let jobs = session.jobs();
    let mut progress = |p: carto_session::ExportProgress| {
        if raster.progress {
            eprintln!("completed {}/{} export steps", p.done_rows, p.total_rows);
        }
        true
    };
    match format {
        ExportFormat::Png | ExportFormat::Tiff | ExportFormat::Jpeg => {
            let options = raster.options(format, width, height, extent)?;
            let job = session
                .prepare_raster_export(&options)
                .context("rendering")?;
            for warning in session.last_render_warnings() {
                eprintln!("warning: {warning}");
            }
            let written = match job
                .run_registered(&jobs, request, out, &mut progress)
                .context("exporting")?
            {
                carto_session::Started::New(written) => written,
                carto_session::Started::Existing(record) => return jobs::existing_export(&record),
            };
            println!(
                "wrote {} ({}×{} px)",
                out.display(),
                written.width,
                written.height
            );
            for file in written.files.iter().skip(1) {
                println!("wrote {}", file.display());
            }
        }
        ExportFormat::Svg => {
            let job = session
                .prepare_svg_export(width, height, &svg.options(extent))
                .context("preparing SVG")?;
            for warning in session.last_render_warnings() {
                eprintln!("warning: {warning}");
            }
            let written = match job
                .run_registered(&jobs, request, out, &mut progress)
                .context("exporting SVG")?
            {
                carto_session::Started::New(written) => written,
                carto_session::Started::Existing(record) => return jobs::existing_export(&record),
            };
            println!(
                "wrote {} ({width}×{height}, {} linked image(s))",
                written.svg.display(),
                written.images.len()
            );
        }
    }
    Ok(())
}

/// Open a package for a command: its changes are the CLI's (#496).
/// Its jobs are journaled under this Mac's job journal root
/// (`default_job_journal_directory`), where it also sees other processes'
/// jobs of the same document (#538).
pub(crate) fn open_cli_session(package: &std::path::Path) -> Result<Session> {
    open_cli_session_in(package, carto_session::default_job_journal_directory())
}

/// [`open_cli_session`] with the job journal under `journal` (`None`: no
/// journal), for tests that must not write this Mac's.
pub(crate) fn open_cli_session_in(
    package: &std::path::Path,
    journal: Option<std::path::PathBuf>,
) -> Result<Session> {
    let mut s = carto_session::PreparedPackageRead::open_cli(package)
        .and_then(carto_session::PreparedPackageRead::into_session)
        .context("opening package")?;
    s.set_change_origin(carto_session::ChangeOrigin::Cli);
    s.set_job_journal_directory(journal);
    Ok(s)
}

/// A new project for `carto new`, its changes the CLI's.
fn new_cli_session(name: String) -> Session {
    let mut s = Session::new(name);
    s.set_change_origin(carto_session::ChangeOrigin::Cli);
    s
}

/// Save a command's changes. With `events` (`--events`), first print each
/// change the command committed as one JSON line: before the package is
/// saved, and so before the line a command prints once the save succeeded
/// (`changed the map CRS to …`), which is never printed for a failed save.
/// Lines a command prints before it saves come first.
pub(crate) fn save_cli_session(
    s: &mut Session,
    package: &std::path::Path,
    events: bool,
) -> Result<()> {
    let committed = s.take_change_events();
    if events {
        for event in &committed {
            println!("{}", serde_json::to_string(event)?);
        }
    }
    s.save_package(package).context("saving package")?;
    Ok(())
}

/// `carto describe <package>`: the document card.
fn document_lines(s: &Session) -> Vec<String> {
    let info = s.document_info();
    let names: std::collections::HashMap<String, String> = s
        .list_layers()
        .into_iter()
        .map(|l| (l.id, l.name))
        .collect();
    let mut lines = vec![
        format!("document_id {}", info.document_id),
        format!(
            "parent_document_id {}",
            info.parent_document_id
                .map_or_else(|| "-".to_string(), |id| id.to_string())
        ),
        format!("revision {}", info.revision),
        format!("schema_version {}", info.schema_version),
    ];
    if let Some(from) = info.migrated_from_schema {
        lines.push(format!("migrated_from_schema {from}"));
    }
    lines.push(format!("name {}", info.name));
    lines.push(format!("crs {}", info.crs));
    for layer in info.layers {
        let id = layer.id.to_string();
        let name = names.get(&id).map(String::as_str).unwrap_or_default();
        lines.push(format!("layer {id} revision {} {name}", layer.revision));
    }
    lines
}

#[cfg(test)]
mod document_card_tests {
    use super::*;

    #[test]
    fn the_document_card_lists_identity_and_layer_revisions() {
        let mut s = new_cli_session("Card".into());
        assert_eq!(s.change_origin(), carto_session::ChangeOrigin::Cli);
        s.set_crs("EPSG:4326").unwrap();
        let lines = document_lines(&s);
        assert_eq!(lines[0], format!("document_id {}", s.document_id()));
        assert_eq!(
            lines[1..],
            [
                "parent_document_id -",
                "revision 1",
                "schema_version 6",
                "name Card",
                "crs EPSG:4326"
            ]
        );
        let events = s.take_change_events();
        assert_eq!(events[0].origin, carto_session::ChangeOrigin::Cli);
        let json = serde_json::to_string(&events[0]).unwrap();
        assert!(
            json.starts_with(r#"{"revision":1,"origin":"cli","kind":"apply""#),
            "{json}"
        );
    }

    #[test]
    fn the_document_card_names_a_migrated_source() {
        let directory = tempfile::tempdir().unwrap();
        let package = directory.path().join("Legacy.bcarto");
        Session::new("Legacy").save_package(&package).unwrap();
        let file = package.join("project.json");
        let mut json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        json["schema_version"] = 4.into();
        for key in ["document_id", "parent_document_id", "revision", "pages"] {
            json.as_object_mut().unwrap().remove(key);
        }
        std::fs::write(&file, json.to_string()).unwrap();
        carto_testkit::unstamp_fixture(&package);
        let s = open_cli_session(&package).unwrap();
        let lines = document_lines(&s);
        assert_eq!(
            lines[3..6],
            ["schema_version 6", "migrated_from_schema 4", "name Legacy"]
        );
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    /// `carto add` adds a raster as a raster layer and a vector file as an
    /// imported table, and `style set --json` takes inline JSON.
    #[test]
    fn add_xyz_parses_options_and_refuses_ambiguous_file_inputs() {
        let url = "https://{s}.example/{z}/{x}/{y}.png";
        let cli = Cli::try_parse_from([
            "carto",
            "add",
            "m.bcarto",
            "--xyz",
            url,
            "--min-zoom",
            "2",
            "--max-zoom",
            "16",
            "--tile-size",
            "512",
            "--subdomains",
            "a,b",
            "--attribution",
            "© fixture",
        ])
        .unwrap();
        let Command::Add {
            file,
            xyz,
            min_zoom,
            max_zoom,
            tile_size,
            subdomains,
            attribution,
            ..
        } = cli.command
        else {
            panic!("not add")
        };
        assert_eq!(file, None);
        assert_eq!(xyz.as_deref(), Some(url));
        assert_eq!(
            (min_zoom, max_zoom, tile_size),
            (Some(2), Some(16), Some(512))
        );
        assert_eq!(subdomains, ["a", "b"]);
        assert_eq!(attribution.as_deref(), Some("© fixture"));
        assert!(Cli::try_parse_from(["carto", "add", "m.bcarto"]).is_err());
        assert!(
            Cli::try_parse_from(["carto", "add", "m.bcarto", "data.tif", "--xyz", url]).is_err()
        );
        assert!(
            Cli::try_parse_from(["carto", "add", "m.bcarto", "data.tif", "--max-zoom", "4"])
                .is_err()
        );
    }

    #[test]
    fn add_accepts_remote_raster_urls_without_rewriting_them() {
        let url = "https://example.test/cog?token=example&version=1";
        let cli = Cli::try_parse_from(["carto", "add", "map.bcarto", url]).unwrap();
        let Command::Add {
            file: Some(file),
            xyz: None,
            ..
        } = cli.command
        else {
            panic!("raster URL")
        };
        assert_eq!(file.to_str(), Some(url));
    }

    #[test]
    fn add_detects_rasters() {
        let dir = tempfile::tempdir().unwrap();
        let tif = dir.path().join("dem.tif");
        carto_data::raster::test_rasters::write_gradient(&tif);
        let geojson = dir.path().join("square.geojson");
        std::fs::write(
            &geojson,
            r#"{"type": "FeatureCollection", "features": [{"type": "Feature",
            "properties": {}, "geometry": {"type": "Point", "coordinates": [1, 2]}}]}"#,
        )
        .unwrap();
        assert!(carto_session::is_raster_file(&tif));
        assert!(!carto_session::is_raster_file(&geojson));
        assert!(!carto_session::is_raster_file(&dir.path().join("none.tif")));
        let cli = Cli::try_parse_from([
            "carto",
            "add",
            "m.bcarto",
            tif.to_str().unwrap(),
            "--name",
            "DEM",
        ])
        .unwrap();
        let Command::Add { file, name, .. } = cli.command else {
            panic!("not add");
        };
        assert_eq!((file, name.as_deref()), (Some(tif), Some("DEM")));
        let cli = Cli::try_parse_from([
            "carto",
            "style",
            "set",
            "m.bcarto",
            "L1",
            "--json",
            r#"{"bands":{"type":"rgb"}}"#,
        ])
        .unwrap();
        let Command::Style {
            action: StyleAction::Set {
                json: Some(json), ..
            },
        } = cli.command
        else {
            panic!("not style set --json");
        };
        assert_eq!(json.to_str(), Some(r#"{"bands":{"type":"rgb"}}"#));
    }

    #[test]
    fn asset_commands_parse() {
        let cli = Cli::try_parse_from(["carto", "asset", "add", "m.bcarto", "pin.svg"]).unwrap();
        let Command::Asset {
            action: AssetAction::Add { package, file },
        } = cli.command
        else {
            panic!("asset add");
        };
        assert_eq!(
            (package.to_str(), file.to_str()),
            (Some("m.bcarto"), Some("pin.svg"))
        );
        let cli = Cli::try_parse_from(["carto", "asset", "list", "m.bcarto"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Asset {
                action: AssetAction::List { .. }
            }
        ));
        assert!(Cli::try_parse_from(["carto", "asset", "add", "m.bcarto"]).is_err());
    }

    #[test]
    fn style_library_commands_parse() {
        let action = |args: &[&str]| match Cli::try_parse_from(args).unwrap().command {
            Command::Style { action } => action,
            _ => panic!("{args:?}"),
        };
        assert!(matches!(
            action(&["carto", "style", "presets"]),
            StyleAction::Presets
        ));
        assert!(matches!(
            action(&["carto", "style", "swatches"]),
            StyleAction::Swatches
        ));
        assert!(matches!(
            action(&["carto", "style", "ramps"]),
            StyleAction::Ramps { stops: false }
        ));
        assert!(matches!(
            action(&["carto", "style", "ramps", "--stops"]),
            StyleAction::Ramps { stops: true }
        ));
        match action(&["carto", "style", "apply", "map.bcarto", "L1", "water"]) {
            StyleAction::Apply {
                package,
                layer,
                preset,
            } => {
                assert_eq!(package, Path::new("map.bcarto"));
                assert_eq!((layer.as_str(), preset.as_str()), ("L1", "water"));
            }
            _ => panic!("not style apply"),
        }
        assert!(Cli::try_parse_from(["carto", "style", "apply", "map.bcarto", "L1"]).is_err());
    }

    #[test]
    fn label_commands_parse() {
        let action = |args: &[&str]| match Cli::try_parse_from(args).unwrap().command {
            Command::Label { action } => action,
            _ => panic!("{args:?}"),
        };
        assert_eq!(
            action(&["carto", "label", "list", "m.bcarto", "L1"]),
            LabelAction::List {
                package: "m.bcarto".into(),
                layer: "L1".into()
            }
        );
        assert_eq!(
            action(&[
                "carto",
                "label",
                "set",
                "m.bcarto",
                "L1",
                "42",
                "--position",
                "-5.0,45.5",
                "--rotation",
                "-15",
                "--text",
                "Gaul",
            ]),
            LabelAction::Set {
                package: "m.bcarto".into(),
                layer: "L1".into(),
                feature: 42,
                position: Some([-5.0, 45.5]),
                rotation: Some(-15.0),
                hide: false,
                show: false,
                text: Some("Gaul".into()),
            }
        );
        assert!(matches!(
            action(&["carto", "label", "set", "m.bcarto", "L1", "7", "--hide"]),
            LabelAction::Set {
                hide: true,
                position: None,
                ..
            }
        ));
        assert_eq!(
            action(&["carto", "label", "clear", "m.bcarto", "L1", "7"]),
            LabelAction::Clear {
                package: "m.bcarto".into(),
                layer: "L1".into(),
                feature: Some(7)
            }
        );
        assert!(matches!(
            action(&["carto", "label", "clear", "m.bcarto", "L1"]),
            LabelAction::Clear { feature: None, .. }
        ));
        // Something to set; not both --hide and --show; a point is two numbers.
        for bad in [
            &["carto", "label", "set", "m.bcarto", "L1", "7"][..],
            &[
                "carto", "label", "set", "m.bcarto", "L1", "7", "--hide", "--show",
            ],
            &[
                "carto",
                "label",
                "set",
                "m.bcarto",
                "L1",
                "7",
                "--position",
                "1,2,3",
            ],
            &[
                "carto",
                "label",
                "set",
                "m.bcarto",
                "L1",
                "7",
                "--position",
                "1,inf",
            ],
            &["carto", "label", "set", "m.bcarto", "L1", "x", "--hide"],
        ] {
            assert!(Cli::try_parse_from(bad).is_err(), "{bad:?}");
        }
        let o = carto_session::LabelOverride {
            position: Some([-5.0, 45.5]),
            rotation_deg: Some(30.0),
            hidden: true,
            text: Some("Gaul \"a\"".into()),
        };
        assert_eq!(
            label_override_line(42, &o),
            "42\tposition=-5,45.5\trotation=30\thidden\ttext=\"Gaul \\\"a\\\"\""
        );
        assert_eq!(label_override_line(1, &Default::default()), "1");
    }

    #[test]
    fn join_command_parses_key_mapping_columns_and_prefix() {
        let command = Cli::try_parse_from([
            "carto",
            "join",
            "m.bcarto",
            "L1",
            "hdi.csv",
            "--on",
            "ISO_A3=code",
            "--columns",
            "hdi,pop",
            "--prefix",
            "stats_",
        ])
        .unwrap()
        .command;
        let Command::Join {
            on,
            columns,
            prefix,
            ..
        } = command
        else {
            panic!("join expected")
        };
        assert_eq!(on, ("ISO_A3".into(), "code".into()));
        assert_eq!(columns.unwrap(), ["hdi", "pop"]);
        assert_eq!(prefix.as_deref(), Some("stats_"));
        assert_eq!(
            parse_join_keys("code").unwrap(),
            ("code".into(), "code".into())
        );
        for bad in ["", "=code", "key=", "a=b=c"] {
            assert!(parse_join_keys(bad).is_err());
        }
        assert!(Cli::try_parse_from(["carto", "join", "m", "L1", "hdi.csv"]).is_err());
    }

    #[test]
    fn column_commands_parse() {
        let action = |args: &[&str]| match Cli::try_parse_from(args).unwrap().command {
            Command::Column { action } => action,
            _ => panic!("{args:?}"),
        };
        assert_eq!(
            action(&[
                "carto",
                "column",
                "add",
                "map.bcarto",
                "L1",
                "density",
                "--expr",
                "POP_EST / ST_Area(geom)",
            ]),
            ColumnAction::Add {
                package: "map.bcarto".into(),
                layer: "L1".into(),
                name: "density".into(),
                expr: "POP_EST / ST_Area(geom)".into(),
                data_type: None,
            }
        );
        assert_eq!(
            action(&[
                "carto", "column", "add", "m", "L1", "n", "--expr", "1", "--type", "BIGINT",
            ]),
            ColumnAction::Add {
                package: "m".into(),
                layer: "L1".into(),
                name: "n".into(),
                expr: "1".into(),
                data_type: Some("BIGINT".into()),
            }
        );
        assert_eq!(
            action(&["carto", "column", "set", "m", "L1", "n", "--expr", "-1"]),
            ColumnAction::Set {
                package: "m".into(),
                layer: "L1".into(),
                name: "n".into(),
                expr: "-1".into(),
            }
        );
        assert_eq!(
            action(&["carto", "column", "drop", "m", "L1", "n"]),
            ColumnAction::Drop {
                package: "m".into(),
                layer: "L1".into(),
                name: "n".into(),
            }
        );
        // An expression is required, and drop takes none.
        for args in [
            &["carto", "column", "add", "m", "L1", "n"][..],
            &["carto", "column", "set", "m", "L1", "n"],
            &["carto", "column", "drop", "m", "L1", "n", "--expr", "1"],
        ] {
            assert!(Cli::try_parse_from(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn extents_parse_from_four_numbers() {
        assert_eq!(
            parse_extent("-2e6, 4e6,3e6,7000000.5"),
            Ok(Bbox::new(-2e6, 4e6, 3e6, 7_000_000.5))
        );
        for bad in [
            "1,2,3",
            "1,2,3,4,5",
            "0,0,x,1",
            "1,0,0,1",
            "0,1,1,1",
            "0,0,inf,1",
            "",
        ] {
            assert!(parse_extent(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn render_takes_a_negative_extent_without_an_equals_sign() {
        let cli = Cli::try_parse_from([
            "carto",
            "render",
            "map.bcarto",
            "--out",
            "map.png",
            "--extent",
            "-180,-85,180,85",
        ])
        .unwrap();
        let Command::Render { extent, .. } = cli.command else {
            panic!("not a render command");
        };
        assert_eq!(extent, Some(Bbox::new(-180.0, -85.0, 180.0, 85.0)));
    }

    /// The page size and precision rules live in the engine (`write_svg`),
    /// so `carto export` reports exactly what `Engine.export_svg` does; clap
    /// lets the values through.
    #[test]
    fn export_leaves_page_size_and_precision_to_the_engine() {
        let cli = Cli::try_parse_from([
            "carto",
            "export",
            "map.bcarto",
            "-o",
            "map.svg",
            "--width",
            "0",
            "--precision",
            "7",
        ])
        .unwrap();
        let Command::Export { width, svg, .. } = cli.command else {
            panic!("not an export command");
        };
        assert_eq!((width, svg.precision), (0, Some(7)));
        assert_eq!(svg.options(None).precision, 7);
    }

    #[test]
    fn outline_text_is_an_export_flag() {
        let outline_text = |args: &[&str]| {
            let cli = Cli::try_parse_from(
                [&["carto", "export", "map.bcarto", "-o", "map.svg"], args].concat(),
            )
            .unwrap();
            let Command::Export { svg, .. } = cli.command else {
                panic!("not an export command");
            };
            svg.outline_text
        };
        assert!(!outline_text(&[]));
        assert!(outline_text(&["--outline-text"]));
        assert!(outline_text(&["--illustrator", "--outline-text"]));
    }

    /// Parses `carto export map.bcarto -o <out> <args…>` and returns what
    /// `check_export_flags` says about it.
    fn export_flags_check(out: &str, args: &[&str]) -> Result<()> {
        let cli =
            Cli::try_parse_from([&["carto", "export", "map.bcarto", "-o", out], args].concat())
                .unwrap();
        let Command::Export {
            out,
            format,
            svg,
            raster,
            ..
        } = cli.command
        else {
            panic!("not an export command");
        };
        check_export_flags(export_format(format, &out)?, &svg, &raster)
    }

    /// #169: SVG-only flags given for a raster are refused, naming them,
    /// instead of being ignored; the defaults alone are not "given".
    #[test]
    fn raster_export_refuses_svg_only_flags() {
        let refused = |out, args: &[&str]| {
            export_flags_check(out, args)
                .expect_err("should be refused")
                .to_string()
        };
        assert_eq!(
            refused("out.png", &["--precision", "2"]),
            "--precision applies to SVG only"
        );
        assert_eq!(
            refused("out.png", &["--unit", "px"]),
            "--unit applies to SVG only"
        );
        assert_eq!(
            refused("out.tif", &["--unit", "mm", "--precision", "3"]),
            "--precision, --unit apply to SVG only"
        );
        assert_eq!(
            refused(
                "out.png",
                &["--illustrator", "--link-images", "--outline-text"]
            ),
            "--illustrator, --link-images, --outline-text apply to SVG only"
        );
        export_flags_check("out.png", &["--dpi", "300"]).unwrap();
        export_flags_check("out.svg", &["--precision", "3", "--unit", "mm"]).unwrap();
        assert_eq!(
            refused("out.svg", &["--dpi", "300", "--transparent"]),
            "--transparent applies to PNG, TIFF and JPEG only"
        );
        assert_eq!(
            refused("out.jpg", &["--outline-text"]),
            "--outline-text applies to SVG only"
        );
        assert_eq!(
            refused("out.svg", &["--quality", "85", "--bits", "16"]),
            "--bits, --quality apply to PNG, TIFF and JPEG only"
        );
    }

    #[test]
    fn svg_export_defaults_to_two_decimals_in_pixels() {
        let cli = Cli::try_parse_from(["carto", "export", "map.bcarto", "-o", "map.svg"]).unwrap();
        let Command::Export { svg, .. } = cli.command else {
            panic!("not an export command");
        };
        assert!(svg.given().is_empty());
        let options = svg.options(None);
        assert_eq!(options.precision, 2);
        assert_eq!(options.extent, None);
        assert!(matches!(options.unit, SvgUnit::Px));
    }

    #[test]
    fn scales_parse_with_or_without_the_ratio() {
        let parse = |s| parse_scale(s).map(|a| a.0);
        assert_eq!(parse("250000"), Ok(Some(250_000.0)));
        assert_eq!(parse("1:250_000"), Ok(Some(250_000.0)));
        assert_eq!(parse(" 1: 2.5e5 "), Ok(Some(250_000.0)));
        assert_eq!(parse("None"), Ok(None));
        assert!(parse("1:").is_err() && parse("big").is_err());
    }

    /// `carto layer <package> <layer> …` and `carto layer move …` share the
    /// `layer` command; a subcommand name in the package's place picks the
    /// subcommand.
    #[test]
    fn layer_edits_and_subcommands_parse() {
        let parse = |args: &[&str]| Cli::try_parse_from([&["carto", "layer"], args].concat());
        let Command::Layer(edit) = parse(&["m.bcarto", "id", "--opacity", "0.5", "--lock"])
            .unwrap()
            .command
        else {
            panic!("not a layer command");
        };
        assert!(edit.action.is_none());
        assert_eq!(edit.edit.opacity, Some(0.5));
        assert!(edit.edit.lock);
        let Command::Layer(group) = parse(&["group", "m.bcarto", "a", "b", "--name", "Water"])
            .unwrap()
            .command
        else {
            panic!("not a layer command");
        };
        assert!(matches!(
            group.action,
            Some(LayerAction::Group { layers, name, .. }) if layers == ["a", "b"] && name == "Water"
        ));
        assert!(parse(&["move", "m.bcarto", "id", "--index", "2"]).is_ok());
        let Command::Layer(remove) = parse(&["remove", "m.bcarto", "a", "b"]).unwrap().command
        else {
            panic!("not a layer command");
        };
        assert!(matches!(
            remove.action,
            Some(LayerAction::Remove { layers, .. }) if layers == ["a", "b"]
        ));
        assert!(parse(&["remove", "m.bcarto"]).is_err(), "no layer");
        assert!(parse(&["m.bcarto", "id"]).is_err(), "nothing to change");
        assert!(parse(&["m.bcarto", "id", "--lock", "--unlock"]).is_err());
        assert!(parse(&["move", "m.bcarto", "id"]).is_err(), "no --index");
        let Command::Layer(protect) = parse(&["m.bcarto", "id", "--protect-from-assistant"])
            .unwrap()
            .command
        else {
            panic!("not a layer command");
        };
        assert!(protect.edit.protect_from_assistant && !protect.edit.allow_assistant);
        assert!(
            parse(&[
                "m.bcarto",
                "id",
                "--protect-from-assistant",
                "--allow-assistant"
            ])
            .is_err()
        );
        let Command::Layer(allow) = parse(&["m.bcarto", "id", "--allow-assistant"])
            .unwrap()
            .command
        else {
            panic!("not a layer command");
        };
        assert!(allow.edit.allow_assistant, "satisfies the change group");
    }

    /// `carto crs <package> [crs]` keeps working beside `carto crs search`,
    /// `suggest` and `preview`.
    #[test]
    fn crs_commands_parse() {
        let parse = |args: &[&str]| Cli::try_parse_from([&["carto", "crs"], args].concat());
        let crs = |args: &[&str]| match parse(args).unwrap().command {
            Command::Crs(c) => c,
            _ => panic!("not a crs command"),
        };
        let bare = crs(&["m.bcarto"]);
        assert!(bare.action.is_none());
        assert_eq!(bare.show.package, Some(PathBuf::from("m.bcarto")));
        assert_eq!(bare.show.crs, None);
        let set = crs(&["m.bcarto", "EPSG:8857"]);
        assert_eq!(set.show.crs.as_deref(), Some("EPSG:8857"));
        assert!(parse(&[]).is_err(), "no package");

        let search = crs(&["search", "british", "national", "--limit", "3"]);
        assert!(matches!(
            search.action,
            Some(CrsAction::Search { query, limit: 3 }) if query == ["british", "national"]
        ));
        assert!(matches!(
            crs(&["search", "2056"]).action,
            Some(CrsAction::Search { limit: 20, .. })
        ));
        assert!(parse(&["search"]).is_err(), "no query");
        assert!(matches!(
            crs(&["suggest", "m.bcarto"]).action,
            Some(CrsAction::Suggest { package }) if package.as_os_str() == "m.bcarto"
        ));
        let preview = crs(&["preview", "m.bcarto", "+proj=laea +lat_0=45", "-o", "p.png"]);
        assert!(matches!(
            preview.action,
            Some(CrsAction::Preview { crs, width: 480, height: 300, .. })
                if crs == "+proj=laea +lat_0=45"
        ));
        assert!(
            parse(&["preview", "m.bcarto", "EPSG:3031"]).is_err(),
            "no -o"
        );
    }

    #[test]
    fn crs_search_lines() {
        let hits = carto_session::search_crs("lv95", 1);
        assert_eq!(
            crs_line(&hits[0]),
            "EPSG:2056  CH1903+ / LV95  projected  Liechtenstein; Switzerland."
        );
    }

    #[test]
    fn layer_lines_show_what_is_not_the_default() {
        let mut l = LayerSummary {
            attribution: None,
            id: "id".into(),
            name: "Lakes".into(),
            kind: "vector".into(),
            visible: true,
            depth: 1,
            parent_id: Some("g".into()),
            opacity: 1.0,
            blend: "normal".into(),
            locked: false,
            assistant_protected: false,
            min_scale: None,
            max_scale: None,
            source: None,
        };
        assert_eq!(layer_line(&l), "  ● Lakes [vector] id");
        l.attribution = Some("© Fixture".into());
        assert!(layer_line(&l).contains("© Fixture"));
        l.attribution = None;
        l.visible = false;
        l.opacity = 0.5;
        l.blend = "multiply".into();
        l.locked = true;
        l.assistant_protected = true;
        l.max_scale = Some(5e7);
        assert_eq!(
            layer_line(&l),
            "  ○ Lakes [vector] id opacity=0.5 blend=multiply locked protected scale=..1:50000000"
        );
        assert_eq!(scale_range_text(Some(2500.5), None), "1:2500.5..");
        assert_eq!(scale_range_text(None, None), "none");
    }

    fn export_args(args: &[&str]) -> Result<(u32, u32, RasterArgs), clap::Error> {
        let cli =
            Cli::try_parse_from([&["carto", "export", "m.bcarto", "-o", "m.png"], args].concat())?;
        let Command::Export {
            width,
            height,
            raster,
            ..
        } = cli.command
        else {
            panic!("not an export command");
        };
        Ok((width, height, raster))
    }

    #[test]
    fn raster_export_flags_parse() {
        let (w, h, raster) = export_args(&[
            "--page",
            "594x841",
            "--dpi",
            "300",
            "--transparent",
            "--world-file",
            "--progress",
        ])
        .unwrap();
        assert_eq!((w, h), (1600, 1000), "the defaults, unused");
        assert_eq!(raster.page, Some((594.0, 841.0)));
        assert_eq!(raster.dpi, Some(300.0));
        let extent = Some(Bbox::new(-1.0, -2.0, 3.0, 4.0));
        let options = raster.options(ExportFormat::Png, w, h, extent).unwrap();
        assert_eq!(
            options.size,
            ExportSize::Page {
                width_mm: 594.0,
                height_mm: 841.0,
                dpi: 300.0
            }
        );
        assert_eq!(options.background, None);
        assert!(options.world_file);
        assert_eq!(options.extent, extent);
        assert_eq!(raster.given().len(), 5);

        let (w, h, raster) = export_args(&["--width", "800", "--height", "600"]).unwrap();
        let options = raster.options(ExportFormat::Tiff, w, h, None).unwrap();
        assert_eq!(options.extent, None);
        assert_eq!(
            options.size,
            ExportSize::Pixels {
                width: 800,
                height: 600,
                dpi: 72.0
            }
        );
        assert_eq!(options.background, Some(Color::WHITE));
        assert_eq!(
            options.format,
            RasterFormat::Tiff {
                compression: TiffCompression::Lzw
            }
        );
        assert!(raster.given().is_empty());

        let (w, h, raster) = export_args(&["--compress", "deflate"]).unwrap();
        assert!(
            raster.options(ExportFormat::Png, w, h, None).is_err(),
            "TIFF only"
        );
        assert_eq!(
            raster
                .options(ExportFormat::Tiff, w, h, None)
                .unwrap()
                .format,
            RasterFormat::Tiff {
                compression: TiffCompression::Deflate
            }
        );

        assert!(export_args(&["--page", "594x841"]).is_err(), "needs --dpi");
        assert!(export_args(&["--page", "594x841", "--dpi", "300", "--width", "10"]).is_err());
        for bad in ["594", "0x841", "ax841", "594x-1"] {
            assert!(parse_page(bad).is_err(), "{bad}");
        }
        assert_eq!(parse_page("210×297"), Ok((210.0, 297.0)));
    }

    /// #164: `--bits 16` for a TIFF, `--quality` for a JPEG (85 by
    /// default), each refused for the other formats; `--tfw` is
    /// `--world-file`.
    #[test]
    fn bits_quality_and_tfw_parse() {
        let (w, h, raster) = export_args(&["--bits", "16", "--compress", "deflate"]).unwrap();
        let options = raster.options(ExportFormat::Tiff, w, h, None).unwrap();
        assert_eq!(options.bits, 16);
        for format in [ExportFormat::Png, ExportFormat::Jpeg] {
            let err = raster.options(format, w, h, None).unwrap_err().to_string();
            assert!(err.contains("TIFF only"), "{err}");
        }
        let (w, h, raster) = export_args(&["--bits", "8"]).unwrap();
        assert_eq!(
            raster.options(ExportFormat::Png, w, h, None).unwrap().bits,
            8
        );
        for bad in ["12", "0", "sixteen"] {
            assert!(export_args(&["--bits", bad]).is_err(), "{bad}");
        }

        let (w, h, raster) = export_args(&["--quality", "60"]).unwrap();
        let options = raster.options(ExportFormat::Jpeg, w, h, None).unwrap();
        assert_eq!(options.format, RasterFormat::Jpeg { quality: 60 });
        assert_eq!(options.bits, 8);
        let err = raster.options(ExportFormat::Png, w, h, None).unwrap_err();
        assert!(err.to_string().contains("JPEG only"), "{err}");
        for bad in ["0", "101"] {
            assert!(export_args(&["--quality", bad]).is_err(), "{bad}");
        }
        let (w, h, raster) = export_args(&[]).unwrap();
        assert_eq!(
            raster
                .options(ExportFormat::Jpeg, w, h, None)
                .unwrap()
                .format,
            RasterFormat::Jpeg { quality: 85 }
        );

        let (_, _, raster) = export_args(&["--tfw"]).unwrap();
        assert!(raster.world_file);
        assert_eq!(raster.given(), ["--world-file"]);
    }

    /// `--extent` applies to every export format (#165): `all`, or four
    /// numbers as `carto render --extent` takes them.
    #[test]
    fn export_extent_parses_all_or_four_numbers() {
        let extent = |out: &str, args: &[&str]| {
            let cli =
                Cli::try_parse_from([&["carto", "export", "m.bcarto", "-o", out], args].concat())?;
            let Command::Export {
                extent,
                svg,
                raster,
                ..
            } = cli.command
            else {
                panic!("not an export command");
            };
            assert!(svg.given().is_empty() && raster.given().is_empty());
            Ok::<_, clap::Error>(extent)
        };
        for out in ["m.svg", "m.png", "m.tif"] {
            assert_eq!(extent(out, &[]).unwrap(), None);
            assert_eq!(
                extent(out, &["--extent", "all"]).unwrap(),
                Some(ExportExtent::All)
            );
            assert_eq!(
                extent(out, &["--extent", "-1,-2,3,4"]).unwrap(),
                Some(ExportExtent::Bbox(Bbox::new(-1.0, -2.0, 3.0, 4.0)))
            );
            assert!(extent(out, &["--extent", "most"]).is_err());
        }
        assert_eq!(parse_export_extent(" ALL "), Ok(ExportExtent::All));
        let err = parse_export_extent("1,2,3").unwrap_err();
        assert!(
            err.contains("four numbers") && err.contains("`all`"),
            "{err}"
        );
        assert!(parse_export_extent("3,0,1,1").is_err());
    }

    #[test]
    fn describe_and_style_check_parse() {
        let cli = Cli::try_parse_from(["carto", "describe", "m.bcarto", "id"]).unwrap();
        assert!(!cli.events);
        assert!(matches!(
            cli.command,
            Command::Describe { layer: Some(layer), json: false, .. } if layer == "id"
        ));
        let cli = Cli::try_parse_from(["carto", "describe", "m.bcarto"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Describe {
                layer: None,
                json: false,
                ..
            }
        ));
        let cli = Cli::try_parse_from(["carto", "describe", "m.bcarto", "--json"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Describe {
                layer: None,
                json: true,
                ..
            }
        ));
        for args in [
            &["carto", "--events", "crs", "m.bcarto", "EPSG:4326"][..],
            &["carto", "crs", "m.bcarto", "EPSG:4326", "--events"][..],
        ] {
            assert!(Cli::try_parse_from(args).unwrap().events, "{args:?}");
        }
        let check = |args: &[&str]| {
            Cli::try_parse_from([&["carto", "style", "check", "m.bcarto", "id"], args].concat())
        };
        let Command::Style {
            action: StyleAction::Check(c),
        } = check(&["--color", "color_ramp('viridis', POP_EST / 1e9)"])
            .unwrap()
            .command
        else {
            panic!("not a style check");
        };
        assert_eq!(
            c.sql(),
            (StyleSqlKind::Color, "color_ramp('viridis', POP_EST / 1e9)")
        );
        assert_eq!(c.layer, "id");
        for (flag, kind) in [
            ("--filter", StyleSqlKind::Filter),
            ("--number", StyleSqlKind::Number),
            ("--text", StyleSqlKind::Text),
        ] {
            let Command::Style {
                action: StyleAction::Check(c),
            } = check(&[flag, "x"]).unwrap().command
            else {
                panic!("not a style check");
            };
            assert_eq!(c.sql(), (kind, "x"), "{flag}");
        }
        assert!(check(&[]).is_err(), "no SQL");
        assert!(check(&["--filter", "a", "--text", "b"]).is_err(), "two");
    }

    #[test]
    fn describe_lines_align_names_and_mark_the_geometry() {
        let column = |name: &str, data_type: &str| carto_session::ColumnInfo {
            name: name.into(),
            data_type: data_type.into(),
        };
        let schema = LayerSchema {
            json_properties: Vec::new(),
            table: "countries".into(),
            geometry_column: "geom".into(),
            geometry_type: Some("MULTIPOLYGON".into()),
            crs: "EPSG:4326".into(),
            row_count: 177,
            columns: vec![
                column("NAME", "VARCHAR"),
                column("POP_EST", "BIGINT"),
                column("geom", "GEOMETRY('EPSG:4326')"),
            ],
        };
        assert_eq!(
            describe_lines(&schema),
            [
                "NAME     VARCHAR",
                "POP_EST  BIGINT",
                "geom     GEOMETRY('EPSG:4326')  (geometry, MULTIPOLYGON)",
                "177 rows in countries, CRS EPSG:4326",
            ]
        );
    }

    #[test]
    fn table_command_parses() {
        let table = |args: &[&str]| {
            Cli::try_parse_from([&["carto", "table", "m.bcarto", "id"], args].concat())
                .map(|cli| cli.command)
        };
        let Command::Table {
            layer,
            limit,
            offset,
            sort,
            filter,
            json,
            ..
        } = table(&[]).unwrap()
        else {
            panic!("not a table command");
        };
        assert_eq!((layer.as_str(), limit, offset), ("id", 20, 0));
        assert_eq!((sort, filter, json), (None, None, false));
        let Command::Table {
            limit,
            offset,
            sort,
            filter,
            json,
            ..
        } = table(&[
            "--limit",
            "3",
            "--offset",
            "40",
            "--sort",
            "POP_EST:desc",
            "--filter",
            "CONTINENT = 'Africa'",
            "--json",
        ])
        .unwrap()
        else {
            panic!("not a table command");
        };
        assert_eq!((limit, offset, json), (3, 40, true));
        assert_eq!(
            sort,
            Some(SortSpec {
                column: "POP_EST".into(),
                descending: true
            })
        );
        assert_eq!(filter.as_deref(), Some("CONTINENT = 'Africa'"));
        for bad in [
            &["--limit", "0"][..],
            &["--limit", "1001"],
            &["--sort", ":desc"],
        ] {
            assert!(table(bad).is_err(), "{bad:?}");
        }

        let sort = |s| parse_sort(s).map(|s| (s.column, s.descending));
        assert_eq!(sort("NAME"), Ok(("NAME".into(), false)));
        assert_eq!(sort("NAME:ASC"), Ok(("NAME".into(), false)));
        assert_eq!(sort("a:b"), Ok(("a:b".into(), false)), "not a direction");
        assert_eq!(sort("a:b:desc"), Ok(("a:b".into(), true)));
    }

    fn sample_page() -> TablePage {
        let column = |name: &str, data_type: &str| carto_session::ColumnInfo {
            name: name.into(),
            data_type: data_type.into(),
        };
        let row = |feature_id, cells| carto_session::TableRow { feature_id, cells };
        TablePage {
            columns: vec![
                column("NAME", "VARCHAR"),
                column("POP_EST", "DOUBLE"),
                column("member", "BOOLEAN"),
            ],
            rows: vec![
                row(
                    12,
                    vec![
                        CellValue::Text("Nigeria".into()),
                        CellValue::Real(200963599.0),
                        CellValue::Boolean(true),
                    ],
                ),
                row(
                    7,
                    vec![
                        CellValue::Text("A\nname longer than forty characters, cut short".into()),
                        CellValue::Null,
                        CellValue::Null,
                    ],
                ),
            ],
            total: 51,
        }
    }

    #[test]
    fn table_lines_align_columns_and_count_rows() {
        let lines = table_lines(&sample_page(), 20);
        assert_eq!(
            lines,
            [
                "feature_id  NAME                                      POP_EST    member",
                "12          Nigeria                                   200963599  true",
                "7           A name longer than forty characters, cu…  ∅          ∅",
                "rows 21–22 of 51",
            ]
        );
        let empty = TablePage {
            rows: Vec::new(),
            ..sample_page()
        };
        assert_eq!(table_lines(&empty, 60).last().unwrap(), "no rows of 51");
    }

    #[test]
    fn table_json_lines_keep_column_order() {
        let lines = table_json_lines(&sample_page());
        assert_eq!(
            lines[0],
            r#"{"feature_id":12,"NAME":"Nigeria","POP_EST":200963599.0,"member":true}"#
        );
        assert!(
            lines[1].ends_with(r#""POP_EST":null,"member":null}"#),
            "{}",
            lines[1]
        );
    }

    #[test]
    fn export_format_comes_from_the_flag_or_the_extension() {
        let format = |flag, out: &str| export_format(flag, Path::new(out));
        assert_eq!(format(None, "map.svg").unwrap(), ExportFormat::Svg);
        assert_eq!(format(None, "out/Map.SVG").unwrap(), ExportFormat::Svg);
        assert_eq!(format(None, "map.Png").unwrap(), ExportFormat::Png);
        assert_eq!(format(None, "map.tif").unwrap(), ExportFormat::Tiff);
        assert_eq!(format(None, "map.TIFF").unwrap(), ExportFormat::Tiff);
        assert_eq!(format(None, "map.jpg").unwrap(), ExportFormat::Jpeg);
        assert_eq!(format(None, "map.JPEG").unwrap(), ExportFormat::Jpeg);
        assert_eq!(
            format(Some(ExportFormat::Png), "map.svg").unwrap(),
            ExportFormat::Png,
            "--format wins over the extension"
        );
        assert_eq!(
            format(Some(ExportFormat::Svg), "map").unwrap(),
            ExportFormat::Svg
        );
        for out in ["map", "map.pdf", "map.svg.bak"] {
            let err = format(None, out).unwrap_err().to_string();
            assert!(err.contains("--format svg"), "{out}: {err}");
        }
    }
}

#[derive(Subcommand)]
enum TilesAction {
    /// Read PMTiles v3 metadata without adding it to a project.
    Info { path_or_url: String },
    /// A vector tile layer's completeness: the last canvas view's tiles
    /// (requested, cached, empty, pending, failed) and the cache's totals.
    /// Reads only; contacts no server.
    Status {
        package: PathBuf,
        layer: String,
        /// Print the TileLayerStatus object.
        #[arg(long)]
        json: bool,
    },
    /// Browse a vector tile layer's cached attributes, read-only: its
    /// source layer's rows in the tiles cached at one zoom (in a bbox),
    /// with fids, tile keys, source ids and properties. Counts are of the
    /// cached tiles, not the whole source. Contacts no server.
    Table {
        package: PathBuf,
        layer: String,
        /// The fetched zoom; with one cached zoom it is that one.
        #[arg(long)]
        zoom: Option<u8>,
        /// Only the tiles inside this rectangle of the map, in map CRS
        /// units: minx,miny,maxx,maxy.
        #[arg(long, value_parser = parse_extent, allow_hyphen_values = true)]
        bbox: Option<Bbox>,
        /// Read a page of this snapshot (from an earlier run) instead of
        /// taking a new one; refused when its tiles changed. The snapshot
        /// fixes the zoom and tiles, so it takes no --zoom or --bbox, and
        /// --json prints only its page.
        #[arg(long, conflicts_with_all = ["zoom", "bbox"])]
        snapshot: Option<String>,
        /// Rows to print, 1 to 1000.
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(u32).range(1..=1000))]
        limit: u32,
        /// Rows to skip first.
        #[arg(long, default_value_t = 0)]
        offset: u64,
        /// Property key to sort by (numbers, then strings, then booleans,
        /// missing last); `KEY:desc` sorts descending.
        #[arg(long, value_parser = parse_sort)]
        sort: Option<SortSpec>,
        /// SQL condition on fid, z, x, y, source_id and properties, e.g.
        /// "properties->>'class' = 'ocean'".
        #[arg(long)]
        filter: Option<String>,
        /// Print the snapshot and the page as JSON objects.
        #[arg(long)]
        json: bool,
    },
    /// Check selected tile features (fids, as `carto tiles table` prints
    /// them) against a snapshot: each current or stale with the reason.
    Select {
        package: PathBuf,
        layer: String,
        #[arg(long)]
        snapshot: String,
        #[arg(required = true, allow_hyphen_values = true)]
        fids: Vec<i64>,
        /// Print the TileSelectionResolution object.
        #[arg(long)]
        json: bool,
    },
}

/// `carto tiles table`'s options.
struct TilesTableArgs {
    zoom: Option<u8>,
    bbox: Option<Bbox>,
    snapshot: Option<String>,
    limit: u32,
    offset: u64,
    sort: Option<SortSpec>,
    filter: Option<String>,
    json: bool,
}

/// What `carto tiles table` prints: the snapshot's header (its id, that it
/// is read-only, the coverage), the rows (fid, tile, source id and the
/// property columns) and `rows A–B of N in K cached tiles at zoom Z (not
/// the whole source)`. Without `--zoom` the one cached zoom is browsed;
/// with several, they are named and nothing is printed. With `--snapshot`
/// no new snapshot is taken: the header and footer are of that snapshot,
/// as its page reports it (its zoom and its own cached tiles), and
/// `--zoom` and `--bbox` are not read.
fn tiles_table_lines(s: &Session, layer: &str, args: TilesTableArgs) -> Result<Vec<String>> {
    use carto_session::{TileScopeRequest, TileTableQuery};
    if let Some(snapshot) = args.snapshot.clone() {
        let page = s
            .query_tile_table(
                layer,
                &TileTableQuery {
                    snapshot_id: snapshot.clone(),
                    offset: args.offset,
                    limit: args.limit,
                    sort: args.sort,
                    filter: args.filter,
                },
            )
            .context("reading the tile table")?;
        if args.json {
            return Ok(vec![serde_json::to_string(&page)?]);
        }
        let cached = page.snapshot_tiles;
        let header = vec![
            format!("snapshot: {snapshot}"),
            format!("read-only: {}", carto_session::TILE_READ_ONLY_REASON),
            format!(
                "coverage: {cached} cached {} at zoom {} in this snapshot. {} {} in these \
                 cached tiles only, not the whole source.",
                if cached == 1 { "tile" } else { "tiles" },
                page.zoom,
                page.scope_rows,
                if page.scope_rows == 1 {
                    "row is"
                } else {
                    "rows are"
                },
            ),
        ];
        return Ok(tiles_page_lines(header, &page, args.offset));
    }
    let zoom = match args.zoom {
        Some(zoom) => zoom,
        None => {
            let zooms = s
                .tile_table_scope(
                    layer,
                    &TileScopeRequest::Zoom {
                        zoom: 0,
                        bbox: None,
                    },
                )
                .context("reading the tile cache")?
                .available_zooms;
            match zooms.as_slice() {
                [only] => only.zoom,
                [] => bail!("no tiles of this layer are cached; render or view the map first"),
                many => bail!(
                    "tiles are cached at zooms {}: pass --zoom",
                    many.iter()
                        .map(|z| format!("{} ({} tiles)", z.zoom, z.tiles))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            }
        }
    };
    let scope = s
        .tile_table_scope(
            layer,
            &TileScopeRequest::Zoom {
                zoom,
                bbox: args.bbox,
            },
        )
        .context("reading the tile cache")?;
    let snapshot = scope.snapshot_id.clone();
    let page = s
        .query_tile_table(
            layer,
            &TileTableQuery {
                snapshot_id: snapshot.clone(),
                offset: args.offset,
                limit: args.limit,
                sort: args.sort,
                filter: args.filter,
            },
        )
        .context("reading the tile table")?;
    if args.json {
        return Ok(vec![
            serde_json::to_string(&scope)?,
            serde_json::to_string(&page)?,
        ]);
    }
    let header = vec![
        format!("snapshot: {snapshot}"),
        format!("read-only: {}", scope.read_only_reason),
        format!("coverage: {}", scope.coverage_note),
        format!("source ids: {}", scope.source_ids.replace('_', " ")),
    ];
    Ok(tiles_page_lines(header, &page, args.offset))
}

/// `header`, then a newer-tiles note, the rows of `page` (read from
/// `offset`) and the footer, whose counts are the page's snapshot's.
fn tiles_page_lines(
    header: Vec<String>,
    page: &carto_session::TileTablePage,
    offset: u64,
) -> Vec<String> {
    let mut lines = header;
    if page.newer_tiles > 0 {
        lines.push(format!(
            "{} newer tile(s) cached since this snapshot: run without --snapshot to include them",
            page.newer_tiles
        ));
    }
    let mut grid: Vec<Vec<String>> = vec![
        ["fid", "tile", "source_id"]
            .into_iter()
            .map(String::from)
            .chain(page.columns.iter().map(|c| c.key.clone()))
            .collect(),
    ];
    for row in &page.rows {
        let mut cells = vec![
            row.feature_id.to_string(),
            format!("{}/{}/{}", row.key.z, row.key.x, row.key.y),
            row.source_id.clone().unwrap_or_else(|| "∅".into()),
        ];
        for column in &page.columns {
            let value = row.properties.get(&column.key);
            cells.push(cell_text(&match value {
                None | Some(serde_json::Value::Null) => CellValue::Null,
                Some(serde_json::Value::String(t)) => CellValue::Text(t.clone()),
                Some(other) => CellValue::Other(other.to_string()),
            }));
        }
        grid.push(cells);
    }
    let widths: Vec<usize> = (0..grid[0].len())
        .map(|i| grid.iter().map(|r| r[i].chars().count()).max().unwrap_or(0))
        .collect();
    lines.extend(grid.iter().map(|r| {
        r.iter()
            .zip(&widths)
            .map(|(cell, &width)| format!("{cell:width$}"))
            .collect::<Vec<_>>()
            .join("  ")
            .trim_end()
            .to_string()
    }));
    let (cached, zoom) = (page.snapshot_tiles, page.zoom);
    let tiles = if cached == 1 { "tile" } else { "tiles" };
    lines.push(if page.rows.is_empty() {
        format!(
            "no rows of {} in {cached} cached {tiles} at zoom {zoom} (not the whole source)",
            page.total
        )
    } else {
        format!(
            "rows {}–{} of {} in {cached} cached {tiles} at zoom {zoom} (not the whole source)",
            offset + 1,
            offset + page.rows.len() as u64,
            page.total
        )
    });
    lines
}

/// What `carto tiles select` prints: one line per fid, current with its
/// tile or stale with the reason, then what to do.
fn tiles_select_lines(
    s: &Session,
    layer: &str,
    snapshot: &str,
    fids: &[i64],
    json: bool,
) -> Result<Vec<String>> {
    let max = carto_session::TILE_SELECTION_MAX_IDS;
    if fids.len() > max {
        bail!(
            "at most {max} features at once, not {}: select them in batches",
            fids.len()
        );
    }
    let r = s
        .resolve_tile_features(layer, snapshot, fids)
        .context("checking the selection")?;
    if json {
        return Ok(vec![serde_json::to_string_pretty(&r)?]);
    }
    let mut lines: Vec<String> = r
        .features
        .iter()
        .map(|f| match (&f.key, &f.reason) {
            (Some(k), None) => format!("{} current (tile {}/{}/{})", f.feature_id, k.z, k.x, k.y),
            (_, reason) => format!(
                "{} stale: {}",
                f.feature_id,
                reason.as_deref().unwrap_or("not current")
            ),
        })
        .collect();
    if let Some(action) = &r.action {
        lines.push(action.clone());
    }
    Ok(lines)
}

/// What `carto tiles status` prints. A CLI session draws no canvas frame,
/// so its view is the reason there is none.
fn tile_status_lines(s: &Session, layer: &str, json: bool) -> Result<Vec<String>> {
    let status = s
        .tile_layer_status(layer)
        .context("reading the tile layer status")?;
    if json {
        return Ok(vec![serde_json::to_string_pretty(&status)?]);
    }
    let view = match (&status.view, &status.view_reason) {
        (Some(v), _) => format!(
            "view: requested {}, cached {}, empty {}, pending {}, failed {} (zoom {})",
            v.requested,
            v.cached,
            v.empty,
            v.pending,
            v.failed.len(),
            v.zoom
        ),
        (None, reason) => format!("view: {}", reason.as_deref().unwrap_or("none")),
    };
    let c = status.cache;
    Ok(vec![
        view,
        format!(
            "cache: {} tiles, {} empty, {} rows, {} pinned",
            c.tiles, c.empty_tiles, c.rows, c.pinned_tiles
        ),
    ])
}

#[cfg(test)]
mod tiles_status_tests {
    use super::*;

    /// `carto tiles status` prints the cache a saved package holds (the
    /// tiles `render` fetched), and the view's reason: a CLI run draws no
    /// canvas frame. `--json` is the session's object.
    #[test]
    fn tiles_status_cli_prints_counts() {
        use carto_testkit::catalog::server::{Fault, FaultServer, Resource};
        let server = FaultServer::start();
        server.script(
            "/0/0/0.pbf",
            vec![Fault::Ok(Resource::new(
                carto_data::tiles::test_tiles::mvt(),
                "\"t1\"",
                "application/x-protobuf",
            ))],
        );
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("m.bcarto");
        let mut s = Session::new("Tiles");
        s.set_view_extent(carto_session::Bbox::new(
            -20_037_508.342789244,
            -20_037_508.342789244,
            20_037_508.342789244,
            20_037_508.342789244,
        ))
        .unwrap();
        let layer = s
            .add_vector_tile_layer(carto_session::VectorTileSpec {
                name: "Water".into(),
                url: carto_session::TileUrl::Xyz(server.url("/{z}/{x}/{y}.pbf")),
                source_layer: "water".into(),
                min_zoom: 0,
                max_zoom: 0,
                attribution: None,
            })
            .unwrap()
            .id;
        s.render_png(256, 256).unwrap();
        s.save_package(&package).unwrap();
        let cli = Cli::try_parse_from([
            "carto",
            "tiles",
            "status",
            package.to_str().unwrap(),
            &layer,
        ])
        .unwrap();
        let Command::Tiles {
            action:
                TilesAction::Status {
                    package: parsed,
                    layer: id,
                    json,
                },
        } = cli.command
        else {
            panic!("expected carto tiles status");
        };
        assert!(!json);
        let s = open_cli_session_in(&parsed, None).unwrap();
        assert_eq!(
            tile_status_lines(&s, &id, false).unwrap(),
            [
                format!("view: {}", carto_session::NO_CANVAS_VIEW),
                "cache: 1 tiles, 0 empty, 2 rows, 0 pinned".to_string(),
            ]
        );
        let json: serde_json::Value =
            serde_json::from_str(&tile_status_lines(&s, &id, true).unwrap()[0]).unwrap();
        assert_eq!(
            json,
            serde_json::to_value(s.tile_layer_status(&id).unwrap()).unwrap()
        );
        assert_eq!(json["cache"]["tiles"], 1);
        assert_eq!(server.requests().len(), 1, "status asked for nothing");
        let imported = dir.path().join("square.geojson");
        std::fs::write(
            &imported,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
            "geometry":{"type":"Point","coordinates":[0,0]}}]}"#,
        )
        .unwrap();
        let mut s = s;
        let point = s.import_vector(&imported, None).unwrap().id;
        let error = format!("{:#}", tile_status_lines(&s, &point, false).unwrap_err());
        assert!(error.contains("is not a vector tile layer"), "{error}");
    }
}

#[cfg(test)]
mod tiles_table_tests {
    use super::*;

    /// A saved package with a `water` tile layer whose zoom 0 and zoom 1
    /// tile 1/0/0 were rendered from a loopback server; the package, the
    /// layer id and the server.
    fn package(
        dir: &std::path::Path,
    ) -> (PathBuf, String, carto_testkit::catalog::server::FaultServer) {
        use carto_testkit::catalog::server::{Fault, FaultServer, Resource};
        let server = FaultServer::start();
        for route in ["/0/0/0.pbf", "/1/0/0.pbf"] {
            server.script(
                route,
                vec![Fault::Ok(Resource::new(
                    carto_data::tiles::test_tiles::mvt(),
                    "\"t1\"",
                    "application/x-protobuf",
                ))],
            );
        }
        let package = dir.join("m.bcarto");
        let mut s = Session::new("Tiles");
        let world = carto_data::tiles::TileCoord::new(0, 0, 0).unwrap().bounds();
        s.set_view_extent(world).unwrap();
        let layer = s
            .add_vector_tile_layer(carto_session::VectorTileSpec {
                name: "Water".into(),
                url: carto_session::TileUrl::Xyz(server.url("/{z}/{x}/{y}.pbf")),
                source_layer: "water".into(),
                min_zoom: 0,
                max_zoom: 0,
                attribution: None,
            })
            .unwrap()
            .id;
        s.render_png(256, 256).unwrap();
        s.save_package(&package).unwrap();
        (package, layer, server)
    }

    fn table_args(zoom: Option<u8>) -> TilesTableArgs {
        TilesTableArgs {
            zoom,
            bbox: None,
            snapshot: None,
            limit: 20,
            offset: 0,
            sort: None,
            filter: None,
            json: false,
        }
    }

    /// `carto tiles table` parses its options and prints the header, the
    /// rows and the footer of cached tiles; without `--zoom` it browses the
    /// one cached zoom, and `--json` is the session's objects. Nothing is
    /// fetched.
    #[test]
    fn tiles_table_cli_prints_scope_rows_and_footer() {
        let dir = tempfile::tempdir().unwrap();
        let (package, layer, server) = package(dir.path());
        let requests = server.requests().len();
        let cli = Cli::try_parse_from([
            "carto",
            "tiles",
            "table",
            package.to_str().unwrap(),
            &layer,
            "--zoom",
            "0",
            "--bbox=-1e7,-1e7,1e7,1e7",
            "--sort",
            "name:desc",
            "--filter",
            "properties->>'class' = 'ocean'",
            "--limit",
            "5",
            "--json",
        ])
        .unwrap();
        let Command::Tiles {
            action:
                TilesAction::Table {
                    zoom,
                    bbox,
                    sort,
                    filter,
                    limit,
                    json,
                    ..
                },
        } = cli.command
        else {
            panic!("expected carto tiles table");
        };
        assert_eq!((zoom, limit, json), (Some(0), 5, true));
        assert!(bbox.is_some() && filter.is_some());
        assert!(sort.unwrap().descending);
        let s = open_cli_session_in(&package, None).unwrap();
        let lines = tiles_table_lines(&s, &layer, table_args(None)).unwrap();
        let snapshot = s
            .tile_table_scope(
                &layer,
                &carto_session::TileScopeRequest::Zoom {
                    zoom: 0,
                    bbox: None,
                },
            )
            .unwrap()
            .snapshot_id;
        assert_eq!(lines[0], format!("snapshot: {snapshot}"));
        assert!(lines[1].starts_with("read-only: "), "{lines:?}");
        assert!(
            lines[2].starts_with("coverage: 1 of 1 tiles of this range cached at zoom 0"),
            "{lines:?}"
        );
        assert_eq!(lines[3], "source ids: recorded");
        assert!(
            lines[4].starts_with("fid") && lines[4].contains("class"),
            "{lines:?}"
        );
        assert!(
            lines[5].contains("0/0/0") && lines[5].contains("ocean"),
            "{lines:?}"
        );
        assert_eq!(
            lines.last().unwrap(),
            "rows 1–1 of 1 in 1 cached tile at zoom 0 (not the whole source)"
        );
        let json = tiles_table_lines(
            &s,
            &layer,
            TilesTableArgs {
                json: true,
                ..table_args(Some(0))
            },
        )
        .unwrap();
        let page: serde_json::Value = serde_json::from_str(&json[1]).unwrap();
        assert_eq!(page["rows"][0]["key"]["source_layer"], "water");
        assert_eq!(page["rows"][0]["properties"]["class"], "ocean");
        // A stale or malformed snapshot is refused, never another page.
        let error = format!(
            "{:#}",
            tiles_table_lines(
                &s,
                &layer,
                TilesTableArgs {
                    snapshot: Some("tts1:0:0-0:0-0:1:0000000000000000".into()),
                    ..table_args(Some(0))
                }
            )
            .unwrap_err()
        );
        assert!(
            error.contains("stale") || error.contains("evicted"),
            "{error}"
        );
        assert_eq!(server.requests().len(), requests, "nothing fetched");
    }

    /// Several cached zooms without `--zoom`: they are named, and nothing
    /// is printed. `carto tiles select` reports current and stale fids.
    #[test]
    fn tiles_select_cli_prints_current_and_stale() {
        let dir = tempfile::tempdir().unwrap();
        let (package, layer, server) = package(dir.path());
        let s = open_cli_session_in(&package, None).unwrap();
        let fetcher = carto_data::tiles::XyzFetcher::new(&server.url("/{z}/{x}/{y}.pbf")).unwrap();
        let table = carto_session::TileUrl::Xyz(server.url("/{z}/{x}/{y}.pbf")).table_name();
        s.database()
            .unwrap()
            .fetch_tile(
                &table,
                carto_data::tiles::TileCoord::new(1, 0, 0).unwrap(),
                &fetcher,
            )
            .unwrap();
        let error = format!(
            "{:#}",
            tiles_table_lines(&s, &layer, table_args(None)).unwrap_err()
        );
        assert!(
            error.contains("zooms 0 (1 tiles), 1 (1 tiles): pass --zoom"),
            "{error}"
        );
        let snapshot = s
            .tile_table_scope(
                &layer,
                &carto_session::TileScopeRequest::Zoom {
                    zoom: 0,
                    bbox: None,
                },
            )
            .unwrap()
            .snapshot_id;
        let fid = carto_data::tiles::feature_id(
            carto_data::tiles::TileCoord::new(0, 0, 0).unwrap(),
            "water",
            0,
        );
        let deep = carto_data::tiles::feature_id(
            carto_data::tiles::TileCoord::new(1, 0, 0).unwrap(),
            "water",
            0,
        );
        let cli = Cli::try_parse_from([
            "carto",
            "tiles",
            "select",
            package.to_str().unwrap(),
            &layer,
            "--snapshot",
            &snapshot,
            &fid.to_string(),
            &deep.to_string(),
        ])
        .unwrap();
        let Command::Tiles {
            action: TilesAction::Select { fids, json, .. },
        } = cli.command
        else {
            panic!("expected carto tiles select");
        };
        assert_eq!((fids.as_slice(), json), (&[fid, deep][..], false));
        let lines = tiles_select_lines(&s, &layer, &snapshot, &fids, false).unwrap();
        assert_eq!(lines[0], format!("{fid} current (tile 0/0/0)"));
        assert!(
            lines[1].starts_with(&format!("{deep} stale: its tile 1/0/0 is outside")),
            "{lines:?}"
        );
        assert!(
            lines[2].starts_with("1 of 2 selected features is stale"),
            "{lines:?}"
        );
    }

    /// `--snapshot` prints that snapshot's coverage, never a new scope's:
    /// it needs no `--zoom` with several zooms cached, and a tile cached
    /// after it is a newer tile, not one of the footer's cached tiles.
    #[test]
    fn tiles_table_cli_snapshot_footer_is_of_the_snapshot() {
        use carto_testkit::catalog::server::{Fault, Resource};
        let dir = tempfile::tempdir().unwrap();
        let (package, layer, server) = package(dir.path());
        let s = open_cli_session_in(&package, None).unwrap();
        let fetcher = carto_data::tiles::XyzFetcher::new(&server.url("/{z}/{x}/{y}.pbf")).unwrap();
        let table = carto_session::TileUrl::Xyz(server.url("/{z}/{x}/{y}.pbf")).table_name();
        let db = s.database().unwrap();
        db.fetch_tile(
            &table,
            carto_data::tiles::TileCoord::new(1, 0, 0).unwrap(),
            &fetcher,
        )
        .unwrap();
        let zoom = |z| {
            s.tile_table_scope(
                &layer,
                &carto_session::TileScopeRequest::Zoom {
                    zoom: z,
                    bbox: None,
                },
            )
            .unwrap()
            .snapshot_id
        };
        let (z0, z1) = (zoom(0), zoom(1));
        // A tile arrives at zoom 1 after its snapshot.
        server.script(
            "/1/1/0.pbf",
            vec![Fault::Ok(Resource::new(
                carto_data::tiles::test_tiles::mvt(),
                "\"t1\"",
                "application/x-protobuf",
            ))],
        );
        db.fetch_tile(
            &table,
            carto_data::tiles::TileCoord::new(1, 1, 0).unwrap(),
            &fetcher,
        )
        .unwrap();
        let with = |snapshot: &str| TilesTableArgs {
            snapshot: Some(snapshot.into()),
            ..table_args(None)
        };
        let lines = tiles_table_lines(&s, &layer, with(&z0)).unwrap();
        assert_eq!(lines[0], format!("snapshot: {z0}"));
        assert!(
            lines[2].starts_with("coverage: 1 cached tile at zoom 0 in this snapshot"),
            "{lines:?}"
        );
        assert_eq!(
            lines.last().unwrap(),
            "rows 1–1 of 1 in 1 cached tile at zoom 0 (not the whole source)"
        );
        let lines = tiles_table_lines(&s, &layer, with(&z1)).unwrap();
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("1 newer tile(s) cached")),
            "{lines:?}"
        );
        assert!(
            lines
                .last()
                .unwrap()
                .ends_with("in 1 cached tile at zoom 1 (not the whole source)"),
            "the newer tile is not counted: {lines:?}"
        );
        // The page alone, in JSON, carries the snapshot's zoom and tiles.
        let json = tiles_table_lines(
            &s,
            &layer,
            TilesTableArgs {
                json: true,
                ..with(&z1)
            },
        )
        .unwrap();
        assert_eq!(json.len(), 1);
        let page: serde_json::Value = serde_json::from_str(&json[0]).unwrap();
        assert_eq!(
            (&page["zoom"], &page["snapshot_tiles"], &page["newer_tiles"]),
            (&1.into(), &1.into(), &1.into())
        );
        // A snapshot fixes the zoom and tiles.
        for extra in [["--zoom", "1"], ["--bbox", "0,0,1,1"]] {
            let mut argv = vec![
                "carto",
                "tiles",
                "table",
                package.to_str().unwrap(),
                &layer,
                "--snapshot",
                &z1,
            ];
            argv.extend(extra);
            assert!(Cli::try_parse_from(argv).is_err(), "{extra:?}");
        }
    }
}

#[cfg(test)]
mod mvt_cli_tests {
    use super::*;

    #[test]
    fn mvt_requires_source_layer_and_conflicts_with_other_sources() {
        let url = "https://example.test/{z}/{x}/{y}.pbf";
        let cli = Cli::try_parse_from([
            "carto",
            "add",
            "map.bcarto",
            "--mvt",
            url,
            "--source-layer",
            "water",
            "--min-zoom",
            "2",
            "--max-zoom",
            "12",
            "--attribution",
            "© Map",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Command::Add {
                mvt: Some(_),
                source_layer: Some(_),
                min_zoom: Some(2),
                max_zoom: Some(12),
                ..
            }
        ));
        for args in [
            vec!["carto", "add", "map.bcarto", "--mvt", url],
            vec!["carto", "add", "map.bcarto", "--source-layer", "water"],
            vec![
                "carto",
                "add",
                "map.bcarto",
                "data.geojson",
                "--mvt",
                url,
                "--source-layer",
                "water",
            ],
            vec![
                "carto",
                "add",
                "map.bcarto",
                "--xyz",
                url,
                "--mvt",
                url,
                "--source-layer",
                "water",
            ],
            vec![
                "carto",
                "add",
                "map.bcarto",
                "--mvt",
                url,
                "--source-layer",
                "water",
                "--tile-size",
                "256",
            ],
        ] {
            assert!(Cli::try_parse_from(&args).is_err(), "accepted {args:?}");
        }
    }
}

#[cfg(test)]
mod pmtiles_cli_tests {
    use super::*;
    #[test]
    fn pmtiles_parses_vector_raster_info_and_rejects_ambiguous_sources() {
        for extra in [
            vec![],
            vec!["--source-layer", "water"],
            vec!["--all-layers"],
        ] {
            let mut args = vec!["carto", "add", "map.bcarto", "--pmtiles", "map.pmtiles"];
            args.extend(extra);
            assert!(Cli::try_parse_from(args).is_ok());
        }
        assert!(matches!(
            Cli::try_parse_from(["carto", "tiles", "info", "map.pmtiles"])
                .unwrap()
                .command,
            Command::Tiles {
                action: TilesAction::Info { .. }
            }
        ));
        for extra in [
            vec!["--all-layers", "--source-layer", "water"],
            vec!["--xyz", "https://example/{z}/{x}/{y}.png"],
            vec!["data.tif"],
            vec!["--tile-size", "256"],
        ] {
            let mut args = vec!["carto", "add", "map.bcarto", "--pmtiles", "map.pmtiles"];
            args.extend(extra);
            assert!(Cli::try_parse_from(&args).is_err(), "accepted {args:?}");
        }
    }
}

/// Every `carto` subcommand has a row in the capability manifest (#321, ADR
/// 0012), and every CLI path a row cites exists: a new subcommand fails here
/// until a row in `carto-session/src/capabilities/` cites it.
#[cfg(test)]
mod capability_coverage {
    use std::collections::BTreeSet;

    use clap::CommandFactory;

    use super::Cli;

    #[test]
    fn command_tree_has_no_argument_or_group_collisions() {
        Cli::command().debug_assert();
    }

    /// Collects every subcommand path into `all`, and into `needed` the ones
    /// that need a row: each leaf, and each node that also runs on its own
    /// (`carto crs <package>`, `carto layer <package> <layer> --opacity …`).
    fn walk(
        cmd: &clap::Command,
        prefix: &str,
        needed: &mut BTreeSet<String>,
        all: &mut BTreeSet<String>,
    ) {
        for sub in cmd.get_subcommands().filter(|s| s.get_name() != "help") {
            let path = if prefix.is_empty() {
                sub.get_name().to_string()
            } else {
                format!("{prefix} {}", sub.get_name())
            };
            all.insert(path.clone());
            let leaf = sub.get_subcommands().all(|s| s.get_name() == "help");
            if leaf || sub.is_args_conflicts_with_subcommands_set() {
                needed.insert(path.clone());
            }
            walk(sub, &path, needed, all);
        }
    }

    #[test]
    fn walk_needs_leaves_and_runnable_groups() {
        let cmd = clap::Command::new("carto")
            .subcommand(clap::Command::new("leaf"))
            .subcommand(clap::Command::new("group").subcommand(clap::Command::new("child")))
            .subcommand(
                clap::Command::new("both")
                    .args_conflicts_with_subcommands(true)
                    .arg(clap::Arg::new("package"))
                    .subcommand(
                        clap::Command::new("sub")
                            .subcommand(clap::Command::new("deep"))
                            .subcommand(clap::Command::new("deeper")),
                    ),
            )
            .subcommand(clap::Command::new("help"));
        let mut needed = BTreeSet::new();
        let mut all = BTreeSet::new();
        walk(&cmd, "", &mut needed, &mut all);
        assert_eq!(
            needed.iter().map(String::as_str).collect::<Vec<_>>(),
            [
                "both",
                "both sub deep",
                "both sub deeper",
                "group child",
                "leaf"
            ]
        );
        assert_eq!(
            all.iter().map(String::as_str).collect::<Vec<_>>(),
            [
                "both",
                "both sub",
                "both sub deep",
                "both sub deeper",
                "group",
                "group child",
                "leaf"
            ]
        );
    }

    #[test]
    fn cli_subcommands_have_capability_rows() {
        let mut needed = BTreeSet::new();
        let mut all = BTreeSet::new();
        walk(&Cli::command(), "", &mut needed, &mut all);
        for path in ["layer", "crs", "layer move", "terrain project parameter"] {
            assert!(needed.contains(path), "{path} is not enumerated");
        }
        let cited: BTreeSet<&str> = carto_session::capabilities::manifest()
            .iter()
            .flat_map(|row| row.bindings.cli.iter().copied())
            .collect();
        // #331: executable/configuration selection belongs to the trusted eval
        // caller. It is harness orchestration, not a model-callable operation;
        // exposing arbitrary executable paths would create an inference escape.
        // #1547: seven owner-approved CLI-only format 1.0 conformance tools.
        // Transfer inspect and describe to their rows in #1552 and #1559.
        let host_harness_only = BTreeSet::from([
            "eval run",
            "publish inspect",
            "publish render",
            "publish locate",
            "publish identify",
            "publish make-fixtures",
            "field describe",
            "field make-fixture",
        ]);
        for path in &host_harness_only {
            assert!(all.contains(*path), "stale host-harness exception: {path}");
            assert!(
                !cited.contains(path),
                "host harness must not be a model tool: {path}"
            );
        }
        let missing: Vec<&String> = needed
            .iter()
            .filter(|p| !cited.contains(p.as_str()) && !host_harness_only.contains(p.as_str()))
            .collect();
        assert!(
            missing.is_empty(),
            "carto subcommands without a capability row (cite them in a row's bindings.cli in \
             carto-session/src/capabilities/): {missing:?}"
        );
        let unknown: Vec<&&str> = cited.iter().filter(|p| !all.contains(**p)).collect();
        assert!(
            unknown.is_empty(),
            "capability rows cite carto subcommands that do not exist: {unknown:?}"
        );
    }
}
