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
//! The whole pass (resolving labels, shaping their text with SkParagraph,
//! generating candidates, collecting obstacles, placing) is timed on
//! Natural Earth by `cargo run -p carto-session --example label_pass_time`.

use std::hint::black_box;
use std::time::{Duration, Instant};

use carto_labels::{Budget, Candidate, Obstacle, PointOptions, place_with, point_candidates};
use criterion::{Criterion, criterion_group};

const LABELS: u64 = 625;
const BUDGET: Duration = Duration::from_millis(100);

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
            offset: 2.0,
            leader: None,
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
    c.bench_function("place 5000 candidates", |b| {
        b.iter(|| place_with(black_box(&candidates), &obstacles, Budget::default()))
    });
    c.bench_function("place 5000 candidates greedily", |b| {
        b.iter(|| place_with(black_box(&candidates), &obstacles, Budget::GREEDY))
    });
}

criterion_group!(benches, bench);

fn main() {
    assert_budget();
    benches();
    Criterion::default().configure_from_args().final_summary();
}
