//! Rebuild the tetons-fixture-pack@1 package, PNG and Illustrator SVG through
//! `Session`, mirroring docs/qa/tetons-fixture/recipe.sh.
#[path = "support/tetons_map.rs"]
mod tetons_map;

use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let output = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("usage: tetons_map OUTPUT_DIR")?,
    );
    let mut session = tetons_map::build()?.ok_or(tetons_map::SKIP)?;
    std::fs::create_dir_all(&output)?;
    let package = output.join("tetons.bcarto");
    if package.exists() {
        return Err(format!(
            "{} already exists; choose a new output directory",
            package.display()
        )
        .into());
    }
    session.save_package(&package)?;
    for (file, svg) in [("tetons-relief.png", false), ("tetons-relief.svg", true)] {
        let written = tetons_map::export(&session, &output.join(file), svg)?;
        for warning in written.warnings {
            eprintln!("warning: {warning}");
        }
    }
    println!(
        "Tetons package, PNG and SVG written to {}",
        output.display()
    );
    Ok(())
}
