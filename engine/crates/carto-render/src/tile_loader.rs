//! Vector tiles for the canvas (#272): missing XYZ/MVT and PMTiles tiles are
//! fetched on a bounded pool of worker threads, never on the scene build that
//! asks for them, and a canvas frame draws what is cached meanwhile.
//!
//! It mirrors the raster loader (`crate::raster_loader`): a scene build asks
//! for the tiles of its view ([`TileLoader::request`]) and gets back what is
//! cached, pending and failed; the layer's fragment is `pending` while a tile
//! is, so the scene is incomplete and the frame stale; each tile stored bumps
//! the layer's version, which is part of its fragment key, and calls the
//! scene observer, so the next frame rebuilds the layer with the new tile.
//!
//! - At most [`TILE_WORKERS`] requests are in flight in the process, whatever
//!   the number of documents and layers. Layers of one tile set (the same
//!   cache table) share each fetch. One tile set has at most
//!   [`TILE_WORKERS_PER_SOURCE`] of them, counted across every document on
//!   the pool, so one slow source always leaves a worker to the others.
//!   Several slow sources together can still fill the pool, each request
//!   for at most the fetch timeout (30 s).
//! - Each request carries a generation; the queue runs newest first. A
//!   queued tile no layer's newest request still wants (a rapid pan, zoom,
//!   CRS, style or source change, a hidden layer) is dropped unfetched; a
//!   tile that was fetched is always stored: it is validated, reusable cache.
//! - A failed tile is not asked for again until its backoff ends:
//!   [`TILE_RETRY_BACKOFF`] after its first failure, doubled after each
//!   failure in a row up to [`TILE_RETRY_BACKOFF_MAX`], and never before a
//!   `Retry-After` the server sent. It is never stored (`carto_data::tiles`),
//!   so it never becomes an empty tile. When the backoff of a retryable
//!   failure (a 5xx, 429, timeout or transport error) a layer still wants
//!   ends, a timer bumps that layer's version and calls the observer, so a
//!   canvas that is not moving asks for the tile again, at most
//!   [`TILE_RETRY_LIMIT`] times in a row. An invalid tile (403, malformed or
//!   oversized body, an archive that cannot be read), and a retryable one
//!   past the limit, is asked for again only when a frame rebuilds the layer
//!   for another reason after its backoff.
//! - Each insert evicts the oldest unpinned tiles down to the cache budget
//!   (`carto_data::tiles::MAX_TILE_ROWS`), but never a tile some layer's
//!   newest request wants, so a view over the budget by itself is fetched
//!   once rather than in a loop. A tile evicted anyway (a request that
//!   began after the eviction chose what to keep) leaves its layers'
//!   coverage and is queued again; coverage is complete only when every
//!   requested tile is cached.
//! - Failures of tiles no newest request wants are forgotten once their
//!   backoff ends, with their count of failures in a row.
//! - Closing the document (dropping its scene cache) or replacing its
//!   database cancels the requests in flight and drops the queue; so does
//!   the process's exit (`crate::cache`'s exit hook), and a fetch that ends
//!   while the process exits stores nothing.
//!
//! A tile fetch never runs inside a `History::transaction`: cache tables are
//! not project state, so inserting tiles bumps no project revision and adds
//! no Undo step. Canvas churn is not a job either (`job_journal.rs`):
//! completeness is the layer's [`TileCoverage`]. Requested tiles and cached
//! tiles stay distinct numbers, and visited tiles are never offline
//! coverage (only pinned ones are, `Database::pin_tiles`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use carto_core::{LayerId, TileUrl};
use carto_data::Database;
use carto_data::tiles::{
    MAX_TILE_ROWS, PmtilesFetcher, TileBudget, TileCoord, TileFetchError, TileFetched, TileFetcher,
    XyzFetcher,
};
use serde::{Deserialize, Serialize};

use crate::cache::{BuildGuard, SceneObserver};

/// Most tile requests in flight in the process.
pub const TILE_WORKERS: usize = 4;
/// Most requests in flight for one tile set (cache table), across every
/// document on the pool: a single slow host leaves a worker for a local
/// PMTiles archive or another provider.
pub const TILE_WORKERS_PER_SOURCE: usize = TILE_WORKERS - 1;
/// How long a tile that failed once is not asked for again; it doubles with
/// each failure in a row, up to [`TILE_RETRY_BACKOFF_MAX`].
pub const TILE_RETRY_BACKOFF: Duration = Duration::from_secs(5);
/// The longest backoff a run of failures reaches by itself.
pub const TILE_RETRY_BACKOFF_MAX: Duration = Duration::from_secs(5 * 60);
/// How many failures in a row of one tile the retry timer asks again after;
/// past it the tile waits for a view change.
pub const TILE_RETRY_LIMIT: u32 = 5;
/// The longest `Retry-After` honoured, so a nonsense value cannot overflow
/// the clock.
const TILE_RETRY_AFTER_MAX: Duration = Duration::from_secs(24 * 60 * 60);

/// How long the `attempt`th failure in a row of a tile waits before it is
/// asked for again: the exponential backoff, or the server's `Retry-After`
/// when that is longer.
fn backoff(attempt: u32, retry_after: Option<Duration>) -> Duration {
    let doubled = TILE_RETRY_BACKOFF
        .saturating_mul(1 << attempt.saturating_sub(1).min(16))
        .min(TILE_RETRY_BACKOFF_MAX);
    retry_after.map_or(doubled, |after| {
        after.min(TILE_RETRY_AFTER_MAX).max(doubled)
    })
}

/// One tile of a view that could not be fetched, and when it may be asked
/// for again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TileFailure {
    pub z: u8,
    pub x: u32,
    pub y: u32,
    /// The error, its URL without user information, query or fragment.
    pub reason: String,
    /// Milliseconds until the loader asks for it again by itself, waking
    /// the canvas; `None` when it will not: an invalid tile, a retryable one
    /// past [`TILE_RETRY_LIMIT`] failures in a row (each asked again when a
    /// later frame rebuilds the layer for another reason), or one whose
    /// backoff has just ended.
    pub retry_after_ms: Option<u64>,
}

/// The tiles one layer's newest canvas request covers (#272): `requested`
/// tiles at `zoom`; of them `cached` are stored (`empty` of those genuinely
/// empty), `pending` are queued or being fetched, and `failed` could not be
/// fetched. The view is [complete](Self::complete) when every requested
/// tile is cached, so nothing is pending, failed or missing (a tile evicted
/// while no worker can fetch it again); that is derived, never stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TileCoverage {
    pub zoom: u8,
    pub requested: u32,
    pub cached: u32,
    pub empty: u32,
    pub pending: u32,
    pub failed: Vec<TileFailure>,
}

impl TileCoverage {
    pub fn complete(&self) -> bool {
        self.pending == 0 && self.failed.is_empty() && self.cached == self.requested
    }
}

type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;
type Key = (String, TileCoord);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Worker threads shared by the loaders on them. A queued tile is one token
/// naming its loader; the worker that takes it runs the loader's newest
/// wanted tile, so at most `workers` tiles are in flight. Dropping the last
/// handle stops the threads (the process-wide pool is never dropped).
struct Pool {
    inner: Arc<PoolInner>,
}

struct PoolInner {
    tokens: Mutex<PoolState>,
    ready: Condvar,
    /// Requests in flight per tile set (cache table), across every loader
    /// on the pool, and the loaders with a tile of it waiting for a slot.
    /// Locked after a loader's state, never before.
    sources: Mutex<HashMap<String, Slots>>,
}

#[derive(Default)]
struct Slots {
    inflight: usize,
    waiting: Vec<Weak<Shared>>,
}

#[derive(Default)]
struct PoolState {
    tokens: VecDeque<Weak<Shared>>,
    stop: bool,
}

impl Pool {
    fn start(workers: usize) -> Arc<Pool> {
        crate::cache::register_exit_hook();
        let inner = Arc::new(PoolInner {
            tokens: Mutex::new(PoolState::default()),
            ready: Condvar::new(),
            sources: Mutex::new(HashMap::new()),
        });
        for i in 0..workers {
            let inner = inner.clone();
            std::thread::Builder::new()
                .name(format!("carto-tiles-{i}"))
                .spawn(move || {
                    while let Some(token) = inner.next() {
                        if let Some(shared) = token.upgrade() {
                            work(&shared, &inner);
                        }
                    }
                })
                .expect("start a tile worker");
        }
        Arc::new(Pool { inner })
    }

