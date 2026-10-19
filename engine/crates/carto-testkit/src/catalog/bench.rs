//! Stage timing for acquisition benchmarks: how long catalog lookup,
//! search, network, decode, import and render each took, how many bytes
//! each moved and how often each ran, for a cold or warm cache.
//!
//! A fixture run reports `"environment": "fixture"` and, when the fault
//! server throttled it, the simulated chunk size and per-chunk latency.
//! These numbers describe the fixture run only; they are not measurements
//! of any provider and support no performance claim (#363 owns those).
//!
//! ```ignore
//! let timer = StageTimer::new(CacheState::Cold).simulated(server.throttle());
//! {
//!     let _network = timer.start(Stage::Network);
//!     let bytes = fetch_all(&server);
//!     timer.add_bytes(Stage::Network, bytes.len() as u64);
//! }
//! let json = timer.report().to_json();
//! ```
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;

use super::server::Throttle;

/// The `schema` value of a [`BenchReport`].
pub const BENCH_SCHEMA: &str = "carto-bench-stages@1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Catalog,
    Search,
    Network,
    Decode,
    Import,
    Render,
}

impl Stage {
    pub const ALL: [Stage; 6] = [
        Stage::Catalog,
        Stage::Search,
        Stage::Network,
        Stage::Decode,
        Stage::Import,
        Stage::Render,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CacheState {
    Cold,
    Warm,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Totals {
    elapsed: Duration,
    bytes: u64,
    count: u64,
}

/// Collects stage durations, bytes and counts. Cloning shares the totals,
/// so worker threads can record into one timer.
#[derive(Clone)]
pub struct StageTimer {
    cache: CacheState,
    simulated: Option<Throttle>,
    totals: Arc<Mutex<[Totals; 6]>>,
}

/// Records the time since [`StageTimer::start`] when dropped.
pub struct StageGuard {
    timer: StageTimer,
    stage: Stage,
    started: Instant,
}

impl Drop for StageGuard {
    fn drop(&mut self) {
        self.timer.record(self.stage, self.started.elapsed());
    }
}

impl StageTimer {
    pub fn new(cache: CacheState) -> Self {
        Self {
            cache,
            simulated: None,
            totals: Arc::new(Mutex::new([Totals::default(); 6])),
        }
    }

    /// Note the fault server's simulated bandwidth in the report.
    pub fn simulated(mut self, throttle: Option<Throttle>) -> Self {
        self.simulated = throttle;
        self
    }

    pub fn start(&self, s: Stage) -> StageGuard {
        StageGuard {
            timer: self.clone(),
            stage: s,
            started: Instant::now(),
        }
    }

    /// Add one run of `s` that took `elapsed` (for durations measured
    /// elsewhere, or deterministic tests).
    pub fn record(&self, s: Stage, elapsed: Duration) {
        let mut totals = self.totals.lock().unwrap();
        let t = &mut totals[s as usize];
        t.elapsed += elapsed;
        t.count += 1;
    }

    pub fn add_bytes(&self, s: Stage, n: u64) {
        self.totals.lock().unwrap()[s as usize].bytes += n;
    }

    /// Stages that ran or moved bytes, in [`Stage::ALL`] order.
    pub fn report(&self) -> BenchReport {
        let totals = *self.totals.lock().unwrap();
        BenchReport {
            schema: BENCH_SCHEMA,
            environment: "fixture",
            cache: self.cache,
            simulated: self.simulated.map(|t| Simulated {
                chunk_bytes: t.chunk_bytes,
                per_chunk_ms: t.per_chunk.as_secs_f64() * 1000.0,
            }),
            stages: Stage::ALL
                .iter()
                .zip(totals)
                .filter(|(_, t)| t.count > 0 || t.bytes > 0)
                .map(|(stage, t)| StageReport {
                    stage: *stage,
                    nanos: u64::try_from(t.elapsed.as_nanos()).unwrap_or(u64::MAX),
                    bytes: t.bytes,
                    count: t.count,
                })
                .collect(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Simulated {
    pub chunk_bytes: usize,
    pub per_chunk_ms: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StageReport {
    pub stage: Stage,
    pub nanos: u64,
    pub bytes: u64,
    pub count: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BenchReport {
    pub schema: &'static str,
    /// Always `fixture` here; live suites write `live` themselves.
    pub environment: &'static str,
    pub cache: CacheState,
    pub simulated: Option<Simulated>,
    pub stages: Vec<StageReport>,
}

impl BenchReport {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("bench reports serialize")
    }

    pub fn stage(&self, s: Stage) -> Option<&StageReport> {
        self.stages.iter().find(|r| r.stage == s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::server::{FaultServer, Resource};
    use std::io::{Read, Write};

    #[test]
    fn stages_are_kept_apart_and_serialize_in_order() {
        let timer = StageTimer::new(CacheState::Warm);
        timer.record(Stage::Render, Duration::from_nanos(30));
        timer.record(Stage::Catalog, Duration::from_nanos(5));
        timer.record(Stage::Catalog, Duration::from_nanos(7));
        timer.add_bytes(Stage::Network, 2048);
        let report = timer.report();
        assert_eq!(
            report.to_json(),
            r#"{"schema":"carto-bench-stages@1","environment":"fixture","cache":"warm","simulated":null,"stages":[{"stage":"catalog","nanos":12,"bytes":0,"count":2},{"stage":"network","nanos":0,"bytes":2048,"count":0},{"stage":"render","nanos":30,"bytes":0,"count":1}]}"#
        );
        assert_eq!(report.stage(Stage::Catalog).unwrap().count, 2);
        assert!(report.stage(Stage::Decode).is_none());
    }

    #[test]
    fn guards_record_on_drop_across_clones() {
        let timer = StageTimer::new(CacheState::Cold);
        let worker = timer.clone();
        std::thread::spawn(move || {
            let _decode = worker.start(Stage::Decode);
        })
        .join()
        .unwrap();
        {
            let _import = timer.start(Stage::Import);
        }
        let report = timer.report();
        assert_eq!(report.stage(Stage::Decode).unwrap().count, 1);
        assert_eq!(report.stage(Stage::Import).unwrap().count, 1);
        assert_eq!(report.cache, CacheState::Cold);
    }

    #[test]
    fn a_throttled_fixture_fetch_reports_its_simulated_bandwidth() {
        let throttle = Throttle {
            chunk_bytes: 512,
            per_chunk: Duration::from_millis(2),
        };
        let server = FaultServer::with_throttle(throttle);
        server.set_resource(
            "/asset",
            Resource::new(vec![7; 2048], "\"a\"", "application/octet-stream"),
        );
        let timer = StageTimer::new(CacheState::Cold).simulated(server.throttle());
        let body = {
            let _network = timer.start(Stage::Network);
            let mut stream =
                std::net::TcpStream::connect(server.base_url().trim_start_matches("http://"))
                    .unwrap();
            stream
                .write_all(b"GET /asset HTTP/1.1\r\nHost: f\r\n\r\n")
                .unwrap();
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes).unwrap();
            bytes
        };
        timer.add_bytes(Stage::Network, body.len() as u64);
        let json: serde_json::Value = serde_json::from_str(&timer.report().to_json()).unwrap();
        assert_eq!(json["environment"], "fixture");
        assert_eq!(json["simulated"]["chunk_bytes"], 512);
        assert_eq!(json["simulated"]["per_chunk_ms"], 2.0);
        assert_eq!(json["stages"][0]["stage"], "network");
        assert!(json["stages"][0]["bytes"].as_u64().unwrap() > 2048);
        // Four chunks with three gaps: at least the simulated latency. No
        // upper bound is asserted; this is not a measurement.
        assert!(json["stages"][0]["nanos"].as_u64().unwrap() >= 6_000_000);
    }
}
