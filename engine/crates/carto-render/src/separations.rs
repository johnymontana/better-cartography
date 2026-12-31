//! Indicative process/spot preview (#892). A plate is the amount of ink
//! averaged over the trim box. Replay the real clipping, drawing order,
//! glyphs, alpha and masks in a scalar color space for each ink. Keep the
//! original display list untouched for normal viewing and export.

use carto_core::Color;
use carto_core::color::ColorValue;
use carto_core::display_list::{BlendMode, DisplayList, Effect, Group, ImageItem, Item, Paint};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Debug)]
pub struct Plate {
    pub id: String,
    pub name: String,
    pub spot: bool,
    /// Mean ink fraction from zero to one.
    pub coverage: f64,
    color: Color,
    ink: Vec<u8>,
}

pub struct Separations {
    pub plates: Vec<Plate>,
    pub warnings: Vec<String>,
    size: [f32; 2],
    width: u32,
    height: u32,
}

#[derive(Default)]
struct Inventory {
    spots: BTreeMap<String, Color>,
    warnings: BTreeSet<String>,
    image_bytes: usize,
}

impl Inventory {
    fn inspect(&mut self, paint: &Paint) {
        let white = match paint.tagged.as_deref() {
            Some(ColorValue::Cmyk { c, m, y, k, .. }) => c + m + y + k == 0.0,
            Some(ColorValue::Spot {
                name,
                tint,
                alternate,
            }) => {
                let color = Color::from(alternate.as_ref());
                if self
                    .spots
                    .insert(name.clone(), color)
                    .is_some_and(|old| old != color)
                {
                    self.warnings
                        .insert(format!("Spot {name} has conflicting alternate colors."));
                }
                *tint == 0.0
            }
            _ => paint.color == Color::WHITE,
        };
        if paint.overprint && white {
            self.warnings
                .insert("White overprint can disappear on press. Check fills and strokes.".into());
        }
        if let Some(pattern) = &paint.pattern {
            self.image_bytes = self.image_bytes.saturating_add(pattern.image.rgba.len());
        }
    }

    fn visit(&mut self, group: &Group) {
        if group.blend != BlendMode::Normal || !group.effects.is_empty() {
            self.warnings.insert(
                "Separations approximate blend modes and effects. Review the exported plates."
                    .into(),
            );
        }
        for item in &group.items {
            match item {
                Item::Group(g) => self.visit(g),
                Item::Text(t) => self.inspect(&t.paint),
                Item::Path(p) => {
                    if let Some(fill) = &p.fill {
                        self.inspect(fill);
                    }
                    if let Some(stroke) = &p.stroke {
                        self.inspect(&stroke.paint);
                    }
                }
                Item::Image(image) => {
                    self.image_bytes = self.image_bytes.saturating_add(image.rgba.len())
                }
            }
        }
    }
}

// RGB artwork has no declared process numbers. Use an achromatic black
// component for this screen approximation. Tagged artwork retains its inks.
fn process(c: Color, channel: usize) -> u8 {
    let white = c.r.max(c.g).max(c.b);
    match channel {
        3 => 255 - white,
        0..=2 if white > 0 => {
            let component = [c.r, c.g, c.b][channel];
            ((white - component) as f32 * 255.0 / white as f32).round() as u8
        }
        _ => 0,
    }
}

fn scalar(ink: u8, alpha: u8) -> Color {
    Color::rgba(ink, ink, ink, alpha)
}

struct Channel<'a> {
    index: usize,
    name: &'a str,
    overprint: bool,
}

