//! Render a sheet of display-list text to a PNG for a visual check: halos,
//! text on a path, a user-chosen font, tracking, two lines, OpenType
//! features and a variable-font axis (the sheet is in `sheet.rs`).
//!
//! ```sh
//! cargo run -p carto-render --example text_sample -- /tmp/text_sample.png
//! ```

mod sheet;

use carto_render::render_png;

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "text_sample.png".into());
    let png = render_png(
        &sheet::sheet(),
        sheet::WIDTH,
        sheet::HEIGHT,
        Some(sheet::SEA),
    )
    .expect("render");
    std::fs::write(&out, png).expect("write PNG");
    println!("{out}");
}
