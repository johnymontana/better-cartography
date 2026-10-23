//! Exercise the native picture cache, not only the display list that precedes
//! it. A correct new IR must never replay an older empty/foreign layer picture.
use std::{
    collections::HashSet,
    sync::{
        Arc,
        atomic::{AtomicU8, AtomicU64, Ordering},
    },
};

use carto_core::{
    Bbox, Color, Layer, LayerId, LayerKind, Project, RasterSource,
    display_list::{DisplayList, Group, ImageItem, ImagePixels, Item},
    terrain::{LegacyTerrainPipeline, TerrainDocument, TerrainQuality},
};

use crate::{
    FrameKind, PictureKeys, SceneCache, SceneObserver, Viewport, picture, render_rgba,
    terrain_scene::{
        TerrainDatabaseFactory, TerrainOutputGrid, TerrainSceneReply, TerrainSceneSource,
    },
};

const SIDE: u32 = 8;
const PENDING: u8 = 0;
const PUBLISH_ON_REQUEST: u8 = 1;
const READY: u8 = 2;

struct SyntheticTerrain {
    version: AtomicU64,
    state: AtomicU8,
    pixels: ImagePixels,
    dimensions: [u32; 2],
    destination: Option<[f32; 4]>,
}

impl SyntheticTerrain {
    fn new(color: [u8; 4], pending: bool) -> Arc<Self> {
        Arc::new(Self {
            version: AtomicU64::new(7),
            state: AtomicU8::new(if pending { PENDING } else { READY }),
            pixels: ImagePixels::with_terrain_owner(
                color.to_vec(),
                Arc::new(()),
                TerrainQuality::Final,
            ),
            dimensions: [1, 1],
            destination: None,
        })
    }

    fn publish_on_next_request(&self) {
        assert_eq!(
            self.state.swap(PUBLISH_ON_REQUEST, Ordering::SeqCst),
            PENDING
        );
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
        1
    }
    fn request(
        &self,
        _: &Project,
        _: &Layer,
        grid: TerrainOutputGrid,
        _: Option<TerrainDatabaseFactory>,
    ) -> TerrainSceneReply {
        // The real controller collects completed work in request(), after the
        // scene worker has sampled layer_version for its fragment key.
        if self
            .state
            .compare_exchange(
                PUBLISH_ON_REQUEST,
                READY,
                Ordering::SeqCst,
                Ordering::SeqCst,
            )
            .is_ok()
        {
            self.version.fetch_add(1, Ordering::SeqCst);
        }
        let ready = self.state.load(Ordering::SeqCst) == READY;
        TerrainSceneReply {
            image: ready.then(|| ImageItem {
                width: self.dimensions[0],
                height: self.dimensions[1],
                rgba: self.pixels.clone(),
                dest: self
                    .destination
                    .unwrap_or_else(|| grid.dest.map(|v| v as f32)),
            }),
            pending: !ready,
            warnings: Vec::new(),
        }
    }
    fn retain_visible(&self, _: &HashSet<LayerId>) {}
    fn wait(&self) {}
    fn set_observer(&self, _: Option<SceneObserver>) {}
}

fn project() -> Project {
    let mut project = Project::new("terrain picture identity");
    project.layers.push(Layer::new(
        "same terrain",
        LayerKind::Terrain {
            document: TerrainDocument::from_legacy(
                RasterSource::File {
                    path: "not-opened-by-synthetic-scene.tif".into(),
                    managed: None,
                },
                LegacyTerrainPipeline::default(),
            ),
        },
    ));
    project
}

fn viewport() -> Viewport {
    Viewport::fit(Bbox::new(0., 0., 8., 8.), SIDE, SIDE)
}

fn cache(source: Arc<SyntheticTerrain>) -> SceneCache {
    let mut cache = SceneCache::new();
    cache.set_terrain_source(Some(source));
    cache
}

fn image_count(group: &Group) -> usize {
    group
        .items
        .iter()
        .map(|item| match item {
            Item::Group(group) => image_count(group),
            Item::Image(_) => 1,
            _ => 0,
        })
        .sum()
}

fn picture_pixels(list: &DisplayList, keys: &PictureKeys) -> Vec<u8> {
    let picture = picture::scene_picture(list, keys).expect("recorded scene picture");
    let mut surface = skia_safe::surfaces::raster_n32_premul((SIDE as i32, SIDE as i32)).unwrap();
    surface.canvas().clear(skia_safe::Color::WHITE);
    surface.canvas().draw_picture(&picture, None, None);
    let info = skia_safe::ImageInfo::new(
        (SIDE as i32, SIDE as i32),
        skia_safe::ColorType::RGBA8888,
        skia_safe::AlphaType::Unpremul,
        None,
    );
    let mut pixels = vec![0; (SIDE * SIDE * 4) as usize];
    assert!(surface.read_pixels(&info, &mut pixels, SIDE as usize * 4, (0, 0)));
    pixels
}

