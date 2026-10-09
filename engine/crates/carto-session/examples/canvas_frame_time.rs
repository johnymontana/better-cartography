//! Frame time of the Metal canvas on real data. Imports vector files into a
//! session, then draws what the app draws during a trackpad pan and pinch and
//! a live window resize into an offscreen texture the size of a Retina window,
//! timing every frame: the engine call alone, and until the GPU has finished
//! the frame. Scenes are built on the engine's render thread (#10), so the
//! frame at the end of a gesture draws the old scene moved into place
//! ("stale redraw") and the rebuild is timed on its own, as the app sees it:
//! from that frame until the render thread reports the scene ready. A pinch
//! on past the 2× zoom drift asks for a scene mid-gesture: the frame on which
//! it arrives, which records its pictures, is reported on its own line.
//!
//! ```sh
//! cd engine
//! cargo run -p carto-session --example canvas_frame_time -- \
//!     ../testdata/natural-earth/*.geojson
//! # 1:10 m countries, rivers and places (`testdata/fetch.sh --10m`):
//! cargo run -p carto-session --example canvas_frame_time -- \
//!     ../testdata/natural-earth/ne_10m_*.geojson
//! # A cold first frame of a 1 M-point GeoParquet layer:
//! cargo run -p carto-session --example canvas_frame_time -- --points 1000000
//! ```
//!
//! Add `--release` for optimized workspace crates (`make app` builds them
//! unoptimized). Options: `--size WxH` in pixels (default 2560x1600, a
//! 1280×800 pt window at 2×), `--frames N` per gesture (default 120),
//! `--crs CRS` for the map (default Web Mercator), `--points N` to add a
//! layer of N random points written to a GeoParquet file by DuckDB,
//! `--png-dir DIR` to save the last gesture frame (`gesture.png`, the cached
//! scene redrawn under the pinch transform) and the same view once its scene
//! is rebuilt (`committed.png`), as read back from the GPU.

use std::error::Error;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use carto_render::metal::offscreen::{Offscreen, Texture};
use carto_session::{Bbox, FrameKind, Session};

struct Stats {
    name: &'static str,
    engine_ms: Vec<f64>,
    frame_ms: Vec<f64>,
    stale: usize,
}

impl Stats {
    fn new(name: &'static str) -> Self {
        Stats {
            name,
            engine_ms: Vec::new(),
            frame_ms: Vec::new(),
            stale: 0,
        }
    }

    fn print(&self) {
        println!(
            "{:<26} {:>4} frames ({} stale)  engine call ms: {}\n{:<44} until GPU done ms: {}",
            self.name,
            self.engine_ms.len(),
            self.stale,
            summary(&self.engine_ms),
            "",
            summary(&self.frame_ms)
        );
    }
}

/// Times of something other than a frame (a rebuild on the render thread).
struct Times {
    name: &'static str,
    ms: Vec<f64>,
}

impl Times {
    fn print(&self) {
        println!(
            "{:<26} {:>4} scenes            ms: {}",
            self.name,
            self.ms.len(),
            summary(&self.ms)
        );
    }
}

/// The frame of a gesture on which a scene the render thread built for it
/// arrives.
struct Arrival {
    /// Of the gesture, from 0.
    frame: usize,
    /// Frames since the first stale one, which asked for a scene.
    after: usize,
    since_asked_ms: f64,
    engine_ms: f64,
    frame_ms: f64,
}