    fn push(&self, shared: &Arc<Shared>, count: usize) {
        self.inner.push(shared, count);
    }
}

impl PoolInner {
    fn push(&self, shared: &Arc<Shared>, count: usize) {
        let mut state = lock(&self.tokens);
        for _ in 0..count {
            state.tokens.push_back(Arc::downgrade(shared));
        }
        drop(state);
        self.ready.notify_all();
    }

    /// A request of `table` ended: free its slot and give every loader that
    /// waited for one a turn.
    fn release(&self, table: &str) {
        let waiting = {
            let mut sources = lock(&self.sources);
            let Some(slots) = sources.get_mut(table) else {
                return;
            };
            slots.inflight = slots.inflight.saturating_sub(1);
            let waiting = std::mem::take(&mut slots.waiting);
            if slots.inflight == 0 {
                sources.remove(table);
            }
            waiting
        };
        for shared in waiting.iter().filter_map(Weak::upgrade) {
            self.push(&shared, 1);
        }
    }

    /// The next token, or `None` once the pool stopped.
    fn next(&self) -> Option<Weak<Shared>> {
        let mut state = lock(&self.tokens);
        loop {
            if state.stop {
                return None;
            }
            if let Some(token) = state.tokens.pop_front() {
                return Some(token);
            }
            state = self
                .ready
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        lock(&self.inner.tokens).stop = true;
        self.inner.ready.notify_all();
    }
}

static POOL: LazyLock<Arc<Pool>> = LazyLock::new(|| Pool::start(TILE_WORKERS));

/// Connections to one document's database for the workers: one per tile
/// being stored, made as needed and kept.
struct Connections {
    base: Mutex<Database>,
    free: Mutex<Vec<Database>>,
}

impl Connections {
    fn take(&self) -> Result<Database, carto_data::DataError> {
        if let Some(db) = lock(&self.free).pop() {
            return Ok(db);
        }
        lock(&self.base).try_clone()
    }

    fn give(&self, db: Database) {
        lock(&self.free).push(db);
    }
}

struct Task {
    table: String,
    url: TileUrl,
    coord: TileCoord,
    generation: u64,
}

/// A layer's newest request.
struct Latest {
    table: String,
    zoom: u8,
    /// In request order.
    coords: Vec<TileCoord>,
    wanted: HashSet<TileCoord>,
    cached: HashSet<TileCoord>,
    empty: HashSet<TileCoord>,
}

#[derive(Default)]
struct LayerState {
    latest: Option<Latest>,
    /// Bumped each time a tile of its newest request is stored or fails:
    /// part of its fragment's key (`crate::cache`).
    version: u64,
}

struct Failure {
    reason: String,
    at: Instant,
    /// How long after `at` it may be asked for again ([`backoff`]).
    wait: Duration,
    /// A 5xx, 429, timeout or transport error within [`TILE_RETRY_LIMIT`]
    /// failures in a row: the retry timer wakes the canvas when its backoff
    /// ends. Any other failure waits for a rebuild.
    timed: bool,
    /// The retry timer has woken the layers wanting it.
    woken: bool,
}

impl Failure {
    fn due(&self) -> Instant {
        self.at + self.wait
    }
}

#[derive(Default)]
struct State {
    /// The document's database, for the workers; `None` before the first
    /// canvas frame and for a document without one.
    connections: Option<Arc<Connections>>,
    database: Option<u64>,
    /// Handed to every fetcher; set (and replaced) when the database changes
    /// or the loader closes, which stops the requests in flight.
    cancel: Arc<AtomicBool>,
    /// Counts database changes: work of an older epoch publishes nothing.
    epoch: u64,
    closed: bool,
    /// Cache tables known to exist in this epoch's database.
    tables: HashSet<String>,
    /// Newest generation first.
    queue: VecDeque<Task>,
    queued: HashSet<Key>,
    inflight: HashSet<Key>,
    failed: HashMap<Key, Failure>,
    /// Failures in a row per tile, kept while it is asked for again and
    /// cleared when it is stored.
    attempts: HashMap<Key, u32>,
    layers: HashMap<LayerId, LayerState>,
    generation: u64,
    version: u64,
    observer: Option<SceneObserver>,
    /// Fetches that ended because they were cancelled (diagnostics).
    cancelled: usize,
    /// The retry timer thread is running.
    timer: bool,
}

impl State {
    /// Whether some layer's newest request still wants `coord` of `table`.
    fn wanted(&self, table: &str, coord: TileCoord) -> bool {
        self.layers.values().any(|l| {
            l.latest
                .as_ref()
                .is_some_and(|r| r.table == table && r.wanted.contains(&coord))
        })
    }

    fn busy(&self, key: &Key) -> bool {
        self.queued.contains(key) || self.inflight.contains(key)
    }

    fn coverage(&self, layer: LayerId, now: Instant) -> Option<TileCoverage> {
        let latest = self.layers.get(&layer)?.latest.as_ref()?;
        let mut pending = 0;
        let mut failed = Vec::new();
        for &coord in &latest.coords {
            if latest.cached.contains(&coord) {
                continue;
            }
            let key = (latest.table.clone(), coord);
            if self.busy(&key) {
                pending += 1;
            } else if let Some(failure) = self.failed.get(&key) {
                let left = failure.due().saturating_duration_since(now);
                failed.push(TileFailure {
                    z: coord.z,
                    x: coord.x,
                    y: coord.y,
                    reason: failure.reason.clone(),
                    retry_after_ms: (failure.timed && !left.is_zero())
                        .then_some(left.as_millis() as u64),
                });
            }
        }
        Some(TileCoverage {
            zoom: latest.zoom,
            requested: latest.coords.len() as u32,
            cached: latest.cached.len() as u32,
            empty: latest.empty.len() as u32,
            pending,
            failed,
        })
    }

    /// When the next retryable failure some layer still wants may be asked
    /// for again.
    fn next_retry(&self) -> Option<Instant> {
        self.failed
            .iter()
            .filter(|((table, coord), f)| f.timed && !f.woken && self.wanted(table, *coord))
            .map(|(_, f)| f.due())
            .min()
    }

    /// Wake the layers wanting a retryable failure whose backoff ended at
    /// `now`: bump their versions, so their fragments and the scene are
    /// rebuilt and ask for the tile again. Whether any layer was woken.
    fn wake_due(&mut self, now: Instant) -> bool {
        let due: Vec<Key> = self
            .failed
            .iter()
            .filter(|(_, f)| f.timed && !f.woken && now >= f.due())
            .map(|(key, _)| key.clone())
            .collect();
        let mut touched = false;
        for key in due {
            if let Some(f) = self.failed.get_mut(&key) {
                f.woken = true;
            }
            for layer in self.layers.values_mut() {
                if layer
                    .latest
                    .as_ref()
                    .is_some_and(|r| r.table == key.0 && r.wanted.contains(&key.1))
                {
                    layer.version += 1;
                    touched = true;
                }
            }
        }
        if touched {
            self.version += 1;
        }
        touched
    }

    /// Drop queued tiles no layer's newest request wants any more.
    /// Also forget the failures, and the failures in a row, of tiles no
    /// newest request wants whose backoff ended at `now`: a pan back asks
    /// for such a tile afresh anyway, and a long session would otherwise
    /// keep every tile that ever failed.
    fn prune(&mut self, now: Instant) {
        let queue = std::mem::take(&mut self.queue);
        let (keep, drop): (VecDeque<Task>, VecDeque<Task>) = queue
            .into_iter()
            .partition(|t| self.wanted(&t.table, t.coord));
        for task in drop {
            self.queued.remove(&(task.table, task.coord));
        }
        self.queue = keep;
        let stale: Vec<Key> = self
            .failed
            .iter()
            .filter(|((table, coord), f)| now >= f.due() && !self.wanted(table, *coord))
            .map(|(key, _)| key.clone())
            .collect();
        for key in stale {
            self.failed.remove(&key);
        }
        let stale: Vec<Key> = self
            .attempts
            .keys()
            .filter(|key| {
                !self.failed.contains_key(*key) && !self.busy(key) && !self.wanted(&key.0, key.1)
            })
            .cloned()
            .collect();
        for key in stale {
            self.attempts.remove(&key);
        }
    }