impl Channel<'_> {
    fn rgb(&self, c: Color) -> Color {
        scalar(process(c, self.index), c.a)
    }

    fn pixels(&self, src: &[u8]) -> Vec<u8> {
        let mut data = src.to_vec();
        for p in data.chunks_exact_mut(4) {
            let value = process(Color::rgb(p[0], p[1], p[2]), self.index);
            p[..3].fill(value);
        }
        data
    }

    fn paint(&self, p: &mut Paint, isolated: bool) {
        let overprint = self.overprint && p.overprint && !isolated;
        let (value, skip) = match p.tagged.take().as_deref() {
            Some(ColorValue::Cmyk { c, m, y, k, .. }) => {
                let v = [*c, *m, *y, *k].get(self.index).copied().unwrap_or(0.0);
                (v, overprint && v == 0.0)
            }
            Some(ColorValue::Spot { name, tint, .. }) => {
                let own = self.index >= 4 && name == self.name;
                (if own { *tint } else { 0.0 }, overprint && !own)
            }
            _ => {
                p.color = self.rgb(p.color);
                if let Some(g) = &mut p.gradient {
                    for stop in &mut g.stops {
                        stop.color = self.rgb(stop.color);
                    }
                }
                if let Some(pattern) = &mut p.pattern {
                    let bytes = self.pixels(pattern.image.rgba.as_slice());
                    Arc::make_mut(&mut pattern.image).rgba = Arc::new(bytes);
                }
                return;
            }
        };
        // In PDF nonzero overprint mode a zero process component leaves
        // the ink underneath. An ordinary zero is an opaque knockout.
        p.color = scalar(
            (value * 2.55).round() as u8,
            if skip { 0 } else { p.color.a },
        );
    }

    fn map(&self, group: &mut Group, isolated: bool) {
        let isolated = isolated || group.blend != BlendMode::Normal;
        for effect in &mut group.effects {
            match effect {
                Effect::DropShadow { color, .. } | Effect::EdgeLight { color, .. } => {
                    *color = self.rgb(*color)
                }
                Effect::Blur { .. } => {}
            }
        }
        // A mask's luminosity comes from the original mask, not its
        // separation. Only its painted content changes here.
        for item in &mut group.items {
            match item {
                Item::Group(g) => self.map(g, isolated),
                Item::Text(t) => {
                    self.paint(&mut t.paint, isolated);
                    if let Some(halo) = &mut t.halo {
                        halo.color = self.rgb(halo.color);
                    }
                }
                Item::Path(path) => {
                    if let Some(fill) = &mut path.fill {
                        self.paint(fill, isolated);
                    }
                    if let Some(stroke) = &mut path.stroke {
                        self.paint(&mut stroke.paint, isolated);
                    }
                }
                Item::Image(image) => image.rgba = self.pixels(image.rgba.as_ref()).into(),
            }
        }
    }
}

/// A bounded window in trim coordinates, independent of whole-page ink statistics.
#[derive(Clone, Copy)]
pub struct Region {
    pub origin: [f64; 2],
    pub pixels: [u32; 2],
    pub scale: f64,
}

pub fn proof_region(
    dl: &DisplayList,
    size: [f64; 2],
    overprint: bool,
    hidden: &[String],
    region: Region,
    control: &carto_terrain::TerrainReadControl,
) -> Result<DisplayList, String> {
    let Region {
        origin,
        pixels,
        scale,
    } = region;
    if !scale.is_finite()
        || !(0.001..=128.).contains(&scale)
        || (0..2).any(|i| {
            !origin[i].is_finite()
                || origin[i] < 0.
                || origin[i] >= size[i]
                || !(1..=4096).contains(&pixels[i])
                || f64::from(pixels[i]) > ((size[i] - origin[i]) * scale).ceil() + 1.
        })
    {
        return Err("Choose a smaller proof area inside the page.".into());
    }
    let check = || control.check_cancelled().map_err(|e| e.to_string());
    check()?;
    let plates = separate_at(dl, size, overprint, region, check)?;
    check()?;
    let mut display = plates.preview(hidden);
    if let Item::Image(image) = &mut display.root.items[0] {
        image.dest = [
            origin[0] as f32,
            origin[1] as f32,
            (f64::from(pixels[0]) / scale) as f32,
            (f64::from(pixels[1]) / scale) as f32,
        ];
    }
    check()?;
    Ok(display)
}

