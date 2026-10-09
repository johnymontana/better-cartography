//! Frame time of the Metal canvas on real data. Imports vector files into a
//! session, then draws what the app draws during a trackpad pan and pinch and
//! a live window resize into an offscreen texture the size of a Retina window,
//! timing every frame: the engine call alone, and until the GPU has finished
//! the frame.
//!
//! ```sh
//! cd engine
//! cargo run -p carto-session --example canvas_frame_time -- \
//!     ../testdata/natural-earth/*.geojson
//! ```
//!
//! Add `--release` for optimized workspace crates (`make app` builds them
//! unoptimized). Options: `--size WxH` in pixels (default 2560x1600, a
//! 1280×800 pt window at 2×), `--frames N` per gesture (default 120),
//! `--png-dir DIR` to save the last gesture frame (`gesture.png`, the cached
//! scene redrawn under the pinch transform) and the same view after the
//! gesture ends (`committed.png`, rebuilt), as read back from the GPU.

use std::error::Error;
use std::path::PathBuf;
use std::time::Instant;

use carto_render::metal::offscreen::{Offscreen, Texture};
use carto_session::{Bbox, FrameKind, Session};

struct Stats {
    name: &'static str,
    engine_ms: Vec<f64>,
    frame_ms: Vec<f64>,
}

impl Stats {
    fn new(name: &'static str) -> Self {
        Stats {
            name,
            engine_ms: Vec::new(),
            frame_ms: Vec::new(),
        }
    }

    fn print(&self) {
        fn summary(v: &[f64]) -> String {
            let mut s = v.to_vec();
            s.sort_by(f64::total_cmp);
            let pct = |p: f64| s[((s.len() - 1) as f64 * p).round() as usize];
            let mean = s.iter().sum::<f64>() / s.len() as f64;
            format!(
                "mean {mean:6.2}  p50 {:6.2}  p95 {:6.2}  max {:6.2}",
                pct(0.5),
                pct(0.95),
                pct(1.0)
            )
        }
        println!(
            "{:<22} {:>4} frames  engine call ms: {}\n{:<33} until GPU done ms: {}",
            self.name,
            self.engine_ms.len(),
            summary(&self.engine_ms),
            "",
            summary(&self.frame_ms)
        );
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut files = Vec::new();
    let (mut width, mut height, mut frames) = (2560u32, 1600u32, 120usize);
    let mut png_dir: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--size" => {
                let v = args.next().ok_or("--size WxH")?;
                let (w, h) = v.split_once('x').ok_or("--size WxH")?;
                (width, height) = (w.parse()?, h.parse()?);
            }
            "--frames" => frames = args.next().ok_or("--frames N")?.parse()?,
            "--png-dir" => png_dir = Some(args.next().ok_or("--png-dir DIR")?.into()),
            _ => files.push(PathBuf::from(arg)),
        }
    }
    if files.is_empty() {
        return Err(
            "usage: canvas_frame_time [--size WxH] [--frames N] [--png-dir DIR] FILE...".into(),
        );
    }
    let gpu = Offscreen::system_default().ok_or("no Metal device")?;

    let mut session = Session::new("frame time");
    for f in &files {
        session.import_vector(f, None)?;
    }
    let view = session.view_extent();
    let tex = gpu.texture(width, height);
    let scale = 2.0;
    println!(
        "{} layer(s), {width}×{height} px at {scale}×, {frames} frames per gesture",
        files.len()
    );

    let frame =
        |session: &mut Session, tex: &Texture, extent: Bbox, kind: FrameKind, stats: &mut Stats| {
            let target = gpu.target(tex);
            let start = Instant::now();
            // SAFETY: the offscreen device, queue and texture outlive the call.
            unsafe { session.render_into_texture(&target, scale, extent, kind) }
                .expect("render_into_texture");
            stats.engine_ms.push(start.elapsed().as_secs_f64() * 1e3);
            gpu.finish(tex);
            stats.frame_ms.push(start.elapsed().as_secs_f64() * 1e3);
        };

    let mut first = Stats::new("first frame (cold)");
    frame(&mut session, &tex, view, FrameKind::Settled, &mut first);

    // A pan across 40 % of the view, then a pinch to 1.9×: live frames, drawn
    // from the cached scene under a transform.
    let mut pan = Stats::new("pan (cached scene)");
    for i in 0..frames {
        let dx = view.width() * 0.4 * i as f64 / frames as f64;
        let extent = shift(view, dx, 1.0);
        frame(&mut session, &tex, extent, FrameKind::Live, &mut pan);
    }
    let mut pinch = Stats::new("pinch (cached scene)");
    let zoom_at = |i: usize| 1.0 + 0.9 * i as f64 / frames as f64;
    for i in 0..frames {
        let extent = shift(view, 0.0, zoom_at(i));
        frame(&mut session, &tex, extent, FrameKind::Live, &mut pinch);
    }
    let gesture_builds = session.scene_builds();
    let save = |name: &str| -> Result<(), Box<dyn Error>> {
        if let Some(dir) = &png_dir {
            std::fs::write(dir.join(name), gpu.read_png(&tex)?)?;
        }
        Ok(())
    };
    save("gesture.png")?;

    // Gesture end: the view is committed and the scene rebuilt.
    let mut commit = Stats::new("gesture end (rebuild)");
    let mut extent = view;
    for i in 0..10 {
        extent = shift(view, 0.0, zoom_at(frames - 1) + 0.05 * i as f64);
        session.set_view_extent(extent)?;
        frame(&mut session, &tex, extent, FrameKind::Settled, &mut commit);
        if i == 0 {
            save("committed.png")?;
        }
    }

    // A live window resize: the drawable shrinks to 70 % of the width and
    // back, one size per frame, drawn from the cached scene; then one settled
    // frame rebuilds the scene for the final size.
    let mut resize = Stats::new("live resize (cached)");
    let before_resize = session.scene_builds();
    for i in 0..frames {
        let t = (i as f64 / frames as f64 * std::f64::consts::TAU).cos();
        let w = (width as f64 * (0.85 + 0.15 * t)).round() as u32;
        let sized = gpu.texture(w, height);
        frame(&mut session, &sized, extent, FrameKind::Live, &mut resize);
    }
    let resize_builds = session.scene_builds() - before_resize;
    let mut settle = Stats::new("resize end (rebuild)");
    let settled = gpu.texture(width * 9 / 10, height);
    frame(
        &mut session,
        &settled,
        extent,
        FrameKind::Settled,
        &mut settle,
    );

    for s in [&first, &pan, &pinch, &commit, &resize, &settle] {
        s.print();
    }
    println!(
        "scene builds: {gesture_builds} for the first frame and {} gesture frames, \
         {resize_builds} for {frames} live resize frames",
        2 * frames
    );
    Ok(())
}

/// `view` moved right by `dx` map units and zoomed in by `zoom` around its centre.
fn shift(view: Bbox, dx: f64, zoom: f64) -> Bbox {
    let [cx, cy] = view.center();
    let (hw, hh) = (view.width() / 2.0 / zoom, view.height() / 2.0 / zoom);
    Bbox::new(cx + dx - hw, cy - hh, cx + dx + hw, cy + hh)
}
