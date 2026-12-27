//! Export label admission; rendering and placement equations are shared with canvas.
use super::*;
use carto_labels::bounded::Admission;
use carto_labels::candidates::{
    line_candidates_bounded, point_candidates_bounded, polygon_candidates_bounded,
};

impl LabelPass {
    pub(crate) fn for_export(admission: Arc<ExportSceneAdmission>) -> Self {
        Self {
            export: Some(admission),
            ..Self::default()
        }
    }
    pub(crate) fn export_result(&self) -> Result<(), RenderError> {
        if let Some(error) = &self.export_error {
            return Err(RenderError::Build(error.clone()));
        }
        self.export.as_ref().map_or(Ok(()), |a| a.check())
    }
    pub(super) fn admit_export(&mut self, bytes: u64) -> bool {
        if self.export_error.is_some() {
            return false;
        }
        if let Some(a) = &self.export
            && let Err(e) = a.charge(bytes, "label metadata")
        {
            self.export_error = Some(e.to_string());
            return false;
        }
        true
    }
    pub(crate) fn finish_export(
        mut self,
        root: &mut Group,
        vp: &Viewport,
        turn: Option<&SceneTurn>,
        warnings: &mut Vec<String>,
    ) -> Result<Option<Group>, RenderError> {
        self.export_result()?;
        let admission = self
            .export
            .clone()
            .ok_or_else(|| RenderError::Build("export label pass has no admission".into()))?;
        let mut admit = |bytes| admission.charge(bytes, "labels").map_err(|e| e.to_string());
        admission.charge(
            (self.layers.len() as u64).saturating_mul(1024),
            "label layer maps",
        )?;
        if self.requests.is_empty() {
            return Ok(None);
        }
        let layer_index: HashMap<LayerId, usize> = self
            .layers
            .iter()
            .enumerate()
            .map(|(i, l)| (l.id, i))
            .collect();
        let view = match turn {
            Some(t) => [0.0, 0.0, t.box_pt[0] as f32, t.box_pt[1] as f32],
            None => [0.0, 0.0, vp.width_px as f32, vp.height_px as f32],
        };
        let to_box = turn.map(|t| &t.transform);
        if let Some(t) = to_box {
            for request in &mut self.requests {
                admission.check()?;
                request.geometry.map_points(|p| apply(t, p));
                request.anchor_px = request.anchor_px.map(|p| apply(t, p));
            }
        }
        let page_deg = turn.map_or(0.0, |t| t.page_deg);
        let angle_of = |r: &LabelRequest| text_angle(r, page_deg);
        let mut obstacles = Vec::new();
        let mut markers: HashMap<FeatureRef, f32> = HashMap::new();
        self.collect_obstacles_export(
            root,
            &layer_index,
            &view,
            to_box,
            &mut obstacles,
            &mut markers,
            &admission,
        )?;

        admission.charge(
            (self.requests.len() as u64)
                .saturating_mul(256)
                .saturating_add(
                    (self.requests.len().min(diagnostics::LIMIT) as u64).saturating_mul(2048),
                ),
            "label decision indexes and bounded diagnostics",
        )?;
        let mut trace = DecisionTrace::start(&self.requests);
        let mut candidates = Vec::new();
        // Per label id: the request it labels.
        let mut owners: Vec<usize> = Vec::new();
        // Labels fixed by hand: (request, where), drawn whatever is in the
        // way, and in the way of every automatic label.
        let mut fixed: Vec<(usize, Position)> = Vec::new();
        for (r, request) in self.requests.iter().enumerate() {
            admission.check()?;
            admit_text(&admission, request, 1)?;
            let Some(extent) = trace[r].extent(request) else {
                continue;
            };
            let rotation = angle_of(request);
            if let Some(anchor) = request.anchor_px {
                admission.charge(1024, "fixed label")?;
                let position = turned(extent, anchor, rotation.unwrap_or(0.0));
                if position.boxes.iter().any(|b| meets(b, &view)) {
                    obstacles.extend(position.boxes.iter().map(|b| Obstacle::new(*b)));
                    trace[r].clipped = position.boxes.iter().any(|b| !within(b, &view));
                    fixed.push((r, position));
                } else {
                    trace[r].clipped = true;
                }
                continue;
            }
            let radius = markers.get(&request.feature).copied().unwrap_or(0.0);
            for group in
                positions_export(request, extent, radius, &view, page_deg as f32, &mut admit)
                    .map_err(RenderError::Build)?
            {
                // Owner, converted candidates, rotated boxes, and final path copies.
                // Selected text/font output is admitted separately before draw.
                admission.charge(
                    (group.len() as u64).saturating_mul(1024),
                    "label candidates",
                )?;
                let id = owners.len() as u64;
                let generated = !group.is_empty();
                let inside: Vec<Position> = group
                    .into_iter()
                    .map(|p| match rotation {
                        // Straight text turns about its anchor; text along
                        // a line keeps to the line.
                        Some(angle) if p.path.is_none() => Position {
                            cost: p.cost,
                            leader: p.leader,
                            ..turned(extent, p.anchor, angle)
                        },
                        _ => p,
                    })
                    .filter(|p| p.boxes.iter().all(|b| within(b, &view)))
                    .collect();
                if inside.is_empty() {
                    trace[r].clipped |= generated;
                    continue;
                }
                owners.push(r);
                for position in inside {
                    candidates.push(
                        Candidate::new(id, request.priority, position)
                            .in_layer(request.layer as u32),
                    );
                }
            }
        }
        let placed = carto_labels::place_with_bounded(
            &candidates,
            &obstacles,
            Budget::default(),
            &mut admit,
        )
        .map_err(RenderError::Build)?;

        root.label_diagnostics = Some(Arc::new(diagnostics(
            &self,
            trace,
            &fixed,
            &owners,
            &candidates,
            &placed,
            &obstacles,
        )));

        // One group per layer, in layer order: its leader lines under its
        // texts. Its id is the layer's with `-labels`, so that it differs
        // from the layer's own group in SVG and PDF output.
        let mut layer_groups: Vec<Group> = self
            .layers
            .iter()
            .map(|l| Group {
                id: Some(format!("{}-labels", l.id)),
                name: Some(l.name.clone()),
                opacity: l.opacity,
                blend: l.blend,
                ..Default::default()
            })
            .collect();
        let mut texts: Vec<Vec<Item>> = vec![Vec::new(); self.layers.len()];
        let mut placed_per_layer = vec![0usize; self.layers.len()];
        let mut draw = |request: &LabelRequest,
                        position: &Position,
                        leader: Option<[[f32; 2]; 2]>|
         -> Result<(), RenderError> {
            // Candidate alternatives retain geometry, not text/font
            // copies. Admit the unchanged output/shaping allowance for
            // each actually selected label, before mutating output IR.
            admit_text(&admission, request, 1)?;
            let stroke = request.leader_stroke();
            if let Some(leader) = leader
                && stroke.is_drawn()
            {
                layer_groups[request.layer].push(Item::Path(PathItem {
                    path: Path::polyline(&leader),
                    fill: None,
                    stroke: Some(stroke),
                    feature: Some(request.feature),
                }));
            }
            if request.shield.is_some() {
                admission.charge(2048, "label shield paths")?;
            }
            shield::draw(&mut texts[request.layer], request, position);
            texts[request.layer].push(Item::Text(TextItem {
                origin: position.anchor,
                path: position.path.as_deref().map(Path::polyline),
                ..text_item(request)
            }));
            Ok(())
        };
        for (r, position) in &fixed {
            let request = &self.requests[*r];
            let leader = match (request.anchor_px, extent_of(request)) {
                (Some(anchor), Some(extent)) => fixed_leader(
                    &request.geometry,
                    extent,
                    anchor,
                    angle_of(request).unwrap_or(0.0),
                ),
                _ => None,
            };
            draw(request, position, leader)?;
        }
        for p in &placed {
            let request = &self.requests[owners[p.label_id as usize]];
            placed_per_layer[request.layer] += 1;
            let position = &candidates[p.candidate_index].position;
            draw(request, position, position.leader)?;
        }
        let mut group = Group::named("labels");
        for (mut layer_group, texts) in layer_groups.into_iter().zip(texts) {
            layer_group.items.extend(texts);
            if !layer_group.is_empty() {
                group.push(Item::Group(layer_group));
            }
        }

        let mut labels_per_layer = vec![0usize; self.layers.len()];
        for &r in &owners {
            labels_per_layer[self.requests[r].layer] += 1;
        }
        for (layer, (total, placed)) in self
            .layers
            .iter()
            .zip(labels_per_layer.iter().zip(&placed_per_layer))
        {
            if placed < total {
                warnings.push(format!(
                    "layer “{}”: {} of {total} labels found no room and are not shown",
                    layer.name,
                    total - placed
                ));
            }
        }
        admission.check()?;
        Ok((!group.is_empty()).then_some(group))
    }