    /// Every tile of `table` some layer's newest request wants: what an
    /// insert's eviction must leave, or the view would fetch it again.
    fn wanted_of(&self, table: &str) -> Vec<TileCoord> {
        let mut tiles = HashSet::new();
        for latest in self.layers.values().filter_map(|l| l.latest.as_ref()) {
            if latest.table == table {
                tiles.extend(latest.wanted.iter().copied());
            }
        }
        tiles.into_iter().collect()
    }

    /// The tiles of `table` an insert's eviction removed are no longer
    /// cached: no layer's coverage counts them. A newest request wants one
    /// only when it began after the eviction chose what to keep; that tile
    /// is queued again and its layer rebuilt, so it is pending, never
    /// silently missing. Returns the tasks queued and whether a layer
    /// changed.
    fn forget_evicted(
        &mut self,
        table: &str,
        url: &TileUrl,
        evicted: &[TileCoord],
    ) -> (usize, bool) {
        if evicted.is_empty() {
            return (0, false);
        }
        let mut touched = false;
        let mut again = HashSet::new();
        for layer in self.layers.values_mut() {
            let Some(latest) = layer.latest.as_mut() else {
                continue;
            };
            if latest.table != table {
                continue;
            }
            let mut changed = false;
            for coord in evicted {
                changed |= latest.cached.remove(coord);
                latest.empty.remove(coord);
                if latest.wanted.contains(coord) {
                    again.insert(*coord);
                }
            }
            if changed {
                layer.version += 1;
                touched = true;
            }
        }
        let mut queued = 0;
        if !self.closed && self.connections.is_some() {
            for coord in again {
                let key = (table.to_string(), coord);
                if self.busy(&key) {
                    continue;
                }
                self.queued.insert(key);
                self.queue.push_front(Task {
                    table: table.to_string(),
                    url: url.clone(),
                    coord,
                    generation: self.generation,
                });
                queued += 1;
            }
        }
        if touched {
            self.version += 1;
        }
        (queued, touched)
    }

    /// A database change or close: stop what is in flight, forget the queue.
    fn cancel_all(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.cancel = Arc::new(AtomicBool::new(false));
        self.epoch += 1;
        self.queue.clear();
        self.queued.clear();
        self.inflight.clear();
        self.failed.clear();
        self.attempts.clear();
        self.tables.clear();
        for layer in self.layers.values_mut() {
            layer.latest = None;
        }
    }

    /// Remember that `key` failed at `at` with `error` (never
    /// [`TileFetchError::Cancelled`]): its failures in a row, its backoff and
    /// whether the retry timer asks for it again. Whether it did.
    fn record_failure(&mut self, key: Key, error: &TileFetchError, at: Instant) -> bool {
        let attempt = {
            let n = self.attempts.entry(key.clone()).or_insert(0);
            *n = n.saturating_add(1);
            *n
        };
        let timed = error.is_retryable() && attempt <= TILE_RETRY_LIMIT;
        self.failed.insert(
            key,
            Failure {
                reason: error.to_string(),
                at,
                wait: backoff(attempt, error.retry_after()),
                timed,
                woken: false,
            },
        );
        timed
    }
}

/// The loaders in the process, so the exit hook can cancel what they have
/// in flight (`crate::cache::wait_for_builds_at_exit`).
static LOADERS: Mutex<Vec<Weak<Shared>>> = Mutex::new(Vec::new());

/// The process is exiting: cancel every loader's requests in flight, so no
/// worker holds a scene build's place for up to a request's timeout and
/// none stores a tile while `exit` tears DuckDB down. Never takes the lock
/// of `crate::cache`'s running builds.
pub(crate) fn cancel_all_at_exit() {
    let loaders: Vec<Arc<Shared>> = lock(&LOADERS).iter().filter_map(Weak::upgrade).collect();
    for shared in loaders {
        cancel_in_flight(&shared);
    }
}

/// Stop `shared`'s requests in flight without replacing its cancel flag, so
/// nothing it starts later runs either.
fn cancel_in_flight(shared: &Shared) {
    lock(&shared.state).cancel.store(true, Ordering::Release);
}

/// A fetcher that reports a fetch ending while the process exits as
/// cancelled, so `Database::fetch_tile` stores nothing (`crate::cache`'s
/// exit hook waits for the worker only so long).
struct UnlessExiting<F> {
    fetcher: Box<dyn TileFetcher>,
    exiting: F,
}

impl<F: Fn() -> bool> TileFetcher for UnlessExiting<F> {
    fn fetch(&self, z: u8, x: u32, y: u32) -> Result<Option<Vec<u8>>, carto_data::DataError> {
        Ok(self.try_fetch(z, x, y)?)
    }

    fn try_fetch(&self, z: u8, x: u32, y: u32) -> Result<Option<Vec<u8>>, TileFetchError> {
        if (self.exiting)() {
            return Err(TileFetchError::Cancelled);
        }
        let result = self.fetcher.try_fetch(z, x, y);
        if (self.exiting)() {
            return Err(TileFetchError::Cancelled);
        }
        result
    }
}

struct Shared {
    state: Mutex<State>,
    /// A tile finished or was dropped.
    idle: Condvar,
    /// The retry timer waits on it: notified when the loader closes, its
    /// database changes or (tests) the injected clock moves.
    timer: Condvar,
    now: Clock,
    /// The cache budget each insert evicts down to
    /// (`carto_data::tiles::MAX_TILE_ROWS`; smaller in tests).
    max_rows: usize,
}

/// Each scene cache owns one; its render thread holds a clone. See the
/// module documentation.
#[derive(Clone)]
pub(crate) struct TileLoader {
    shared: Arc<Shared>,
    pool: Option<Arc<Pool>>,
}

impl Default for TileLoader {
    fn default() -> Self {
        Self::new()
    }
}

impl TileLoader {
    /// On the process's workers, which start with the first tile asked for.
    pub(crate) fn new() -> Self {
        Self::with(None, Arc::new(Instant::now), MAX_TILE_ROWS)
    }

