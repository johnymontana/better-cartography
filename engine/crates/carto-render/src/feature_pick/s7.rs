//! S7 reference comparison. Only the two view-sheet fixtures are in scope.
//! The ID plane has one opaque RGB token per feature, 0 = empty. Tokens
//! index the original FeatureRefs, including row 0. No ids leave the test.
use super::{feature_at, visible_ink};
use crate::raster::{sk_matrix, sk_path, stroke_shape_paint};
use carto_core::display_list::{DisplayList, FeatureRef, Group, Item};
use carto_core::{LayerId, Project};
use skia_safe::{Canvas, Color, Matrix, Paint, Path, PathOp, Pixmap, Rect, surfaces};
use std::collections::HashMap;

const DENSITY: i32 = 12;
// An iPhone at native detail displays 3 native pixels per screen point.
// A 22-screen-point probe spans 66 pixels radially (5.5 sheet points).
const TAP: f64 = 22. * 3. / DENSITY as f64;

fn layers(group: &Group, ids: &mut Vec<LayerId>) {
    for item in &group.items {
        match item {
            Item::Group(child) => layers(child, ids),
            Item::Path(path) => {
                if let Some(f) = path.feature
                    && !ids.contains(&f.layer)
                {
                    ids.push(f.layer);
                }
            }
            _ => {}
        }
    }
}

#[derive(Default)]
struct Palette {
    tokens: HashMap<FeatureRef, u32>,
    rows: Vec<FeatureRef>,
}

impl Palette {
    fn color(&mut self, f: FeatureRef) -> Color {
        let token = *self.tokens.entry(f).or_insert_with(|| {
            self.rows.push(f);
            self.rows.len() as u32
        });
        assert!(token <= 0xffffff);
        Color::from(0xff000000 | token)
    }
    fn at(&self, pix: &Pixmap, x: i32, y: i32) -> Option<FeatureRef> {
        if !(0..pix.width()).contains(&x) || !(0..pix.height()).contains(&y) {
            return None;
        }
        let c = pix.get_color((x, y));
        if c.a() == 0 {
            return None;
        }
        assert_eq!(c.a(), 255, "antialiasing in an ID plane");
        let token = u32::from_be_bytes([0, c.r(), c.g(), c.b()]);
        Some(self.rows[(token - 1) as usize])
    }
}

// Same clips, transforms, dashes, joins and caps as the production picker.
// Rasterize fill and stroke independently, without PathOps hit testing.
fn paint_ids(group: &Group, layer: LayerId, canvas: &Canvas, palette: &mut Palette) {
    if group.opacity <= 0.0 {
        return;
    }
    canvas.save();
    canvas.concat(&sk_matrix(&group.transform));
    if let Some(clip) = &group.clip {
        canvas.clip_path(&sk_path(clip), None, false);
    }
    for item in &group.items {
        match item {
            Item::Group(child) => paint_ids(child, layer, canvas, palette),
            Item::Path(mark) => {
                let Some(f) = mark.feature.filter(|f| f.layer == layer) else {
                    continue;
                };
                let path = sk_path(&mark.path);
                let color = palette.color(f);
                if mark.fill.as_ref().is_some_and(visible_ink) {
                    let mut fill = Paint::default();
                    fill.set_color(color).set_anti_alias(false);
                    canvas.draw_path(&path, &fill);
                }
                if let Some(s) = mark
                    .stroke
                    .as_ref()
                    .filter(|s| s.is_drawn() && visible_ink(&s.paint))
                {
                    let mut stroke = stroke_shape_paint(s);
                    stroke.set_color(color).set_anti_alias(false);
                    canvas.draw_path(&path, &stroke);
                }
            }
            _ => {}
        }
    }
    canvas.restore();
}

