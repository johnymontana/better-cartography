//! Display-list geometry is already in page points. Preserve its transforms
//! and draw order, with an editable clip child instead of cutting rings.

use super::*;
use carto_core::Project;
use carto_core::art::{
    Appearance, AppearanceSlot, FillRule, FontSpec, FrozenSource, IDENTITY, MAX_ITEMS_PER_PAGE,
    MAX_PATH_NODES, Paint, PathNode, SlotId, SlotKind, StrokeAlign, Subpath, TextAlign, TextFrame,
    is_valid_name,
    surface_paint::*,
    transform::{Affine, compose, translation},
    transformed_box,
};
use carto_core::display_list::{self as dl, FeatureRef, Item, PathCmd};
use uuid::Uuid;

pub(super) fn stamp(node: &mut ArtNode, snapshot: &str) {
    if let Some(source) = &mut node.provenance {
        snapshot.clone_into(&mut source.snapshot);
    }
    if let ArtKind::Group { children, .. } = &mut node.kind {
        for child in children {
            stamp(child, snapshot);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn convert(
    map: dl::Group,
    project: &Project,
    frame: &ArtNode,
    size: [f64; 2],
    report: &mut FreezeReport,
    assets: &mut Assets,
    admission: &ExportSceneAdmission,
    credits: HashMap<LayerId, Vec<String>>,
    seed: &[u8],
) -> Result<ArtNode, SessionError> {
    let mut c = Conversion {
        report,
        project,
        size,
        assets,
        admission,
        credits,
        seed,
        count: 0,
        features: HashSet::new(),
        clipped: HashSet::new(),
    };
    let mut node = c.group(map, None, &IDENTITY, true)?;
    node.transform = frame.transform;
    c.report.feature_count = c.features.len() as u64;
    c.report.clipped_features = c.clipped.len() as u64;
    Ok(node)
}

struct Conversion<'a> {
    report: &'a mut FreezeReport,
    project: &'a Project,
    size: [f64; 2],
    assets: &'a mut Assets,
    admission: &'a ExportSceneAdmission,
    credits: HashMap<LayerId, Vec<String>>,
    seed: &'a [u8],
    count: usize,
    features: HashSet<FeatureRef>,
    clipped: HashSet<FeatureRef>,
}

impl Conversion<'_> {
    fn loss(&mut self, reason: &str) {
        if !self.report.losses.iter().any(|s| s == reason) {
            self.report.losses.push(reason.into());
        }
    }

    fn node(
        &mut self,
        name: &str,
        kind: ArtKind,
        layer: Option<LayerId>,
        key: &str,
    ) -> Result<ArtNode, SessionError> {
        self.admission
            .charge(4096, "editable artwork")
            .map_err(failure)?;
        self.count += 1;
        if self.count > MAX_ITEMS_PER_PAGE {
            return Err(refuse(
                "/layers",
                "too many artwork objects; select fewer layers or a smaller extent",
            ));
        }
        let mut node = ArtNode::new(if is_valid_name(name) { name } else { "Artwork" }, kind);
        let mut hash = Sha256::new();
        hash.update(self.seed);
        hash.update((self.count as u64).to_be_bytes());
        let bytes = hash.finalize();
        node.id = ArtId(Uuid::from_bytes(bytes[..16].try_into().unwrap()));
        if let Some(layer) = layer {
            node.provenance = Some(Box::new(FrozenSource {
                layer,
                frame: self.report.request.frame,
                key: key.into(),
                snapshot: String::new(),
                bound: false,
                credits: vec![],
            }));
        }
        Ok(node)
    }

    fn group(
        &mut self,
        group: dl::Group,
        inherited: Option<LayerId>,
        parent: &Affine,
        root: bool,
    ) -> Result<ArtNode, SessionError> {
        self.admission.check().map_err(failure)?;
        if group.knockout || group.mask.is_some() {
            return Err(refuse(
                "/layers",
                "a knockout or soft mask cannot be frozen faithfully",
            ));
        }
        if group.opacity != 1.0 || group.blend != dl::BlendMode::Normal {
            self.loss("Group opacity and blend modes become opaque, normal groups.");
        }
        let direct = group
            .id
            .as_deref()
            .and_then(|id| id.parse::<LayerId>().ok());
        let layer = direct
            .or_else(|| group.id.as_deref()?.strip_suffix("-labels")?.parse().ok())
            .or(inherited);
        let matrix = group.transform.map(f64::from);
        let local = compose(parent, &matrix);
        let mut children = vec![];
        let clip = if root && self.report.request.clip {
            let [w, h] = self.size;
            let boundary = self.node(
                "Frame clip",
                ArtKind::Rect { w, h, corner: 0.0 },
                None,
                "clip",
            )?;
            let id = boundary.id;
            children.push(boundary);
            Some(id)
        } else if let Some(path) = group.clip {
            let kind = path_kind(&path, self.admission)?;
            let boundary = self.node("Clip", kind, layer, "clip")?;
            let id = boundary.id;
            children.push(boundary);
            Some(id)
        } else {
            None
        };
        for item in group.items {
            self.admission.check().map_err(failure)?;
            match item {
                Item::Group(g) => {
                    let node = self.group(g, layer, &local, false)?;
                    if !matches!(&node.kind, ArtKind::Group { children, .. } if children.is_empty())
                    {
                        children.push(node);
                    }
                }
                Item::Path(p) => {
                    let Some(bounds) = p.path.bounds() else {
                        continue;
                    };
                    let reach = p.stroke.as_ref().map_or(0., |s| f64::from(s.width) / 2.);
                    let [a, b, c, d] = transformed_box(&local, bounds.map(f64::from));
                    if !self.include([a - reach, b - reach, c + reach, d + reach], p.feature) {
                        continue;
                    }
                    let (source, key) = source_key(p.feature, layer);
                    let kind = path_kind(&p.path, self.admission)?;
                    let mut node = self.node("Path", kind, source, &key)?;
                    let mut slots = Vec::new();
                    if let Some(fill) = p.fill {
                        slots.push(AppearanceSlot::new(
                            SlotId::LEGACY_FILL,
                            SlotKind::Fill,
                            self.paint(fill)?,
                        ));
                    }
                    if let Some(stroke) = p.stroke.filter(|s| s.is_drawn()) {
                        let mut dash = stroke
                            .dash
                            .map(|d| d.into_iter().map(f64::from).collect::<Vec<_>>());
                        if let Some(dash) = &mut dash
                            && dash.len() % 2 == 1
                        {
                            dash.extend_from_within(..);
                        }
                        slots.push(AppearanceSlot::new(
                            SlotId::LEGACY_STROKE,
                            SlotKind::Stroke {
                                width_pt: f64::from(stroke.width),
                                cap: stroke.cap,
                                join: stroke.join,
                                dash,
                                align: StrokeAlign::Center,
                                width_profile: vec![],
                                markers: Default::default(),
                            },
                            self.paint(stroke.paint)?,
                        ));
                    }
                    node.appearance = Appearance::from_slots(slots);
                    children.push(node);
                    self.report.paths += 1;
                }
                Item::Text(t) => self.text(t, layer, &mut children)?,
                Item::Image(image) => {
                    let [x, y, w, h] = image.dest.map(f64::from);
                    if !self.include(transformed_box(&local, [x, y, x + w, y + h]), None) {
                        continue;
                    }
                    self.loss(
                        "Raster layers become embedded PNGs at the frame's render resolution.",
                    );
                    self.admission
                        .charge(image.rgba.len() as u64 * 3, "PNG encoding")
                        .map_err(failure)?;
                    let mut bytes = Vec::new();
                    {
                        let mut encoder = png::Encoder::new(&mut bytes, image.width, image.height);
                        encoder.set_color(png::ColorType::Rgba);
                        encoder.set_depth(png::BitDepth::Eight);
                        let mut writer = encoder.write_header().map_err(failure)?;
                        writer.write_image_data(&image.rgba).map_err(failure)?;
                        writer.finish().map_err(failure)?;
                    }
                    let sha256 = format!("{:x}", Sha256::digest(&bytes));
                    let name = format!("frozen-{sha256}.png");
                    let asset = self.assets.stage_snapshot(&name, bytes).map_err(failure)?;
                    let mut node = self.node(
                        "Raster snapshot",
                        ArtKind::Image {
                            asset,
                            sha256,
                            px: [image.width, image.height],
                            crop_px: [0., 0., f64::from(image.width), f64::from(image.height)],
                            w,
                            h,
                            profile: None,
                            link: None,
                            source_name: name,
                        },
                        layer,
                        "raster",
                    )?;
                    node.transform = translation(x, y);
                    children.push(node);
                    self.report.images += 1;
                }
            }
        }
        let name = if root {
            "Frozen artwork"
        } else {
            group.name.as_deref().unwrap_or("Group")
        };
        let source = if root {
            Some(self.report.request.layers[0])
        } else {
            layer
        };
        let mut node = self.node(
            name,
            ArtKind::Group {
                children,
                clip,
                mask: None,
            },
            source,
            "group",
        )?;
        node.transform = matrix;
        if let Some(meta) = &mut node.provenance {
            meta.bound = root;
            if let Some(id) = direct
                && let Some(l) = self.project.layer(id)
            {
                meta.credits = self.credits.remove(&id).unwrap_or_default();
                node.appearance = node.appearance.with_effects(l.effects.clone());
            }
        }
        Ok(node)
    }

    fn include(&mut self, [x, y, r, b]: [f64; 4], feature: Option<FeatureRef>) -> bool {
        let [w, h] = self.size;
        // The renderer buffers a pan margin. Do not retain those marks.
        if r < 0. || b < 0. || x > w || y > h {
            return false;
        }
        if let Some(feature) = feature {
            self.features.insert(feature);
            if self.report.request.clip && (x < 0. || y < 0. || r > w || b > h) {
                self.clipped.insert(feature);
            }
        }
        true
    }

    fn paint(&mut self, paint: dl::Paint) -> Result<Paint, SessionError> {
        if paint.pattern.is_some() {
            return Err(refuse(
                "/layers",
                "a repeating image pattern needs an editable package tile before freezing",
            ));
        }
        if let Some(g) = paint.gradient {
            let (shape, start, end) = match g.kind {
                dl::GradientKind::Linear { start, end } => (GradientShape::Linear, start, end),
                dl::GradientKind::Radial { center, radius } => (
                    GradientShape::Radial,
                    center,
                    [center[0] + radius, center[1]],
                ),
            };
            let units = match g.units {
                dl::GradientUnits::Bounds => GradientSpace::Object,
                dl::GradientUnits::Points | dl::GradientUnits::TransformedPoints(_) => {
                    return Err(refuse(
                        "/layers",
                        "a map-space gradient cannot be converted to a page gradient",
                    ));
                }
            };
            return Ok(Paint::from_surface(SurfacePaint::Gradient(ArtGradient {
                shape,
                units,
                start: start.map(f64::from),
                end: end.map(f64::from),
                stops: g
                    .stops
                    .iter()
                    .map(|s| ArtGradientStop {
                        swatch: None,
                        offset: f64::from(s.offset),
                        color: s.color.into(),
                    })
                    .collect(),
            })));
        }
        Ok(Paint::solid(paint.color))
    }

    fn text(
        &mut self,
        t: dl::TextItem,
        layer: Option<LayerId>,
        children: &mut Vec<ArtNode>,
    ) -> Result<(), SessionError> {
        if let Some(f) = t.feature {
            self.features.insert(f);
        }
        let (layer, key) = source_key(t.feature, layer);
        if t.halo.is_some() {
            self.loss("Editable label text loses its cartographic halo.");
        }
        if !t.font.variations.is_empty() || !t.font.features.is_empty() {
            self.loss("Editable labels use the font's default OpenType features and axes.");
        }
        let (frame, anchor) = if let Some(path) = t.path {
            if t.origin[1] != 0.0 {
                self.loss("Path labels sit on their baseline without a vertical offset.");
            }
            let kind = path_kind(&path, self.admission)?;
            let path = self.node("Label baseline", kind, layer, &key)?;
            let frame = TextFrame::OnPath {
                path: path.id,
                offset: f64::from(t.origin[0]),
            };
            children.push(path);
            (frame, [0., 0.])
        } else {
            (TextFrame::Point, t.origin.map(f64::from))
        };
        let mut text = self.node(
            "Label",
            ArtKind::Text {
                content: t.text,
                font: FontSpec {
                    family: t.font.family.unwrap_or_else(|| "Helvetica".into()),
                    size_pt: f64::from(t.size),
                    weight: t.font.weight,
                    italic: t.font.italic,
                },
                align: match t.align {
                    dl::TextAlign::Start => TextAlign::Left,
                    dl::TextAlign::Center => TextAlign::Center,
                    dl::TextAlign::End => TextAlign::Right,
                },
                tracking_pt: f64::from(t.tracking),
                anchor,
                frame,
                paragraph_style: None,
                overrides: vec![],
                runs: vec![],
                leading_pt: None,
                space_before_pt: 0.,
                space_after_pt: 0.,
                indent_pt: 0.,
            },
            layer,
            &key,
        )?;
        text.appearance = Appearance::fill(self.paint(t.paint)?);
        children.push(text);
        self.report.labels += 1;
        Ok(())
    }
}

fn source_key(feature: Option<FeatureRef>, layer: Option<LayerId>) -> (Option<LayerId>, String) {
    match feature {
        Some(f) => (Some(f.layer), f.feature_id.to_string()),
        None => (layer, "symbol".into()),
    }
}

fn path_kind(path: &dl::Path, admission: &ExportSceneAdmission) -> Result<ArtKind, SessionError> {
    if path.commands.len() > MAX_PATH_NODES * 2 {
        return Err(refuse(
            "/layers",
            "a path would exceed the editable node limit",
        ));
    }
    admission
        .charge(path.commands.len() as u64 * 320, "editable path nodes")
        .map_err(failure)?;
    let mut subpaths = Vec::<Subpath>::new();
    for (i, cmd) in path.commands.iter().enumerate() {
        let id = i as u32 + 1;
        if let PathCmd::MoveTo(p) = cmd {
            subpaths.push(Subpath {
                closed: false,
                nodes: vec![PathNode::corner(id, p.map(f64::from))],
            });
            continue;
        }
        let sub = subpaths
            .last_mut()
            .ok_or_else(|| refuse("/layers", "missing initial path move"))?;
        let prev = sub.nodes.last_mut().expect("move");
        let next = match cmd {
            PathCmd::LineTo(p) => PathNode::corner(id, p.map(f64::from)),
            PathCmd::QuadTo(q, p) => {
                let p = p.map(f64::from);
                let q = q.map(f64::from);
                let handle = |a: [f64; 2]| std::array::from_fn(|k| (a[k] + 2. * q[k]) / 3.);
                prev.out_handle = Some(handle(prev.p));
                let mut next = PathNode::corner(id, p);
                next.in_handle = Some(handle(p));
                next
            }
            PathCmd::CubicTo(a, b, p) => {
                prev.out_handle = Some(a.map(f64::from));
                let mut next = PathNode::corner(id, p.map(f64::from));
                next.in_handle = Some(b.map(f64::from));
                next
            }
            PathCmd::Close => {
                sub.closed = true;
                if sub.nodes.len() > 2
                    && sub.nodes.first().unwrap().p == sub.nodes.last().unwrap().p
                {
                    let last = sub.nodes.pop().unwrap();
                    sub.nodes[0].in_handle = last.in_handle;
                }
                continue;
            }
            PathCmd::MoveTo(_) => unreachable!(),
        };
        sub.nodes.push(next);
    }
    let fill_rule = match path.fill_rule {
        dl::FillRule::NonZero => FillRule::Nonzero,
        dl::FillRule::EvenOdd => FillRule::Evenodd,
    };
    Ok(ArtKind::Path {
        subpaths,
        fill_rule,
    })
}