#[test]
fn pending_picture_cannot_hide_image_published_inside_same_version_request() {
    let project = project();
    let source = SyntheticTerrain::new([0, 180, 70, 255], true);
    let mut cache = cache(source.clone());
    cache
        .frame_with_optional_database(None, &project, viewport(), FrameKind::Settled)
        .unwrap();
    cache.wait();
    let pending = cache
        .frame_with_optional_database(None, &project, viewport(), FrameKind::Settled)
        .unwrap();
    assert!(pending.stale);
    assert_eq!(image_count(&pending.list.root), 0);
    let pending_keys = pending.pictures.unwrap().clone();
    assert!(
        pending_keys
            .layers
            .contains_key(&project.layers[0].id.to_string())
    );
    assert_eq!(
        picture_pixels(pending.list, &pending_keys),
        vec![255; (SIDE * SIDE * 4) as usize],
        "the pending empty layer picture really entered the native cache"
    );

    source.publish_on_next_request();
    assert_eq!(source.version(), 7, "publication occurs inside request");
    // A normal unrelated data/scene invalidation requests reassembly without
    // changing terrain numeric identity. The pending fragment must ask again.
    cache.invalidate();
    cache
        .frame_with_optional_database(None, &project, viewport(), FrameKind::Settled)
        .unwrap();
    cache.wait();
    assert_eq!(source.version(), 8);
    // Capture this new scene immediately. Waiting until every subsequent
    // version is settled would hide the first wrongly submitted native frame.
    let ready = cache
        .frame_with_optional_database(None, &project, viewport(), FrameKind::Settled)
        .unwrap();
    assert_eq!(image_count(&ready.list.root), 1);
    let keys = ready.pictures.unwrap();
    assert_ne!(keys.scene, pending_keys.scene);
    let expected = [0, 180, 70, 255].repeat((SIDE * SIDE) as usize);
    assert_eq!(
        render_rgba(ready.list, SIDE, SIDE, Some(Color::WHITE)).unwrap(),
        expected,
        "the ready IR already contains the correct image"
    );
    assert_eq!(
        picture_pixels(ready.list, keys),
        expected,
        "new ready IR must not replay the cached empty pending layer"
    );
}

#[test]
fn equal_local_versions_in_two_documents_cannot_share_terrain_layer_pictures() {
    // Both documents deliberately retain the same layer ID, model and view,
    // just like independently opened copies of one saved package.
    let project = project();
    let red = SyntheticTerrain::new([210, 30, 50, 255], false);
    let blue = SyntheticTerrain::new([20, 70, 220, 255], false);
    assert_eq!(red.version(), blue.version());
    let mut first = cache(red);
    let mut second = cache(blue);
    let frame = first
        .settled_scene_with_optional_database(None, &project, viewport())
        .unwrap();
    let first_keys = frame.pictures.unwrap().clone();
    let expected_red = [210, 30, 50, 255].repeat((SIDE * SIDE) as usize);
    assert_eq!(picture_pixels(frame.list, &first_keys), expected_red);

    let frame = second
        .settled_scene_with_optional_database(None, &project, viewport())
        .unwrap();
    let second_keys = frame.pictures.unwrap();
    assert_ne!(first_keys.scene, second_keys.scene);
    assert_eq!(image_count(&frame.list.root), 1);
    let expected_blue = [20, 70, 220, 255].repeat((SIDE * SIDE) as usize);
    assert_eq!(
        render_rgba(frame.list, SIDE, SIDE, Some(Color::WHITE)).unwrap(),
        expected_blue,
        "the second document has its own correct IR"
    );
    assert_eq!(
        picture_pixels(frame.list, second_keys),
        expected_blue,
        "same-thread native picture caching must not bleed between documents"
    );
}

#[test]
fn same_immutable_pixels_keep_destination_and_dimensions_in_native_picture_identity() {
    let project = project();
    // Two opaque source pixels: changing only their dimensions turns a
    // horizontal red/blue image into a vertical one without changing storage.
    let pixels = ImagePixels::with_terrain_owner(
        vec![255, 0, 0, 255, 0, 0, 255, 255],
        Arc::new(()),
        TerrainQuality::Final,
    );
    let pixel_at = |bytes: &[u8], x: usize, y: usize| -> [u8; 4] {
        let offset = (y * SIDE as usize + x) * 4;
        bytes[offset..offset + 4].try_into().unwrap()
    };
    let cases = [
        ([2, 1], [0., 0., 8., 8.]),
        ([2, 1], [2., 2., 4., 4.]),
        ([1, 2], [0., 0., 8., 8.]),
    ];
    // Keep all caches alive, and record on this same test thread so their
    // pictures compete in precisely the same native layer-picture cache.
    let mut caches: Vec<_> = cases
        .iter()
        .map(|&(dimensions, destination)| {
            let source = Arc::new(SyntheticTerrain {
                version: AtomicU64::new(7),
                state: AtomicU8::new(READY),
                pixels: pixels.clone(),
                dimensions,
                destination: Some(destination),
            });
            assert_eq!(source.pixels.as_ptr(), pixels.as_ptr());
            cache(source)
        })
        .collect();
    let mut previous = Vec::new();
    for (case, cache) in caches.iter_mut().enumerate() {
        let frame = cache
            .settled_scene_with_optional_database(None, &project, viewport())
            .unwrap();
        assert_eq!(image_count(&frame.list.root), 1);
        let direct = render_rgba(frame.list, SIDE, SIDE, Some(Color::WHITE)).unwrap();
        match case {
            0 => {
                assert_eq!(pixel_at(&direct, 0, 0), [255, 0, 0, 255]);
                assert_eq!(pixel_at(&direct, 7, 0), [0, 0, 255, 255]);
            }
            1 => {
                assert_eq!(pixel_at(&direct, 0, 0), [255; 4]);
                assert_eq!(pixel_at(&direct, 7, 7), [255; 4]);
                assert_eq!(pixel_at(&direct, 2, 2), [255, 0, 0, 255]);
                assert_eq!(pixel_at(&direct, 5, 5), [0, 0, 255, 255]);
            }
            2 => {
                assert_eq!(pixel_at(&direct, 7, 0), [255, 0, 0, 255]);
                assert_eq!(pixel_at(&direct, 0, 7), [0, 0, 255, 255]);
            }
            _ => unreachable!(),
        }
        assert!(previous.iter().all(|prior| prior != &direct));
        assert_eq!(
            picture_pixels(frame.list, frame.pictures.unwrap()),
            direct,
            "case {case}: identical storage must use the current destination and dimensions"
        );
        previous.push(direct);
    }
}
