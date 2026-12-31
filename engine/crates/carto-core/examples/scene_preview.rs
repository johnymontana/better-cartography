//! Portable CPU microbenchmark. Run in release, with no arguments for a
//! deterministic synthetic ridge or pass WIDTH HEIGHT PITCH_M HEIGHTS RGBA.
//! Heights are row-major little-endian f32 metres. RGBA8 alpha zero marks
//! missing data. The first sample has local coordinates (0, 0). No disk
//! cache eviction, application startup, source verification or GPU timing.
use carto_core::scene_mesh::{SurfaceGrid, resolve_surface};
use std::{error::Error, fs, time::Instant};

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let cold = Instant::now();
    let (w, h, pitch, z, rgba) = match &args[..] {
        [] => {
            let z = (0..257 * 257)
                .map(|i| {
                    let x = (i % 257) as f32;
                    let y = (i / 257) as f32;
                    Some(1200. + 160. * (x / 11.).sin() * (y / 8.).cos())
                })
                .collect::<Vec<_>>();
            (257, 257, 30., z, [188, 179, 141, 255].repeat(257 * 257))
        }
        [w, h, pitch, heights, rgba] => {
            let (w, h) = (w.parse::<u32>()?, h.parse::<u32>()?);
            if !(2..=257).contains(&w) || !(2..=257).contains(&h) {
                return Err("expected 2–257 samples on each axis".into());
            }
            for path in [heights, rgba] {
                if fs::metadata(path)?.len() != u64::from(w * h) * 4 {
                    return Err("wrong file length".into());
                }
            }
            let rgba = fs::read(rgba)?;
            let z = fs::read(heights)?
                .chunks_exact(4)
                .zip(rgba.chunks_exact(4))
                .map(|(raw, pixel)| {
                    (pixel[3] != 0).then(|| f32::from_le_bytes(raw.try_into().unwrap()))
                })
                .collect();
            (w, h, pitch.parse()?, z, rgba)
        }
        _ => return Err("expected WIDTH HEIGHT PITCH_M HEIGHTS RGBA".into()),
    };
    let grid = SurfaceGrid {
        width: w,
        height: h,
        step_m: pitch,
        west_m: 0.,
        north_m: 0.,
        elevations_m: &z,
        rgba: &rgba,
        baked: false,
    };
    let mut camera = grid.fit_camera(WIDTH, HEIGHT, 25.)?;
    let initial = resolve_surface(grid, camera, WIDTH, HEIGHT, || false)?;
    let cold_us = cold.elapsed().as_micros();
    println!(
        "CPU 1920×1080 · {w}×{h} samples · cold fixture + first solve {cold_us} µs · {} triangles · {} estimated preview bytes",
        initial.triangles,
        grid.preview_bytes(WIDTH, HEIGHT)?
    );
    drop(initial);
    let mut times = [0; 10];
    for (i, t) in times.iter_mut().enumerate() {
        camera.heading_deg = 36. * (i + 1) as f64 % 360.;
        let start = Instant::now();
        let image = resolve_surface(grid, camera, WIDTH, HEIGHT, || false)?;
        std::hint::black_box(&image);
        *t = start.elapsed().as_micros();
    }
    println!("Warm orbit solves (µs) {times:?}");
    times.sort();
    println!("Nearest-rank p95 {} µs", times[9]);
    Ok(())
}
