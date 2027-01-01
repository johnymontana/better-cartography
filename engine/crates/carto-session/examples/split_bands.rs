//! S2, view sheets only. From engine/: cargo run -p carto-session --example
//! split_bands -- /path/to/Tetons.bcarto /path/to/countries.bcarto /path/to/empty.bcarto
//! Use independent copies of the documents. No edits, saves or publish calls.
//! Each painted leaf is a candidate one-member group, including its labels.
use carto_core::{
    Layer, LayerKind,
    display_list::{BlendMode, DisplayList, Group, Item, Path as Shape, PathItem},
    style::Color,
};
use carto_render::raster::{probe_premul, render_rgba};
use carto_session::{ExportSize, RasterExportOptions, Session, map_export::MapExportControl};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const W: u32 = 800;
const H: u32 = 1000;

fn leaf_names(layers: &[Layer], names: &mut BTreeMap<String, String>) {
    for l in layers {
        if let LayerKind::Group { children } = &l.kind {
            leaf_names(children, names);
        } else {
            names.insert(l.id.to_string(), l.name.clone());
        }
    }
}

fn owner(group: &Group) -> Option<&str> {
    let id = group.id.as_deref()?;
    Some(id.strip_suffix("-labels").unwrap_or(id))
}

// Only non-isolated descendants can sample the backdrop of the entire subtree.
fn reads_backdrop(g: &Group) -> Option<String> {
    let name = g.name.as_deref().unwrap_or("unnamed group");
    if g.knockout {
        return Some(format!("{name} knockout"));
    }
    if g.blend != BlendMode::Normal {
        return Some(format!("{name} {:?}", g.blend));
    }
    if g.isolates() {
        return None;
    }
    g.items.iter().find_map(|item| match item {
        Item::Group(child) => reads_backdrop(child),
        Item::Image(_) | Item::Text(_) | Item::Path(_) => None,
    })
}

struct Slot {
    owner: Option<String>,
    item: Item,
}

#[derive(Default)]
struct Split {
    names: BTreeMap<String, String>,
    painted: BTreeSet<String>,
    blocked: BTreeMap<String, String>,
    order: Vec<Slot>,
}

impl Split {
    fn block_descendants(&mut self, g: &Group, why: &str) {
        if let Some(id) = owner(g).filter(|id| self.names.contains_key(*id)) {
            self.painted.insert(id.to_owned());
            self.blocked.insert(id.to_owned(), why.to_owned());
        }
        for item in &g.items {
            if let Item::Group(child) = item {
                self.block_descendants(child, why);
            }
        }
    }

    fn walk(&mut self, g: &Group) {
        if g.leaf_count() == 0 {
            return;
        }
        if let Some(id) = owner(g).filter(|id| self.names.contains_key(*id)) {
            self.painted.insert(id.to_owned());
            if g.mask.is_some() || g.clip.is_some() || g.contains_knockout() {
                self.blocked
                    .insert(id.to_owned(), "mask, clip or knockout on layer".to_owned());
            }
            self.order.push(Slot {
                owner: Some(id.to_owned()),
                item: Item::Group(g.clone()),
            });
            return;
        }
        // Preserve an unsupported scope intact in the always-on band.
        // No map-frame clips are needed for a view sheet.
        if g.isolates() || g.knockout {
            self.block_descendants(g, &format!("isolated ancestor {:?}", g.name));
            self.order.push(Slot {
                owner: None,
                item: Item::Group(g.clone()),
            });
            return;
        }
        let first = self.order.len();
        for item in &g.items {
            match item {
                Item::Group(child) => self.walk(child),
                Item::Path(_) | Item::Text(_) | Item::Image(_) => {
                    self.order.push(Slot {
                        owner: None,
                        item: item.clone(),
                    });
                }
            }
        }
        if g.is_transformed() {
            for slot in &mut self.order[first..] {
                slot.item = Item::Group(Group {
                    transform: g.transform,
                    items: vec![slot.item.clone()],
                    ..Group::default()
                });
            }
        }
    }

