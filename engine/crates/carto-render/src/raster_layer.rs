//! Raster layers (#212): a window of the raster read for the viewport
//! ([`carto_data::RasterReader`]), coloured by the layer's
//! [`RasterStyle`] into one [`ImageItem`] that covers the viewport.
//!
//! The window is read at [`RASTER_SAMPLES_PER_POINT`] samples per point of
//! the viewport, which is sharp on a Retina canvas and in a 144-dpi export;
//! an export at a higher resolution draws those samples scaled up (a
//! resolution-aware read is a follow-up, with #164). Very large pages read
//! fewer, up to [`MAX_RASTER_SAMPLES`] in all.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use carto_core::display_list::{ImageItem, Item};
use carto_core::library;
use carto_core::{
    BandStyle, Color, Layer, LayerKind, Levels, Project, RampSpec, RasterSource, RasterStyle,
};
use carto_data::{DataError, RasterReader, RasterWindow};

use crate::scene::{Fragment, Viewport};

/// Samples per point (per viewport pixel) a raster layer is read at.
pub const RASTER_SAMPLES_PER_POINT: f64 = 2.0;

/// Most samples one raster layer reads for a scene: 16 M, about 64 MB of
/// colour and as much again per band read.
pub const MAX_RASTER_SAMPLES: f64 = 16_777_216.0;

/// Readers kept on a thread: GDAL datasets are `Send` but not `Sync`, so
/// each of the render thread's workers keeps its own, and with them
/// GDAL's open files and parsed headers between scenes.
const READERS_PER_THREAD: usize = 16;

thread_local! {
    static READERS: RefCell<HashMap<PathBuf, RasterReader>> = RefCell::new(HashMap::new());
}

/// Run `f` with this thread's reader of `path`, opening it if needed.
fn with_reader<T>(
    source: &RasterSource,
    package_dir: Option<&Path>,
    f: impl FnOnce(&RasterReader) -> Result<T, DataError>,
) -> Result<T, DataError> {
    let path = carto_data::xyz::raster_source_path(source, package_dir)?;
    READERS.with(|readers| {
        let mut readers = readers.borrow_mut();
        // A file changed or gone since it was opened is opened again, so a
        // render sees what is on disk (and says when it is missing).
        if readers.get(&path).is_some_and(|r| !r.is_current()) {
            readers.remove(&path);
        }
        if !readers.contains_key(&path) {
            let reader = RasterReader::open_source(source, package_dir)?;
            if readers.len() >= READERS_PER_THREAD {
                readers.clear();
            }
            readers.insert(path.to_path_buf(), reader);
        }
        f(&readers[&path])
    })
}

/// The number of samples across and down a raster layer reads for `vp`.
pub(crate) fn sample_size(vp: &Viewport) -> (usize, usize) {
    let (w, h) = (f64::from(vp.width_px), f64::from(vp.height_px));
    let factor = RASTER_SAMPLES_PER_POINT.min((MAX_RASTER_SAMPLES / (w * h).max(1.0)).sqrt());
    (
        (w * factor).round().max(1.0) as usize,
        (h * factor).round().max(1.0) as usize,
    )
}

/// Build a raster layer for `vp`: one image over the whole viewport. A
/// raster that cannot be read is a warning naming the layer and GDAL's
/// message, and an empty fragment, never a failed scene.
pub(crate) fn build_raster_fragment(
    project: &Project,
    layer: &Layer,
    vp: &Viewport,
    package_dir: Option<&Path>,
) -> Fragment {
    crate::raster_loader::RasterLoader::blocking(project, layer, vp, package_dir)
}

