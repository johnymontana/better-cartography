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
//!   cache table) share each fetch.
//! - Each request carries a generation; the queue runs newest first. A
//!   queued tile no layer's newest request still wants (a rapid pan, zoom,
//!   CRS, style or source change, a hidden layer) is dropped unfetched; a
//!   tile that was fetched is always stored: it is validated, reusable cache.
//! - A failed tile is not asked for again for [`TILE_RETRY_BACKOFF`]. It is
//!   never stored (`carto_data::tiles`), so it never becomes an empty tile.
//! - Closing the document (dropping its scene cache) or replacing its
//!   database cancels the requests in flight and drops the queue.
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
    PmtilesFetcher, TileCoord, TileFetchError, TileFetched, TileFetcher, XyzFetcher,
};
use serde::{Deserialize, Serialize};

use crate::cache::{BuildGuard, SceneObserver};

/// Most tile requests in flight in the process.
pub const TILE_WORKERS: usize = 4;
/// Most requests in flight for one tile set (cache table): one worker is
/// always left for every other source, so a slow host cannot hold up a
/// local PMTiles archive or another provider.
pub const TILE_WORKERS_PER_SOURCE: usize = TILE_WORKERS - 1;
/// How long a failed tile is not asked for again.
pub const TILE_RETRY_BACKOFF: Duration = Duration::from_secs(5);

/// One tile of a view that could not be fetched, and when it may be asked
/// for again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TileFailure {
    pub z: u8,
    pub x: u32,
    pub y: u32,
    /// The error, its URL without query.
    pub reason: String,
    /// Milliseconds until a canvas frame asks for it again; `None` once it
    /// may.
    pub retry_after_ms: Option<u64>,
}

