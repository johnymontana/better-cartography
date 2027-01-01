//! R05 lossless calibration probe, using R03's S2 view split. From engine/: cargo run -p carto-session --example
//! published_parity -- /path/to/Tetons.bcarto /path/to/countries.bcarto /path/to/empty.bcarto
//! Use independent copies of the documents. No edits, saves or publish calls.
//! Each painted leaf is a candidate one-member group, including its labels.
use carto_core::{
    Layer, LayerKind,
    display_list::{BlendMode, DisplayList, Group, ImageItem, Item, Path as Shape, PathItem},
    schema::published::compose::{LOSSLESS_TOLERANCE, check_lossless, over},
    style::Color,
    terrain::TerrainQuality,
};
use carto_data::terrain::TerrainResolver;
use carto_render::{
    SceneOptions, export_admission::ExportSceneAdmission, raster::render_rgba,
    scene::build_export_scene,
};
use carto_session::{
    ExportSize, RasterExportOptions, Session,
    map_export::{ExportLayout, MapExportControl},
    terrain_render::TerrainRenderCapturePolicy,
};
use carto_terrain::executor::{Backend, TerrainExecutor};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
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
fn hide(g: &mut Group, hidden: &BTreeSet<&str>) {
    g.items.retain_mut(|item| {
        if let Item::Group(child) = item {
            if owner(child).is_some_and(|id| hidden.contains(id)) {
                return false;
            }
            hide(child, hidden);
        }
        true
    });
}

// Opaque calibration draws see only the isolated band on fixed solids. They
// never see the rest of the map, even at a single pixel. Fit one integer
// source-over term to account for rounding inside Skia's sequence of draws.
// The five renders are scratch buffers. Only one RGBA plane would be stored.
const SOLIDS: [u8; 5] = [0, 64, 128, 192, 255];

fn calibrate(pixel: &mut [u8], samples: [&[u8]; 5]) {
    if pixel[3] == 0
        || samples.iter().zip(SOLIDS).all(|(rgb, value)| {
            let transmission = (u16::from(value) * u16::from(255 - pixel[3]) + 127) / 255;
            (0..3).all(|c| u16::from(pixel[c]) + transmission == u16::from(rgb[c]))
        })
    {
        return;
    }
    // Search within four codes of the isolated coverage, keeping ink present.
    // For a fixed alpha the midpoint of the extremes minimises maximum
    // error in each channel. Prefer the closest isolated coverage on ties.
    let a = pixel[3];
    let mut score = (u8::MAX, u8::MAX);
    for alpha in a.saturating_sub(4).max(1)..=a.saturating_add(4) {
        let mut low = [255i16; 3];
        let mut high = [-255i16; 3];
        for (rgb, value) in samples.iter().zip(SOLIDS) {
            let t = ((u16::from(value) * u16::from(255 - alpha) + 127) / 255) as i16;
            for c in 0..3 {
                let src = i16::from(rgb[c]) - t;
                low[c] = low[c].min(src);
                high[c] = high[c].max(src);
            }
        }
        let mut candidate = [alpha; 4];
        let mut error = 0;
        for c in 0..3 {
            let src = ((low[c] + high[c] + 1) / 2).clamp(0, i16::from(alpha));
            candidate[c] = src as u8;
            error = error.max((high[c] - src).max(src - low[c]) as u8);
        }
        let rank = (error, alpha.abs_diff(a));
        if rank < score {
            score = rank;
            pixel.copy_from_slice(&candidate);
        }
    }
}

struct Band<'a> {
    owner: Option<&'a str>,
    raw: Vec<u8>,
    fitted: Vec<u8>,
}

fn bake<'a>(id: Option<&'a str>, dl: &DisplayList) -> Result<Band<'a>> {
    let mut raw = render_rgba(dl, W, H, None)?;
    for p in raw.chunks_exact_mut(4) {
        let alpha = u16::from(p[3]);
        for ch in &mut p[..3] {
            *ch = ((u16::from(*ch) * alpha + 127) / 255) as u8;
        }
    }
    let solids = SOLIDS
        .into_iter()
        .map(|v| render_rgba(dl, W, H, Some(Color::rgb(v, v, v))))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut fitted = raw.clone();
    for (i, p) in fitted.chunks_exact_mut(4).enumerate() {
        calibrate(p, std::array::from_fn(|n| &solids[n][4 * i..4 * i + 3]));
    }
    Ok(Band {
        owner: id,
        raw,
        fitted,
    })
}