/// Blocking GDAL read, shared by exports and the background raster loader.
pub(crate) fn read_raster_fragment(
    project: &Project,
    layer: &Layer,
    vp: &Viewport,
    package_dir: Option<&Path>,
) -> Fragment {
    let LayerKind::Raster { source, style } = &layer.kind else {
        return Fragment::default();
    };
    let target_crs = project.crs.to_auth_string();
    let (width, height) = sample_size(vp);
    let image = with_reader(source, package_dir, |reader| {
        let bands = style.bands_read();
        let window = reader.read_window(
            &target_crs,
            vp.extent,
            width,
            height,
            &bands,
            style.resampling,
            style.nodata_transparent,
        )?;
        let range = match &style.bands {
            BandStyle::SingleBand {
                band,
                ramp: RampSpec::Named(_),
                min,
                max,
                ..
            } if min.is_none() || max.is_none() => {
                let (lo, hi) = reader.statistics(*band)?;
                Some((min.unwrap_or(lo), max.unwrap_or(hi)))
            }
            _ => None,
        };
        Ok(colorize(&window, style, range, vp))
    });
    match image {
        Ok(image) => Fragment {
            items: vec![Item::Image(image)],
            ..Fragment::default()
        },
        Err(e) => Fragment {
            warnings: vec![format!("layer “{}”: {e}", layer.name)],
            ..Fragment::default()
        },
    }
}

/// Colour a window read for `vp` by `style` into an image that covers the
/// viewport (`dest` is the viewport in points). `range` is the single band's
/// `(min, max)` when the style leaves either to the statistics; the style's
/// own values win.
///
/// A single band maps `(v - min) / (max - min)` through a named ramp (its
/// colours evenly spaced, blended or stepped), or each value through a ramp
/// of stops at data values. RGB applies the levels to each channel,
/// `((v - black) / (white - black)) ^ (1 / gamma)`, clamped, with the alpha
/// band (0 to 255) as alpha. NaN (outside the raster, or nodata) is
/// transparent.
pub fn colorize(
    window: &RasterWindow,
    style: &RasterStyle,
    range: Option<(f64, f64)>,
    vp: &Viewport,
) -> ImageItem {
    let n = window.width * window.height;
    let mut rgba = vec![0u8; n * 4];
    let band = |k: usize| window.bands.get(k).filter(|b| b.len() == n);
    match &style.bands {
        BandStyle::SingleBand {
            ramp,
            min,
            max,
            interpolate,
            ..
        } => {
            if let Some(values) = band(0) {
                let lookup = RampLookup::new(ramp, *min, *max, range, *interpolate);
                for (px, &v) in rgba.chunks_exact_mut(4).zip(values) {
                    if let Some(c) = lookup.color(v) {
                        px.copy_from_slice(&[c.r, c.g, c.b, c.a]);
                    }
                }
            }
        }
        BandStyle::Rgb { alpha, levels, .. } => {
            if let (Some(r), Some(g), Some(b)) = (band(0), band(1), band(2)) {
                let a = alpha.and_then(|_| band(3));
                let level = LevelLookup::new(levels);
                for (i, px) in rgba.chunks_exact_mut(4).enumerate() {
                    let (vr, vg, vb) = (r[i], g[i], b[i]);
                    if vr.is_nan() || vg.is_nan() || vb.is_nan() {
                        continue;
                    }
                    let opacity = match a {
                        Some(a) if a[i].is_nan() => continue,
                        Some(a) => a[i].clamp(0.0, 255.0).round() as u8,
                        None => 255,
                    };
                    px.copy_from_slice(&[level.map(vr), level.map(vg), level.map(vb), opacity]);
                }
            }
        }
    }
    ImageItem {
        width: window.width as u32,
        height: window.height as u32,
        rgba: Arc::new(rgba).into(),
        dest: [0.0, 0.0, vp.width_px as f32, vp.height_px as f32],
    }
}

/// A single band's ramp, ready to colour values.
struct RampLookup {
    /// Stops at data values, ascending.
    stops: Vec<(f64, Color)>,
    interpolate: bool,
    /// For a named ramp, its `[min, max]`; `None` for stops at values.
    stretch: Option<(f64, f64)>,
}