    fn split_bands(&mut self, scene: &DisplayList) -> Vec<(Option<String>, DisplayList)> {
        self.walk(&scene.root);
        let mut above: Option<String> = None;
        for slot in self.order.iter().rev() {
            if let Some(id) = &slot.owner
                && let Some(reason) = &above
            {
                self.blocked
                    .entry(id.clone())
                    .or_insert_with(|| format!("backdrop read above: {reason}"));
            }
            if let Item::Group(g) = &slot.item
                && let Some(reason) = reads_backdrop(g)
            {
                if let Some(id) = &slot.owner {
                    self.blocked.insert(id.clone(), reason.clone());
                }
                above = Some(reason);
            }
        }
        // The base is opaque even when all layers are independently switchable.
        let mut planes = vec![(None, DisplayList::default())];
        let mut admitted = BTreeSet::new();
        for slot in self.order.drain(..) {
            let mut key = slot.owner.filter(|id| !self.blocked.contains_key(id));
            if let Some(id) = &key
                && admitted.insert(id.clone())
                && admitted.len() > 16
            {
                self.blocked.insert(id.clone(), "16-group limit".to_owned());
                key = None;
            }
            if planes.last().unwrap().0 != key {
                planes.push((key, DisplayList::default()));
            }
            planes.last_mut().unwrap().1.root.items.push(slot.item);
        }
        planes
    }
}

// Filter the original, unflattened scene for off-state references, retaining
// the exact positions of the labels placed when all layers were visible.
fn hide(g: &mut Group, hidden: Option<&str>) {
    g.items.retain_mut(|item| {
        if let Item::Group(child) = item {
            if hidden.is_some() && owner(child) == hidden {
                return false;
            }
            hide(child, hidden);
        }
        true
    });
}

fn over(base: &mut [u8], plane: &[u8]) {
    for (dst, src) in base.chunks_exact_mut(4).zip(plane.chunks_exact(4)) {
        let a = u32::from(src[3]);
        for ch in 0..3 {
            let premul = u32::from(src[ch]);
            dst[ch] = (premul + (u32::from(dst[ch]) * (255 - a) + 127) / 255) as u8;
        }
    }
}

fn probe(path: &Path) -> Result<()> {
    let session = Session::open_package(path)?;
    let options = RasterExportOptions {
        size: ExportSize::Pixels {
            width: W,
            height: H,
            dpi: 72.,
        },
        ..Default::default()
    };
    let control = MapExportControl::new()?;
    let prepared = session
        .capture_map_export(options.into(), &control)?
        .prepare()?;
    let mut scene = session.finish_map_export(prepared)?.probe_scene()?;
    let mut names = BTreeMap::new();
    leaf_names(&session.project().layers, &mut names);
    evaluate(&path.display().to_string(), &scene, names.clone())?;

    // Extra control on a copy of the IR, never the project. This exercises
    // both sides of a blend boundary even if the original has none.
    if let Some(Item::Group(relief)) = scene.root.items.first_mut()
        && relief.name.as_deref() == Some("Relief")
        && relief.blend == BlendMode::Normal
    {
        relief.blend = BlendMode::Multiply;
        let mut shape = Shape::new();
        shape.add_ring(&[
            [0., 0.],
            [W as f32, 0.],
            [W as f32, H as f32],
            [0., H as f32],
        ]);
        let mut tint = Group::named("synthetic tint");
        tint.id = Some("s2-tint".into());
        tint.push(Item::Path(PathItem {
            path: shape,
            fill: Some(Color::rgb(247, 232, 198).into()),
            stroke: None,
            feature: None,
        }));
        scene.root.items.insert(0, Item::Group(tint));
        names.insert("s2-tint".into(), "synthetic tint".into());
        evaluate("CONTROL: synthetic tint + Multiply Relief", &scene, names)?;
    }
    Ok(())
}

