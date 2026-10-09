//! Canvas scenes as Skia pictures, recorded once and replayed each frame
//! (PLAN §4.7: "recorded as a Skia picture for caching").
//!
//! Drawing a display list converts every path to Skia's and shapes every
//! label on every frame, and Ganesh keeps its GPU tessellation of a path only
//! for a path it has seen before. A picture holds the converted paths and
//! shaped text, so replaying it costs neither, and Ganesh finds the same
//! paths again on the next frame: on Natural Earth 1:10 m at 2560 × 1600 px
//! a pan frame went from ~250 ms to ~11 ms until the GPU is done, ~7 ms of
//! it in the engine call (with the 4× MSAA of `crate::metal`, which lets
//! Ganesh tessellate on the GPU).
//!
//! A scene is recorded under its [`PictureKeys`]: the scene's own number, and
//! for each layer the render thread built on its own (`scene::Fragment`) the
//! hash of what it was built from. Each such layer is recorded as a picture
//! of its own, which the scene's picture draws, so a scene that only one
//! layer changed in (a style edit, an undo) records that layer and reuses the
//! others' pictures. The pictures are drawn under the frame's transform; the
//! display list stays what the backends consume (ADR 0002), pictures are only
//! the Skia backends' cache of it.
//!
//! Pictures are not `Send`, so the cache is per thread: the app draws every
//! canvas on the main thread. It keeps the pictures of the last few scenes
//! within a memory budget.

use std::cell::RefCell;
use std::collections::HashMap;

use carto_core::display_list::{DisplayList, Group};
use skia_safe::{Picture, PictureRecorder, Rect};

use crate::raster::{self, Markers};

/// What a backend caches a scene's pictures under; see the [module
/// docs](self) and [`crate::cache::Frame::pictures`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PictureKeys {
    /// The scene's number, unique in the process.
    pub scene: u64,
    /// The id of each layer group built on its own, with the hash of what
    /// it was built from (the layer's source and style, the viewport, the
    /// data version, which no two scene caches share): a group under the
    /// same id and hash draws the same.
    pub layers: HashMap<String, u64>,
}

/// Scenes whose pictures are kept, at most.
const MAX_SCENES: usize = 4;
/// Bytes of pictures kept, at most (Skia's estimate).
const MAX_BYTES: usize = 512 << 20;

/// Everything outside the scene's own viewport is recorded too (the layers
/// read one view size around it), and drawn under a transform during a
/// gesture.
fn record_bounds() -> Rect {
    Rect::new(-1e7, -1e7, 1e7, 1e7)
}

struct Cached {
    picture: Picture,
    /// [`Pictures::uses`] when it was last drawn.
    used: u64,
}

#[derive(Default)]
struct Pictures {
    scenes: HashMap<u64, Cached>,
    layers: HashMap<(String, u64), Cached>,
    uses: u64,
    /// Pictures recorded so far, for tests.
    recorded: u64,
}

thread_local! {
    static PICTURES: RefCell<Pictures> = RefCell::default();
}

/// The picture of `dl`, recorded on first use under `keys` (with its layers'
/// pictures, reused where they are cached) and kept for the next frames.
pub(crate) fn scene_picture(dl: &DisplayList, keys: &PictureKeys) -> Option<Picture> {
    PICTURES.with(|p| p.borrow_mut().scene(dl, keys))
}

/// Pictures recorded on this thread so far, scenes and layers; for tests.
pub fn pictures_recorded() -> u64 {
    PICTURES.with(|p| p.borrow().recorded)
}

impl Pictures {
    fn scene(&mut self, dl: &DisplayList, keys: &PictureKeys) -> Option<Picture> {
        self.uses += 1;
        let uses = self.uses;
        if let Some(cached) = self.scenes.get_mut(&keys.scene) {
            cached.used = uses;
            return Some(cached.picture.clone());
        }
        let layers = &mut self.layers;
        let recorded = &mut self.recorded;
        let mut leaf = |g: &Group| -> Option<Picture> {
            let id = g.id.as_ref()?;
            let hash = *keys.layers.get(id)?;
            let key = (id.clone(), hash);
            if let Some(cached) = layers.get_mut(&key) {
                cached.used = uses;
                return Some(cached.picture.clone());
            }
            let picture = record(|canvas| raster::draw_items(canvas, &g.items, Markers::Batched))?;
            *recorded += 1;
            layers.insert(
                key,
                Cached {
                    picture: picture.clone(),
                    used: uses,
                },
            );
            Some(picture)
        };
        let picture = record(|canvas| {
            raster::draw_group_with(canvas, &dl.root, Markers::Batched, &mut leaf)
        })?;
        self.recorded += 1;
        self.scenes.insert(
            keys.scene,
            Cached {
                picture: picture.clone(),
                used: uses,
            },
        );
        self.evict();
        Some(picture)
    }