impl RampLookup {
    fn new(
        ramp: &RampSpec,
        min: Option<f64>,
        max: Option<f64>,
        range: Option<(f64, f64)>,
        interpolate: bool,
    ) -> Self {
        match ramp {
            RampSpec::Named(name) => {
                let colors = library::ramp(name)
                    .or_else(|| library::ramp("viridis"))
                    .map(|r| r.stops.clone())
                    .unwrap_or_else(|| vec![Color::BLACK, Color::WHITE]);
                let last = (colors.len().max(2) - 1) as f64;
                let stops = colors
                    .into_iter()
                    .enumerate()
                    .map(|(i, c)| (i as f64 / last, c))
                    .collect();
                let (lo, hi) = range.unwrap_or((0.0, 1.0));
                RampLookup {
                    stops,
                    interpolate,
                    stretch: Some((min.unwrap_or(lo), max.unwrap_or(hi))),
                }
            }
            RampSpec::Stops(stops) => RampLookup {
                stops: stops.clone(),
                interpolate,
                stretch: None,
            },
        }
    }

    fn color(&self, v: f32) -> Option<Color> {
        if v.is_nan() || self.stops.is_empty() {
            return None;
        }
        let v = f64::from(v);
        let stops = &self.stops;
        let Some((lo, hi)) = self.stretch else {
            return Some(stop_color(stops, v, self.interpolate));
        };
        // Position along a named ramp, 0 to 1; a flat range sits midway.
        let t = if hi > lo {
            ((v - lo) / (hi - lo)).clamp(0.0, 1.0)
        } else {
            0.5
        };
        if self.interpolate {
            return Some(stop_color(stops, t, true));
        }
        // Stepped: as many equal classes as the ramp has colours.
        let n = stops.len();
        let class = ((t * n as f64).floor() as usize).min(n - 1);
        Some(stops[class].1)
    }
}

/// The colour at `v` along stops at values: blended between the two
/// around it, or the last stop at or below it; clamped at both ends.
fn stop_color(stops: &[(f64, Color)], v: f64, interpolate: bool) -> Color {
    let first = stops[0];
    if v <= first.0 {
        return first.1;
    }
    let next = stops.partition_point(|(s, _)| *s <= v);
    if next >= stops.len() {
        return stops[stops.len() - 1].1;
    }
    let (a, b) = (stops[next - 1], stops[next]);
    if !interpolate || b.0 <= a.0 {
        return a.1;
    }
    let f = (v - a.0) / (b.0 - a.0);
    let mix = |x: u8, y: u8| (f64::from(x) + (f64::from(y) - f64::from(x)) * f).round() as u8;
    Color::rgba(
        mix(a.1.r, b.1.r),
        mix(a.1.g, b.1.g),
        mix(a.1.b, b.1.b),
        mix(a.1.a, b.1.a),
    )
}

/// RGB levels, ready to map values.
struct LevelLookup {
    black: f64,
    span: f64,
    exponent: f64,
}

impl LevelLookup {
    fn new(levels: &Levels) -> Self {
        LevelLookup {
            black: levels.black,
            span: (levels.white - levels.black).max(f64::MIN_POSITIVE),
            exponent: 1.0 / levels.gamma.max(f64::MIN_POSITIVE),
        }
    }

    fn map(&self, v: f32) -> u8 {
        let t = ((f64::from(v) - self.black) / self.span).clamp(0.0, 1.0);
        (t.powf(self.exponent) * 255.0).round() as u8
    }
}

#[cfg(test)]
mod tests {
    use carto_core::{Bbox, Resampling};

    use super::*;

    fn vp(width: u32, height: u32) -> Viewport {
        Viewport {
            extent: Bbox::new(0.0, 0.0, f64::from(width), f64::from(height)),
            width_px: width,
            height_px: height,
        }
    }

    fn window(bands: Vec<Vec<f32>>) -> RasterWindow {
        let n = bands[0].len();
        RasterWindow {
            width: n,
            height: 1,
            nodata: vec![None; bands.len()],
            bands,
        }
    }