// The label index uses the union of tight outline boxes after clipping,
// rather than nominal ascent, descent, or symbol bounds.
fn label_boxes(
    group: &Group,
    parent: &Matrix,
    viewport: &Path,
    boxes: &mut Vec<(FeatureRef, Rect)>,
) {
    if group.opacity <= 0. {
        return;
    }
    let matrix = Matrix::concat(parent, &sk_matrix(&group.transform));
    let region;
    let clip = if let Some(mask) = &group.clip {
        region = viewport
            .op(&sk_path(mask).with_transform(&matrix), PathOp::Intersect)
            .expect("group clip");
        &region
    } else {
        viewport
    };
    for item in &group.items {
        match item {
            Item::Group(child) => label_boxes(child, &matrix, clip, boxes),
            Item::Text(t) => {
                let Some(f) = t.feature else { continue };
                if !visible_ink(&t.paint) {
                    continue;
                }
                let mut ink = Rect::default();
                for glyph in crate::text::glyph_paths(t) {
                    let part = glyph
                        .with_transform(&matrix)
                        .op(clip, PathOp::Intersect)
                        .expect("glyph clip");
                    if !part.is_empty() {
                        ink.join(part.compute_tight_bounds());
                    }
                }
                if !ink.is_empty() {
                    boxes.push((f, ink));
                }
            }
            _ => {}
        }
    }
}

struct Probe {
    point: [f64; 2],
    direct: Option<FeatureRef>,
    radius: Option<FeatureRef>,
}

fn samples(
    list: &DisplayList,
    layer: LayerId,
    pix: &Pixmap,
    palette: &Palette,
    scale: i32,
) -> Vec<Probe> {
    let mut points = Vec::new();
    // Fixed 16 by 16 stratified sample of the entire view.
    for y in 0..16 {
        for x in 0..16 {
            points.push([
                (x as f64 + 0.47) * pix.width() as f64 / 16. / scale as f64,
                (y as f64 + 0.53) * pix.height() as f64 / 16. / scale as f64,
            ]);
        }
    }
    // Oversample visible ink so that narrow river and town symbols have
    // weight. Select once from the divisor-2 grid. Reuse the exact same
    // sheet points with all three divisors. Report the two strata apart.
    let mut seed = 1546_u64;
    let mut next = |limit: i32| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        ((seed >> 32) % limit as u64) as i32
    };
    for _ in 0..500_000 {
        let x = next(pix.width());
        let y = next(pix.height());
        if palette.at(pix, x, y).is_some() {
            // Jitter within each chosen cell. Testing only its center would
            // favor the middle divisor over both alternatives.
            let p = [
                (x as f64 + (next(65536) as f64 + 0.5) / 65536.) / scale as f64,
                (y as f64 + (next(65536) as f64 + 0.5) / 65536.) / scale as f64,
            ];
            if !points[256..].contains(&p) {
                points.push(p);
            }
        }
        if points.len() == 384 {
            break;
        }
    }
    points
        .into_iter()
        .map(|point| Probe {
            point,
            direct: feature_at(list, None, Some(layer), point, 0.0),
            radius: feature_at(list, None, Some(layer), point, TAP),
        })
        .collect()
}

#[derive(Default)]
struct Score {
    n: usize,
    direct_hits: usize,
    direct_match: usize,
    neighbor: usize,
    touch_hits: usize,
    touch_match: usize,
    same_presence: usize,
}