    /// Keep the [`MAX_SCENES`] scenes drawn last, and the layer pictures
    /// drawn since the oldest of them, within [`MAX_BYTES`].
    fn evict(&mut self) {
        if self.scenes.len() > MAX_SCENES {
            let mut used: Vec<u64> = self.scenes.values().map(|c| c.used).collect();
            used.sort_unstable();
            let oldest_kept = used[used.len() - MAX_SCENES];
            self.scenes.retain(|_, c| c.used >= oldest_kept);
            self.layers.retain(|_, c| c.used >= oldest_kept);
        }
        let bytes = |c: &Cached| c.picture.approximate_bytes_used();
        let mut total: usize = self.scenes.values().map(bytes).sum::<usize>()
            + self.layers.values().map(bytes).sum::<usize>();
        while total > MAX_BYTES {
            // The least recently drawn, layer or scene.
            let layer = self
                .layers
                .iter()
                .min_by_key(|(_, c)| c.used)
                .map(|(k, c)| (k.clone(), c.used));
            let scene = self
                .scenes
                .iter()
                .min_by_key(|(_, c)| c.used)
                .map(|(k, c)| (*k, c.used));
            let freed = match (layer, scene) {
                (Some((k, lu)), Some((_, su))) if lu <= su => self.layers.remove(&k),
                (_, Some((k, _))) => self.scenes.remove(&k),
                (Some((k, _)), None) => self.layers.remove(&k),
                (None, None) => None,
            };
            match freed {
                Some(c) => total = total.saturating_sub(bytes(&c)),
                None => break,
            }
        }
    }
}