    fn single(
        ramp: RampSpec,
        min: Option<f64>,
        max: Option<f64>,
        interpolate: bool,
    ) -> RasterStyle {
        RasterStyle {
            bands: BandStyle::SingleBand {
                band: 1,
                ramp,
                min,
                max,
                interpolate,
            },
            resampling: Resampling::Bilinear,
            nodata_transparent: true,
        }
    }

    fn pixels(image: &ImageItem) -> Vec<[u8; 4]> {
        image
            .rgba
            .chunks_exact(4)
            .map(|p| [p[0], p[1], p[2], p[3]])
            .collect()
    }

    fn hex(c: Color) -> [u8; 4] {
        [c.r, c.g, c.b, c.a]
    }

    /// Viridis from 0 to 100: its ends at and beyond them, its middle stop
    /// (the fifth of nine) at 50, and NaN transparent.
    #[test]
    fn a_named_ramp_stretches_from_min_to_max() {
        let viridis = &library::ramp("viridis").unwrap().stops;
        let style = single(
            RampSpec::Named("viridis".into()),
            Some(0.0),
            Some(100.0),
            true,
        );
        let w = window(vec![vec![-5.0, 0.0, 50.0, 100.0, 300.0, f32::NAN]]);
        let image = colorize(&w, &style, None, &vp(6, 1));
        assert_eq!((image.width, image.height), (6, 1));
        assert_eq!(image.dest, [0.0, 0.0, 6.0, 1.0]);
        let px = pixels(&image);
        assert_eq!(px[0], hex(viridis[0]));
        assert_eq!(px[1], hex(viridis[0]));
        assert_eq!(px[2], hex(viridis[4]));
        assert_eq!(px[3], hex(viridis[8]));
        assert_eq!(px[4], hex(viridis[8]));
        assert_eq!(px[5][3], 0, "NaN is transparent");
        // Between stops, blended: 6.25 is halfway from the first to the second.
        let w = window(vec![vec![6.25]]);
        let mid = pixels(&colorize(&w, &style, None, &vp(1, 1)))[0];
        let (a, b) = (viridis[0], viridis[1]);
        let half = |x: u8, y: u8| ((f64::from(x) + f64::from(y)) / 2.0).round() as u8;
        assert_eq!(mid, [half(a.r, b.r), half(a.g, b.g), half(a.b, b.b), 255]);
    }

    /// Stepped, a named ramp is as many equal classes as it has colours;
    /// stops at values take the last stop at or below.
    #[test]
    fn stepped_ramps_take_class_colours() {
        let greys = &library::ramp("Greys").unwrap().stops;
        let style = single(
            RampSpec::Named("Greys".into()),
            Some(0.0),
            Some(90.0),
            false,
        );
        let w = window(vec![vec![0.0, 9.9, 10.0, 6.25, 89.0]]);
        let px = pixels(&colorize(&w, &style, None, &vp(5, 1)));
        assert_eq!(px[0], hex(greys[0]));
        assert_eq!(px[1], hex(greys[0]));
        assert_eq!(px[2], hex(greys[1]));
        assert_eq!(px[3], hex(greys[0]), "not blended");
        assert_eq!(px[4], hex(greys[8]));

        let stops = RampSpec::Stops(vec![
            (0.0, Color::rgb(0, 0, 255)),
            (1000.0, Color::rgb(0, 255, 0)),
            (3000.0, Color::rgb(255, 255, 255)),
        ]);
        let w = window(vec![vec![-10.0, 500.0, 1000.0, 2000.0, 5000.0]]);
        let stepped = pixels(&colorize(
            &w,
            &single(stops.clone(), None, None, false),
            None,
            &vp(5, 1),
        ));
        assert_eq!(stepped[1], [0, 0, 255, 255]);
        assert_eq!(stepped[2], [0, 255, 0, 255]);
        assert_eq!(stepped[3], [0, 255, 0, 255]);
        assert_eq!(stepped[4], [255, 255, 255, 255]);
        let blended = pixels(&colorize(
            &w,
            &single(stops, None, None, true),
            None,
            &vp(5, 1),
        ));
        assert_eq!(blended[0], [0, 0, 255, 255]);
        assert_eq!(blended[1], [0, 128, 128, 255]);
        assert_eq!(blended[3], [128, 255, 128, 255]);
        assert_eq!(blended[4], [255, 255, 255, 255]);
    }