pub fn separate(dl: &DisplayList, size: [f64; 2], overprint: bool) -> Result<Separations, String> {
    let scale = (1440.0 / size[0].max(size[1])).min(1.0);
    let pixels = size.map(|v| (v * scale).ceil().max(1.) as u32);
    separate_at(
        dl,
        size,
        overprint,
        Region {
            origin: [0.; 2],
            scale,
            pixels,
        },
        || Ok(()),
    )
}

fn separate_at(
    dl: &DisplayList,
    size: [f64; 2],
    overprint: bool,
    region: Region,
    check: impl Fn() -> Result<(), String>,
) -> Result<Separations, String> {
    if !size.iter().all(|v| v.is_finite() && *v > 0.) {
        return Err("Invalid page dimensions.".into());
    }
    if let Some(why) = crate::pdf::spot_refusal(dl) {
        return Err(why.message());
    }
    let mut inventory = Inventory::default();
    inventory.visit(&dl.root);
    let Region {
        pixels: [width, height],
        scale,
        origin,
    } = region;
    let n = 4 + inventory.spots.len();
    if n > 32
        || n * width as usize * height as usize > 32 * 1024 * 1024
        || inventory.image_bytes > 64 * 1024 * 1024
    {
        return Err("This page exceeds the separations preview budget. Use fewer spot inks or smaller images.".into());
    }
    inventory
        .warnings
        .extend(crate::pdf::overprint_warnings(dl));
    let process = [
        ("Cyan", Color::rgb(0, 255, 255)),
        ("Magenta", Color::rgb(255, 0, 255)),
        ("Yellow", Color::rgb(255, 255, 0)),
        ("Black", Color::BLACK),
    ];
    let inks = process
        .into_iter()
        .map(|(name, c)| (name.to_owned(), c))
        .chain(inventory.spots);
    let mut plates = Vec::with_capacity(n);
    for (index, (name, color)) in inks.enumerate() {
        check()?;
        let mut group = dl.root.clone();
        Channel {
            index,
            name: &name,
            overprint,
        }
        .map(&mut group, false);
        check()?;
        let [tx, ty] = origin.map(|v| (-v * scale) as f32);
        let scale = scale as f32;
        let scaled = DisplayList {
            root: Group {
                transform: [scale, 0., 0., scale, tx, ty],
                items: vec![Item::Group(group)],
                ..Group::default()
            },
            ..DisplayList::default()
        };
        let bytes = crate::render_rgba(&scaled, width, height, Some(Color::BLACK))
            .map_err(|e| e.to_string())?;
        let ink: Vec<_> = bytes.chunks_exact(4).map(|px| px[0]).collect();
        let coverage =
            ink.iter().map(|v| u64::from(*v)).sum::<u64>() as f64 / (255. * ink.len() as f64);
        let spot = index >= 4;
        let id = format!("{}:{name}", if spot { "spot" } else { "process" });
        plates.push(Plate {
            id,
            name,
            spot,
            coverage,
            color,
            ink,
        });
    }
    Ok(Separations {
        plates,
        warnings: inventory.warnings.into_iter().collect(),
        size: size.map(|v| v as f32),
        width,
        height,
    })
}