fn evaluate(label: &str, scene: &DisplayList, names: BTreeMap<String, String>) -> Result<()> {
    let mut split = Split {
        names,
        ..Default::default()
    };
    let planes = split.split_bands(scene);
    println!(
        "{} {W}x{H} layers={} candidates={} refused={} planes={} warnings={:?}",
        label,
        split.names.len(),
        split.painted.len(),
        split.blocked.len(),
        planes.len(),
        scene.warnings
    );
    for (id, reason) in &split.blocked {
        println!("  refused {:?}: {reason}", split.names[id]);
    }
    let mut pixels = Vec::new();
    let mut recovery_diff = 0usize;
    for (i, (key, dl)) in planes.iter().enumerate() {
        let data = if i == 0 {
            render_rgba(dl, W, H, Some(Color::WHITE))?
        } else {
            let native = probe_premul(dl, W, H)?;
            // Quantify whether a straight RGBA readback followed by rounding
            // back to premultiplied bytes would have changed this experiment.
            let straight = render_rgba(dl, W, H, None)?;
            for (rgba, expected) in straight.chunks_exact(4).zip(native.chunks_exact(4)) {
                let a = u32::from(rgba[3]);
                for channel in 0..3 {
                    let recovered = (u32::from(rgba[channel]) * a + 127) / 255;
                    recovery_diff += usize::from(recovered != u32::from(expected[channel]));
                }
            }
            native
        };
        pixels.push((key.as_deref(), data));
    }
    println!("  native vs recovered premul: {recovery_diff} differing channels");
    let accepted = split
        .painted
        .iter()
        .filter(|id| !split.blocked.contains_key(*id));
    for hidden in std::iter::once(None).chain(accepted.map(|s| Some(s.as_str()))) {
        let mut direct = scene.clone();
        hide(&mut direct.root, hidden);
        let reference = render_rgba(&direct, W, H, Some(Color::WHITE))?;
        let mut actual = pixels[0].1.clone();
        for (id, src) in &pixels[1..] {
            if hidden.is_none() || *id != hidden {
                over(&mut actual, src);
            }
        }
        let mut histogram = [0usize; 256];
        for (a, b) in actual.iter().zip(reference) {
            histogram[usize::from(a.abs_diff(b))] += 1;
        }
        let max = histogram.iter().rposition(|n| *n != 0).unwrap();
        println!(
            "  {} max={} changed_channels={} over_2={}",
            hidden.map_or_else(
                || "all on".to_owned(),
                |id| format!("hide {:?}", split.names[id])
            ),
            max,
            actual.len() - histogram[0],
            histogram[3..].iter().sum::<usize>()
        );
    }
    Ok(())
}

fn main() -> Result<()> {
    let paths = std::env::args_os().skip(1);
    if paths.len() == 0 {
        return Err("supply one or more .bcarto package paths".into());
    }
    for path in paths {
        probe(Path::new(&path))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::display_list::TextItem;

    fn mark(id: &str) -> Group {
        let mut g = Group::named(id);
        g.id = Some(id.into());
        g.push(Item::Text(TextItem::new("A", [2., 8.], 8., Color::BLACK)));
        g
    }

    fn split(groups: Vec<Group>) -> (Split, Vec<Option<String>>) {
        let mut dl = DisplayList::default();
        dl.root.items = groups.into_iter().map(Item::Group).collect();
        let mut s = Split::default();
        for id in ["a", "b", "c"] {
            s.names.insert(id.into(), id.into());
        }
        let order = s.split_bands(&dl).into_iter().map(|(id, _)| id).collect();
        (s, order)
    }

    #[test]
    fn a_backdrop_read_blocks_earlier_layers_and_their_later_labels() {
        let mut b = mark("b");
        b.blend = BlendMode::Multiply;
        let (s, order) = split(vec![
            mark("a"),
            b,
            mark("c"),
            mark("a-labels"),
            mark("c-labels"),
        ]);
        assert_eq!(s.blocked.len(), 2);
        assert_eq!(order, [None, Some("c".into()), None, Some("c".into())]);
    }

    #[test]
    fn a_knockout_label_also_blocks_its_geometry() {
        let mut g = mark("a-labels");
        g.knockout = true;
        let (s, order) = split(vec![mark("a"), g]);
        assert!(s.blocked.contains_key("a"));
        assert_eq!(order, [None]);
    }

    #[test]
    fn an_isolated_ancestor_cannot_split_but_contains_descendant_blends() {
        let mut b = mark("b");
        b.blend = BlendMode::Multiply;
        let mut folder = Group::named("folder");
        folder.opacity = 0.5;
        folder.push(Item::Group(b));
        let (s, order) = split(vec![mark("a"), folder]);
        assert!(s.blocked.contains_key("b"));
        assert_eq!(order, [None, Some("a".into()), None]);
    }
}