fn record(draw: impl FnOnce(&skia_safe::Canvas)) -> Option<Picture> {
    let mut recorder = PictureRecorder::new();
    let canvas = recorder.begin_recording(record_bounds(), false);
    draw(canvas);
    recorder.finish_recording_as_picture(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster::render_rgba;
    use carto_core::Color;
    use carto_core::display_list::{Item, Path, PathItem};

    fn square(id: &str, x: f32, color: Color) -> Item {
        let mut g = Group {
            id: Some(id.into()),
            ..Default::default()
        };
        g.push(Item::Path(PathItem {
            path: Path::polygon(&[[x, 8.0], [x + 16.0, 8.0], [x + 16.0, 24.0], [x, 24.0]]),
            fill: Some(color.into()),
            stroke: None,
            feature: None,
        }));
        Item::Group(g)
    }

    fn scene(colors: [Color; 2]) -> DisplayList {
        let mut root = Group::default();
        root.push(square("a", 4.0, colors[0]));
        root.push(square("b", 40.0, colors[1]));
        DisplayList {
            root,
            ..Default::default()
        }
    }

    fn rgba_of(picture: &Picture) -> Vec<u8> {
        let mut surface = skia_safe::surfaces::raster_n32_premul((64, 32)).unwrap();
        surface.canvas().clear(skia_safe::Color::WHITE);
        surface.canvas().draw_picture(picture, None, None);
        let info = skia_safe::ImageInfo::new(
            (64, 32),
            skia_safe::ColorType::RGBA8888,
            skia_safe::AlphaType::Unpremul,
            None,
        );
        let mut buf = vec![0u8; 64 * 32 * 4];
        assert!(surface.read_pixels(&info, &mut buf, 64 * 4, (0, 0)));
        buf
    }

    /// A scene's picture draws what the display list draws; a scene where
    /// one layer changed records that layer and the scene, and reuses the
    /// other layer's picture.
    #[test]
    fn scenes_record_once_and_share_unchanged_layers() {
        let red = Color::rgb(255, 0, 0);
        let blue = Color::rgb(0, 0, 255);
        let first = scene([red, blue]);
        let keys = PictureKeys {
            scene: 1,
            layers: HashMap::from([("a".into(), 10), ("b".into(), 20)]),
        };
        let before = pictures_recorded();
        let picture = scene_picture(&first, &keys).unwrap();
        assert_eq!(pictures_recorded() - before, 3, "two layers and the scene");
        assert_eq!(
            rgba_of(&picture),
            render_rgba(&first, 64, 32, Some(Color::WHITE)).unwrap()
        );
        scene_picture(&first, &keys).unwrap();
        assert_eq!(
            pictures_recorded() - before,
            3,
            "drawn again from the cache"
        );

        // Layer b's style changed: its key did, a's did not.
        let second = scene([red, red]);
        let keys = PictureKeys {
            scene: 2,
            layers: HashMap::from([("a".into(), 10), ("b".into(), 21)]),
        };
        let picture = scene_picture(&second, &keys).unwrap();
        assert_eq!(pictures_recorded() - before, 5, "layer b and the scene");
        assert_eq!(
            rgba_of(&picture),
            render_rgba(&second, 64, 32, Some(Color::WHITE)).unwrap()
        );
    }

    /// Runs of markers alike are drawn as a sprite atlas, in order: the
    /// picture matches the markers drawn as paths up to anti-aliasing, the
    /// later markers on top, and a marker of another colour breaks the run.
    #[test]
    fn marker_runs_draw_like_their_paths() {
        let red = Color::rgb(229, 57, 53);
        let blue = Color::rgb(0, 0, 255);
        let marker = |x: f32, y: f32, fill: Color| {
            Item::Path(PathItem {
                path: Path::circle(x, y, 3.0),
                fill: Some(fill.into()),
                stroke: Some(carto_core::display_list::Stroke::new(Color::WHITE, 1.0)),
                feature: None,
            })
        };
        let mut root = Group::default();
        // Overlapping rows of 20, so each marker covers part of the one
        // before it, and a blue one in the middle of the second row.
        for i in 0..20 {
            root.push(marker(4.0 + i as f32 * 2.8, 8.0, red));
        }
        for i in 0..20 {
            let fill = if i == 10 { blue } else { red };
            root.push(marker(4.0 + i as f32 * 2.8, 22.0, fill));
        }
        let dl = DisplayList {
            root,
            ..Default::default()
        };
        let keys = PictureKeys {
            scene: 1_000_001,
            layers: HashMap::new(),
        };
        let picture = scene_picture(&dl, &keys).unwrap();
        // At two pixels per point, as the canvas draws.
        let rgba_2x = |draw: &dyn Fn(&skia_safe::Canvas)| {
            let mut surface = skia_safe::surfaces::raster_n32_premul((128, 64)).unwrap();
            surface.canvas().clear(skia_safe::Color::WHITE);
            surface.canvas().scale((2.0, 2.0));
            draw(surface.canvas());
            let info = skia_safe::ImageInfo::new(
                (128, 64),
                skia_safe::ColorType::RGBA8888,
                skia_safe::AlphaType::Unpremul,
                None,
            );
            let mut buf = vec![0u8; 128 * 64 * 4];
            assert!(surface.read_pixels(&info, &mut buf, 128 * 4, (0, 0)));
            buf
        };
        let sprites = rgba_2x(&|c| {
            c.draw_picture(&picture, None, None);
        });
        let paths = rgba_2x(&|c| raster::draw(c, &dl, Some(Color::WHITE)));
        let differing = sprites
            .chunks_exact(4)
            .zip(paths.chunks_exact(4))
            .filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 48))
            .count();
        assert!(
            differing <= 128 * 64 / 50,
            "{differing} of {} pixels differ",
            128 * 64
        );
        // The blue marker (at 32 pt) lies over its predecessor and under its
        // successor, which covers its right side.
        let at = |buf: &[u8], x: usize, y: usize| {
            let i = (y * 128 + x) * 4;
            [buf[i], buf[i + 1], buf[i + 2]]
        };
        for buf in [&sprites, &paths] {
            assert_eq!(at(buf, 61, 44), [0, 0, 255]);
            assert_eq!(at(buf, 66, 44), [229, 57, 53]);
            assert_eq!(at(buf, 5, 16), [229, 57, 53]);
        }
    }
}
