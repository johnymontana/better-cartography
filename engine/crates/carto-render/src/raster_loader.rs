//! Raster reads run on one process-wide worker, independently of scene
//! assembly. A session keeps bounded decoded windows; a queued viewport
//! superseded before it starts never touches GDAL.
use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, PoisonError, Weak, mpsc};

use carto_core::display_list::Item;
use carto_core::{Bbox, Layer, LayerId, Project};

use crate::cache::SceneObserver;
use crate::scene::{Fragment, Viewport};

const WINDOWS_PER_LAYER: usize = 64;
const WINDOW_BYTES: usize = 256 * 1024 * 1024;
type Task = Box<dyn FnOnce() + Send>;
type Reader = Arc<dyn Fn(&Request) -> Fragment + Send + Sync>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn start_worker() -> mpsc::Sender<Task> {
    let (tx, rx) = mpsc::channel::<Task>();
    std::thread::Builder::new()
        .name("carto-raster".into())
        .spawn(move || {
            for task in rx {
                task();
            }
        })
        .expect("start raster worker");
    tx
}

static WORKER: LazyLock<mpsc::Sender<Task>> = LazyLock::new(start_worker);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct WindowKey {
    content: String,
    crs: String,
    extent: [u64; 4],
    size: (u32, u32),
    data_version: u64,
    package_dir: Option<PathBuf>,
}

#[derive(Clone)]
struct Request {
    project: Project,
    layer: Layer,
    viewport: Viewport,
    key: WindowKey,
}

impl Request {
    fn new(
        project: &Project,
        layer: &Layer,
        viewport: &Viewport,
        data_version: u64,
        package_dir: Option<&Path>,
    ) -> Self {
        // Snap the origin to the sample grid. The returned image is moved
        // back into the requested viewport, rather than stretching a nearby
        // window over it and introducing a registration error.
        let (width, height) = crate::raster_layer::sample_size(viewport);
        let e = viewport.extent;
        let (dx, dy) = (e.width() / width as f64, e.height() / height as f64);
        let snap = |v: f64, step: f64| {
            if step.is_finite() && step > 0.0 {
                (v / step).round() * step
            } else {
                v
            }
        };
        let (x, y) = (snap(e.min_x, dx), snap(e.min_y, dy));
        let viewport = Viewport {
            extent: Bbox::new(x, y, x + e.width(), y + e.height()),
            ..*viewport
        };
        let e = viewport.extent;
        Self {
            project: project.clone(),
            layer: layer.clone(),
            viewport,
            key: WindowKey {
                content: serde_json::to_string(&(&layer.name, &layer.kind)).unwrap_or_default(),
                crs: project.crs.to_auth_string(),
                extent: [e.min_x, e.min_y, e.max_x, e.max_y].map(f64::to_bits),
                size: (viewport.width_px, viewport.height_px),
                data_version,
                package_dir: package_dir.map(Path::to_path_buf),
            },
        }
    }
}

struct Cached {
    fragment: Fragment,
    used: u64,
    bytes: usize,
}

#[derive(Default)]
struct LayerState {
    latest: Option<WindowKey>,
    queued: HashSet<WindowKey>,
    windows: HashMap<WindowKey, Cached>,
    version: u64,
}

#[derive(Default)]
struct State {
    layers: HashMap<LayerId, LayerState>,
    clock: u64,
    bytes: usize,
    version: u64,
    observer: Option<SceneObserver>,
}

struct Shared {
    state: Mutex<State>,
    idle: Condvar,
}

/// Each scene cache owns this handle. Datasets stay on the shared worker;
/// dropping a document releases its windows and queued work without waiting.
#[derive(Clone)]
pub(crate) struct RasterLoader {
    shared: Arc<Shared>,
    worker: mpsc::Sender<Task>,
    reader: Reader,
}

impl Default for RasterLoader {
    fn default() -> Self {
        Self::new()
    }
}