/// The tiles one layer's newest canvas request covers (#272): `requested`
/// tiles at `zoom`; of them `cached` are stored (`empty` of those genuinely
/// empty), `pending` are queued or being fetched, and `failed` could not be
/// fetched. The view is [complete](Self::complete) when nothing is pending
/// and nothing failed; that is derived, never stored.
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
        self.pending == 0 && self.failed.is_empty()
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
    layers: HashMap<LayerId, LayerState>,
    generation: u64,
    version: u64,
    observer: Option<SceneObserver>,
    /// Fetches that ended because they were cancelled (diagnostics).
    cancelled: usize,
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
                let left =
                    TILE_RETRY_BACKOFF.saturating_sub(now.saturating_duration_since(failure.at));
                failed.push(TileFailure {
                    z: coord.z,
                    x: coord.x,
                    y: coord.y,
                    reason: failure.reason.clone(),
                    retry_after_ms: (!left.is_zero()).then_some(left.as_millis() as u64),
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

    /// Drop queued tiles no layer's newest request wants any more.
    fn prune(&mut self) {
        let queue = std::mem::take(&mut self.queue);
        let (keep, drop): (VecDeque<Task>, VecDeque<Task>) = queue
            .into_iter()
            .partition(|t| self.wanted(&t.table, t.coord));
        for task in drop {
            self.queued.remove(&(task.table, task.coord));
        }
        self.queue = keep;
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
        self.tables.clear();
        for layer in self.layers.values_mut() {
            layer.latest = None;
        }
    }
}

struct Shared {
    state: Mutex<State>,
    /// A tile finished or was dropped.
    idle: Condvar,
    now: Clock,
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
        Self::with(None, Arc::new(Instant::now))
    }

    fn with(pool: Option<Arc<Pool>>, now: Clock) -> Self {
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State::default()),
                idle: Condvar::new(),
                now,
            }),
            pool,
        }
    }

    /// A loader on `workers` threads of its own and the clock `now`, so a
    /// test neither shares the process's workers nor waits for real time.
    #[cfg(test)]
    pub(crate) fn for_test(
        workers: usize,
        now: impl Fn() -> Instant + Send + Sync + 'static,
    ) -> Self {
        Self::with(Some(Pool::start(workers)), Arc::new(now))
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
        let mut state = lock(&self.shared.state);
        for (id, layer) in &mut state.layers {
            if !ids.contains(id) {
                layer.latest = None;
            }
        }
        state.prune();
        drop(state);
        self.shared.idle.notify_all();
    }

    pub(crate) fn coverage(&self, layer: LayerId) -> Option<TileCoverage> {
        let now = (self.shared.now)();
        lock(&self.shared.state).coverage(layer, now)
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
        // as the synchronous path always did; nothing is requested.
        let stale: Vec<TileCoord> = cached
            .iter()
            .filter(|(_, t)| !t.prepared)
            .map(|(c, _)| *c)
            .collect();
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
                db.fetch_tile(table, coord, &Offline)
                    .map_err(carto_data::DataError::from)?;
                if let Some(tile) = cached.get_mut(&coord) {
                    tile.prepared = true;
                }
            }
        }
        let now = (self.shared.now)();
        let mut state = lock(&self.shared.state);
        if !known {
            state.tables.insert(table.to_string());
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
        state.prune();
        let mut tasks = Vec::new();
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
                    if now.saturating_duration_since(failure.at) < TILE_RETRY_BACKOFF {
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

/// One worker turn: the loader's newest wanted tile whose source is under
/// [`TILE_WORKERS_PER_SOURCE`], fetched and stored outside the state lock,
/// then published.
fn work(shared: &Arc<Shared>, pool: &PoolInner) {
    let picked = {
        let mut state = lock(&shared.state);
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
            let busy = state.inflight.iter().filter(|(t, _)| *t == table).count();
            if busy < TILE_WORKERS_PER_SOURCE {
                chosen = state.queue.remove(i);
                break;
            }
            // Its source is at its limit: the next tile of that source to
            // finish hands its turn on (below).
            i += 1;
        }
        match (chosen, state.connections.clone()) {
            (Some(task), Some(connections)) => {
                let key = (task.table.clone(), task.coord);
                state.queued.remove(&key);
                state.inflight.insert(key);
                Some((task, connections, state.cancel.clone(), state.epoch))
            }
            (Some(task), None) => {
                state.queued.remove(&(task.table, task.coord));
                None
            }
            (None, _) => None,
        }
    };
    let Some((task, connections, cancel, epoch)) = picked else {
        shared.idle.notify_all();
        return;
    };
    let result = match BuildGuard::begin() {
        None => Err(TileFetchError::Cancelled),
        Some(_running) => catch_unwind(AssertUnwindSafe(|| {
            let fetcher = fetcher(&task.url, cancel)?;
            let db = connections
                .take()
                .map_err(|e| TileFetchError::Retryable(e.to_string()))?;
            let result = db.fetch_tile(&task.table, task.coord, fetcher.as_ref());
            connections.give(db);
            result
        }))
        .unwrap_or_else(|_| Err(TileFetchError::Invalid("storing the tile panicked".into()))),
    };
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
            let key = (task.table.clone(), task.coord);
            state.inflight.remove(&key);
            let stored = match &result {
                Ok(TileFetched::Cached { empty }) => Some(*empty),
                Ok(TileFetched::Empty) => Some(true),
                Ok(TileFetched::Inserted(_)) => Some(false),
                Err(TileFetchError::Cancelled) => None,
                Err(e) => {
                    let at = (shared.now)();
                    state.failed.insert(
                        key.clone(),
                        Failure {
                            reason: e.to_string(),
                            at,
                        },
                    );
                    None
                }
            };
            if stored.is_some() {
                state.failed.remove(&key);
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
            (touched && !matches!(result, Err(TileFetchError::Cancelled)))
                .then(|| state.observer.clone())
                .flatten()
        }
    };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coverage_counts_are_distinct_and_complete_is_derived() {
        let c = TileCoverage {
            zoom: 1,
            requested: 4,
            cached: 2,
            empty: 1,
            pending: 1,
            failed: vec![],
        };
        assert!(!c.complete());
        assert!(
            TileCoverage {
                pending: 0,
                ..c.clone()
            }
            .complete()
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
}
