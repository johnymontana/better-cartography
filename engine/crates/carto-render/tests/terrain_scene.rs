//! Scene assembly contracts independent of DEM acquisition or GPU execution.
use carto_core::{
    Bbox, Layer, LayerId, LayerKind, Project, RasterSource,
    display_list::{ImageItem, Item},
    terrain::{LegacyTerrainPipeline, TerrainDocument},
};
use carto_render::{
    FrameKind, SceneCache, SceneObserver, Viewport,
    terrain_scene::{
        TerrainDatabaseFactory, TerrainOutputGrid, TerrainSceneReply, TerrainSceneSource,
    },
};
use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

struct SyntheticTerrain {
    version: AtomicU64,
    compatibility: AtomicU64,
    pending: AtomicBool,
    calls: AtomicU64,
    waits: AtomicU64,
    saw_database: AtomicBool,
    visible: Mutex<HashSet<LayerId>>,
    observer: Mutex<Option<SceneObserver>>,
}
impl SyntheticTerrain {
    fn new(pending: bool) -> Arc<Self> {
        Arc::new(Self {
            version: AtomicU64::new(0),
            compatibility: AtomicU64::new(10),
            pending: AtomicBool::new(pending),
            calls: AtomicU64::new(0),
            waits: AtomicU64::new(0),
            saw_database: AtomicBool::new(false),
            visible: Mutex::default(),
            observer: Mutex::default(),
        })
    }
}
impl TerrainSceneSource for SyntheticTerrain {
    fn version(&self) -> u64 {
        self.version.load(Ordering::SeqCst)
    }
    fn layer_version(&self, _: LayerId) -> u64 {
        self.version()
    }
    fn compatibility(&self) -> u64 {
        self.compatibility.load(Ordering::SeqCst)
    }
    fn request(
        &self,
        _: &Project,
        layer: &Layer,
        grid: TerrainOutputGrid,
        database: Option<TerrainDatabaseFactory>,
    ) -> TerrainSceneReply {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.saw_database
            .store(database.is_some(), Ordering::SeqCst);
        TerrainSceneReply {
            image: Some(ImageItem {
                width: 1,
                height: 1,
                rgba: vec![if layer.name == "upper" { 255 } else { 0 }, 40, 100, 128].into(),
                dest: grid.dest.map(|v| v as f32),
            }),
            pending: self.pending.load(Ordering::SeqCst),
            warnings: vec![],
        }
    }
    fn retain_visible(&self, layers: &HashSet<LayerId>) {
        *self.visible.lock().unwrap() = layers.clone();
    }
    fn wait(&self) {
        self.waits.fetch_add(1, Ordering::SeqCst);
        if self.pending.swap(false, Ordering::SeqCst) {
            self.version.fetch_add(1, Ordering::SeqCst);
            let observer = self.observer.lock().unwrap().clone();
            if let Some(observer) = observer {
                observer();
            }
        }
    }
    fn set_observer(&self, observer: Option<SceneObserver>) {
        *self.observer.lock().unwrap() = observer;
    }
}
fn terrain(name: &str) -> Layer {
    Layer::new(
        name,
        LayerKind::Terrain {
            document: TerrainDocument::from_legacy(
                RasterSource::File {
                    path: "not-read-by-scene.tif".into(),
                    managed: None,
                },
                LegacyTerrainPipeline::default(),
            ),
        },
    )
}
fn viewport() -> Viewport {
    Viewport::fit(Bbox::new(0., 0., 100., 50.), 400, 200)
}
fn images(items: &[Item]) -> Vec<&ImageItem> {
    items
        .iter()
        .flat_map(|item| match item {
            Item::Image(image) => vec![image],
            Item::Group(group) => images(&group.items),
            _ => vec![],
        })
        .collect()
}