    fn with(pool: Option<Arc<Pool>>, now: Clock, max_rows: usize) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            idle: Condvar::new(),
            timer: Condvar::new(),
            now,
            max_rows,
        });
        let mut loaders = lock(&LOADERS);
        loaders.retain(|w| w.strong_count() > 0);
        loaders.push(Arc::downgrade(&shared));
        drop(loaders);
        Self { shared, pool }
    }

    /// A loader on `workers` threads of its own and the clock `now`, so a
    /// test neither shares the process's workers nor waits for real time.
    #[cfg(test)]
    pub(crate) fn for_test(
        workers: usize,
        now: impl Fn() -> Instant + Send + Sync + 'static,
    ) -> Self {
        Self::on_pool(Pool::start(workers), now)
    }

    /// A loader on `pool`, shared with other test loaders as documents share
    /// the process's pool, and the clock `now`.
    #[cfg(test)]
    fn on_pool(pool: Arc<Pool>, now: impl Fn() -> Instant + Send + Sync + 'static) -> Self {
        Self::with(Some(pool), Arc::new(now), MAX_TILE_ROWS)
    }

    /// [`for_test`](Self::for_test) with a cache budget of `max_rows`
    /// features, so a test can fill it with a few tiles.
    #[cfg(test)]
    pub(crate) fn for_test_with_budget(
        workers: usize,
        now: impl Fn() -> Instant + Send + Sync + 'static,
        max_rows: usize,
    ) -> Self {
        Self::with(Some(Pool::start(workers)), Arc::new(now), max_rows)
    }

    /// The injected clock moved: the retry timer re-reads it.
    #[cfg(test)]
    pub(crate) fn clock_moved(&self) {
        let _state = lock(&self.shared.state);
        self.shared.timer.notify_all();
    }

    /// Wait until [`version`](Self::version) passes `seen`; `false` after
    /// `guard`, a hang guard only.
    #[cfg(test)]
    pub(crate) fn wait_version_past(&self, seen: u64, guard: Duration) -> bool {
        let deadline = Instant::now() + guard;
        let mut state = lock(&self.shared.state);
        while state.version <= seen {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            state = self
                .shared
                .idle
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }

    /// Whether a retry timer is running (tests).
    #[cfg(test)]
    fn retry_timer_running(&self) -> bool {
        lock(&self.shared.state).timer
    }

    fn pool(&self) -> &Arc<Pool> {
        self.pool.as_ref().unwrap_or(&POOL)
    }

    pub(crate) fn set_observer(&self, observer: Option<SceneObserver>) {
        lock(&self.shared.state).observer = observer;
    }

    /// The database the workers store tiles in. Another database (a
    /// replaced document, an attached package) cancels the requests in
    /// flight and drops the queue first, before any request for it.
    pub(crate) fn set_database(&self, db: Option<Database>) {
        let id = db.as_ref().map(Database::id);
        let mut state = lock(&self.shared.state);
        if state.database == id && state.connections.is_some() == db.is_some() {
            return;
        }
        state.cancel_all();
        state.database = id;
        state.connections = db.map(|db| {
            Arc::new(Connections {
                base: Mutex::new(db),
                free: Mutex::new(Vec::new()),
            })
        });
        drop(state);
        self.shared.idle.notify_all();
        self.shared.timer.notify_all();
    }

    /// Stop for good: the document closed. Requests in flight are
    /// cancelled and nothing more is fetched or stored.
    pub(crate) fn close(&self) {
        let mut state = lock(&self.shared.state);
        state.cancel_all();
        state.closed = true;
        state.connections = None;
        drop(state);
        self.shared.idle.notify_all();
        self.shared.timer.notify_all();
    }

    /// Changes whenever a tile some layer's newest request wants is stored
    /// or fails: part of the scene key (`crate::cache`).
    pub(crate) fn version(&self) -> u64 {
        lock(&self.shared.state).version
    }

    pub(crate) fn layer_version(&self, layer: LayerId) -> u64 {
        lock(&self.shared.state)
            .layers
            .get(&layer)
            .map_or(0, |l| l.version)
    }

    /// Forget the requests of layers not drawn any more (hidden, removed),
    /// so their queued tiles are dropped. Stored tiles stay.
    pub(crate) fn retain_requests(&self, ids: &HashSet<LayerId>) {
        let now = (self.shared.now)();
        let mut state = lock(&self.shared.state);
        for (id, layer) in &mut state.layers {
            if !ids.contains(id) {
                layer.latest = None;
            }
        }
        state.prune(now);
        drop(state);
        self.shared.idle.notify_all();
    }

    pub(crate) fn coverage(&self, layer: LayerId) -> Option<TileCoverage> {
        let now = (self.shared.now)();
        lock(&self.shared.state).coverage(layer, now)
    }

    /// `layer`'s newest request: its zoom, cache table and tiles in request
    /// order (#273). Read under the state lock; changes nothing.
    pub(crate) fn view(&self, layer: LayerId) -> Option<TileView> {
        let state = lock(&self.shared.state);
        let latest = state.layers.get(&layer)?.latest.as_ref()?;
        Some(TileView {
            zoom: latest.zoom,
            table: latest.table.clone(),
            tiles: latest.coords.clone(),
        })
    }

    /// Ask for `coords` of tile set `url`, cached in `table`, as the newest
    /// request of `layer`, and say what of them is cached, pending and
    /// failed. Reads the cache on `db` (the scene build's connection) and
    /// never waits for a fetch.
    pub(crate) fn request(
        &self,
        db: &Database,
        layer: LayerId,
        table: &str,
        url: &TileUrl,
        coords: &[TileCoord],
    ) -> Result<TileCoverage, carto_data::DataError> {
        let known = lock(&self.shared.state).tables.contains(table);
        if !known {
            db.tile_table(table)?;
        }
        let mut cached = db.cached_tiles(table, coords)?;
        // Tiles a package cached before their geometry was prepared for
        // projection are upgraded here, offline and before they are drawn,
        // as the synchronous path always did; nothing is requested. One
        // that cannot be prepared is a failure of that tile, with a warning,
        // and is not counted cached; its stored rows stay in the table and
        // the layer's query (by zoom and source layer) still reads them as
        // they are, within the vertex budget, as the synchronous path did.
        // Its preparation is not tried again within its backoff.
        let mut stale: Vec<TileCoord> = cached
            .iter()
            .filter(|(_, t)| !t.prepared)
            .map(|(c, _)| *c)
            .collect();
        let mut unprepared = Vec::new();
        if !stale.is_empty() {
            let now = (self.shared.now)();
            let state = lock(&self.shared.state);
            stale.retain(|c| {
                state
                    .failed
                    .get(&(table.to_string(), *c))
                    .is_none_or(|f| now >= f.due())
            });
        }
        if !stale.is_empty() {
            struct Offline;
            impl TileFetcher for Offline {
                fn fetch(
                    &self,
                    z: u8,
                    x: u32,
                    y: u32,
                ) -> Result<Option<Vec<u8>>, carto_data::DataError> {
                    Err(carto_data::DataError::Other(format!(
                        "tile {z}/{x}/{y} is cached; preparing it fetches nothing"
                    )))
                }
            }
            for coord in stale {
                match db.fetch_tile(table, coord, &Offline) {
                    Ok(_) => {
                        if let Some(tile) = cached.get_mut(&coord) {
                            tile.prepared = true;
                        }
                    }
                    Err(error) => unprepared.push((coord, error)),
                }
            }
        }
        let now = (self.shared.now)();
        let mut state = lock(&self.shared.state);
        if !known {
            state.tables.insert(table.to_string());
        }
        for (coord, error) in unprepared {
            let key = (table.to_string(), coord);
            if !matches!(error, TileFetchError::Cancelled) && !state.busy(&key) {
                state.record_failure(key, &error, now);
            }
        }
        state.generation += 1;
        let generation = state.generation;
        let prepared = |c: &TileCoord| cached.get(c).is_some_and(|t| t.prepared);
        let entry = state.layers.entry(layer).or_default();
        entry.latest = Some(Latest {
            table: table.to_string(),
            zoom: coords.first().map_or(0, |c| c.z),
            coords: coords.to_vec(),
            wanted: coords.iter().copied().collect(),
            cached: coords.iter().copied().filter(prepared).collect(),
            empty: coords
                .iter()
                .copied()
                .filter(|c| prepared(c) && cached[c].empty)
                .collect(),
        });
        // The tiles of this layer's older requests that it no longer shows
        // are not fetched unless another layer still wants them.
        state.prune(now);
        let mut tasks = Vec::new();
        let mut backing_off = false;
        if !state.closed && state.connections.is_some() {
            for &coord in coords {
                if prepared(&coord) {
                    continue;
                }
                let key = (table.to_string(), coord);
                if state.inflight.contains(&key) {
                    continue;
                }
                if let Some(failure) = state.failed.get(&key) {
                    if now < failure.due() {
                        backing_off |= failure.timed && !failure.woken;
                        continue;
                    }
                    state.failed.remove(&key);
                }
                if state.queued.contains(&key) {
                    // Already queued for an older request: move it up.
                    if let Some(i) = state
                        .queue
                        .iter()
                        .position(|t| t.table == table && t.coord == coord)
                        && let Some(mut task) = state.queue.remove(i)
                    {
                        task.generation = generation;
                        tasks.push((task, false));
                    }
                    continue;
                }
                state.queued.insert(key);
                tasks.push((
                    Task {
                        table: table.to_string(),
                        url: url.clone(),
                        coord,
                        generation,
                    },
                    true,
                ));
            }
        }
        // A failure no layer wanted when the timer last looked (a pan away
        // and back within its backoff) needs the timer again.
        if backing_off && !state.timer {
            state.timer = start_retry_timer(&self.shared);
        }
        let fresh = tasks.iter().filter(|(_, fresh)| *fresh).count();
        // Newest first, the view's tiles in request order (row by row).
        for (task, _) in tasks.into_iter().rev() {
            state.queue.push_front(task);
        }
        let coverage = state.coverage(layer, now).expect("just requested");
        drop(state);
        if fresh > 0 {
            self.pool().push(&self.shared, fresh);
        }
        Ok(coverage)
    }

    /// Wait until `count` fetches ended cancelled; `false` after `guard`.
    #[cfg(test)]
    pub(crate) fn wait_cancelled(&self, count: usize, guard: Duration) -> bool {
        self.monitor().wait_cancelled(count, guard)
    }

    pub(crate) fn monitor(&self) -> TileFetchMonitor {
        TileFetchMonitor(self.shared.clone())
    }

    /// Wait until `done` holds of `layer`'s coverage, re-checked each time
    /// a tile finishes; `false` after `guard`, which only stops a broken
    /// caller from hanging and is never what it tests.
    pub(crate) fn wait_for(
        &self,
        layer: LayerId,
        guard: Duration,
        done: impl Fn(&TileCoverage) -> bool,
    ) -> bool {
        let deadline = Instant::now() + guard;
        let mut state = lock(&self.shared.state);
        loop {
            let now = (self.shared.now)();
            if state.coverage(layer, now).is_some_and(|c| done(&c)) {
                return true;
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            state = self
                .shared
                .idle
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Wait until nothing is queued or in flight: for settled renders and
    /// tests, never a canvas frame.
    pub(crate) fn wait(&self) {
        let mut state = lock(&self.shared.state);
        while !state.queue.is_empty() || !state.inflight.is_empty() {
            state = self
                .shared
                .idle
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// [`wait`](Self::wait), or `false` after `guard`: a hang guard, so a
    /// fetch loop that never ends fails a test instead of hanging it.
    #[cfg(test)]
    fn wait_idle(&self, guard: Duration) -> bool {
        let deadline = Instant::now() + guard;
        let mut state = lock(&self.shared.state);
        while !state.queue.is_empty() || !state.inflight.is_empty() {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            state = self
                .shared
                .idle
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }
}

/// A view of one scene cache's tile fetches that outlives the cache, so a
/// test can see what closing a document did to the fetch in flight.
/// Diagnostics only: it neither starts nor keeps any fetch.
#[derive(Clone)]
pub struct TileFetchMonitor(Arc<Shared>);

impl TileFetchMonitor {
    /// How many fetches ended because they were cancelled.
    pub fn cancelled(&self) -> usize {
        lock(&self.0.state).cancelled
    }

    /// Wait until `count` fetches ended cancelled; `false` after `timeout`.
    pub fn wait_cancelled(&self, count: usize, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = lock(&self.0.state);
        while state.cancelled < count {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            state = self
                .0
                .idle
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        true
    }
}

fn fetcher(url: &TileUrl, cancel: Arc<AtomicBool>) -> Result<Box<dyn TileFetcher>, TileFetchError> {
    let invalid = |e: carto_data::DataError| TileFetchError::Invalid(e.to_string());
    Ok(match url {
        TileUrl::Xyz(template) => {
            Box::new(XyzFetcher::with_cancel(template, cancel).map_err(invalid)?)
        }
        // PMTiles readers keep their own per-archive lock and directory
        // cache (`carto_data::tiles::PmtilesFetcher`); no global reader.
        TileUrl::Pmtiles(path) => Box::new(PmtilesFetcher::new(path).map_err(invalid)?),
    })
}

/// One worker turn: the loader's newest wanted tile whose source has fewer
/// than [`TILE_WORKERS_PER_SOURCE`] requests in flight on the pool, fetched
/// and stored outside the state lock, then published.
fn work(shared: &Arc<Shared>, pool: &PoolInner) {
    let picked = {
        let mut state = lock(&shared.state);
        if state.connections.is_none() {
            // Nowhere to store a tile: nothing queued can run.
            state.queue.clear();
            state.queued.clear();
        }
        let mut i = 0;
        let mut chosen = None;
        while !state.closed && i < state.queue.len() {
            let (table, coord) = (state.queue[i].table.clone(), state.queue[i].coord);
            if !state.wanted(&table, coord) {
                // Obsolete before it started: never fetched.
                state.queue.remove(i);
                state.queued.remove(&(table, coord));
                continue;
            }
            let mut sources = lock(&pool.sources);
            let slots = sources.entry(table).or_default();
            if slots.inflight < TILE_WORKERS_PER_SOURCE {
                slots.inflight += 1;
                drop(sources);
                chosen = state.queue.remove(i);
                break;
            }
            // Its source is at its limit, perhaps with another document's
            // requests: the next of them to end gives this loader a turn.
            if !slots
                .waiting
                .iter()
                .any(|w| w.as_ptr() == Arc::as_ptr(shared))
            {
                slots.waiting.push(Arc::downgrade(shared));
            }
            i += 1;
        }
        match (chosen, state.connections.clone()) {
            (Some(task), Some(connections)) => {
                let key = (task.table.clone(), task.coord);
                state.queued.remove(&key);
                state.inflight.insert(key);
                Some((task, connections, state.cancel.clone(), state.epoch))
            }
            _ => None,
        }
    };
    let Some((task, connections, cancel, epoch)) = picked else {
        shared.idle.notify_all();
        return;
    };
    let result = match BuildGuard::begin() {
        None => Err(TileFetchError::Cancelled),
        Some(_running) => catch_unwind(AssertUnwindSafe(|| {
            let fetcher = UnlessExiting {
                fetcher: fetcher(&task.url, cancel)?,
                exiting: crate::cache::exiting,
            };
            let db = connections
                .take()
                .map_err(|e| TileFetchError::Retryable(e.to_string()))?;
            // Eviction after the insert leaves every tile a layer's newest
            // request wants: evicting one of the view being drawn would
            // have the next frame fetch it again, and so on forever when
            // the view alone is over the budget.
            let keep = || lock(&shared.state).wanted_of(&task.table);
            let budget = TileBudget {
                max_rows: shared.max_rows,
                keep: &keep,
            };
            let result = db.fetch_tile_within(&task.table, task.coord, &fetcher, &budget);
            connections.give(db);
            result
        }))
        .unwrap_or_else(|_| Err(TileFetchError::Invalid("storing the tile panicked".into()))),
    };
    let (result, evicted) = match result {
        Ok(stored) => (Ok(stored.fetched), stored.evicted),
        Err(e) => (Err(e), Vec::new()),
    };
    // The source's slot is free whatever became of the request.
    pool.release(&task.table);
    let mut requeued = 0;
    let observer = {
        let mut state = lock(&shared.state);
        if matches!(result, Err(TileFetchError::Cancelled)) {
            state.cancelled += 1;
        }
        if state.epoch != epoch {
            // The database was replaced or the document closed meanwhile:
            // whatever was stored went to the old database; publish nothing.
            None
        } else {
            let (queued, evicted_touched) = state.forget_evicted(&task.table, &task.url, &evicted);
            requeued = queued;
            let key = (task.table.clone(), task.coord);
            state.inflight.remove(&key);
            let stored = match &result {
                Ok(TileFetched::Cached { empty }) => Some(*empty),
                Ok(TileFetched::Empty) => Some(true),
                Ok(TileFetched::Inserted(_)) => Some(false),
                Err(TileFetchError::Cancelled) => None,
                Err(e) => {
                    let at = (shared.now)();
                    if state.record_failure(key.clone(), e, at) && !state.timer {
                        state.timer = start_retry_timer(shared);
                    }
                    None
                }
            };
            if stored.is_some() {
                state.failed.remove(&key);
                state.attempts.remove(&key);
            }
            let mut touched = false;
            for layer in state.layers.values_mut() {
                let Some(latest) = layer.latest.as_mut() else {
                    continue;
                };
                if latest.table != task.table || !latest.wanted.contains(&task.coord) {
                    continue;
                }
                if let Some(empty) = stored {
                    latest.cached.insert(task.coord);
                    if empty {
                        latest.empty.insert(task.coord);
                    }
                }
                layer.version += 1;
                touched = true;
            }
            if touched {
                state.version += 1;
            }
            ((touched && !matches!(result, Err(TileFetchError::Cancelled))) || evicted_touched)
                .then(|| state.observer.clone())
                .flatten()
        }
    };
    if requeued > 0 {
        pool.push(shared, requeued);
    }
    if let Some(observer) = observer {
        let _ = catch_unwind(AssertUnwindSafe(|| observer()));
    }
    // A tile of a source at its limit may be waiting for this one's slot.
    let waiting = {
        let state = lock(&shared.state);
        !state.closed && !state.queue.is_empty()
    };
    if waiting {
        pool.push(shared, 1);
    }
    shared.idle.notify_all();
}

/// Wake the layers that want a retryable failed tile once its backoff
/// ends, so a canvas that is not moving asks for it again. One thread per
/// loader while it has such a failure; it ends when there is none left,
/// the loader closes or its last handle goes. Called with the loader's
/// state locked; whether the thread started.
fn start_retry_timer(shared: &Arc<Shared>) -> bool {
    let weak = Arc::downgrade(shared);
    let spawned = std::thread::Builder::new()
        .name("carto-tiles-retry".into())
        .spawn(move || {
            loop {
                let Some(shared) = weak.upgrade() else {
                    return;
                };
                let mut state = lock(&shared.state);
                let next = (!state.closed).then(|| state.next_retry()).flatten();
                let Some(next) = next else {
                    state.timer = false;
                    return;
                };
                let now = (shared.now)();
                if now < next {
                    let _ = shared
                        .timer
                        .wait_timeout(state, next - now)
                        .unwrap_or_else(PoisonError::into_inner);
                    continue;
                }
                let observer = state
                    .wake_due(now)
                    .then(|| state.observer.clone())
                    .flatten();
                drop(state);
                shared.idle.notify_all();
                if let Some(observer) = observer {
                    let _ = catch_unwind(AssertUnwindSafe(|| observer()));
                }
            }
        });
    // Without a timer the tile is asked for again when the view next
    // changes; the next retryable failure tries to start one again.
    spawned.is_ok()
}

/// The tiles the newest canvas request of a vector tile layer asked for
/// (#273): what an attribute browse of "the view" is scoped to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileView {
    pub zoom: u8,
    /// The cache table, `__carto_tiles_<hash>`.
    pub table: String,
    /// In request order.
    pub tiles: Vec<TileCoord>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_counts_are_distinct_and_complete_is_derived() {
        let c = TileCoverage {
            zoom: 1,
            requested: 4,
            cached: 3,
            empty: 1,
            pending: 1,
            failed: vec![],
        };
        assert!(!c.complete());
        assert!(
            TileCoverage {
                pending: 0,
                cached: 4,
                ..c.clone()
            }
            .complete()
        );
        assert!(
            !TileCoverage {
                pending: 0,
                ..c.clone()
            }
            .complete(),
            "a tile neither cached, pending nor failed is missing"
        );
        let json = serde_json::to_value(&c).unwrap();
        assert!(json.get("complete").is_none(), "derived, not stored");
    }

    /// The longest a test waits on a worker: a hang guard only.
    const HANG_GUARD: Duration = Duration::from_secs(60);

    fn resource() -> carto_testkit::catalog::server::Resource {
        carto_testkit::catalog::server::Resource::new(
            carto_data::tiles::test_tiles::mvt(),
            "\"t1\"",
            "application/x-protobuf",
        )
    }

    /// A 503 is a failure, not an empty tile: the tile is not stored, the
    /// coverage names it with the time left before it is asked again, and
    /// it is not asked again until then, on the injected clock. Afterwards
    /// a success stores it.
    #[test]
    fn a_failed_tile_backs_off_on_the_clock_and_is_never_empty() {
        use carto_testkit::catalog::server::{Fault, FaultServer};
        let Ok(db) = Database::open_in_memory() else {
            eprintln!("skipped: spatial extension unavailable");
            return;
        };
        let server = FaultServer::start();
        server.script(
            "/0/0/0.pbf?key=k",
            vec![
                Fault::Status {
                    code: 503,
                    body: vec![],
                    headers: vec![],
                },
                Fault::Ok(resource()),
            ],
        );
        let start = Instant::now();
        let offset = Arc::new(Mutex::new(Duration::ZERO));
        let clock = offset.clone();
        let loader = TileLoader::for_test(1, move || start + *lock(&clock));
        loader.set_database(Some(db.try_clone().unwrap()));
        let url = TileUrl::Xyz(server.url("/{z}/{x}/{y}.pbf?key=k"));
        let table = url.table_name();
        let layer = LayerId::new();
        let tile = [TileCoord::new(0, 0, 0).unwrap()];
        loader.request(&db, layer, &table, &url, &tile).unwrap();
        loader.wait();
        let c = loader.coverage(layer).unwrap();
        assert_eq!((c.cached, c.empty, c.pending), (0, 0, 0));
        assert_eq!(c.failed.len(), 1);
        assert!(
            c.failed[0].reason.ends_with("/0/0/0.pbf: HTTP 503"),
            "{c:?}"
        );
        assert!(!c.failed[0].reason.contains("key=k"));
        assert_eq!(c.failed[0].retry_after_ms, Some(5000));
        assert_eq!(db.tile_cache_counts(&table, &tile).unwrap(), (0, 0));
        *lock(&offset) = Duration::from_secs(4);
        let c = loader.request(&db, layer, &table, &url, &tile).unwrap();
        assert_eq!(c.failed[0].retry_after_ms, Some(1000));
        loader.wait();
        assert_eq!(server.requests().len(), 1, "within the backoff");
        *lock(&offset) = TILE_RETRY_BACKOFF;
        let c = loader.request(&db, layer, &table, &url, &tile).unwrap();
        assert_eq!((c.pending, c.failed.len()), (1, 0));
        loader.wait();
        let c = loader.coverage(layer).unwrap();
        assert!(c.complete() && c.cached == 1 && c.empty == 0, "{c:?}");
        assert_eq!(server.requests().len(), 2);
    }

    /// An invalid tile (a 403) is not retried by the timer: it waits for a
    /// rebuild of the layer for another reason, so the coverage gives no
    /// time it will be asked again.
    #[test]
    fn an_invalid_tile_does_not_start_the_retry_timer() {
        use carto_testkit::catalog::server::{Fault, FaultServer};
        let Ok(db) = Database::open_in_memory() else {
            eprintln!("skipped: spatial extension unavailable");
            return;
        };
        let server = FaultServer::start();
        server.script(
            "/0/0/0.pbf",
            vec![Fault::Status {
                code: 403,
                body: vec![],
                headers: vec![],
            }],
        );
        let loader = TileLoader::for_test(1, Instant::now);
        loader.set_database(Some(db.try_clone().unwrap()));
        let url = TileUrl::Xyz(server.url("/{z}/{x}/{y}.pbf"));
        let layer = LayerId::new();
        let tile = [TileCoord::new(0, 0, 0).unwrap()];
        loader
            .request(&db, layer, &url.table_name(), &url, &tile)
            .unwrap();
        loader.wait();
        let c = loader.coverage(layer).unwrap();
        assert!(c.failed[0].reason.ends_with("HTTP 403"), "{c:?}");
        assert_eq!(c.failed[0].retry_after_ms, None);
        assert!(!loader.retry_timer_running());
        assert!(lock(&loader.shared.state).next_retry().is_none());
    }

    #[test]
    fn backoff_doubles_to_its_cap_and_honours_retry_after() {
        let s = Duration::from_secs;
        assert_eq!(backoff(1, None), TILE_RETRY_BACKOFF);
        assert_eq!(backoff(2, None), s(10));
        assert_eq!(backoff(3, None), s(20));
        assert_eq!(backoff(40, None), TILE_RETRY_BACKOFF_MAX);
        assert_eq!(backoff(1, Some(s(30))), s(30), "Retry-After is longer");
        assert_eq!(backoff(3, Some(s(1))), s(20), "the backoff is longer");
        assert_eq!(backoff(1, Some(s(u64::MAX))), TILE_RETRY_AFTER_MAX);
    }

    /// A tile that keeps answering 503 is asked again after a backoff that
    /// doubles each time, on the injected clock, and after
    /// `TILE_RETRY_LIMIT` failures in a row the retry timer gives up: the
    /// coverage gives no retry time and nothing more is asked by itself. A
    /// 429's `Retry-After` longer than the backoff is waited out.
    #[test]
    fn retries_back_off_exponentially_honour_retry_after_and_stop() {
        use carto_testkit::catalog::server::{Fault, FaultServer};
        let Ok(db) = Database::open_in_memory() else {
            eprintln!("skipped: spatial extension unavailable");
            return;
        };
        let server = FaultServer::start();
        server.script(
            "/0/0/0.pbf",
            vec![Fault::Status {
                code: 503,
                body: vec![],
                headers: vec![],
            }],
        );
        server.script("/1/0/0.pbf", vec![Fault::RateLimited { retry_after_s: 60 }]);
        let start = Instant::now();
        let offset = Arc::new(Mutex::new(Duration::ZERO));
        let clock = offset.clone();
        let loader = TileLoader::for_test(1, move || start + *lock(&clock));
        loader.set_database(Some(db.try_clone().unwrap()));
        let url = TileUrl::Xyz(server.url("/{z}/{x}/{y}.pbf"));
        let table = url.table_name();
        let layer = LayerId::new();
        let tile = [TileCoord::new(0, 0, 0).unwrap()];
        for attempt in 1..=TILE_RETRY_LIMIT + 1 {
            let c = loader.request(&db, layer, &table, &url, &tile).unwrap();
            assert_eq!(c.pending, 1, "attempt {attempt}: asked again");
            loader.wait();
            let c = loader.coverage(layer).unwrap();
            let wait = backoff(attempt, None);
            let expected = (attempt <= TILE_RETRY_LIMIT).then_some(wait.as_millis() as u64);
            assert_eq!(c.failed[0].retry_after_ms, expected, "attempt {attempt}");
            // Just before the backoff ends it is not asked.
            *lock(&offset) += wait - Duration::from_millis(1);
            let c = loader.request(&db, layer, &table, &url, &tile).unwrap();
            assert_eq!((c.pending, c.failed.len()), (0, 1), "attempt {attempt}");
            *lock(&offset) += Duration::from_millis(1);
        }
        assert_eq!(
            server.requests_for("/0/0/0.pbf").len(),
            TILE_RETRY_LIMIT as usize + 1
        );
        assert!(
            lock(&loader.shared.state).next_retry().is_none(),
            "the timer gives up"
        );
        let limited = LayerId::new();
        let tile = [TileCoord::new(1, 0, 0).unwrap()];
        loader.request(&db, limited, &table, &url, &tile).unwrap();
        loader.wait();
        let c = loader.coverage(limited).unwrap();
        assert!(c.failed[0].reason.ends_with("HTTP 429"), "{c:?}");
        assert_eq!(c.failed[0].retry_after_ms, Some(60_000), "Retry-After");
        *lock(&offset) += Duration::from_secs(59);
        let c = loader.request(&db, limited, &table, &url, &tile).unwrap();
        assert_eq!((c.pending, c.failed.len()), (0, 1));
        assert_eq!(server.requests_for("/1/0/0.pbf").len(), 1);
    }

    /// Cancelling a loader's requests in flight as the exit hook does ends
    /// a held request at once, and a fetch that ends while the process is
    /// exiting stores nothing.
    #[test]
    fn the_exit_cancel_stops_held_requests_and_nothing_is_stored() {
        use carto_testkit::catalog::server::{Fault, FaultServer, Gate};
        let Ok(db) = Database::open_in_memory() else {
            eprintln!("skipped: spatial extension unavailable");
            return;
        };
        let server = FaultServer::start();
        let gate = Gate::new();
        server.script("/0/0/0.pbf", vec![Fault::Hold(gate.clone())]);
        let url = TileUrl::Xyz(server.url("/{z}/{x}/{y}.pbf"));
        let table = url.table_name();
        let loader = TileLoader::for_test(1, Instant::now);
        loader.set_database(Some(db.try_clone().unwrap()));
        let tile = [TileCoord::new(0, 0, 0).unwrap()];
        loader
            .request(&db, LayerId::new(), &table, &url, &tile)
            .unwrap();
        assert!(server.wait_for_requests(1, HANG_GUARD));
        assert!(
            lock(&LOADERS)
                .iter()
                .any(|w| w.as_ptr() == Arc::as_ptr(&loader.shared))
        );
        cancel_in_flight(&loader.shared);
        assert!(
            loader.wait_cancelled(1, HANG_GUARD),
            "the held request ended"
        );
        assert!(!gate.is_released());
        // A fetch that returns a tile while the process exits.
        server.script("/0/0/0.pbf", vec![Fault::Ok(resource())]);
        let exiting = UnlessExiting {
            fetcher: Box::new(XyzFetcher::new(&server.url("/{z}/{x}/{y}.pbf")).unwrap()),
            exiting: {
                let calls = std::sync::atomic::AtomicUsize::new(0);
                move || calls.fetch_add(1, Ordering::SeqCst) > 0
            },
        };
        assert_eq!(
            db.fetch_tile(&table, tile[0], &exiting),
            Err(TileFetchError::Cancelled)
        );
        assert_eq!(server.requests_for("/0/0/0.pbf").len(), 2, "it was fetched");
        assert_eq!(db.tile_cache_counts(&table, &tile).unwrap(), (0, 0));
        gate.release();
    }

    /// The per-source limit holds across documents on one pool: two
    /// documents asking one held XYZ host for the same view have at most
    /// `TILE_WORKERS_PER_SOURCE` requests open between them, and a third
    /// document's PMTiles layer completes on the worker left.
    #[test]
    fn the_per_source_limit_is_shared_by_every_document_on_the_pool() {
        use carto_data::pmtiles::{TileType, test_archives::archive};
        use carto_testkit::catalog::server::{Fault, FaultServer, Gate};
        let Ok(db) = Database::open_in_memory() else {
            eprintln!("skipped: spatial extension unavailable");
            return;
        };
        let server = FaultServer::start();
        let gate = Gate::new();
        for route in ["/1/0/0.pbf", "/1/1/0.pbf", "/1/0/1.pbf", "/1/1/1.pbf"] {
            server.script(route, vec![Fault::Hold(gate.clone())]);
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("water.pmtiles");
        let mvt = carto_data::tiles::test_tiles::mvt();
        let view: Vec<_> = (0..2)
            .flat_map(|y| (0..2).map(move |x| TileCoord { z: 1, x, y }))
            .collect();
        let tiles: Vec<_> = view.iter().map(|t| (t.z, t.x, t.y, mvt.clone())).collect();
        std::fs::write(
            &path,
            archive(
                TileType::Mvt,
                &tiles,
                serde_json::json!({"vector_layers": []}),
            ),
        )
        .unwrap();
        let xyz = TileUrl::Xyz(server.url("/{z}/{x}/{y}.pbf"));
        let pmtiles = TileUrl::Pmtiles(path.to_string_lossy().into_owned());
        let pool = Pool::start(TILE_WORKERS);
        let documents: Vec<(TileLoader, Database, LayerId)> = (0..2)
            .map(|_| {
                let db = Database::open_in_memory().unwrap();
                let loader = TileLoader::on_pool(pool.clone(), Instant::now);
                loader.set_database(Some(db.try_clone().unwrap()));
                (loader, db, LayerId::new())
            })
            .collect();
        for (loader, db, layer) in &documents {
            loader
                .request(db, *layer, &xyz.table_name(), &xyz, &view)
                .unwrap();
        }
        assert!(server.wait_for_requests(TILE_WORKERS_PER_SOURCE, HANG_GUARD));
        let archive_doc = TileLoader::on_pool(pool.clone(), Instant::now);
        archive_doc.set_database(Some(db.try_clone().unwrap()));
        let b = LayerId::new();
        archive_doc
            .request(&db, b, &pmtiles.table_name(), &pmtiles, &view)
            .unwrap();
        assert!(archive_doc.wait_for(b, HANG_GUARD, |c| c.complete()));
        assert_eq!(archive_doc.coverage(b).unwrap().cached, 4);
        let started = server.requests();
        assert_eq!(
            started.len(),
            TILE_WORKERS_PER_SOURCE,
            "the source's limit, across both documents"
        );
        assert!(started.iter().all(|r| r.end_seq.is_none()));
        gate.release();
        // Every tile of both documents is asked for in the end (each fails:
        // a held response that ends without a reply), the slots handed on
        // from one document to the other.
        for (loader, _, layer) in &documents {
            assert!(loader.wait_for(*layer, HANG_GUARD, |c| c.pending == 0));
            loader.wait();
            assert_eq!(loader.coverage(*layer).unwrap().failed.len(), 4);
        }
        assert!(lock(&pool.inner.sources).is_empty(), "every slot freed");
    }

    /// Closing (the document) cancels a request held on the server: its
    /// fetch ends cancelled, nothing is stored and the queue is dropped.
    /// Replacing the database does the same for the old one.
    #[test]
    fn close_and_database_change_cancel_in_flight_tiles() {
        use carto_testkit::catalog::server::{Fault, FaultServer, Gate};
        let Ok(db) = Database::open_in_memory() else {
            eprintln!("skipped: spatial extension unavailable");
            return;
        };
        let server = FaultServer::start();
        let gate = Gate::new();
        for route in ["/1/0/0.pbf", "/1/1/0.pbf", "/1/0/1.pbf", "/1/1/1.pbf"] {
            server.script(
                route,
                vec![Fault::PauseBody {
                    resource: resource(),
                    after_bytes: 0,
                    gate: gate.clone(),
                }],
            );
        }
        let url = TileUrl::Xyz(server.url("/{z}/{x}/{y}.pbf"));
        let table = url.table_name();
        let tiles: Vec<_> = (0..2)
            .flat_map(|y| (0..2).map(move |x| TileCoord { z: 1, x, y }))
            .collect();
        for (round, end) in [(1, "database change"), (2, "close")] {
            let loader = TileLoader::for_test(1, Instant::now);
            loader.set_database(Some(db.try_clone().unwrap()));
            let layer = LayerId::new();
            loader.request(&db, layer, &table, &url, &tiles).unwrap();
            assert!(server.wait_for_requests(round, HANG_GUARD), "{end}");
            if round == 1 {
                loader.set_database(Some(Database::open_in_memory().unwrap()));
            } else {
                loader.close();
            }
            assert!(loader.wait_cancelled(1, HANG_GUARD), "{end}");
            loader.wait();
            assert!(loader.coverage(layer).is_none(), "{end}: request forgotten");
            assert_eq!(server.requests().len(), round, "{end}: queue dropped");
        }
        gate.release();
        assert!(server.wait_idle(HANG_GUARD));
        assert_eq!(db.tile_cache_counts(&table, &tiles).unwrap(), (0, 0));
    }

    fn view(z: u8) -> Vec<TileCoord> {
        (0..2)
            .flat_map(|y| (0..2).map(move |x| TileCoord { z, x, y }))
            .collect()
    }

    /// A view that alone needs more rows than the cache budget (4 tiles of
    /// 2 features, a budget of 2) does not evict its own tiles: each tile
    /// is fetched once however many frames ask for the view again, and the
    /// coverage is complete with every tile cached. Panning to another view
    /// evicts the old one, which no request wants any more, and never the
    /// new one.
    #[test]
    fn a_view_over_the_cache_budget_is_fetched_once_and_stays_cached() {
        use carto_testkit::catalog::server::{Fault, FaultServer};
        let Ok(db) = Database::open_in_memory() else {
            eprintln!("skipped: spatial extension unavailable");
            return;
        };
        let server = FaultServer::start();
        for z in [1, 2] {
            for t in view(z) {
                server.script(
                    &format!("/{z}/{}/{}.pbf", t.x, t.y),
                    vec![Fault::Ok(resource())],
                );
            }
        }
        let url = TileUrl::Xyz(server.url("/{z}/{x}/{y}.pbf"));
        let table = url.table_name();
        let loader = TileLoader::for_test_with_budget(1, Instant::now, 2);
        loader.set_database(Some(db.try_clone().unwrap()));
        let layer = LayerId::new();
        let first = view(1);
        // Each round is a frame of the same view. Before #272's fix every
        // insert evicted a tile of the view and the next frame queued it
        // again, without end.
        for round in 0..6 {
            loader.request(&db, layer, &table, &url, &first).unwrap();
            assert!(
                loader.wait_idle(HANG_GUARD),
                "round {round}: the fetches end"
            );
            assert_eq!(server.requests().len(), 4, "round {round}: each tile once");
        }
        let c = loader.coverage(layer).unwrap();
        assert!(c.complete() && c.cached == 4, "{c:?}");
        assert_eq!(db.tile_cache_counts(&table, &first).unwrap(), (4, 0));
        assert_eq!(db.tile_cache_totals(&table).unwrap().rows, 8, "over budget");
        // Pan: the new view's inserts evict the old view, never their own.
        let second = view(2);
        for _ in 0..4 {
            loader.request(&db, layer, &table, &url, &second).unwrap();
            assert!(loader.wait_idle(HANG_GUARD), "the fetches end");
        }
        assert_eq!(server.requests().len(), 8, "each new tile once");
        assert_eq!(db.tile_cache_counts(&table, &second).unwrap(), (4, 0));
        assert_eq!(
            db.tile_cache_counts(&table, &first).unwrap(),
            (0, 0),
            "the old view went"
        );
        let c = loader.coverage(layer).unwrap();
        assert!(c.complete() && c.cached == 4, "{c:?}");
    }

    /// A tile an insert evicted although a newest request had counted it
    /// cached (that request began after the eviction chose what to keep)
    /// leaves the layer's coverage: it is no longer counted cached, the
    /// view is not complete, and with a database it is queued again and
    /// pending; the layer's version moves so its fragment is rebuilt.
    #[test]
    fn an_evicted_tile_leaves_the_coverage() {
        let url = TileUrl::Xyz("http://tiles.invalid/{z}/{x}/{y}.pbf".into());
        let table = url.table_name();
        let tiles = view(1);
        let layer = LayerId::new();
        let mut state = State::default();
        state.layers.entry(layer).or_default().latest = Some(Latest {
            table: table.clone(),
            zoom: 1,
            coords: tiles.clone(),
            wanted: tiles.iter().copied().collect(),
            cached: tiles.iter().copied().collect(),
            empty: [tiles[3]].into_iter().collect(),
        });
        let now = Instant::now();
        assert!(state.coverage(layer, now).unwrap().complete());
        let before = state.layers[&layer].version;
        // No database: nothing can fetch them again, so they are missing.
        assert_eq!(
            state.forget_evicted(&table, &url, &[tiles[0], tiles[3]]),
            (0, true)
        );
        let c = state.coverage(layer, now).unwrap();
        assert_eq!((c.requested, c.cached, c.empty, c.pending), (4, 2, 0, 0));
        assert!(!c.complete(), "{c:?}");
        assert!(state.layers[&layer].version > before);
        // Another table's eviction changes nothing.
        assert_eq!(
            state.forget_evicted("__carto_tiles_00000000", &url, &[tiles[1]]),
            (0, false)
        );
        // With a database, the evicted wanted tile is queued again.
        let Ok(db) = Database::open_in_memory() else {
            eprintln!("skipped: spatial extension unavailable");
            return;
        };
        state.connections = Some(Arc::new(Connections {
            base: Mutex::new(db),
            free: Mutex::new(Vec::new()),
        }));
        assert_eq!(state.forget_evicted(&table, &url, &[tiles[1]]), (1, true));
        let c = state.coverage(layer, now).unwrap();
        assert_eq!((c.cached, c.pending), (1, 1), "{c:?}");
        assert!(!c.complete());
    }

    /// Failures of tiles no newest request wants, past their backoff, are
    /// forgotten with their count of failures in a row; one still within
    /// its backoff, or still wanted, is kept.
    #[test]
    fn prune_forgets_failures_nobody_wants_past_their_backoff() {
        let table = "__carto_tiles_0000beef".to_string();
        let tiles = view(1);
        let layer = LayerId::new();
        let start = Instant::now();
        let mut state = State::default();
        let error = TileFetchError::Retryable("HTTP 503".into());
        for &t in &tiles {
            state.record_failure((table.clone(), t), &error, start);
        }
        state.layers.entry(layer).or_default().latest = Some(Latest {
            table: table.clone(),
            zoom: 1,
            coords: vec![tiles[0]],
            wanted: [tiles[0]].into_iter().collect(),
            cached: HashSet::new(),
            empty: HashSet::new(),
        });
        state.prune(start + Duration::from_secs(1));
        assert_eq!(state.failed.len(), 4, "all within their backoff");
        assert_eq!(state.attempts.len(), 4);
        state.prune(start + TILE_RETRY_BACKOFF);
        let left: Vec<_> = state.failed.keys().map(|(_, c)| *c).collect();
        assert_eq!(left, [tiles[0]], "only the wanted one stays");
        assert_eq!(state.attempts.len(), 1);
        assert!(state.attempts.contains_key(&(table, tiles[0])));
    }
}