    #[allow(clippy::too_many_arguments)]
    fn collect_obstacles_export(
        &self,
        group: &Group,
        layer_index: &HashMap<LayerId, usize>,
        view: &[f32; 4],
        to_box: Option<&[f64; 6]>,
        obstacles: &mut Vec<Obstacle>,
        markers: &mut HashMap<FeatureRef, f32>,
        admission: &ExportSceneAdmission,
    ) -> Result<(), RenderError> {
        let mut admit = |bytes| {
            admission
                .charge(bytes, "label obstacles")
                .map_err(|e| e.to_string())
        };
        for item in &group.items {
            admission.check()?;
            let p = match item {
                Item::Group(g) => {
                    self.collect_obstacles_export(
                        g,
                        layer_index,
                        view,
                        to_box,
                        obstacles,
                        markers,
                        admission,
                    )?;
                    continue;
                }
                Item::Path(p) => p,
                Item::Text(_) | Item::Image(_) => continue,
            };
            let Some(feature) = p.feature else { continue };
            let half_stroke = p
                .stroke
                .as_ref()
                .map(|s| s.width)
                .filter(|w| w.is_finite())
                .map_or(0.0, |w| w.max(0.0) / 2.0);
            let grown = |b: [f32; 4]| {
                [
                    b[0] - half_stroke,
                    b[1] - half_stroke,
                    b[2] + half_stroke,
                    b[3] + half_stroke,
                ]
            };
            let moved;
            let path = match to_box {
                Some(t) => {
                    admission.charge(p.path.commands.len() as u64 * 32, "turned obstacle")?;
                    moved = map_path(&p.path, |q| apply(t, q));
                    &moved
                }
                None => &p.path,
            };
            let Some(bounds) = path.bounds().map(grown) else {
                continue;
            };
            if self.points.contains(&feature) {
                admission.charge(256, "label marker obstacle")?;
                if meets(&bounds, view) {
                    obstacles.push(Obstacle::new(bounds));
                }
                let radius = ((bounds[2] - bounds[0]).max(bounds[3] - bounds[1])) / 2.0;
                let r = markers.entry(feature).or_insert(0.0);
                *r = r.max(radius);
            }
            let Some(&layer) = layer_index.get(&feature.layer) else {
                continue;
            };
            let obstacle = self.layers[layer].obstacle;
            if obstacle.is_off() || !meets(&bounds, view) {
                continue;
            }
            // Cubics contribute three coordinates per command, closures one;
            // rectangle clipping has at most 16x the input vertex count.
            admission.charge(
                (p.path.commands.len() as u64)
                    .saturating_mul(4096)
                    .saturating_add(256),
                "label obstacle clipping",
            )?;
            let subpaths = polylines(path);
            let filled =
                obstacle.blocks_fills() && p.fill.is_some() && !self.points.contains(&feature);
            if filled {
                // Its edges too: an unstroked fill needs no outline boxes.
                let rings: Vec<Vec<[f32; 2]>> = subpaths
                    .iter()
                    .map(|ring| clip_ring(ring, view))
                    .filter(|ring| ring.len() >= 3)
                    .collect();
                obstacles.extend(
                    carto_labels::obstacles::fill_obstacles_bounded(
                        &rings,
                        OBSTACLE_STEP,
                        Some(layer as u32),
                        &mut admit,
                    )
                    .map_err(RenderError::Build)?,
                );
            }
            if filled && p.stroke.is_none() {
                continue;
            }
            // The path's outline, as wide as its stroke (a line without one).
            let width = p.stroke.as_ref().map_or(0.0, |s| s.width);
            let clip = grown(*view);
            for line in &subpaths {
                for run in clip_polyline(line, &clip) {
                    obstacles.extend(
                        carto_labels::obstacles::stroke_obstacles_bounded(
                            &run,
                            width,
                            OBSTACLE_STEP,
                            Some(layer as u32),
                            &mut admit,
                        )
                        .map_err(RenderError::Build)?,
                    );
                }
            }
        }
        Ok(())
    }
}

