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

impl WindowKey {
    /// A previous window may fill in during a pan/zoom, but never across a
    /// source, style, projection, data or cache-directory change.
    fn same_content(&self, other: &Self) -> bool {
        self.content == other.content
            && self.crs == other.crs
            && self.data_version == other.data_version
            && self.package_dir == other.package_dir
    }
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
    viewport: Viewport,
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
        // Keep the latest compatible picture in map coordinates while the
        // exact read runs. Vectors can then advance to the new viewport
        // without replacing a previously visible raster with empty paper.
        let fallback = entry
            .windows
            .iter_mut()
            .filter(|(key, cached)| {
                key.same_content(&request.key)
                    && overlaps(&cached.viewport, viewport)
                    && !cached.fragment.pending
                    && cached.fragment.warnings.is_empty()
                    && cached
                        .fragment
                        .items
                        .iter()
                        .any(|item| matches!(item, Item::Image(_)))
            })
            .max_by_key(|(_, cached)| cached.used)
            .map(|(_, cached)| {
                cached.used = clock;
                placed(cached.fragment.clone(), &cached.viewport, viewport)
            });
        if entry.queued.insert(request.key.clone()) {
            let shared = Arc::downgrade(&self.shared);
            let reader = self.reader.clone();
            // Never run callbacks or GDAL while holding the state lock.
            let _ = self
                .worker
                .send(Box::new(move || load(shared, request, reader)));
        }
        let mut fragment = fallback.unwrap_or_default();
        fragment.pending = true;
        fragment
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
                viewport: request.viewport,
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
        if state.bytes <= carto_terrain::process_resources().raster_window_bytes as usize
            && over_layer.is_none()
        {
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

/// Only reuse a picture where its actual map extent intersects the new
/// viewport, and its destination rectangle remains representable by the IR.
fn overlaps(source: &Viewport, target: &Viewport) -> bool {
    let a = source.extent;
    let b = target.extent;
    let t = source.transform_to(target);
    a.min_x.max(b.min_x) < a.max_x.min(b.max_x)
        && a.min_y.max(b.min_y) < a.max_y.min(b.max_y)
        && t.scale > 0.0
        && [
            t.translate[0],
            t.translate[1],
            source.width_px as f64 * t.scale,
            source.height_px as f64 * t.scale,
        ]
        .iter()
        .all(|v| (*v as f32).is_finite())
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
                managed: None,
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
                rgba: Arc::new(vec![1, 2, 3, 255]).into(),
                dest: [0.0, 0.0, 10.0, 10.0],
            })],
            ..Fragment::default()
        }
    }

    /// Dropping the sender also releases the worker if an assertion fails.
    fn block_worker(loader: &RasterLoader) -> mpsc::Sender<()> {
        let (release, blocked) = mpsc::channel();
        loader
            .worker
            .send(Box::new(move || {
                let _ = blocked.recv();
            }))
            .unwrap();
        release
    }

    fn destination(fragment: &Fragment) -> [f32; 4] {
        let Item::Image(image) = &fragment.items[0] else {
            panic!("expected a raster image")
        };
        image.dest
    }

    #[test]
    fn pending_pan_and_zoom_keep_a_georeferenced_previous_window() {
        let loader = RasterLoader::with_test_reader(|_| image());
        let project = Project::new("loader");
        let layer = layer();
        loader.request(&project, &layer, &viewport(0.0), 1, None);
        loader.wait();
        let release = block_worker(&loader);
        let bytes = lock(&loader.shared.state).bytes;

        let panned = loader.request(&project, &layer, &viewport(2.0), 1, None);
        assert!(panned.pending);
        assert_eq!(destination(&panned), [-2.0, 0.0, 10.0, 10.0]);
        let zoomed = Viewport {
            extent: Bbox::new(2.0, 2.0, 7.0, 7.0),
            width_px: 20,
            height_px: 20,
        };
        let pending = loader.request(&project, &layer, &zoomed, 1, None);
        assert!(pending.pending);
        assert!(pending.warnings.is_empty());
        assert_eq!(destination(&pending), [-8.0, -12.0, 40.0, 40.0]);
        assert_eq!(lock(&loader.shared.state).bytes, bytes);
        assert_eq!(
            lock(&loader.shared.state).layers[&layer.id].windows.len(),
            1
        );

        release.send(()).unwrap();
        loader.wait();
        let complete = loader.request(&project, &layer, &zoomed, 1, None);
        assert!(!complete.pending);
        assert_eq!(destination(&complete), [0.0, 0.0, 20.0, 20.0]);
    }

    #[test]
    fn pending_windows_never_reuse_incompatible_or_offscreen_images() {
        let loader = RasterLoader::with_test_reader(|_| image());
        let project = Project::new("loader");
        let original = layer();
        let directory = Some(Path::new("cache-a"));
        loader.request(&project, &original, &viewport(0.0), 1, directory);
        loader.wait();
        let _release = block_worker(&loader);
        let mut changed_style = original.clone();
        let carto_core::LayerKind::Raster { style, .. } = &mut changed_style.kind else {
            unreachable!()
        };
        style.resampling = carto_core::Resampling::Nearest;
        let mut changed_source = original.clone();
        let carto_core::LayerKind::Raster { source, .. } = &mut changed_source.kind else {
            unreachable!()
        };
        *source = RasterSource::File {
            path: "other.tif".into(),
            managed: None,
        };
        let mut changed_crs = project.clone();
        changed_crs.crs = carto_core::Crs::WGS84;
        let different_layer = layer();
        for (name, project, layer, view, version, directory) in [
            (
                "offscreen",
                &project,
                &original,
                viewport(10.0),
                1,
                directory,
            ),
            (
                "style",
                &project,
                &changed_style,
                viewport(2.0),
                1,
                directory,
            ),
            (
                "source",
                &project,
                &changed_source,
                viewport(2.0),
                1,
                directory,
            ),
            ("CRS", &changed_crs, &original, viewport(2.0), 1, directory),
            (
                "layer",
                &project,
                &different_layer,
                viewport(2.0),
                1,
                directory,
            ),
            ("data", &project, &original, viewport(2.0), 2, directory),
            (
                "directory",
                &project,
                &original,
                viewport(2.0),
                1,
                Some(Path::new("cache-b")),
            ),
        ] {
            let fragment = loader.request(project, layer, &view, version, directory);
            assert!(fragment.pending, "{name}");
            assert!(fragment.items.is_empty(), "{name}");
            assert!(fragment.warnings.is_empty(), "{name}");
        }
    }

    #[test]
    fn pending_windows_do_not_reuse_failed_reads() {
        let loader = RasterLoader::with_test_reader(|_| Fragment {
            warnings: vec!["HTTP response code: 404".into()],
            ..Fragment::default()
        });
        let project = Project::new("loader");
        let layer = layer();
        loader.request(&project, &layer, &viewport(0.0), 1, None);
        loader.wait();
        let _release = block_worker(&loader);
        let pending = loader.request(&project, &layer, &viewport(2.0), 1, None);
        assert!(pending.pending && pending.items.is_empty() && pending.warnings.is_empty());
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