impl Separations {
    /// Subtractive screen mix. Hiding a plate suppresses ink, without
    /// revealing artwork which was knocked out underneath it.
    pub fn preview(&self, hidden: &[String]) -> DisplayList {
        let mut rgba = vec![255u8; self.width as usize * self.height as usize * 4];
        for plate in &self.plates {
            if hidden.contains(&plate.id) {
                continue;
            }
            let c = plate.color;
            for (px, ink) in rgba.chunks_exact_mut(4).zip(&plate.ink) {
                for (v, solid) in px.iter_mut().zip([c.r, c.g, c.b]) {
                    let transmission = 65025 - u32::from(*ink) * u32::from(255 - solid);
                    *v = ((u32::from(*v) * transmission + 32512) / 65025) as u8;
                }
            }
        }
        let image = ImageItem {
            width: self.width,
            height: self.height,
            rgba: rgba.into(),
            dest: [0., 0., self.size[0], self.size[1]],
        };
        DisplayList {
            root: Group {
                items: vec![Item::Image(image)],
                ..Group::default()
            },
            ..DisplayList::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::display_list::{Path, PathItem};

    fn fill(value: ColorValue, overprint: bool) -> Item {
        Item::Path(PathItem {
            path: Path::polygon(&[[0., 0.], [10., 0.], [10., 10.], [0., 10.]]),
            fill: Some(Paint {
                overprint,
                ..Paint::tagged(Color::from(&value), &value)
            }),
            stroke: None,
            feature: None,
        })
    }

    #[test]
    fn overprint_preserves_zero_channels_and_hiding_black_restores_the_ink_below() {
        let mut dl = DisplayList::default();
        dl.root.items = vec![
            fill(ColorValue::cmyk(100., 0., 0., 0.), false),
            fill(ColorValue::cmyk(0., 0., 0., 100.), true),
        ];
        let original = dl.clone();
        let knock = separate(&dl, [10., 10.], false).unwrap();
        assert_eq!(knock.plates[0].coverage, 0.);
        let printed = separate(&dl, [10., 10.], true).unwrap();
        assert_eq!(printed.plates[0].coverage, 1.);
        assert_eq!(printed.plates[3].coverage, 1.);
        let preview = printed.preview(&["process:Black".into()]);
        let Item::Image(ref img) = preview.root.items[0] else {
            panic!()
        };
        assert_eq!(&img.rgba.as_ref()[0..4], &[0, 255, 255, 255]);
        assert_eq!(dl, original);
    }

    #[test]
    fn proof_region_uses_output_pixels_and_the_original_ink_channels() {
        let mut dl = DisplayList::default();
        dl.root.items = vec![fill(ColorValue::cmyk(100., 0., 0., 0.), false)];
        let selection = Region {
            origin: [8., 2.],
            pixels: [64, 32],
            scale: 8.,
        };
        let control = carto_terrain::TerrainReadControl::new(128 << 20).unwrap();
        let crop = proof_region(&dl, [20., 20.], true, &[], selection, &control).unwrap();
        let Item::Image(img) = &crop.root.items[0] else {
            panic!()
        };
        assert_eq!([img.width, img.height], [64, 32]);
        assert_eq!(img.dest, [8., 2., 8., 4.]);
        for row in img.rgba.as_ref().chunks_exact(64 * 4) {
            assert_eq!(&row[..16 * 4], &[0, 255, 255, 255].repeat(16));
            assert_eq!(&row[16 * 4..], &[255; 48 * 4]);
        }
        for bad in [
            Region {
                origin: [-1., 0.],
                ..selection
            },
            Region {
                scale: f64::NAN,
                ..selection
            },
            Region {
                pixels: [u32::MAX, 2],
                ..selection
            },
        ] {
            assert!(proof_region(&dl, [20., 20.], false, &[], bad, &control).is_err());
        }
        control.cancel();
        assert!(proof_region(&dl, [20., 20.], false, &[], selection, &control).is_err());
    }

    #[test]
    fn spot_tint_has_a_distinct_plate_and_white_overprint_warns() {
        let mut dl = DisplayList::default();
        dl.root.items = vec![
            fill(
                ColorValue::spot("Reflex Blue", 40., ColorValue::rgb(Color::rgb(0, 20, 137))),
                false,
            ),
            fill(ColorValue::cmyk(0., 0., 0., 0.), true),
        ];
        let proof = separate(&dl, [10., 10.], true).unwrap();
        assert_eq!(proof.plates[4].name, "Reflex Blue");
        assert!((proof.plates[4].coverage - 0.4).abs() < 0.001);
        assert!(proof.plates[0..4].iter().all(|p| p.coverage == 0.));
        assert!(proof.warnings.iter().any(|w| w.contains("White overprint")));
    }
}