fn allocation_error() -> RenderError {
    RenderError::Build("export label allocation overflow".into())
}
fn geom_bound(g: &Geometry<f64>, depth: usize) -> Result<u64, RenderError> {
    if depth > 64 {
        return Err(RenderError::Build(
            "export label geometry nesting exceeds 64".into(),
        ));
    }
    let line = |n: usize| {
        (n as u64)
            .checked_mul(64)
            .and_then(|v| v.checked_add(128))
            .ok_or_else(allocation_error)
    };
    let polygon = |p: &geo_types::Polygon<f64>| {
        std::iter::once(p.exterior())
            .chain(p.interiors())
            .try_fold(128u64, |n, r| {
                n.checked_add(line(r.0.len())?).ok_or_else(allocation_error)
            })
    };
    match g {
        Geometry::Point(_) => line(1),
        Geometry::MultiPoint(p) => line(p.0.len()),
        Geometry::Line(_) => line(2),
        Geometry::LineString(l) => line(l.0.len()),
        Geometry::MultiLineString(l) => l.0.iter().try_fold(128u64, |n, l| {
            n.checked_add(line(l.0.len())?).ok_or_else(allocation_error)
        }),
        Geometry::Polygon(p) => polygon(p),
        Geometry::MultiPolygon(p) => p.0.iter().try_fold(128u64, |n, p| {
            n.checked_add(polygon(p)?).ok_or_else(allocation_error)
        }),
        Geometry::GeometryCollection(g) => g.0.iter().try_fold(128u64, |n, g| {
            n.checked_add(geom_bound(g, depth + 1)?)
                .ok_or_else(allocation_error)
        }),
        Geometry::Rect(_) | Geometry::Triangle(_) => line(5),
    }
}
pub(super) fn admit_collect(
    admission: &ExportSceneAdmission,
    template: &LabelTemplate<'_>,
    geom: &Geometry<f64>,
    values: &[Option<SlotValue>],
    label_override: Option<&LabelOverride>,
) -> Result<(), RenderError> {
    admission.check()?;
    // Point-feature hash entry exists even for a rule without labels.
    admission.charge(128, "label point index")?;
    if template.labels.is_empty() {
        return Ok(());
    }
    let geometry = geom_bound(geom, 0)?;
    let copies = (template.labels.len() as u64)
        .checked_add(1)
        .ok_or_else(allocation_error)?;
    admission.charge(
        geometry.checked_mul(copies).ok_or_else(allocation_error)?,
        "label geometry copies",
    )?;
    let override_bytes = label_override
        .and_then(|o| o.text.as_ref())
        .map_or(0, |s| s.len() as u64);
    for label in &template.labels {
        let mut bytes = label
            .symbol
            .text
            .constant()
            .map_or(0, |s| s.len() as u64)
            .checked_add(label.symbol.font.family.as_ref().map_or(0, String::len) as u64)
            .and_then(|v| v.checked_add(override_bytes))
            .ok_or_else(allocation_error)?;
        for (i, _) in &label.slots {
            if let Some(Some(SlotValue::Text(text))) = values.get(*i) {
                bytes = bytes
                    .checked_add(text.len() as u64)
                    .ok_or_else(allocation_error)?;
            }
        }
        // Resolved values, diagnostic sample, override, and request Vec growth.
        admission.charge(
            bytes
                .checked_mul(8)
                .and_then(|v| v.checked_add(2048))
                .ok_or_else(allocation_error)?,
            "resolved label text",
        )?;
    }
    Ok(())
}
fn admit_text(
    admission: &ExportSceneAdmission,
    r: &LabelRequest,
    copies: u64,
) -> Result<(), RenderError> {
    let text = r
        .label_override
        .as_ref()
        .and_then(|o| o.text.as_ref())
        .unwrap_or(&r.text);
    let bytes = (text.len() as u64)
        .checked_add(r.font.family.as_ref().map_or(0, String::len) as u64)
        .and_then(|v| v.checked_add(1))
        .ok_or_else(allocation_error)?;
    // Text/FontSpec copies, per-codepoint shaping arrays and final TextItem.
    // Process-wide font-engine caches are outside this application IR ledger.
    admission.charge(
        bytes
            .checked_mul(512)
            .and_then(|v| v.checked_add(1024))
            .and_then(|v| v.checked_mul(copies))
            .ok_or_else(allocation_error)?,
        "label shaping and output",
    )
}

