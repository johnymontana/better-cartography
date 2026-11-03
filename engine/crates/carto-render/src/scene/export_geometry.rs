//! Export admission around the ordinary geometry equations. Marker placement
//! shares the canvas walk, with a checked sink before every replicated path.
use super::*;
use crate::export_admission::ExportSceneAdmission;

pub(super) fn push(
    group: &mut Group,
    geom: &Geometry<f64>,
    layers: &[ResolvedLayer],
    vp: &Viewport,
    fref: FeatureRef,
    admission: &ExportSceneAdmission,
) -> Result<(), RenderError> {
    let mut admitted_passes = Vec::new();
    admission.reserve(&mut admitted_passes, layers.len(), "symbol passes")?;
    append_passes(layers, &mut admitted_passes);
    for pass in admitted_passes {
        push_checked(group, geom, &pass, vp, fref, admission)?;
    }
    Ok(())
}
fn push_checked(
    group: &mut Group,
    geom: &Geometry<f64>,
    pass: &Pass,
    vp: &Viewport,
    fref: FeatureRef,
    a: &ExportSceneAdmission,
) -> Result<(), RenderError> {
    a.check()?;
    if let Geometry::GeometryCollection(gc) = geom {
        for g in &gc.0 {
            push_checked(group, g, pass, vp, fref, a)?;
        }
        return Ok(());
    }
    // Count from parsed, already row-admitted geometry before reshape or path
    // copies. Chaikin doubles per pass; offset bevels at most double again.
    let mut admitted_coordinates = true;
    visit_coords(geom, &mut |c| {
        let p = vp.to_px(c.x, c.y);
        admitted_coordinates &= p
            .iter()
            .all(|v| v.is_finite() && v.abs() <= 1_073_741_824.0);
    });
    if !admitted_coordinates {
        return Err(RenderError::Build(
            "export geometry exceeds finite page-coordinate bounds".into(),
        ));
    }
    if pass.fill.is_none()
        && pass.marker.is_none()
        && pass.hatch.is_none()
        && let Some(line) = pass.stroke.filter(|line| line.is_plain())
    {
        let lines = match geom {
            Geometry::LineString(line) => Some(std::slice::from_ref(line)),
            Geometry::MultiLineString(lines) => Some(lines.0.as_slice()),
            _ => None,
        };
        if let Some(lines) = lines {
            return plain_lines(group, lines, line, vp, fref, a);
        }
    }
    let smooth = pass
        .marker
        .map(|m| match m {
            PassMarker::Shape(m) => m.smooth,
            PassMarker::Svg(m, _) => m.smooth,
        })
        .or_else(|| pass.stroke.map(|s| s.smooth))
        .unwrap_or(0);
    let n = vertex_count(geom).max(4) as u64;
    let expanded = n
        .checked_mul(1u64.checked_shl(u32::from(smooth)).unwrap_or(u64::MAX))
        .and_then(|n| n.checked_mul(2))
        .ok_or_else(|| RenderError::Build("export smoothing size overflow".into()))?;
    // Includes all smoothing generations, projected/offset copies, path growth,
    // arrows, clip copies and group items. Paint dash/gradient clones are below.
    a.charge(
        expanded
            .checked_mul(512)
            .and_then(|n| n.checked_add(4096))
            .ok_or_else(|| RenderError::Build("export geometry size overflow".into()))?,
        "geometry smoothing/path expansion",
    )?;
    if let Some(marker) = pass.marker {
        return marker_geometry(group, geom, marker, vp, fref, a);
    }
    let paint_bytes = pass
        .stroke
        .map_or(0, |s| s.stroke.dash.as_ref().map_or(0, |d| d.len() * 16));
    a.charge(paint_bytes as u64 + 2048, "path paint")?;
    if let Some(hatch) = pass.hatch {
        let mut bounds = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        visit_coords(geom, &mut |c| {
            let p = vp.to_px(c.x, c.y);
            if p.iter().all(|v| v.is_finite()) {
                bounds[0] = bounds[0].min(p[0]);
                bounds[1] = bounds[1].min(p[1]);
                bounds[2] = bounds[2].max(p[0]);
                bounds[3] = bounds[3].max(p[1]);
            }
        });
        if bounds.iter().all(|v| v.is_finite()) {
            let count =
                crate::hatch::command_count(bounds, hatch.spacing, hatch.angle_deg, hatch.cross);
            a.charge(count as u64 * 64, "hatch path expansion")?;
        }
    }
    push_pass(group, geom, pass, vp, fref);
    Ok(())
}