    /// Without `min` and `max` the statistics' range stretches the ramp;
    /// one given wins over the statistics.
    #[test]
    fn min_and_max_come_from_the_statistics_when_unset() {
        let viridis = &library::ramp("viridis").unwrap().stops;
        let w = window(vec![vec![10.0, 20.0]]);
        let unset = single(RampSpec::default(), None, None, true);
        let px = pixels(&colorize(&w, &unset, Some((10.0, 20.0)), &vp(2, 1)));
        assert_eq!((px[0], px[1]), (hex(viridis[0]), hex(viridis[8])));
        let max_only = single(RampSpec::default(), None, Some(15.0), true);
        let px = pixels(&colorize(&w, &max_only, Some((10.0, 20.0)), &vp(2, 1)));
        assert_eq!((px[0], px[1]), (hex(viridis[0]), hex(viridis[8])));
        let px = pixels(&colorize(&w, &max_only, Some((0.0, 20.0)), &vp(2, 1)));
        assert_ne!(px[0], hex(viridis[0]));
    }

    /// RGB: levels stretch black to white, gamma above 1 brightens, the
    /// alpha band is the alpha and NaN in any channel is transparent.
    #[test]
    fn rgb_levels_gamma_and_alpha() {
        let rgb = |alpha: Option<u32>, levels: Levels| RasterStyle {
            bands: BandStyle::Rgb {
                red: 1,
                green: 2,
                blue: 3,
                alpha,
                levels,
            },
            ..RasterStyle::default()
        };
        let w = window(vec![
            vec![0.0, 64.0, 128.0, 255.0, f32::NAN],
            vec![0.0, 64.0, 128.0, 255.0, 0.0],
            vec![0.0, 64.0, 128.0, 255.0, 0.0],
        ]);
        let px = pixels(&colorize(
            &w,
            &rgb(None, Levels::default()),
            None,
            &vp(5, 1),
        ));
        assert_eq!(px[0], [0, 0, 0, 255]);
        assert_eq!(px[1], [64, 64, 64, 255]);
        assert_eq!(px[3], [255, 255, 255, 255]);
        assert_eq!(px[4][3], 0, "NaN in red");
        let stretched = Levels {
            black: 64.0,
            white: 128.0,
            gamma: 1.0,
        };
        let px = pixels(&colorize(&w, &rgb(None, stretched), None, &vp(5, 1)));
        assert_eq!((px[1][0], px[2][0], px[3][0]), (0, 255, 255));
        let bright = Levels {
            gamma: 2.2,
            ..Levels::default()
        };
        let px = pixels(&colorize(&w, &rgb(None, bright), None, &vp(5, 1)));
        let expected = ((64.0f64 / 255.0).powf(1.0 / 2.2) * 255.0).round() as u8;
        assert_eq!(px[1][0], expected);
        assert!(expected > 64, "gamma 2.2 brightens");
        assert_eq!(px[3][0], 255);

        let mut with_alpha = w.clone();
        with_alpha
            .bands
            .push(vec![255.0, 128.0, 0.0, f32::NAN, 255.0]);
        let px = pixels(&colorize(
            &with_alpha,
            &rgb(Some(4), Levels::default()),
            None,
            &vp(5, 1),
        ));
        assert_eq!(
            [px[0][3], px[1][3], px[2][3], px[3][3], px[4][3]],
            [255, 128, 0, 0, 0]
        );
    }

    #[test]
    fn samples_are_two_per_point_up_to_the_cap() {
        assert_eq!(sample_size(&vp(320, 200)), (640, 400));
        let (w, h) = sample_size(&vp(10_000, 10_000));
        assert!((w * h) as f64 <= MAX_RASTER_SAMPLES * 1.001, "{w} × {h}");
        assert_eq!(w, h);
    }
}