fn positions_export(
    r: &LabelRequest,
    extent: [f32; 4],
    radius: f32,
    view: &[f32; 4],
    up_deg: f32,
    admit: &mut Admission<'_>,
) -> Result<Vec<Vec<Position>>, String> {
    admit(0)?;
    let g = &r.geometry;
    // Preserve the existing polygon/point allowance. Polygon-free lines use
    // the bounded shared Liang–Barsky walk below, whose allocations are
    // admitted at their actual geometric capacity boundaries instead.
    if !g.polygons.is_empty() || g.lines.is_empty() {
        let points = g
            .points
            .len()
            .checked_add(g.lines.iter().map(Vec::len).sum::<usize>())
            .and_then(|n| n.checked_add(g.polygons.iter().flatten().map(Vec::len).sum::<usize>()))
            .ok_or("label clipping count overflow")?;
        admit(
            (points as u64)
                .checked_mul(1024)
                .and_then(|n| n.checked_add(1024))
                .ok_or("label clipping allocation overflow")?,
        )?;
    }
    let point_options = |radius: f32| match r.placement {
        Some(Placement::Point {
            offset,
            leader,
            leader_width,
            ..
        }) => PointOptions {
            radius,
            offset: offset as f32,
            leader: leader.map(|l| l as f32),
            leader_width: leader_width as f32,
        },
        _ => PointOptions {
            radius,
            ..PointOptions::default()
        },
    };
    let line_options = match r.placement {
        Some(Placement::Line { repeat, upright }) => LineOptions {
            repeat: repeat.map(|v| v as f32),
            upright,
            up_deg,
            ..LineOptions::default()
        },
        _ => LineOptions {
            up_deg,
            ..LineOptions::default()
        },
    };
    let inside =
        |p: &[f32; 2]| p[0] >= view[0] && p[0] <= view[2] && p[1] >= view[1] && p[1] <= view[3];
    if !g.polygons.is_empty() {
        let parts: Vec<Vec<Vec<[f32; 2]>>> = g
            .polygons
            .iter()
            .map(|rings| {
                rings
                    .iter()
                    .map(|ring| clip_ring(ring, view))
                    .filter(|ring| ring.len() >= 3)
                    .collect::<Vec<_>>()
            })
            .filter(|rings: &Vec<Vec<[f32; 2]>>| !rings.is_empty())
            .collect();
        return match r.placement {
            _ if r.shield.is_some() => Ok(vec![polygon_candidates_bounded(
                extent,
                &parts,
                PolygonOptions::default(),
                admit,
            )?]),
            Some(Placement::Line { .. }) => {
                let rings: Vec<Vec<[f32; 2]>> = g
                    .polygons
                    .iter()
                    .filter_map(|rings| rings.first().cloned())
                    .collect();
                along_lines_export(&rings, extent, line_options, view, admit)
            }
            Some(Placement::Point { .. }) => {
                let centre =
                    polygon_candidates_bounded(extent, &parts, PolygonOptions::default(), admit)?
                        .first()
                        .map(|p| {
                            let b = p.bbox();
                            [(b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0]
                        });
                match centre {
                    Some(c) => Ok(vec![point_candidates_bounded(
                        extent,
                        c,
                        point_options(0.0),
                        admit,
                    )?]),
                    None => Ok(Vec::new()),
                }
            }
            Some(Placement::Polygon { follow_shape }) => Ok(vec![polygon_candidates_bounded(
                extent,
                &parts,
                PolygonOptions {
                    follow_shape,
                    up_deg,
                },
                admit,
            )?]),
            None => Ok(vec![polygon_candidates_bounded(
                extent,
                &parts,
                PolygonOptions::default(),
                admit,
            )?]),
        };
    }
    if !g.lines.is_empty() {
        let runs = carto_labels::clip_polylines_bounded(&g.lines, view, admit)?;
        if r.shield.is_some() {
            admit(1024)?;
            return Ok(shield::on_line(&runs, extent));
        }
        return match r.placement {
            Some(Placement::Point { .. }) => {
                let Some(longest) = longest(&runs) else {
                    return Ok(Vec::new());
                };
                let middle = midpoint(longest);
                Ok(vec![point_candidates_bounded(
                    extent,
                    middle,
                    point_options(0.0),
                    admit,
                )?])
            }
            _ => along_runs_export(&runs, extent, line_options, admit),
        };
    }
    match g.points.iter().find(|p| inside(p)) {
        Some(&p) => Ok(vec![point_candidates_bounded(
            extent,
            p,
            point_options(radius),
            admit,
        )?]),
        None => Ok(Vec::new()),
    }
}

/// Line labels on the parts of `lines` in view: on the longest part, or on
/// every part when they repeat.
fn along_lines_export(
    lines: &[Vec<[f32; 2]>],
    extent: [f32; 4],
    options: LineOptions,
    view: &[f32; 4],
    admit: &mut Admission<'_>,
) -> Result<Vec<Vec<Position>>, String> {
    let runs: Vec<Vec<[f32; 2]>> = lines.iter().flat_map(|l| clip_polyline(l, view)).collect();
    along_runs_export(&runs, extent, options, admit)
}

fn along_runs_export(
    runs: &[Vec<[f32; 2]>],
    extent: [f32; 4],
    options: LineOptions,
    admit: &mut Admission<'_>,
) -> Result<Vec<Vec<Position>>, String> {
    if options.repeat.is_some() {
        let mut result = Vec::new();
        for run in runs {
            let groups = line_candidates_bounded(extent, run, options, admit)?;
            admit(
                (groups.len() as u64)
                    .checked_mul(96)
                    .ok_or("label group allocation overflow")?,
            )?;
            result
                .try_reserve(groups.len())
                .map_err(|e| e.to_string())?;
            result.extend(groups);
        }
        Ok(result)
    } else {
        longest(runs).map_or(Ok(Vec::new()), |run| {
            line_candidates_bounded(extent, run, options, admit)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_terrain::TerrainReadControl;
    fn admission(limit: u64) -> Arc<ExportSceneAdmission> {
        Arc::new(ExportSceneAdmission::new(
            TerrainReadControl::new(1 << 20).unwrap(),
            limit,
        ))
    }
    fn line_request(lines: Vec<Vec<[f32; 2]>>) -> LabelRequest {
        LabelRequest {
            class: [0, 0],
            shield: None,
            suppress_duplicates: false,
            layer: 0,
            feature: FeatureRef {
                layer: LayerId::new(),
                feature_id: 1,
            },
            text: "120".into(),
            size: 9.,
            color: Color::BLACK,
            font: FontSpec::default(),
            halo: None,
            placement: None,
            priority: 0.,
            geometry: LabelGeometry {
                lines,
                ..Default::default()
            },
            label_override: None,
            anchor_px: None,
        }
    }

    #[test]
    fn bounded_line_positions_keep_canvas_candidates_and_fixed_polygon_admission() {
        let view = [0., 0., 100., 100.];
        let extent = [-5., -3., 5., 3.];
        let mut request = line_request(vec![
            vec![
                [-10., 20.],
                [50., 20.],
                [110., 20.],
                [110., 60.],
                [20., 60.],
            ],
            vec![[10., 80.], [90., 80.]],
        ]);
        for placement in [
            None,
            Some(Placement::Line {
                repeat: None,
                upright: true,
            }),
            Some(Placement::Line {
                repeat: Some(35.),
                upright: true,
            }),
            Some(Placement::point()),
        ] {
            request.placement = placement;
            let ordinary = positions(&request, extent, 0., &view, 0.);
            let a = admission(2 << 20);
            let bounded = positions_export(&request, extent, 0., &view, 0., &mut |bytes| {
                a.charge(bytes, "test").map_err(|e| e.to_string())
            })
            .unwrap();
            assert!(!ordinary.is_empty());
            assert_eq!(bounded, ordinary);
        }
        request.geometry.polygons =
            vec![vec![vec![[10., 10.], [90., 10.], [90., 90.], [10., 90.]]]];
        let points = request.geometry.lines.iter().map(Vec::len).sum::<usize>() + 4;
        let mut first_charge = None;
        let error = positions_export(&request, extent, 0., &view, 0., &mut |bytes| {
            if bytes > 0 {
                first_charge = Some(bytes);
                return Err("polygon precharge retained".into());
            }
            Ok(())
        })
        .unwrap_err();
        assert_eq!(error, "polygon precharge retained");
        assert_eq!(first_charge, Some((points as u64 + 1) * 1024));
    }

    #[test]
    fn many_clipped_line_parts_use_bounded_storage_without_changing_candidates() {
        let request = line_request(vec![vec![[10., 50.], [90., 50.]]; 4096]);
        let view = [0., 0., 100., 100.];
        let extent = [-5., -3., 5., 3.];
        let a = admission(2 << 20);
        let ordinary = positions(&request, extent, 0., &view, 0.);
        assert!(!ordinary.is_empty());
        let bounded = positions_export(&request, extent, 0., &view, 0., &mut |bytes| {
            a.charge(bytes, "test").map_err(|e| e.to_string())
        })
        .unwrap();
        assert_eq!(bounded, ordinary);
        assert!(a.used() < 2 << 20);
        assert!((request.geometry.lines.len() * 2 + 1) * 1024 > 2 << 20);
    }

    #[test]
    fn selected_text_output_is_admitted_before_any_group_can_be_published() {
        let layer = Layer::group("Contours", Vec::new());
        let mut root = Group::default();
        let vp = Viewport {
            extent: carto_core::Bbox::new(0., 0., 400., 200.),
            width_px: 400,
            height_px: 200,
        };
        for fixed in [false, true] {
            let mut request = line_request(vec![vec![[10., 100.], [390., 100.]]]);
            request.feature.layer = layer.id;
            if fixed {
                request.anchor_px = Some([200., 100.]);
            }
            let make = |a: Option<Arc<ExportSceneAdmission>>| {
                let mut pass = a.map_or_else(LabelPass::default, LabelPass::for_export);
                pass.layer(&layer, LabelObstacle::Off);
                pass.requests.push(request.clone());
                pass
            };
            let mut normal_warnings = Vec::new();
            let ordinary = make(None).finish(&mut root, &vp, None, &mut normal_warnings);
            assert!(ordinary.is_some());
            let a = admission(2 << 20);
            let mut warnings = Vec::new();
            let output = make(Some(a.clone()))
                .finish_export(&mut root, &vp, None, &mut warnings)
                .unwrap();
            assert_eq!(output, ordinary);
            assert_eq!(warnings, normal_warnings);
            // A rotated frame must use exactly the same upright choices
            // and box coordinates on the canvas and in a freeze (#905).
            let turn = SceneTurn {
                transform: [0., 1., -1., 0., 200., 0.],
                box_pt: [200., 400.],
                view_deg: 90.,
                page_deg: 105.,
            };
            let rotated = make(None).finish(&mut root, &vp, Some(&turn), &mut Vec::new());
            let frozen = make(Some(admission(2 << 20)))
                .finish_export(&mut root, &vp, Some(&turn), &mut Vec::new())
                .unwrap();
            assert_eq!(rotated, frozen);
            let full = a.used();
            // "120" + terminator, unchanged512 bytes each +1024: exactly
            // one selected output, independent of how many candidates exist.
            const OUTPUT_CHARGE: u64 = 4 * 512 + 1024;
            let short = admission(full - 1);
            let error = make(Some(short.clone()))
                .finish_export(&mut root, &vp, None, &mut Vec::new())
                .unwrap_err();
            assert!(error.to_string().contains("label shaping and output"));
            assert_eq!(short.used() + OUTPUT_CHARGE, full);
        }
    }

    #[test]
    fn shield_paths_and_collision_envelope_match_the_export_pass_and_writers() {
        use crate::pdf::{PdfOptions, PdfPage, write_pdf_page};
        use carto_core::display_list::{DisplayList, LabelReason};
        let layer = Layer::group("Routes", Vec::new());
        let vp = Viewport {
            extent: carto_core::Bbox::new(0., 0., 400., 200.),
            width_px: 400,
            height_px: 200,
        };
        for kind in [LabelShield::Road, LabelShield::Trail, LabelShield::Callout] {
            let mut r = line_request(vec![vec![[10., 100.], [390., 100.]]]);
            r.feature.layer = layer.id;
            r.placement = Some(Placement::Line {
                repeat: Some(40.),
                upright: true,
            });
            let plain = extent_of(&r).unwrap();
            r.shield = Some(kind);
            let padded = extent_of(&r).unwrap();
            assert_eq!(
                padded,
                [plain[0] - 4., plain[1] - 4., plain[2] + 4., plain[3] + 4.]
            );
            // Stagger two identical copies just beyond the bare glyph box.
            // Their only candidate overlaps the other padded body.
            let mut second = r.clone();
            second.feature.feature_id = 2;
            let y = 100. + plain[3] - plain[1] + 1.;
            second.geometry.lines = vec![vec![[10., y], [390., y]]];
            let make = |a: Option<Arc<ExportSceneAdmission>>| {
                let mut pass = a.map_or_else(LabelPass::default, LabelPass::for_export);
                pass.layer(&layer, LabelObstacle::Off);
                pass.requests = vec![r.clone(), second.clone()];
                pass
            };
            let mut root = Group::default();
            let ordinary = make(None)
                .finish(&mut root, &vp, None, &mut Vec::new())
                .unwrap();
            let mut export = Group::default();
            let output = make(Some(admission(2 << 20)))
                .finish_export(&mut export, &vp, None, &mut Vec::new())
                .unwrap()
                .unwrap();
            assert_eq!(ordinary, output);
            assert_eq!(root.label_diagnostics, export.label_diagnostics);
            let d = root.label_diagnostics.as_ref().unwrap();
            assert_eq!((d.placed, d.unplaced), (1, 1));
            assert_eq!(d.decisions[0].reason, LabelReason::LabelCollision);
            assert_eq!(
                d.decisions[0].other_label.as_ref(),
                Some(&d.decisions[1].id)
            );
            let [Item::Group(group)] = output.items.as_slice() else {
                panic!("expected layer")
            };
            let [Item::Path(_), Item::Path(_), Item::Text(t)] = group.items.as_slice() else {
                panic!("expected one composed symbol")
            };
            assert_eq!(t.text, "120");
            assert!(t.path.is_none());
            export.push(Item::Group(output));
            let dl = DisplayList {
                root: export,
                warnings: Vec::new(),
            };
            let svg = crate::write_svg(&dl, 400, 200, None, &crate::SvgOptions::default())
                .unwrap()
                .svg;
            assert!(svg.matches("<path").count() >= 2);
            let pdf = write_pdf_page(&dl, &PdfPage::trimmed([400., 200.]), &PdfOptions::default())
                .unwrap();
            assert!(pdf.starts_with(b"%PDF"));
            let rgba = crate::render_rgba(&dl, 400, 200, None).unwrap();
            assert!(rgba.chunks_exact(4).any(|p| p[3] != 0));
        }
    }

    #[test]
    fn export_failure_survives_fragment_transfer() {
        let mut pass = LabelPass::for_export(admission(0));
        assert!(!pass.admit_export(1));
        assert!(pass.export_result().is_err());
        let labels = pass.into_layer_labels();
        let mut aggregate = LabelPass::for_export(admission(1 << 20));
        aggregate.add_layer_labels(0, labels);
        assert!(aggregate.export_result().is_err());
        assert!(aggregate.requests.is_empty());
    }
    #[test]
    fn geometry_admission_precedes_label_clone() {
        let geom = Geometry::LineString(geo_types::LineString::from(vec![(0.0, 0.0); 1024]));
        assert_eq!(geom_bound(&geom, 0).unwrap(), 1024 * 64 + 128);
        assert!(
            admission(1024)
                .charge(geom_bound(&geom, 0).unwrap(), "geometry")
                .is_err()
        );
    }
    #[test]
    fn label_pass_observes_cancel_without_publication() {
        let control = TerrainReadControl::new(1 << 20).unwrap();
        let pass = LabelPass::for_export(Arc::new(ExportSceneAdmission::new(
            control.clone(),
            1 << 20,
        )));
        control
            .cancellation_token()
            .store(true, std::sync::atomic::Ordering::Release);
        assert!(pass.export_result().is_err());
    }
}