impl RasterLoader {
    pub(crate) fn new() -> Self {
        Self::with_reader(
            WORKER.clone(),
            Arc::new(|r| {
                crate::raster_layer::read_raster_fragment(
                    &r.project,
                    &r.layer,
                    &r.viewport,
                    r.key.package_dir.as_deref(),
                )
            }),
        )
    }

    fn with_reader(worker: mpsc::Sender<Task>, reader: Reader) -> Self {
        Self {
            shared: Arc::new(Shared {
                state: Mutex::new(State::default()),
                idle: Condvar::new(),
            }),
            worker,
            reader,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_test_reader(
        reader: impl Fn(&Viewport) -> Fragment + Send + Sync + 'static,
    ) -> Self {
        Self::with_reader(start_worker(), Arc::new(move |r| reader(&r.viewport)))
    }

    pub(crate) fn set_observer(&self, observer: Option<SceneObserver>) {
        lock(&self.shared.state).observer = observer;
    }

    pub(crate) fn version(&self) -> u64 {
        lock(&self.shared.state).version
    }

    pub(crate) fn layer_version(&self, layer: LayerId) -> u64 {
        lock(&self.shared.state)
            .layers
            .get(&layer)
            .map_or(0, |s| s.version)
    }

    /// Drop queued reads for hidden/removed layers. Completed windows stay
    /// available for undo, subject to the same memory limit.
    pub(crate) fn retain_requests(&self, ids: &HashSet<LayerId>) {
        for (id, layer) in &mut lock(&self.shared.state).layers {
            if !ids.contains(id) {
                layer.latest = None;
            }
        }
    }

    pub(crate) fn request(
        &self,
        project: &Project,
        layer: &Layer,
        viewport: &Viewport,
        data_version: u64,
        package_dir: Option<&Path>,
    ) -> Fragment {
        let request = Request::new(project, layer, viewport, data_version, package_dir);
        let mut state = lock(&self.shared.state);
        state.clock += 1;
        let clock = state.clock;
        let entry = state.layers.entry(layer.id).or_default();
        entry.latest = Some(request.key.clone());
        if let Some(cached) = entry.windows.get_mut(&request.key) {
            cached.used = clock;
            return placed(cached.fragment.clone(), &request.viewport, viewport);
        }
        if entry.queued.insert(request.key.clone()) {
            let shared = Arc::downgrade(&self.shared);
            let reader = self.reader.clone();
            // Never run callbacks or GDAL while holding the state lock.
            let _ = self
                .worker
                .send(Box::new(move || load(shared, request, reader)));
        }
        Fragment {
            pending: true,
            ..Fragment::default()
        }
    }

    /// Wait only on the caller explicitly requesting a settled export or
    /// test. Canvas frames never call this.
    pub(crate) fn wait(&self) {
        let mut state = lock(&self.shared.state);
        while state.layers.values().any(|s| !s.queued.is_empty()) {
            state = self
                .shared
                .idle
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Exports share the worker and its open datasets, and wait for the
    /// complete window instead of publishing a progressive scene.
    pub(crate) fn blocking(
        project: &Project,
        layer: &Layer,
        viewport: &Viewport,
        package_dir: Option<&Path>,
    ) -> Fragment {
        // Synchronous scene callers have initialized the database before
        // reaching here. Register after native initialization so this runs
        // before C++ teardown (atexit callbacks run in reverse order).
        crate::cache::register_exit_hook();
        let mut request = Request::new(project, layer, viewport, 0, package_dir);
        // Exports read their exact extent; grid snapping is only for the
        // interactive window cache.
        request.viewport = *viewport;
        let requested_view = *viewport;
        let (tx, rx) = mpsc::sync_channel(1);
        let _ = WORKER.send(Box::new(move || {
            let result = read(&request, &|r| {
                crate::raster_layer::read_raster_fragment(
                    &r.project,
                    &r.layer,
                    &r.viewport,
                    r.key.package_dir.as_deref(),
                )
            });
            let _ = tx.send(placed(result, &request.viewport, &requested_view));
        }));
        rx.recv().unwrap_or_else(|_| Fragment {
            warnings: vec!["the raster loader stopped".into()],
            ..Fragment::default()
        })
    }
}

fn read(request: &Request, reader: &dyn Fn(&Request) -> Fragment) -> Fragment {
    let Some(_running) = crate::cache::BuildGuard::begin() else {
        return Fragment {
            warnings: vec!["the process is exiting".into()],
            ..Fragment::default()
        };
    };
    catch_unwind(AssertUnwindSafe(|| reader(request))).unwrap_or_else(|_| Fragment {
        warnings: vec![format!(
            "layer “{}”: reading the raster panicked",
            request.layer.name
        )],
        ..Fragment::default()
    })
}

fn load(shared: Weak<Shared>, request: Request, reader: Reader) {
    let Some(shared) = shared.upgrade() else {
        return;
    };
    {
        let mut state = lock(&shared.state);
        let layer = state
            .layers
            .get_mut(&request.layer.id)
            .expect("queued layer");
        if layer.latest.as_ref() != Some(&request.key) {
            layer.queued.remove(&request.key);
            shared.idle.notify_all();
            return;
        }
    }
    let fragment = read(&request, reader.as_ref());
    let bytes = fragment
        .items
        .iter()
        .map(|item| match item {
            Item::Image(image) => image.rgba.len(),
            _ => 0,
        })
        .sum();
    let observer = {
        let mut state = lock(&shared.state);
        state.clock += 1;
        let clock = state.clock;
        let layer = state
            .layers
            .get_mut(&request.layer.id)
            .expect("queued layer");
        layer.windows.insert(
            request.key.clone(),
            Cached {
                fragment,
                used: clock,
                bytes,
            },
        );
        layer.version += 1;
        state.bytes += bytes;
        state.version += 1;
        evict(&mut state);
        state.observer.clone()
    };
    if let Some(observer) = observer {
        let _ = catch_unwind(AssertUnwindSafe(|| observer()));
    }
    lock(&shared.state)
        .layers
        .get_mut(&request.layer.id)
        .expect("queued layer")
        .queued
        .remove(&request.key);
    shared.idle.notify_all();
}

fn evict(state: &mut State) {
    loop {
        let over_layer = state
            .layers
            .iter()
            .find_map(|(id, layer)| (layer.windows.len() > WINDOWS_PER_LAYER).then_some(*id));
        if state.bytes <= WINDOW_BYTES && over_layer.is_none() {
            break;
        }
        let oldest = state
            .layers
            .iter()
            .filter(|(id, _)| over_layer.is_none_or(|over| over == **id))
            .flat_map(|(id, layer)| {
                layer
                    .windows
                    .iter()
                    .map(move |(key, cached)| (*id, key.clone(), cached.used))
            })
            .min_by_key(|(_, _, used)| *used);
        let Some((id, key, _)) = oldest else { break };
        if let Some(cached) = state
            .layers
            .get_mut(&id)
            .and_then(|s| s.windows.remove(&key))
        {
            state.bytes -= cached.bytes;
        }
    }
}

fn placed(mut fragment: Fragment, source: &Viewport, target: &Viewport) -> Fragment {
    let t = source.transform_to(target);
    for item in &mut fragment.items {
        if let Item::Image(image) = item {
            image.dest = [
                t.translate[0] as f32,
                t.translate[1] as f32,
                source.width_px as f32 * t.scale as f32,
                source.height_px as f32 * t.scale as f32,
            ];
        }
    }
    fragment
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::display_list::ImageItem;
    use carto_core::{RasterSource, RasterStyle};
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn layer() -> Layer {
        Layer::raster(
            "remote",
            RasterSource::File {
                path: "https://example.test/cog".into(),
            },
            RasterStyle::default(),
        )
    }
    fn viewport(x: f64) -> Viewport {
        Viewport {
            extent: Bbox::new(x, 0.0, x + 10.0, 10.0),
            width_px: 10,
            height_px: 10,
        }
    }
    pub(crate) fn image() -> Fragment {
        Fragment {
            items: vec![Item::Image(ImageItem {
                width: 1,
                height: 1,
                rgba: Arc::new(vec![1, 2, 3, 255]),
                dest: [0.0, 0.0, 10.0, 10.0],
            })],
            ..Fragment::default()
        }
    }

    #[test]
    fn superseded_windows_are_skipped_and_recent_windows_hit() {
        let worker = start_worker();
        let (release, blocked) = mpsc::sync_channel(0);
        worker
            .send(Box::new(move || {
                blocked.recv().unwrap();
            }))
            .unwrap();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let seen = calls.clone();
        let loader = RasterLoader::with_reader(
            worker,
            Arc::new(move |r| {
                lock(&seen).push(r.viewport.extent.min_x);
                image()
            }),
        );
        let project = Project::new("loader");
        let layer = layer();
        assert!(
            loader
                .request(&project, &layer, &viewport(0.0), 1, None)
                .pending
        );
        assert!(
            loader
                .request(&project, &layer, &viewport(10.0), 1, None)
                .pending
        );
        release.send(()).unwrap();
        loader.wait();
        assert_eq!(*lock(&calls), [10.0], "old queued viewport never reads");
        assert!(
            !loader
                .request(&project, &layer, &viewport(10.0), 1, None)
                .pending
        );
        assert!(
            loader
                .request(&project, &layer, &viewport(0.0), 1, None)
                .pending
        );
        loader.wait();
        assert!(
            !loader
                .request(&project, &layer, &viewport(10.0), 1, None)
                .pending
        );
        assert_eq!(*lock(&calls), [10.0, 0.0], "panning back uses the LRU");
    }

    #[test]
    fn window_cache_is_bounded_and_style_or_data_changes_read_again() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let loader = RasterLoader::with_test_reader(move |_| {
            counter.fetch_add(1, Ordering::Relaxed);
            image()
        });
        let project = Project::new("loader");
        let mut layer = layer();
        for i in 0..=WINDOWS_PER_LAYER {
            loader.request(&project, &layer, &viewport(i as f64 * 10.0), 1, None);
            loader.wait();
        }
        assert_eq!(
            lock(&loader.shared.state).layers[&layer.id].windows.len(),
            WINDOWS_PER_LAYER
        );
        assert!(
            loader
                .request(&project, &layer, &viewport(0.0), 1, None)
                .pending
        );
        loader.wait();
        layer.name = "changed".into();
        assert!(
            loader
                .request(&project, &layer, &viewport(0.0), 1, None)
                .pending
        );
        loader.wait();
        assert!(
            loader
                .request(&project, &layer, &viewport(0.0), 2, None)
                .pending
        );
        loader.wait();
        assert_eq!(calls.load(Ordering::Relaxed), WINDOWS_PER_LAYER + 4);
    }

    #[test]
    fn queued_hidden_layers_are_not_read_and_failures_are_cached() {
        let worker = start_worker();
        let (release, blocked) = mpsc::sync_channel(0);
        worker
            .send(Box::new(move || {
                blocked.recv().unwrap();
            }))
            .unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = calls.clone();
        let loader = RasterLoader::with_reader(
            worker,
            Arc::new(move |_| {
                counter.fetch_add(1, Ordering::Relaxed);
                Fragment {
                    warnings: vec!["HTTP response code: 404".into()],
                    ..Fragment::default()
                }
            }),
        );
        let project = Project::new("loader");
        let layer = layer();
        loader.request(&project, &layer, &viewport(0.0), 1, None);
        loader.retain_requests(&HashSet::new());
        release.send(()).unwrap();
        loader.wait();
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        assert!(
            loader
                .request(&project, &layer, &viewport(0.0), 1, None)
                .warnings
                .is_empty()
        );
        loader.wait();
        let failed = loader.request(&project, &layer, &viewport(0.0), 1, None);
        assert!(!failed.pending);
        assert_eq!(failed.warnings, ["HTTP response code: 404"]);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }
}