// The old branch used a temporary private map-export accessor. Use the
// public Final builder and terrain workers here, on an independent local
// fixture with no concurrent edits. No production exporter hook is needed.
fn hydrate(
    group: &mut Group,
    session: &Session,
    layout: ExportLayout,
    control: &MapExportControl,
) -> Result<()> {
    if let Some(id) = group.id.as_deref()
        && let Ok(key) = id.parse()
        && let Some(layer) = session.project().layer(key)
        && matches!(layer.kind, LayerKind::Terrain { .. })
    {
        let read = control.terrain();
        let resolver = TerrainResolver::local_only(None)
            .url_resolver
            .ok_or("no local resolver")?;
        let prepared = session
            .capture_terrain_render_with_policy(
                id,
                TerrainQuality::Final,
                TerrainRenderCapturePolicy::Durable,
                read,
            )?
            .with_url_resolver(resolver)
            .prepare(session.database(), read)?;
        let mut worker = session.finish_terrain_render(prepared)?.into_worker(read)?;
        let mut executor = TerrainExecutor::new(Backend::Auto, 64 << 20);
        let grid = layout.grid(0, 0, W, H)?;
        let image = worker.render(&mut executor, grid)?;
        if !image.stats.fallback_reasons.as_slice().is_empty() {
            println!("  terrain fallbacks: {:?}", image.stats.fallback_reasons);
        }
        group.items = vec![Item::Image(ImageItem {
            width: W,
            height: H,
            rgba: image.pixels,
            dest: grid.dest.map(|v| v as f32),
        })];
    } else {
        for item in &mut group.items {
            if let Item::Group(child) = item {
                hydrate(child, session, layout, control)?;
            }
        }
    }
    Ok(())
}

fn probe(path: &Path) -> Result<bool> {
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
    let layout = ExportLayout::new(options.size, session.project().view.extent)?;
    // Keep the map export's rights, rotation and source admission checks.
    let _capture = session.capture_map_export(options.into(), &control)?;
    let mut options = SceneOptions {
        package_dir: Some(path.to_path_buf()),
        offline: true,
        ..Default::default()
    };
    for asset in session.list_assets() {
        options
            .assets
            .insert(&asset.name, session.asset_data(&asset.name)?)?;
    }
    let admission = Arc::new(ExportSceneAdmission::with_retained_memory(
        control.terrain().clone(),
        32 << 20,
    )?);
    let mut scene = build_export_scene(
        session.database(),
        session.project(),
        &layout.viewport(),
        options,
        admission.clone(),
    )?;
    hydrate(&mut scene.root, &session, layout, &control)?;
    let mut names = BTreeMap::new();
    leaf_names(&session.project().layers, &mut names);
    let mut passed = evaluate(&path.display().to_string(), &scene, names.clone())?;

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
        passed &= evaluate("CONTROL: synthetic tint + Multiply Relief", &scene, names)?;
    }
    Ok(passed)
}

fn evaluate(label: &str, scene: &DisplayList, names: BTreeMap<String, String>) -> Result<bool> {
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
    // One opaque base and at most eight alpha planes. This also bounds
    // exhaustive enumeration of every possible toggle state to 256.
    if planes.len() > 9 {
        println!(
            "  REFUSED: {} alpha planes exceed the draft limit of 8",
            planes.len() - 1
        );
        return Ok(false);
    }
    let base = render_rgba(&planes[0].1, W, H, Some(Color::WHITE))?;
    let mut bands = planes[1..]
        .iter()
        .map(|(id, dl)| bake(id.as_deref(), dl))
        .collect::<Result<Vec<_>>>()?;
    let accepted: Vec<_> = split
        .painted
        .iter()
        .filter(|id| !split.blocked.contains_key(*id))
        .map(String::as_str)
        .collect();
    let mut adjustments = BTreeMap::new();
    let mut raw_pass = true;
    let mut fit_pass = true;
    let states = (0..(1usize << accepted.len()))
        .map(|bits| {
            accepted
                .iter()
                .enumerate()
                .filter_map(|(i, &id)| (bits & (1 << i) != 0).then_some(id))
                .collect::<BTreeSet<_>>()
        })
        .collect::<Vec<_>>();
    for (bits, hidden) in states.iter().enumerate() {
        let mut direct = scene.clone();
        hide(&mut direct.root, hidden);
        let reference = render_rgba(&direct, W, H, Some(Color::WHITE))?;
        let mut raw = base.clone();
        let mut fitted = base.clone();
        for band in &bands {
            if !band.owner.is_some_and(|id| hidden.contains(id)) {
                over(&mut raw, &band.raw)?;
                over(&mut fitted, &band.fitted)?;
            }
        }
        let state = if bits == 0 {
            "all on".into()
        } else {
            format!(
                "hide {:?}",
                hidden
                    .iter()
                    .map(|&id| &split.names[id])
                    .collect::<Vec<_>>()
            )
        };
        print!("  {state}");
        raw_pass &= measure("raw", &reference, &raw);
        if !measure("fit", &reference, &fitted) {
            fit_pass = false;
            propose_rounding(&bands, hidden, &reference, &fitted, &mut adjustments);
        }
        println!();
    }
    if raw_pass || fit_pass {
        let method = if raw_pass { "isolated" } else { "calibrated" };
        println!("  PASS: {method} RGBA in every state");
        return Ok(true);
    }

    // These are candidate *encoder* rounding choices. Use one set of bytes
    // for every visibility state, then redraw and check all states, including
    // ones which had no error before. Never emit a per-state correction.
    println!("  testing {} fixed rounding choices", adjustments.len());
    for ((band, channel), value) in adjustments {
        bands[band].fitted[channel] = value;
    }
    let mut passed = true;
    for (bits, hidden) in states.iter().enumerate() {
        let mut direct = scene.clone();
        hide(&mut direct.root, hidden);
        let reference = render_rgba(&direct, W, H, Some(Color::WHITE))?;
        let mut rounded = base.clone();
        for band in &bands {
            if !band.owner.is_some_and(|id| hidden.contains(id)) {
                over(&mut rounded, &band.fitted)?;
            }
        }
        print!("  state {bits}");
        passed &= measure("rounded", &reference, &rounded);
        println!();
    }
    if passed {
        println!("  PASS: one rounded RGBA bake in every state");
    } else {
        let refused: Vec<_> = accepted.iter().map(|&id| &split.names[id]).collect();
        println!(
            "  REFUSED toggle plan {refused:?}: no bake met {LOSSLESS_TOLERANCE}/255 in every state"
        );
    }
    Ok(passed)
}

