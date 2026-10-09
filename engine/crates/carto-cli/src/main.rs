//! `carto`: headless access to the engine for CI, docs, batch export and
//! agent evals. Every subcommand maps onto `carto-session` or `carto-data`.

use std::path::PathBuf;

use anyhow::{Context, Result};
use carto_data::Database;
use carto_session::Session;
use carto_session::{Color, SimpleStyle};
use clap::{ArgGroup, Parser, Subcommand};

#[derive(Parser)]
#[command(name = "carto", version, about = "Better Cartography engine CLI")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create an empty .bcarto package.
    New {
        package: PathBuf,
        #[arg(long, default_value = "Untitled Map")]
        name: String,
        /// Map CRS, e.g. EPSG:3857 (default), EPSG:8857 (Equal Earth) or a PROJ string.
        #[arg(long)]
        crs: Option<String>,
    },
    /// Import a vector file into a package and add a layer for it.
    Add {
        package: PathBuf,
        file: PathBuf,
        #[arg(long)]
        name: Option<String>,
    },
    /// List the layers of a package.
    Layers { package: PathBuf },
    /// Print a package's map CRS, or change it and zoom to the data.
    Crs {
        package: PathBuf,
        /// New CRS, e.g. EPSG:8857 (Equal Earth), ESRI:54030 (Robinson) or a PROJ string.
        crs: Option<String>,
    },
    /// Render a package's current view to PNG.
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
        /// raster. Needs a Metal device.
        #[arg(long)]
        gpu: bool,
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
    /// Run SQL against a DuckDB database and print JSON lines.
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
        /// Replace the whole style with JSON read from this file (`-` for stdin).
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

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    match Cli::parse().command {
        Command::New { package, name, crs } => {
            let mut s = Session::new(name);
            if let Some(crs) = crs {
                s.set_crs(&crs).context("setting the CRS")?;
            }
            s.save_package(&package).context("saving package")?;
            println!("created {}", package.display());
        }
        Command::Add {
            package,
            file,
            name,
        } => {
            let mut s = Session::open_package(&package).context("opening package")?;
            let layer = s
                .import_vector(&file, name.as_deref())
                .context("importing")?;
            s.save_package(&package).context("saving package")?;
            println!(
                "added layer “{}” ({}) id={}",
                layer.name, layer.kind, layer.id
            );
        }
        Command::Layers { package } => {
            let s = Session::open_package(&package).context("opening package")?;
            for l in s.list_layers() {
                let indent = "  ".repeat(l.depth as usize);
                let vis = if l.visible { "●" } else { "○" };
                println!("{indent}{vis} {} [{}] {}", l.name, l.kind, l.id);
            }
        }
        Command::Crs { package, crs } => {
            let mut s = Session::open_package(&package).context("opening package")?;
            match crs {
                None => println!("{}", s.crs()),
                Some(crs) => {
                    if s.set_crs(&crs).context("setting the CRS")? {
                        s.save_package(&package).context("saving package")?;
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
        } => {
            let mut s = Session::open_package(&package).context("opening package")?;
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
                        "raster  driver={} size={}×{} bands={}",
                        r.driver, r.width, r.height, r.bands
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
            let database = Database::open(&db).context("opening database")?;
            let stem = file
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            let table = table.unwrap_or_else(|| carto_data::sanitize_table_name(&stem));
            let s = database.import_vector(&file, &table).context("importing")?;
            println!(
                "imported {} rows into {} (geometry: {}, type: {})",
                s.rows,
                s.table,
                s.geometry_column.as_deref().unwrap_or("none"),
                s.geometry_type.as_deref().unwrap_or("none")
            );
        }
        Command::Sql { db, query } => {
            let database = Database::open(&db).context("opening database")?;
            for line in database.query_json(&query).context("running query")? {
                println!("{line}");
            }
        }
        Command::Style {
            action: StyleAction::Get { package, layer },
        } => {
            let s = Session::open_package(&package).context("opening package")?;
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
            let mut s = Session::open_package(&package).context("opening package")?;
            let changed = match json {
                Some(path) => {
                    let text = if path.as_os_str() == "-" {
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
                s.save_package(&package).context("saving package")?;
                println!("updated the style of layer {layer}");
            } else {
                println!("the style of layer {layer} is unchanged");
            }
        }
    }
    Ok(())
}
