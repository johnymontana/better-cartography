//! Validate a packaged runtime without adding a shipping CLI command.
//! Run with `Resources vector-file [raster-file]`; failures are nonzero. The packager can
//! relocate this executable with the same dylibs as the app for a clean-host
//! offline smoke check. Nothing is installed into the user's extension cache.

use std::error::Error;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let resources = PathBuf::from(
        args.next()
            .ok_or("usage: bundled_runtime_smoke Resources vector-file [raster-file]")?,
    );
    let vector = PathBuf::from(
        args.next()
            .ok_or("usage: bundled_runtime_smoke Resources vector-file [raster-file]")?,
    );
    let raster = args.next().map(PathBuf::from);
    if args.next().is_some() {
        return Err("usage: bundled_runtime_smoke Resources vector-file [raster-file]".into());
    }
    carto_session::initialize_bundled_runtime(&resources)?;
    let mut session = carto_session::Session::new("Packaged runtime smoke");
    let layer = session.import_vector(&vector, None)?;
    session.set_crs("EPSG:8857")?;
    let png = session.render_png(256, 128)?;
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err("packaged render did not return a PNG".into());
    }
    println!(
        "bundled runtime ok: imported {} and rendered {} PNG bytes",
        layer.name,
        png.len()
    );
    if let Some(path) = raster {
        let mut raster_session = carto_session::Session::new("Packaged raster smoke");
        let layer = raster_session.import_raster(&path, None)?;
        raster_session.set_crs("EPSG:8857")?;
        let png = raster_session.render_png(256, 128)?;
        if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err("packaged raster render did not return a PNG".into());
        }
        println!(
            "bundled raster ok: imported {} and rendered {} PNG bytes",
            layer.name,
            png.len()
        );
    }
    Ok(())
}
