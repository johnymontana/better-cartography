//! `cargo bench -p carto-labels`: placing 5 000 candidates.
//!
//! PLAN §4.7 budgets the label pass at 100 ms for 5 000 candidates. This
//! bench times its placement step alone (`place_with`: greedy placement
//! and the bounded refinement) on 5 000 ready-made point candidates, and
//! asserts the budget for that step (on the best of five runs, so a busy
//! machine does not fail it) before handing over to criterion for the
//! timings. It is not a `cargo test`, which builds without optimizations.
//! CI runs it as `cargo bench -p carto-labels --bench place -- --test`: the
//! assertion, then each benchmark once.
//!
//! It is also a regression gate against a stored baseline (PLAN §7), on one
//! machine: `make bench-labels-baseline` saves criterion's timings as the
//! baseline `main` (`-- --save-baseline main`), and after a change `make
//! bench-labels` (`-- --baseline main`) compares with them and fails when
//! a benchmark's median is more than [`TOLERANCE`] slower. CI checks only
//! the absolute budget: hosted runners differ from run to run by more than
//! that, while two runs on one Mac differ by a few per cent.
//!
//! The whole pass (resolving labels, shaping their text with SkParagraph,
//! generating candidates, collecting obstacles, placing) is timed on
//! Natural Earth by `cargo run -p carto-session --example label_pass_time`.

use std::hint::black_box;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use carto_labels::{Budget, Candidate, Obstacle, PointOptions, place_with, point_candidates};
use criterion::{Criterion, criterion_group};

const LABELS: u64 = 625;
const BUDGET: Duration = Duration::from_millis(100);
/// How much slower than the baseline a benchmark's median may be.
const TOLERANCE: f64 = 0.20;
/// The benchmarks, as criterion names them and their directories.
const PLACE: &str = "place 5000 candidates";
const PLACE_GREEDILY: &str = "place 5000 candidates greedily";

/// 625 point labels, eight candidates each, scattered over 1 600 × 1 000
/// px: dense enough that greedy placement leaves a fifth of them out. Each
/// point has a 7 px marker, an obstacle.
fn scene() -> (Vec<Candidate>, Vec<Obstacle>) {
    // A linear congruential generator: fixed input without a dependency.
    let mut state = 0x853c_49e6_748f_ea9bu64;
    let mut next = move || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 40) as f32 / (1u64 << 24) as f32
    };
    let mut candidates = Vec::new();
    let mut obstacles = Vec::new();
    for id in 0..LABELS {
        let point = [next() * 1600.0, next() * 1000.0];
        let width = 30.0 + next() * 60.0;
        let extent = [-width / 2.0, -11.0, width / 2.0, 4.0];
        let priority = (next() * 10.0).floor();
        let options = PointOptions {
            radius: 3.5,
            ..PointOptions::default()
        };
        for position in point_candidates(extent, point, options) {
            candidates.push(Candidate::new(id, priority, position));
        }
        obstacles.push(Obstacle::new([
            point[0] - 3.5,
            point[1] - 3.5,
            point[0] + 3.5,
            point[1] + 3.5,
        ]));
    }
    (candidates, obstacles)
}

fn assert_budget() {
    let (candidates, obstacles) = scene();
    assert_eq!(candidates.len(), 5_000);
    let mut placed = 0;
    let best = (0..5)
        .map(|_| {
            let start = Instant::now();
            placed = black_box(place_with(&candidates, &obstacles, Budget::default())).len();
            start.elapsed()
        })
        .min()
        .expect("five runs");
    let greedy = place_with(&candidates, &obstacles, Budget::GREEDY).len();
    println!(
        "placed {placed} of {LABELS} labels ({greedy} greedily) from {} candidates in {best:?} \
         (budget {BUDGET:?})",
        candidates.len()
    );
    assert!(
        best < BUDGET,
        "placing 5 000 candidates took {best:?}, over the {BUDGET:?} budget"
    );
}

fn bench(c: &mut Criterion) {
    let (candidates, obstacles) = scene();
    c.bench_function(PLACE, |b| {
        b.iter(|| place_with(black_box(&candidates), &obstacles, Budget::default()))
    });
    c.bench_function(PLACE_GREEDILY, |b| {
        b.iter(|| place_with(black_box(&candidates), &obstacles, Budget::GREEDY))
    });
}

criterion_group!(benches, bench);

fn main() {
    assert_budget();
    benches();
    Criterion::default().configure_from_args().final_summary();
    if let Some(baseline) = compared_baseline() {
        assert_no_regression(&baseline);
    }
}

/// The baseline criterion compared with: `--baseline <name>` or
/// `--baseline-lenient <name>` (also written `--baseline=<name>`), unless
/// it only ran each benchmark once (`--test`).
fn compared_baseline() -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--test") {
        return None;
    }
    args.iter().enumerate().find_map(|(i, arg)| {
        ["--baseline", "--baseline-lenient"]
            .iter()
            .find_map(|flag| {
                if arg == flag {
                    args.get(i + 1).cloned()
                } else {
                    arg.strip_prefix(flag)?
                        .strip_prefix('=')
                        .map(str::to_string)
                }
            })
    })
}

/// Where criterion keeps its results, found as criterion finds it:
/// `$CRITERION_HOME`, else `criterion` in the Cargo target directory.
fn criterion_home() -> PathBuf {
    if let Some(home) = std::env::var_os("CRITERION_HOME") {
        return home.into();
    }
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            let output = std::process::Command::new(std::env::var_os("CARGO")?)
                .args(["metadata", "--format-version", "1", "--no-deps"])
                .output()
                .ok()?;
            let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
            metadata["target_directory"].as_str().map(PathBuf::from)
        })
        .unwrap_or_else(|| "target".into());
    target.join("criterion")
}

/// The median of a benchmark's run (`new`) or of a baseline, in
/// nanoseconds, from criterion's `estimates.json`.
fn median(home: &std::path::Path, bench: &str, run: &str) -> Option<f64> {
    let path = home.join(bench).join(run).join("estimates.json");
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    json["median"]["point_estimate"].as_f64()
}

/// Fail when a benchmark's median of this run is over [`TOLERANCE`] slower
/// than in `baseline`. A benchmark without the baseline (with
/// `--baseline-lenient`) is reported and passes.
fn assert_no_regression(baseline: &str) {
    let home = criterion_home();
    let mut regressions = Vec::new();
    for bench in [PLACE, PLACE_GREEDILY] {
        let Some(now) = median(&home, bench, "new") else {
            panic!("no results for “{bench}” in {}", home.display());
        };
        let Some(then) = median(&home, bench, baseline) else {
            println!("{bench}: no baseline “{baseline}” to compare with");
            continue;
        };
        let change = now / then - 1.0;
        let verdict = if change > TOLERANCE {
            regressions.push(bench);
            "REGRESSED"
        } else {
            "ok"
        };
        println!(
            "{bench}: median {:.3} ms against {:.3} ms in baseline “{baseline}”: {:+.1} % \
             (tolerance +{:.0} %) {verdict}",
            now / 1e6,
            then / 1e6,
            change * 100.0,
            TOLERANCE * 100.0
        );
    }
    assert!(
        regressions.is_empty(),
        "slower than baseline “{baseline}” by more than {:.0} %: {regressions:?}",
        TOLERANCE * 100.0
    );
}