// If cumulative rounding exceeds tolerance, try the adjacent byte of the
// topmost visible ink at that pixel. Never alter alpha, uncovered pixels,
// or the opaque base. Repeated requests cannot accumulate adjustments.
fn propose_rounding(
    bands: &[Band<'_>],
    hidden: &BTreeSet<&str>,
    reference: &[u8],
    actual: &[u8],
    choices: &mut BTreeMap<(usize, usize), u8>,
) {
    for (i, (&want, &got)) in reference.iter().zip(actual).enumerate() {
        if i % 4 == 3 || want.abs_diff(got) <= LOSSLESS_TOLERANCE {
            continue;
        }
        let alpha = i | 3;
        for (n, band) in bands.iter().enumerate().rev() {
            if band.owner.is_some_and(|id| hidden.contains(id)) || band.fitted[alpha] == 0 {
                continue;
            }
            let v = band.fitted[i];
            let next = if want > got {
                v.saturating_add(1).min(band.fitted[alpha])
            } else {
                v.saturating_sub(1)
            };
            if v != next {
                choices.entry((n, i)).or_insert(next);
            }
            break;
        }
    }
}

fn measure(label: &str, reference: &[u8], actual: &[u8]) -> bool {
    let mut max = 0;
    let mut over_limit = 0usize;
    for (a, b) in reference.iter().zip(actual) {
        let error = a.abs_diff(*b);
        max = max.max(error);
        over_limit += usize::from(error > LOSSLESS_TOLERANCE);
    }
    print!(" {label} max={max} over_{LOSSLESS_TOLERANCE}={over_limit}");
    check_lossless(reference, actual).is_ok()
}

fn main() -> Result<()> {
    let paths = std::env::args_os().skip(1);
    if paths.len() == 0 {
        return Err("supply one or more .bcarto package paths".into());
    }
    let mut passed = true;
    for path in paths {
        passed &= probe(Path::new(&path))?;
    }
    if !passed {
        return Err("one or more view splits failed qualification".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::display_list::TextItem;

    #[test]
    fn rounding_is_bounded_and_respects_hidden_and_transparent_ink() {
        let bands = ["river", "tree"].map(|name| Band {
            owner: Some(name),
            raw: vec![],
            fitted: vec![10, 0, 2, 10, 0, 0, 0, 0],
        });
        let mut choices = BTreeMap::new();
        for _ in 0..2 {
            propose_rounding(
                &bands,
                &BTreeSet::from(["tree"]),
                &[15, 0, 9, 255, 9, 0, 0, 255],
                &[10, 4, 5, 250, 0, 0, 0, 255],
                &mut choices,
            );
        }
        assert_eq!(choices, BTreeMap::from([((0, 2), 3)]));
    }

    #[test]
    fn fit_corrects_coverage_without_a_real_backdrop() {
        let mut pixel = [15, 30, 80, 124];
        let samples = SOLIDS.map(|value| {
            let t = ((u16::from(value) * 127 + 127) / 255) as u8;
            [15 + t, 30 + t, 80 + t]
        });
        calibrate(&mut pixel, std::array::from_fn(|n| &samples[n][..]));
        assert_eq!(pixel, [15, 30, 80, 128]);
    }

    #[test]
    fn no_ink_stays_empty_even_if_control_draws_differ() {
        let mut pixel = [0; 4];
        calibrate(&mut pixel, [&[1, 2, 3]; 5]);
        assert_eq!(pixel, [0; 4]);
    }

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
