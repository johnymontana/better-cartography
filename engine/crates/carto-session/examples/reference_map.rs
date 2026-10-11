//! Rebuild the M1 reference package, PNG and Illustrator SVG from the presets.
#[path = "support/reference_map.rs"]
mod reference_map;

use std::path::PathBuf;

use carto_session::SvgExportOptions;
use reference_map::{HEIGHT, WIDTH};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let output = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("usage: reference_map OUTPUT_DIR")?,
    );
    let mut session = reference_map::build()?.ok_or("run `make fixtures` first")?;
    std::fs::create_dir_all(&output)?;
    let package = output.join("reference-world.bcarto");
    if package.exists() {
        return Err(format!(
            "{} already exists; choose a new output directory",
            package.display()
        )
        .into());
    }
    session.save_package(&package)?;
    std::fs::write(
        output.join("reference-world.png"),
        session.render_png(WIDTH, HEIGHT)?,
    )?;
    session.export_svg(
        &output.join("reference-world.svg"),
        WIDTH,
        HEIGHT,
        &SvgExportOptions {
            illustrator: true,
            ..Default::default()
        },
    )?;
    println!(
        "Reference package, PNG and SVG written to {}",
        output.display()
    );
    Ok(())
}