impl Score {
    fn sample(&mut self, p: &Probe, pix: &Pixmap, palette: &Palette, scale: i32) {
        let [x, y] = p.point.map(|c| c * scale as f64);
        let (cx, cy) = (x.floor() as i32, y.floor() as i32);
        let hit = palette.at(pix, cx, cy);
        self.n += 1;
        self.direct_hits += usize::from(p.direct.is_some());
        self.direct_match += usize::from(hit == p.direct);
        let near = (cy - 1..=cy + 1).any(|j| {
            (cx - 1..=cx + 1).any(|i| {
                (0..pix.width()).contains(&i)
                    && (0..pix.height()).contains(&j)
                    && palette.at(pix, i, j) == p.direct
            })
        });
        self.neighbor += usize::from(near);
        // Feature_at returns the topmost mark within a radius. The Reader
        // specifies nearest ink per layer. Keep those metrics separate.
        let max = TAP * scale as f64;
        let span = max.ceil() as i32;
        let mut best = max * max;
        let mut nearest = None;
        for j in cy - span..=cy + span {
            let dy = j as f64 + 0.5 - y;
            for i in cx - span..=cx + span {
                let dx = i as f64 + 0.5 - x;
                let dist = dx * dx + dy * dy;
                if dist <= best
                    && let Some(f) = palette.at(pix, i, j)
                {
                    best = dist;
                    nearest = Some(f);
                }
            }
        }
        self.touch_hits += usize::from(p.radius.is_some());
        self.touch_match += usize::from(nearest == p.radius);
        self.same_presence += usize::from(nearest.is_some() == p.radius.is_some());
    }
    fn report(&self, title: &str, divisor: i32, stratum: &str) {
        println!(
            "S7 {title} d={divisor} {stratum} n={} path_hits={} exact={} within_1={} radius_hits={} nearest_id={} radius_presence={}",
            self.n,
            self.direct_hits,
            self.direct_match,
            self.neighbor,
            self.touch_hits,
            self.touch_match,
            self.same_presence
        );
    }
}

pub fn measure(name: &str, list: &DisplayList, project: &Project, w: i32, h: i32) {
    let mut ids = Vec::new();
    layers(&list.root, &mut ids);
    assert!(!ids.is_empty(), "no tagged paths");
    let mut boxes = Vec::new();
    let viewport = Path::rect(Rect::from_xywh(0., 0., w as f32, h as f32), None);
    label_boxes(&list.root, &Matrix::default(), &viewport, &mut boxes);
    let mut centers_match = 0;
    let mut geometry_match = 0;
    for &(feature, b) in &boxes {
        let c = b.center();
        let label = boxes.iter().rev().find(|(f, r)| {
            f.layer == feature.layer
                && c.x >= r.left
                && c.x <= r.right
                && c.y >= r.top
                && c.y <= r.bottom
        });
        centers_match += usize::from(label.is_some_and(|(f, _)| *f == feature));
        let path = feature_at(
            list,
            None,
            Some(feature.layer),
            [c.x as f64, c.y as f64],
            0.,
        );
        geometry_match += usize::from(path == Some(feature));
    }
    println!(
        "S7 {name} layers={} label_boxes={} center_label_matches={centers_match} center_path_matches={geometry_match}",
        ids.len(),
        boxes.len()
    );
    let mut scores: [[Score; 2]; 3] = Default::default();
    for layer in ids {
        let mut taps = Vec::new();
        for (i, d) in [2, 1, 4].into_iter().enumerate() {
            let scale = DENSITY / d;
            let mut surface = surfaces::raster_n32_premul((w * scale, h * scale)).unwrap();
            let canvas = surface.canvas();
            canvas.scale((scale as f32, scale as f32));
            let mut palette = Palette::default();
            paint_ids(&list.root, layer, canvas, &mut palette);
            let pixels = surface.peek_pixels().unwrap();
            if i == 0 {
                taps = samples(list, layer, &pixels, &palette, scale);
                println!(
                    "S7 {name} layer={} rows={} probes={}",
                    project.layer(layer).unwrap().name,
                    palette.rows.len(),
                    taps.len()
                );
            }
            for (n, p) in taps.iter().enumerate() {
                scores[i][usize::from(n >= 256)].sample(p, &pixels, &palette, scale);
            }
        }
    }
    for (i, d) in [2, 1, 4].into_iter().enumerate() {
        scores[i][0].report(name, d, "stratified");
        scores[i][1].report(name, d, "ink");
    }
}
