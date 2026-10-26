//! Snapshot assertions for engine tests: golden images for the raster
//! backend and normalized SVG for the SVG writer.
//!
//! ADR 0002 makes the raster backend the regression net for every backend,
//! since they all draw the same display list. Tests render a small scene and
//! hand the pixels to [`golden::assert_png`], or the writer's output to
//! [`svg::assert_snapshot`]. References live next to the test that owns them
//! (`carto-render/tests/golden/` for the raster scenes) and are committed.
//!
//! # Golden images
//!
//! ```ignore
//! let rgba = carto_render::render_rgba(&display_list, 320, 200, Some(Color::WHITE))?;
//! carto_testkit::golden::assert_png(&golden_dir, "polygons-3857", &rgba, 320, 200);
//! ```
//!
//! The rendering is compared with `<dir>/<name>.png` by a perceptual score,
//! [`golden::dssim`]: multi-scale SSIM on CIELAB, computed per 64×64 tile and
//! reported for the worst tile as `1 / SSIM − 1`, so `0` means identical and
//! the score grows without bound. Scoring tiles rather than the whole image
//! keeps a local change (a missing marker or label) from being averaged away
//! by unchanged paper, and makes the score independent of the image size.
//! The test fails when the score exceeds [`golden::THRESHOLD`], 0.02.
//!
//! The threshold is pinned by the calibration tests in
//! `carto-render/tests/golden.rs`: widening every stroke by one pixel, or
//! dropping one marker, must score above it; shifting the whole scene by
//! 0.3 px (anti-aliasing jitter), or drawing it with the Metal backend
//! instead of the CPU raster, must score below it. Moving the edge of a
//! 6 px marker by half a pixel stays under it, so a scene meant to pin
//! marker outlines needs larger markers.
//!
//! **The scale.** The score is this crate's own DSSIM. It follows the
//! convention of kornelski's `dssim` tool (`1 / SSIM − 1`), but the numbers
//! are not interchangeable with that tool's, which is AGPL-3.0 and therefore
//! not a dependency of this Apache-2.0 workspace. The agent evals' "render
//! perceptually matches golden within 0.02" (`evals/tasks/*.yaml`) means a
//! score on this scale, which is the same tolerance as the golden tests.
//!
//! # SVG snapshots
//!
//! [`svg::normalize`] puts SVG text in a canonical form that ignores what
//! does not change the picture: whitespace between tags, attribute order and
//! quoting, and digits past the second decimal of numbers in attribute
//! values. Each element and text run is written on its own line, indented
//! by depth, so a snapshot diff reads like a code diff, and snapshots are
//! stored normalized.
//!
//! The SVG writer is snapshotted with the golden scenes: `assert_scene` in
//! `carto-render/tests/golden.rs` writes each scene's display list to SVG
//! as well and compares it with `tests/golden/<scene>.svg`, next to the PNG
//! of the same display list:
//!
//! ```ignore
//! let svg = write_svg(&display_list, 320, 200, Some(Color::WHITE), &options)?;
//! carto_testkit::svg::assert_snapshot(&golden_dir(), name, &svg.svg);
//! ```
//!
//! # M5 tolerances and fixtures
//!
//! [`tolerance`] holds the frozen M5 comparison bounds (#839, #365): geometry
//! 0.01 pt analytic and 0.05 pt after a boolean or offset, colour ΔE2000 1.0,
//! raster DSSIM 0.02 ([`golden::THRESHOLD`]) plus alpha 2/255 on hard edges,
//! text position 0.1 pt and effect extent ±0.5 px at 300 dpi. Each
//! comparison returns a report of the measured value against the bound; a
//! test names a bound and cannot loosen it.
//!
//! # Updating references
//!
//! Run the tests with `UPDATE_GOLDEN=1` to write the current output as the
//! reference (`UPDATE_GOLDEN=1 cargo test -p carto-render --test golden`),
//! look at the result and commit it. A reference whose pixels (or normalized
//! text) did not change is left untouched, so the update only touches what
//! moved.
//!
//! # Failures
//!
//! A failing assertion writes `<name>.actual.png` and `<name>.diff.png` (or
//! `<name>.actual.svg`) to [`diff_dir`], `engine/target/golden-diffs` unless
//! `CARGO_TARGET_DIR` moves the target directory, and panics with the score
//! and the paths. CI uploads that directory as the `golden-diffs` artifact
//! when the engine job fails.

use std::fs;
use std::path::{Path, PathBuf};

#[cfg(feature = "catalog")]
pub mod catalog;
pub mod golden;
#[cfg(feature = "sql-probe")]
pub mod sql_probe;
pub mod svg;
pub mod terrain;
pub mod tiles;
pub mod tolerance;

/// The environment variable that turns assertions into reference updates.
pub const UPDATE_ENV: &str = "UPDATE_GOLDEN";

/// Whether `UPDATE_GOLDEN` asks for references to be rewritten (`1`, `true`
/// or `yes`).
pub fn update_requested() -> bool {
    std::env::var(UPDATE_ENV)
        .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
}

/// Where failing assertions write what they saw: `golden-diffs` in the
/// Cargo target directory (`engine/target` by default).
pub fn diff_dir() -> PathBuf {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let workspace = workspace.canonicalize().unwrap_or(workspace);
    let target = match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) => workspace.join(dir),
        None => workspace.join("target"),
    };
    target.join("golden-diffs")
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("creating {}: {e}", parent.display()))?;
    }
    fs::write(path, bytes).map_err(|e| format!("writing {}: {e}", path.display()))
}

/// Remove what an earlier failing run left for `name`, so the diff directory
/// only holds failures of the latest run.
fn remove_stale(diff_dir: &Path, name: &str, suffixes: &[&str]) {
    for suffix in suffixes {
        let _ = fs::remove_file(diff_dir.join(format!("{name}{suffix}")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_dir_is_in_the_engine_target_directory() {
        if std::env::var_os("CARGO_TARGET_DIR").is_some() {
            return;
        }
        let dir = diff_dir();
        assert!(dir.ends_with("target/golden-diffs"), "{}", dir.display());
        assert!(
            dir.parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("Cargo.toml")
                .exists(),
            "the workspace root holds the target directory: {}",
            dir.display()
        );
    }
}