/// Unlike the generic smoothing/offset/arrow bound, a plain line allocates one
/// retained command buffer and one reusable projected-part buffer. The shared
/// builder cannot grow either after these checked, fallible reservations.
fn plain_lines(
    group: &mut Group,
    lines: &[LineString<f64>],
    line: &LineSymbol,
    vp: &Viewport,
    fref: FeatureRef,
    a: &ExportSceneAdmission,
) -> Result<(), RenderError> {
    if !lines.iter().any(|part| part.0.len() >= 2) {
        return a.check();
    }
    let mut total = 0usize;
    let mut longest = 0usize;
    for part in lines {
        total = total
            .checked_add(part.0.len())
            .ok_or_else(|| RenderError::Build("export line size overflow".into()))?;
        longest = longest.max(part.0.len());
    }
    let mut buffers = PlainLineBuffers::default();
    a.reserve(&mut buffers.path.commands, total, "plain line commands")?;
    a.reserve(&mut buffers.points, longest, "plain line projected part")?;
    reserve_plain_item(&mut group.items, a)?;
    let path = plain_line_path(lines, vp, buffers);
    push_line_path(group, path, &line.stroke, fref);
    Ok(())
}

/// Reserving exactly one slot per feature would repeatedly charge a whole
/// growing Vec. Geometric growth bounds the cumulative reservations linearly.
/// `reserve` charges twice the target capacity plus slack, covering both the
/// old and new backing stores during reallocation; Item holds the solid paint
/// and Path/Stroke headers inline, with no additional cloned heap payload.
fn reserve_plain_item(items: &mut Vec<Item>, a: &ExportSceneAdmission) -> Result<(), RenderError> {
    if items.len() < items.capacity() {
        return a.check();
    }
    let target = items
        .capacity()
        .checked_mul(2)
        .map(|capacity| capacity.max(4))
        .ok_or_else(|| RenderError::Build("export item capacity overflow".into()))?;
    a.reserve(items, target - items.len(), "plain line group items")
}
fn visit_coords(geom: &Geometry<f64>, f: &mut impl FnMut(&Coord<f64>)) {
    match geom {
        Geometry::Point(p) => f(&p.0),
        Geometry::MultiPoint(p) => p.0.iter().for_each(|p| f(&p.0)),
        Geometry::LineString(l) => l.0.iter().for_each(f),
        Geometry::MultiLineString(m) => m.0.iter().flat_map(|l| &l.0).for_each(f),
        Geometry::Polygon(p) => std::iter::once(p.exterior())
            .chain(p.interiors())
            .flat_map(|r| &r.0)
            .for_each(f),
        Geometry::MultiPolygon(m) => {
            m.0.iter()
                .flat_map(|p| std::iter::once(p.exterior()).chain(p.interiors()))
                .flat_map(|r| &r.0)
                .for_each(f)
        }
        Geometry::Line(l) => {
            f(&l.start);
            f(&l.end);
        }
        Geometry::Rect(r) => {
            f(&r.min());
            f(&r.max());
        }
        Geometry::Triangle(t) => {
            f(&t.v1());
            f(&t.v2());
            f(&t.v3());
        }
        Geometry::GeometryCollection(c) => c.0.iter().for_each(|g| visit_coords(g, f)),
    }
}
fn emit(
    group: &mut Group,
    marker: PassMarker,
    anchor: Anchor,
    fref: FeatureRef,
    a: &ExportSceneAdmission,
) -> Result<(), RenderError> {
    if !marker.reach().is_finite()
        || marker.reach().abs() > 1_048_576.0
        || anchor.at.iter().any(|v| !v.is_finite())
        || !anchor.direction.is_finite()
    {
        return Err(RenderError::Build(
            "export marker placement exceeds finite page bounds".into(),
        ));
    }
    let bytes = match marker {
        PassMarker::Shape(m) => {
            2048 + m
                .stroke
                .as_ref()
                .and_then(|s| s.dash.as_ref())
                .map_or(0, |d| d.len() as u64 * 16)
        }
        PassMarker::Svg(_, symbol) => super::export_assets::symbol_bytes(symbol)?.saturating_mul(3),
    };
    a.charge(bytes, "marker path replication")?;
    a.reserve(&mut group.items, 1, "marker group entries")?;
    push_markers(group, marker, &[anchor], fref);
    Ok(())
}
fn line_markers(
    group: &mut Group,
    parts: &[Vec<[f32; 2]>],
    marker: PassMarker,
    vp: &Viewport,
    fref: FeatureRef,
    a: &ExportSceneAdmission,
) -> Result<(), RenderError> {
    let reach = marker.reach();
    if !reach.is_finite() || reach.abs() > 1_048_576.0 {
        return Err(RenderError::Build(
            "export marker reach exceeds finite 1M-point bound".into(),
        ));
    }
    let (w, h) = (vp.width_px as f32, vp.height_px as f32);
    let clip = [-w - reach, -h - reach, 2.0 * w + reach, 2.0 * h + reach];
    for line in parts {
        a.check()?;
        // Exact-index marker walk requires cumulative distance/spacing below
        // 2^52. This stricter physical-page bound also rejects overflow before
        // midpoint/offset arithmetic, and does not depend on output DPI.
        if line
            .iter()
            .flatten()
            .any(|v| !v.is_finite() || v.abs() > 1_073_741_824.0)
            || line.len() > 1_048_576
        {
            return Err(RenderError::Build(
                "export marker path exceeds admitted coordinate/work bounds".into(),
            ));
        }
        match marker.placement() {
            MarkerPlacement::Vertices => {
                let closed = line.len() > 2 && line.first() == line.last();
                for &at in &line[..line.len() - usize::from(closed)] {
                    a.check()?;
                    if at[0] >= clip[0] && at[0] <= clip[2] && at[1] >= clip[1] && at[1] <= clip[3]
                    {
                        emit(group, marker, Anchor { at, direction: 0.0 }, fref, a)?;
                    }
                }
            }
            MarkerPlacement::Interval {
                spacing, offset, ..
            } => {
                if !spacing.is_finite() || !offset.is_finite() {
                    return Err(RenderError::Build(
                        "export marker spacing/offset must be finite".into(),
                    ));
                }
                markers::visit_along(
                    line,
                    spacing as f32,
                    offset as f32,
                    &clip,
                    &mut || a.charge(1, "marker placement work"),
                    &mut |anchor| emit(group, marker, anchor, fref, a),
                )?;
            }
            MarkerPlacement::Point => {}
        }
    }
    Ok(())
}
fn marker_geometry(
    group: &mut Group,
    geom: &Geometry<f64>,
    marker: PassMarker,
    vp: &Viewport,
    fref: FeatureRef,
    a: &ExportSceneAdmission,
) -> Result<(), RenderError> {
    match geom {
        Geometry::Point(p) => emit(
            group,
            marker,
            Anchor {
                at: vp.to_px(p.x(), p.y()),
                direction: 0.0,
            },
            fref,
            a,
        ),
        Geometry::MultiPoint(mp) => {
            for p in &mp.0 {
                emit(
                    group,
                    marker,
                    Anchor {
                        at: vp.to_px(p.x(), p.y()),
                        direction: 0.0,
                    },
                    fref,
                    a,
                )?;
            }
            Ok(())
        }
        Geometry::LineString(l) => {
            marker_lines(group, std::slice::from_ref(l), marker, vp, fref, a)
        }
        Geometry::MultiLineString(m) => marker_lines(group, &m.0, marker, vp, fref, a),
        Geometry::Polygon(p) => {
            marker_polygons(group, std::slice::from_ref(p), marker, vp, fref, a)
        }
        Geometry::MultiPolygon(m) => marker_polygons(group, &m.0, marker, vp, fref, a),
        Geometry::Line(l) => marker_lines(
            group,
            &[LineString::from(vec![l.start, l.end])],
            marker,
            vp,
            fref,
            a,
        ),
        Geometry::Rect(r) => marker_polygons(group, &[r.to_polygon()], marker, vp, fref, a),
        Geometry::Triangle(t) => marker_polygons(group, &[t.to_polygon()], marker, vp, fref, a),
        Geometry::GeometryCollection(gc) => {
            for g in &gc.0 {
                marker_geometry(group, g, marker, vp, fref, a)?;
            }
            Ok(())
        }
    }
}
fn marker_lines(
    group: &mut Group,
    lines: &[LineString<f64>],
    marker: PassMarker,
    vp: &Viewport,
    fref: FeatureRef,
    a: &ExportSceneAdmission,
) -> Result<(), RenderError> {
    let parts: Vec<_> = lines
        .iter()
        .map(|l| marker.reshape(ring_px(&l.0, vp), false))
        .collect();
    if marker.placement() == MarkerPlacement::Point {
        if let Some(anchor) = parts
            .iter()
            .max_by(|a, b| markers::length(a).total_cmp(&markers::length(b)))
            .and_then(|line| markers::midpoint(line))
        {
            emit(
                group,
                marker,
                Anchor {
                    direction: 0.0,
                    ..anchor
                },
                fref,
                a,
            )?;
        }
        Ok(())
    } else {
        line_markers(group, &parts, marker, vp, fref, a)
    }
}
fn marker_polygons(
    group: &mut Group,
    polys: &[Polygon<f64>],
    marker: PassMarker,
    vp: &Viewport,
    fref: FeatureRef,
    a: &ExportSceneAdmission,
) -> Result<(), RenderError> {
    if marker.placement() != MarkerPlacement::Point {
        let parts: Vec<_> = polys
            .iter()
            .flat_map(|p| std::iter::once(p.exterior()).chain(p.interiors()))
            .map(|r| marker.reshape(ring_px(&r.0, vp), true))
            .collect();
        return line_markers(group, &parts, marker, vp, fref, a);
    }
    let view = [0.0, 0.0, vp.width_px as f32, vp.height_px as f32];
    let mut largest = None;
    let mut largest_area = f32::NEG_INFINITY;
    for p in polys {
        a.check()?;
        let exterior = carto_labels::clip_ring(&ring_px(&p.exterior().0, vp), &view);
        if exterior.len() < 3 {
            continue;
        }
        let mut rings = vec![exterior];
        rings.extend(
            p.interiors()
                .iter()
                .map(|r| carto_labels::clip_ring(&ring_px(&r.0, vp), &view))
                .filter(|r| r.len() >= 3),
        );
        let area = carto_labels::ring_area(&rings[0])
            - rings[1..]
                .iter()
                .map(|r| carto_labels::ring_area(r))
                .sum::<f32>();
        if area.total_cmp(&largest_area).is_ge() {
            largest = Some(rings);
            largest_area = area;
        }
    }
    if let Some(rings) = largest {
        // Wired to the bounded shared label pole routine, preserving its
        // tolerance/point selection rather than adding a second algorithm.
        let at = carto_labels::pole_bounded(&rings, &mut |bytes| {
            a.charge(bytes, "polygon marker pole")
                .map_err(|e| e.to_string())
        })
        .map_err(RenderError::Build)?;
        if let Some(at) = at {
            emit(group, marker, Anchor { at, direction: 0.0 }, fref, a)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::display_list::{LineCap, LineJoin, PathCmd};

    fn plain_stroke() -> LineSymbol {
        LineSymbol {
            stroke: Stroke::new(Color::BLACK, 1.),
            offset: 0.,
            smooth: 0,
            arrows: None,
        }
    }

    fn line_view() -> Viewport {
        Viewport {
            extent: Bbox::new(0., 0., 100., 100.),
            width_px: 100,
            height_px: 100,
        }
    }

    #[test]
    fn plain_lines_preserve_literal_parts_stroke_and_canvas_ir() {
        let vp = line_view();
        let cases = [
            (
                Geometry::LineString(LineString::from(vec![(0., 0.), (50., 100.), (100., 0.)])),
                vec![
                    PathCmd::MoveTo([0., 100.]),
                    PathCmd::LineTo([50., 0.]),
                    PathCmd::LineTo([100., 100.]),
                ],
            ),
            (
                Geometry::MultiLineString(geo_types::MultiLineString(vec![
                    LineString::new(vec![]),
                    LineString::from(vec![(5., 5.)]),
                    LineString::from(vec![(10., 20.), (30., 40.)]),
                    LineString::from(vec![(90., 0.), (100., 100.)]),
                ])),
                vec![
                    PathCmd::MoveTo([10., 80.]),
                    PathCmd::LineTo([30., 60.]),
                    PathCmd::MoveTo([90., 100.]),
                    PathCmd::LineTo([100., 0.]),
                ],
            ),
        ];
        for (geom, commands) in cases {
            for width in [0., 0.35, 9.] {
                let mut line = plain_stroke();
                line.stroke.width = width;
                line.stroke.cap = LineCap::Square;
                line.stroke.join = LineJoin::Bevel;
                let expected_stroke = line.stroke.clone();
                let layers = [ResolvedLayer::Stroke(line)];
                let f = feature();
                let mut normal = Group::default();
                push_geometry(&mut normal, &geom, &layers, &vp, f);
                let mut bounded = Group::default();
                push(&mut bounded, &geom, &layers, &vp, f, &admission(32 << 20)).unwrap();
                assert_eq!(bounded, normal);
                assert_eq!(bounded.items.len(), 1);
                let Item::Path(path) = &bounded.items[0] else {
                    panic!("plain line must remain a path")
                };
                assert_eq!(path.path.commands, commands);
                assert_eq!(path.stroke, Some(expected_stroke));
                assert_eq!(path.feature, Some(f));
                assert!(path.fill.is_none());
            }
        }
    }

    #[test]
    fn many_plain_features_fit_without_losing_items_or_quadratic_group_charges() {
        let vp = line_view();
        let geom = Geometry::LineString(LineString::from(vec![(1., 2.), (99., 98.)]));
        let layers = [ResolvedLayer::Stroke(plain_stroke())];
        let a = admission(32 << 20);
        let mut bounded = Group::default();
        let mut normal = Group::default();
        let mut f = feature();
        for id in 0..4096 {
            f.feature_id = id;
            push_geometry(&mut normal, &geom, &layers, &vp, f);
            push(&mut bounded, &geom, &layers, &vp, f, &a).unwrap();
        }
        // The former generic charge was already40MiB before labels/paints.
        assert!(bounded.items.len() * (4 * 1024 + 6144) > 32 << 20);
        assert_eq!(bounded, normal);
        assert_eq!(bounded.items.len(), 4096);
        assert!(a.used() < 32 << 20);

        let storage = admission(32 << 20);
        let mut items = Vec::new();
        for _ in 0..4096 {
            reserve_plain_item(&mut items, &storage).unwrap();
            items.push(Item::Group(Group::default()));
        }
        // Geometric target capacities sum to less than4N; reserve admits
        // twice each target plus8 slots at each of at most usize::BITS grows.
        let bound = (8 * items.len() + 8 * usize::BITS as usize) * std::mem::size_of::<Item>();
        assert!(storage.used() <= bound as u64);

        let overflow = admission(32 << 20);
        let mut commands = Vec::<PathCmd>::new();
        let error = overflow
            .reserve(&mut commands, usize::MAX, "plain line commands")
            .unwrap_err();
        assert!(error.to_string().contains("capacity overflow"));
        assert_eq!(commands.capacity(), 0);
        assert_eq!(overflow.used(), 0);
    }

    #[test]
    fn plain_replicated_paths_still_exhaust_the_same_scene_allowance() {
        let geom = Geometry::LineString(LineString::from(
            (0..20_000)
                .map(|i| (f64::from(i % 2), f64::from(i % 3)))
                .collect::<Vec<_>>(),
        ));
        let layers = vec![ResolvedLayer::Stroke(plain_stroke()); 32];
        let mut output = Group::default();
        let a = admission(32 << 20);
        let error = push(&mut output, &geom, &layers, &line_view(), feature(), &a).unwrap_err();
        assert!(error.to_string().contains("scene expansion budget"));
        assert!(!output.items.is_empty() && output.items.len() < 32);
        assert!(a.used() <= 32 << 20);
    }

    #[test]
    fn heavy_line_styles_keep_generic_refusal_and_cancel_keeps_output_empty() {
        let geom = Geometry::LineString(LineString::from(
            (0..1000)
                .map(|i| (f64::from(i % 100), 50.))
                .collect::<Vec<_>>(),
        ));
        let mut plain = Group::default();
        push(
            &mut plain,
            &geom,
            &[ResolvedLayer::Stroke(plain_stroke())],
            &line_view(),
            feature(),
            &admission(128 << 10),
        )
        .unwrap();
        assert_eq!(plain.items.len(), 1);
        for variant in 0..5 {
            let mut line = plain_stroke();
            match variant {
                0 => line.smooth = 1,
                1 => line.offset = 1.,
                2 => line.arrows = Some(Arrows::default()),
                3 => line.stroke.dash = Some(vec![1., 2.]),
                _ => {
                    line.stroke.paint.gradient = Some(Box::new(Gradient {
                        kind: GradientKind::Linear {
                            start: [0., 0.],
                            end: [1., 1.],
                        },
                        stops: vec![GradientStop {
                            offset: 0.,
                            color: Color::BLACK,
                        }],
                        units: GradientUnits::Bounds,
                    }));
                }
            }
            let mut output = Group::default();
            let error = push(
                &mut output,
                &geom,
                &[ResolvedLayer::Stroke(line)],
                &line_view(),
                feature(),
                &admission(128 << 10),
            )
            .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("geometry smoothing/path expansion")
            );
            assert!(output.items.is_empty());
        }
        let control = carto_terrain::TerrainReadControl::new(64 << 20).unwrap();
        control.cancel();
        let cancelled = ExportSceneAdmission::new(control, 32 << 20);
        let mut output = Group::default();
        assert!(
            push(
                &mut output,
                &geom,
                &[ResolvedLayer::Stroke(plain_stroke())],
                &line_view(),
                feature(),
                &cancelled,
            )
            .is_err()
        );
        assert!(output.items.is_empty());
        assert_eq!(cancelled.used(), 0);
    }

    fn admission(limit: u64) -> ExportSceneAdmission {
        ExportSceneAdmission::new(
            carto_terrain::TerrainReadControl::new(64 << 20).unwrap(),
            limit,
        )
    }
    fn marker() -> ResolvedLayer {
        ResolvedLayer::Marker(Marker {
            shape: MarkerShape::Star,
            size: 3.,
            fill: Color::BLACK.into(),
            stroke: None,
            rotation: 17.,
            placement: MarkerPlacement::Interval {
                spacing: 7.,
                offset: 1.,
                align: true,
            },
            offset: 2.,
            smooth: 1,
        })
    }
    fn feature() -> FeatureRef {
        FeatureRef {
            layer: carto_core::LayerId::new(),
            feature_id: 1,
        }
    }
    #[test]
    fn admitted_export_markers_equal_canvas_and_expansion_refuses_before_publication() {
        let vp = Viewport {
            extent: Bbox::new(0., 0., 100., 100.),
            width_px: 100,
            height_px: 100,
        };
        let geom = Geometry::LineString(LineString::from(vec![(1., 40.), (50., 70.), (99., 45.)]));
        let layers = vec![marker()];
        let f = feature();
        let mut normal = Group::default();
        push_geometry(&mut normal, &geom, &layers, &vp, f);
        let mut bounded = Group::default();
        push(&mut bounded, &geom, &layers, &vp, f, &admission(1 << 20)).unwrap();
        assert_eq!(normal, bounded);
        let mut dense = layers;
        let ResolvedLayer::Marker(m) = &mut dense[0] else {
            unreachable!()
        };
        m.placement = MarkerPlacement::Interval {
            spacing: 0.001,
            offset: 0.,
            align: true,
        };
        m.smooth = 0;
        m.offset = 0.;
        let mut output = Group::default();
        let err = push(&mut output, &geom, &dense, &vp, f, &admission(32 << 10)).unwrap_err();
        assert!(err.to_string().contains("budget"));
        assert!(output.items.len() < 32);
    }
    #[test]
    fn equal_polygon_parts_preserve_canvas_last_maximum_marker() {
        let vp = Viewport {
            extent: Bbox::new(0., 0., 100., 100.),
            width_px: 100,
            height_px: 100,
        };
        let square = |x| {
            Polygon::new(
                LineString::from(vec![
                    (x, 10.),
                    (x + 10., 10.),
                    (x + 10., 20.),
                    (x, 20.),
                    (x, 10.),
                ]),
                vec![],
            )
        };
        let geom = Geometry::MultiPolygon(geo_types::MultiPolygon(vec![square(10.), square(70.)]));
        let mut layer = marker();
        let ResolvedLayer::Marker(m) = &mut layer else {
            unreachable!()
        };
        m.placement = MarkerPlacement::Point;
        m.smooth = 0;
        m.offset = 0.;
        let mut normal = Group::default();
        let f = feature();
        push_geometry(&mut normal, &geom, std::slice::from_ref(&layer), &vp, f);
        let mut bounded = Group::default();
        push(&mut bounded, &geom, &[layer], &vp, f, &admission(1 << 20)).unwrap();
        assert_eq!(normal, bounded);
        let Item::Path(path) = &bounded.items[0] else {
            panic!()
        };
        assert!(path.path.bounds().unwrap()[0] > 60.);
    }

    #[test]
    fn cancelled_or_excessive_smoothing_never_enters_expansion() {
        let vp = Viewport {
            extent: Bbox::new(0., 0., 10., 10.),
            width_px: 10,
            height_px: 10,
        };
        let geom = Geometry::LineString(LineString::from(vec![(0., 0.), (1., 1.)]));
        let mut layers = vec![marker()];
        let ResolvedLayer::Marker(m) = &mut layers[0] else {
            unreachable!()
        };
        m.smooth = 63;
        let mut output = Group::default();
        assert!(
            push(
                &mut output,
                &geom,
                &layers,
                &vp,
                feature(),
                &admission(1 << 20)
            )
            .is_err()
        );
        assert!(output.is_empty());
        let control = carto_terrain::TerrainReadControl::new(1 << 20).unwrap();
        control.cancel();
        let a = ExportSceneAdmission::new(control, 1 << 20);
        assert!(push(&mut output, &geom, &[marker()], &vp, feature(), &a).is_err());
        assert!(output.is_empty());
    }
}