fn summary(v: &[f64]) -> String {
    if v.is_empty() {
        return "n/a".into();
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let pct = |p: f64| s[((s.len() - 1) as f64 * p).round() as usize];
    let mean = s.iter().sum::<f64>() / s.len() as f64;
    format!(
        "mean {mean:7.2}  p50 {:7.2}  p95 {:7.2}  max {:7.2}",
        pct(0.5),
        pct(0.95),
        pct(1.0)
    )
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut files = Vec::new();
    let (mut width, mut height, mut frames) = (2560u32, 1600u32, 120usize);
    let mut png_dir: Option<PathBuf> = None;
    let mut crs: Option<String> = None;
    let mut points: Option<u64> = None;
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
            "--crs" => crs = Some(args.next().ok_or("--crs CRS")?),
            "--points" => points = Some(args.next().ok_or("--points N")?.parse()?),
            _ => files.push(PathBuf::from(arg)),
        }
    }
    if files.is_empty() && points.is_none() {
        return Err(
            "usage: canvas_frame_time [--size WxH] [--frames N] [--crs CRS] \
                    [--points N] [--png-dir DIR] FILE..."
                .into(),
        );
    }
    let gpu = Offscreen::system_default().ok_or("no Metal device")?;

    let mut session = Session::new("frame time");
    if let Some(crs) = &crs {
        session.set_crs(crs)?;
    }
    let tmp = std::env::temp_dir().join(format!("canvas_frame_time-{}", std::process::id()));
    if let Some(n) = points {
        // A GeoParquet file as DuckDB writes it for a geometry column.
        std::fs::create_dir_all(&tmp)?;
        let path = tmp.join("points.parquet");
        let start = Instant::now();
        let db = carto_data::Database::open_in_memory()?;
        db.execute_batch(&format!(
            "COPY (SELECT ST_Point(random() * 360 - 180, random() * 170 - 85) AS geom, \
             i AS id FROM range({n}) r(i)) TO '{}' (FORMAT parquet)",
            path.display()
        ))?;
        println!(
            "wrote {n} points to GeoParquet in {:.0} ms",
            ms(start.elapsed())
        );
        files.push(path);
    }
    let start = Instant::now();
    for f in &files {
        session.import_vector(f, None)?;
    }
    println!("imported in {:.0} ms", ms(start.elapsed()));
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
            stats.engine_ms.push(ms(start.elapsed()));
            gpu.finish(tex);
            stats.frame_ms.push(ms(start.elapsed()));
            stats.stale += usize::from(session.last_frame_was_stale());
            start
        };

    // The cold first frame: nothing to draw yet, so paper while the render
    // thread builds the scene; the first frame with the map follows once it
    // is ready.
    let mut cold = Stats::new("first frame (cold)");
    let asked = frame(&mut session, &tex, view, FrameKind::Settled, &mut cold);
    session.wait_for_scene();
    let mut first = Stats::new("first frame with the map");
    frame(&mut session, &tex, view, FrameKind::Settled, &mut first);
    let first_map = ms(asked.elapsed());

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
    session.wait_for_scene();
    let gesture_builds = session.scene_builds();
    let save = |name: &str| -> Result<(), Box<dyn Error>> {
        if let Some(dir) = &png_dir {
            std::fs::write(dir.join(name), gpu.read_png(&tex)?)?;
        }
        Ok(())
    };
    save("gesture.png")?;

    // A pinch on to 3×: past the 2× zoom drift every frame asks the render
    // thread for its own scene and draws the cached one meanwhile (stale).
    // The first scene built lands mid-gesture, on the first frame that is
    // not stale again, which records its pictures.
    let mut deep = Stats::new("pinch past 2× (rebuild)");
    let before_deep = session.scene_builds();
    let mut first_stale: Option<(usize, Instant)> = None;
    let mut arrival: Option<Arrival> = None;
    for i in 0..frames {
        let extent = shift(view, 0.0, 1.0 + 2.0 * i as f64 / frames as f64);
        let start = frame(&mut session, &tex, extent, FrameKind::Live, &mut deep);
        if session.last_frame_was_stale() {
            first_stale.get_or_insert((i, start));
        } else if let Some((stale_at, asked)) = first_stale
            && arrival.is_none()
            && session.scene_builds() > before_deep
        {
            arrival = Some(Arrival {
                frame: i,
                after: i - stale_at,
                since_asked_ms: ms(start - asked),
                engine_ms: deep.engine_ms[i],
                frame_ms: deep.frame_ms[i],
            });
        }
    }
    session.wait_for_scene();
    let deep_builds = session.scene_builds() - before_deep;
    // Back to the view the pinches began at, so that the gesture end below
    // starts from the same scene as without this pinch.
    let mut back = Stats::new("back to the first view");
    frame(&mut session, &tex, view, FrameKind::Settled, &mut back);
    session.wait_for_scene();
    frame(&mut session, &tex, view, FrameKind::Settled, &mut back);

    // Gesture end: the view is committed; the settled frame draws the cached
    // scene moved into place at once, and the render thread rebuilds it.
    let mut commit = Stats::new("gesture end (stale redraw)");
    let mut rebuild = Times {
        name: "rebuild (render thread)",
        ms: Vec::new(),
    };
    let mut fresh = Stats::new("gesture end (new scene)");
    let mut extent = view;
    for i in 0..10 {
        extent = shift(view, 0.0, zoom_at(frames - 1) + 0.05 * i as f64);
        session.set_view_extent(extent)?;
        let asked = frame(&mut session, &tex, extent, FrameKind::Settled, &mut commit);
        session.wait_for_scene();
        rebuild.ms.push(ms(asked.elapsed()));
        frame(&mut session, &tex, extent, FrameKind::Settled, &mut fresh);
        if i == 0 {
            save("committed.png")?;
        }
    }

    // A live window resize: the drawable shrinks to 70 % of the width and
    // back, one size per frame, drawn from the cached scene; then one settled
    // frame asks for the scene of the final size.
    let mut resize = Stats::new("live resize (cached)");
    let before_resize = session.scene_builds();
    for i in 0..frames {
        let t = (i as f64 / frames as f64 * std::f64::consts::TAU).cos();
        let w = (width as f64 * (0.85 + 0.15 * t)).round() as u32;
        let sized = gpu.texture(w, height);
        frame(&mut session, &sized, extent, FrameKind::Live, &mut resize);
    }
    session.wait_for_scene();
    let resize_builds = session.scene_builds() - before_resize;
    let mut settle = Stats::new("resize end (stale redraw)");
    let mut resize_rebuild = Times {
        name: "resize rebuild (render)",
        ms: Vec::new(),
    };
    let settled = gpu.texture(width * 9 / 10, height);
    let asked = frame(
        &mut session,
        &settled,
        extent,
        FrameKind::Settled,
        &mut settle,
    );
    session.wait_for_scene();
    resize_rebuild.ms.push(ms(asked.elapsed()));

    for s in [&cold, &first] {
        s.print();
    }
    println!(
        "{:<26} {first_map:.1} ms after the first frame",
        "map on screen"
    );
    for s in [&pan, &pinch, &deep] {
        s.print();
    }
    match &arrival {
        Some(a) => println!(
            "{:<26} frame {} of {frames}, {} after the first stale one ({:.0} ms later)\n\
             {:<44} engine call ms: {:7.2}  until GPU done ms: {:7.2}",
            "new scene mid-gesture",
            a.frame + 1,
            a.after,
            a.since_asked_ms,
            "",
            a.engine_ms,
            a.frame_ms
        ),
        None => println!(
            "{:<26} none: the pinch ended before the render thread built a scene",
            "new scene mid-gesture"
        ),
    }
    commit.print();
    rebuild.print();
    fresh.print();
    resize.print();
    settle.print();
    resize_rebuild.print();
    println!(
        "scene builds: {gesture_builds} for the first frame and {} gesture frames, \
         {deep_builds} for the {frames}-frame pinch past 2×, {resize_builds} for {frames} live \
         resize frames; {} layer builds in all",
        2 * frames,
        session.layer_builds()
    );
    for w in session.last_render_warnings() {
        println!("warning: {w}");
    }
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(())
}

/// `view` moved right by `dx` map units and zoomed in by `zoom` around its centre.
fn shift(view: Bbox, dx: f64, zoom: f64) -> Bbox {
    let [cx, cy] = view.center();
    let (hw, hh) = (view.width() / 2.0 / zoom, view.height() / 2.0 / zoom);
    Bbox::new(cx + dx - hw, cy - hh, cx + dx + hw, cy + hh)
}