#[test]
fn terrain_only_waits_for_aggregate_completion_and_preserves_tree_composition() {
    let source = SyntheticTerrain::new(true);
    let mut lower = terrain("lower");
    lower.opacity = 0.5;
    let upper = terrain("upper");
    let mut group = Layer::group("relief group", vec![lower, upper]);
    group.opacity = 0.25;
    let mut project = Project::new("terrain without database");
    project.layers.push(group);
    let mut cache = SceneCache::new();
    cache.set_terrain_source(Some(source.clone()));
    cache.set_terrain_target(Some((601, 301, 1.5)));
    let frame = cache
        .settled_scene_with_optional_database(None, &project, viewport())
        .unwrap();
    assert!(!frame.stale);
    assert!(frame.list.warnings.is_empty());
    let drawn = images(&frame.list.root.items);
    assert_eq!(drawn.len(), 2);
    assert_eq!(drawn[0].rgba.as_ref(), &[0, 40, 100, 128]);
    assert_eq!(drawn[1].rgba.as_ref(), &[255, 40, 100, 128]);
    assert_eq!(drawn[0].dest, [0., 0., 601. / 1.5, 301. / 1.5]);
    let Item::Group(group) = &frame.list.root.items[0] else {
        panic!("group missing")
    };
    let Item::Group(lower) = &group.items[0] else {
        panic!("lower missing")
    };
    assert_eq!((group.opacity, lower.opacity), (0.25, 0.5));
    assert!(!source.saw_database.load(Ordering::SeqCst));
    assert!(source.waits.load(Ordering::SeqCst) > 0);
    assert_eq!(source.visible.lock().unwrap().len(), 2);
    assert_eq!(
        source.calls.load(Ordering::SeqCst),
        4,
        "pending and ready once per layer"
    );
}

#[test]
fn semantic_source_edits_and_hiding_never_draw_incompatible_whole_scene_fallback() {
    let source = SyntheticTerrain::new(false);
    let mut project = Project::new("terrain changes");
    project.layers.push(terrain("lower"));
    let mut cache = SceneCache::new();
    cache.set_terrain_source(Some(source.clone()));
    cache
        .settled_scene_with_optional_database(None, &project, viewport())
        .unwrap();
    source.compatibility.fetch_add(1, Ordering::SeqCst);
    source.version.fetch_add(1, Ordering::SeqCst);
    let stale = cache
        .frame_with_optional_database(None, &project, viewport(), FrameKind::Live)
        .unwrap();
    assert!(stale.stale);
    assert!(
        images(&stale.list.root.items).is_empty(),
        "source/mask revision cannot show old image"
    );
    cache
        .settled_scene_with_optional_database(None, &project, viewport())
        .unwrap();
    let LayerKind::Terrain { document } = &mut project.layers[0].kind else {
        unreachable!()
    };
    document.map_scale_denominator = Some(50000.);
    let stale = cache
        .frame_with_optional_database(None, &project, viewport(), FrameKind::Settled)
        .unwrap();
    assert!(
        images(&stale.list.root.items).is_empty(),
        "graph semantics cannot show old image"
    );
    cache
        .settled_scene_with_optional_database(None, &project, viewport())
        .unwrap();
    project.layers[0].visible = false;
    let stale = cache
        .frame_with_optional_database(None, &project, viewport(), FrameKind::Settled)
        .unwrap();
    assert!(
        images(&stale.list.root.items).is_empty(),
        "hide is immediate even during scene build"
    );
    cache
        .settled_scene_with_optional_database(None, &project, viewport())
        .unwrap();
    assert!(source.visible.lock().unwrap().is_empty());
    project.layers[0].visible = true;
    let ready = cache
        .settled_scene_with_optional_database(None, &project, viewport())
        .unwrap();
    assert_eq!(images(&ready.list.root.items).len(), 1);
    assert_eq!(source.visible.lock().unwrap().len(), 1);
}

#[test]
fn compatible_pan_reuses_world_placed_fallback_but_another_crs_does_not() {
    let source = SyntheticTerrain::new(false);
    let mut project = Project::new("pan");
    project.layers.push(terrain("lower"));
    let mut cache = SceneCache::new();
    cache.set_terrain_source(Some(source));
    cache
        .settled_scene_with_optional_database(None, &project, viewport())
        .unwrap();
    let shifted = Viewport::fit(Bbox::new(10., 0., 110., 50.), 400, 200);
    let frame = cache
        .frame_with_optional_database(None, &project, shifted, FrameKind::Settled)
        .unwrap();
    assert_eq!(images(&frame.list.root.items).len(), 1);
    assert_eq!(frame.transform.translate, [-40., 0.]);
    project.crs = carto_core::Crs::Epsg { code: 8857 };
    let frame = cache
        .frame_with_optional_database(None, &project, shifted, FrameKind::Settled)
        .unwrap();
    assert!(images(&frame.list.root.items).is_empty());
}
