//! Read-only published map and field commands and conformance generators.
use anyhow::{Result, ensure};
use carto_published::{Reader, field, fixtures};
use clap::Subcommand;
use std::{collections::HashSet, path::PathBuf};

#[derive(Subcommand)]
pub enum PublishAction {
    /// Read a map. Every open checks the digest and validates the payloads.
    Inspect {
        file: PathBuf,
        #[arg(long)]
        verify: bool,
    },
    /// Compose a whole level or a rectangle in pixels, with all groups on unless hidden.
    Render {
        file: PathBuf,
        #[arg(long)]
        sheet: u32,
        #[arg(long)]
        level: u32,
        #[arg(long,value_parser=rectangle,value_name="X,Y,WIDTH,HEIGHT")]
        rect: Option<[u32; 4]>,
        #[arg(long, value_name = "GROUP")]
        hide: Vec<String>,
        #[arg(short = 'o', long)]
        output: PathBuf,
    },
    /// Place a WGS 84 fix in every accepting frame.
    Locate {
        file: PathBuf,
        #[arg(long, allow_negative_numbers = true)]
        lat: f64,
        #[arg(long, allow_negative_numbers = true)]
        lon: f64,
    },
    /// Identify visible ink and labels in sheet points at a display level (defaults to the finest built level).
    Identify {
        file: PathBuf,
        #[arg(long)]
        sheet: u32,
        #[arg(long)]
        level: Option<u32>,
        #[arg(long)]
        x: f64,
        #[arg(long)]
        y: f64,
        #[arg(long, default_value_t = 22.0)]
        radius: f64,
        #[arg(long, value_name = "GROUP")]
        hide: Vec<String>,
    },
    /// Generate the provisional Reader conformance set.
    MakeFixtures { dir: PathBuf },
}

#[derive(Subcommand)]
pub enum FieldAction {
    /// Validate the file and print its binding and summary, without importing.
    Describe { file: PathBuf },
    /// Write the matching field return for the River bend fixture.
    MakeFixture { output: PathBuf },
}

fn rectangle(value: &str) -> Result<[u32; 4], String> {
    let numbers = value
        .split(',')
        .map(str::parse)
        .collect::<Result<Vec<u32>, _>>()
        .map_err(|e| e.to_string())?;
    numbers
        .try_into()
        .map_err(|_| "expected x,y,width,height".to_string())
}

fn hidden(reader: &Reader, names: Vec<String>) -> Result<HashSet<String>> {
    for name in &names {
        ensure!(
            reader
                .manifest()
                .groups
                .iter()
                .any(|group| &group.id == name),
            "unknown group {name}"
        );
    }
    Ok(names.into_iter().collect())
}

pub fn run(action: PublishAction) -> Result<()> {
    match action {
        PublishAction::Inspect { file, verify } => {
            let reader = Reader::open(&file)?;
            if verify {
                println!("ok")
            } else {
                println!("{}", serde_json::to_string_pretty(reader.manifest())?);
            }
        }
        PublishAction::Render {
            file,
            sheet,
            level,
            rect,
            hide,
            output,
        } => {
            let reader = Reader::open(&file)?;
            let data = reader.render(sheet, level, rect, &hidden(&reader, hide)?)?;
            ensure!(
                output
                    .extension()
                    .is_some_and(|s| s.eq_ignore_ascii_case("png")),
                "use a .png destination"
            );
            if output.try_exists()? {
                ensure!(
                    std::fs::canonicalize(&output)? != std::fs::canonicalize(&file)?,
                    "the output must not replace the source"
                );
            }
            let mut target = tempfile::NamedTempFile::new_in(
                output
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(std::path::Path::new(".")),
            )?;
            std::io::Write::write_all(&mut target, &data)?;
            target.persist(&output)?;
        }
        PublishAction::Locate { file, lat, lon } => {
            let reader = Reader::open(&file)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&reader.locate(lat, lon)?)?
            );
        }
        PublishAction::Identify {
            file,
            sheet,
            level,
            x,
            y,
            radius,
            hide,
        } => {
            let reader = Reader::open(&file)?;
            println!(
                "{}",
                serde_json::to_string_pretty(&reader.identify(
                    sheet,
                    match level {
                        Some(id) => id,
                        None => reader.finest_built(sheet)?,
                    },
                    x,
                    y,
                    radius,
                    &hidden(&reader, hide)?
                )?)?
            );
        }
        PublishAction::MakeFixtures { dir } => fixtures::make(&dir)?,
    }
    Ok(())
}

pub fn run_field(action: FieldAction) -> Result<()> {
    match action {
        FieldAction::Describe { file } => println!(
            "{}",
            serde_json::to_string_pretty(&field::describe(&file)?)?
        ),
        FieldAction::MakeFixture { output } => field::make_fixture(&output)?,
    }
    Ok(())
}
