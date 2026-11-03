//! Per-feature overrides in the scene (#876; `carto_core::feature_override`).
//!
//! A layer's layer-wide overrides are looked up once per fragment, in one
//! query counting matches and resolving unique keys ([`by_rowid`]). The
//! appearance of externally duplicated keys is resolved for drawn rows. A layer without
//! overrides runs none and draws exactly as before. Each feature is then
//! drawn as its rule resolves it, and after that: recoloured
//! ([`recolour`]), left out with its label when hidden, or moved by its
//! offset in a group of its own ([`push_moved`]); labels never move. A map
//! frame draws its own overrides because `page::frame` folds them over the
//! layer-wide ones in a copy of the project before it builds its scene.
//!
//! [`rule_symbol`] is what `feature.override.get` reports as a feature's
//! rule value: the colours its rule gives it, resolved by the same
//! [`SymbolTemplate`] the scene draws with, so there is no second
//! evaluator.

use std::borrow::Cow;
use std::collections::HashMap;

use carto_core::display_list::{Group, IDENTITY_TRANSFORM, Item, Paint};
use carto_core::{Assets, Color, FeatureOverride, Layer, LayerKind, VectorSource};
use carto_data::Database;
use carto_data::style_query::{RenderParams, TableSource};

use super::{
    ResolvedLayer, ResolvedSymbol, SymbolTemplate, Viewport, map_scale_denominator, query_rule,
};
use crate::RenderError;

#[derive(Default)]
pub(super) struct ResolvedOverrides<'a> {
    pub appearance: HashMap<i64, &'a FeatureOverride>,
    duplicate_appearance: HashMap<&'a str, &'a FeatureOverride>,
    pub paths: Vec<(i64, &'a carto_core::feature_override::GeometryOverride)>,
}

/// Resolve unique rowids and record duplicated appearance keys. Empty,
/// without a query, when the layer
/// has none. A tile layer has no keys, and a key column the table no
/// longer has keys nothing: either draws the layer without its overrides,
/// with a warning.
pub(super) fn by_rowid<'a>(
    db: &Database,
    layer: &'a Layer,
    table: &str,
    tiles: bool,
    warnings: &mut Vec<String>,
) -> Result<ResolvedOverrides<'a>, RenderError> {
    let overrides = &layer.feature_overrides;
    if overrides.layer.is_empty() {
        return Ok(ResolvedOverrides::default());
    }
    if tiles {
        warnings.push(format!(
            "layer “{}”: a tile layer has no feature keys, so its feature overrides are not drawn",
            layer.name
        ));
        return Ok(ResolvedOverrides::default());
    }
    let column = overrides.key_column.as_deref();
    if let Some(column) = column
        && !db.describe(table)?.iter().any(|c| c.name == column)
    {
        warnings.push(format!(
            "layer “{}”: its feature overrides are keyed by column “{column}”, which its table \
             does not have, so they are not drawn",
            layer.name
        ));
        return Ok(ResolvedOverrides::default());
    }
    let mut keys = Vec::new();
    db.reserve_export_row_storage(&mut keys, overrides.layer.len())?;
    keys.extend(overrides.layer.keys().map(String::as_str));
    let mut resolved = ResolvedOverrides::default();
    for (key, id, count) in db.feature_key_counts(table, column, &keys)? {
        let Some((stored_key, value)) = overrides.layer.get_key_value(&key) else {
            continue;
        };
        if count == 1 {
            if value.has_appearance() {
                resolved.appearance.insert(id, value);
            }
            if let Some(path) = &value.geometry {
                resolved.paths.push((id, path));
            }
        } else {
            if value.has_appearance() {
                resolved.duplicate_appearance.insert(stored_key, value);
            }
            if value.geometry.is_some() {
                warnings.push(format!("layer “{}”: key “{key}” now matches multiple rows, so its edited geometry is held back",layer.name));
            }
        }
    }
    Ok(resolved)
}

impl ResolvedOverrides<'_> {
    /// Preserve the appearance of externally duplicated keys without ever
    /// materializing IDs or strings for all their source rows. Geometry uses
    /// only the unique-key aggregates. The vertex budget has already selected
    /// the features that will draw in this map/frame.
    pub(super) fn resolve_visible_duplicates(
        &mut self,
        db: &Database,
        table: &str,
        column: Option<&str>,
        ids: impl Iterator<Item = i64>,
    ) -> Result<(), RenderError> {
        let Some(column) = column.filter(|_| !self.duplicate_appearance.is_empty()) else {
            return Ok(());
        };
        let mut ids = ids;
        let mut chunk = Vec::new();
        db.reserve_export_row_storage(&mut chunk, 128)?;
        loop {
            chunk.clear();
            chunk.extend(ids.by_ref().take(128));
            if chunk.is_empty() {
                return Ok(());
            }
            for (key, id) in db.visible_feature_keys(table, column, &chunk)? {
                if let Some(value) = self.duplicate_appearance.get(key.as_str()) {
                    self.appearance.insert(id, *value);
                }
            }
        }
    }
}

/// `symbol` with `o`'s colours: `fill` for its fills (a gradient fill
/// becomes solid), hatches and marker fills, `stroke` for its strokes and
/// marker outlines. Pattern fills and labels keep theirs. Borrowed when `o`
/// recolours nothing.
pub(super) fn recolour<'a>(
    symbol: Cow<'a, ResolvedSymbol>,
    o: Option<&FeatureOverride>,
) -> Cow<'a, ResolvedSymbol> {
    let Some(o) = o.filter(|o| o.recolours()) else {
        return symbol;
    };
    let mut symbol = symbol.into_owned();
    for layer in &mut symbol.layers {
        match layer {
            ResolvedLayer::Fill(paint) => {
                if let Some(c) = o.fill {
                    *paint = Paint::from(c);
                }
            }
            ResolvedLayer::Hatch(h) => {
                if let Some(c) = o.fill {
                    h.color = c;
                }
            }
            ResolvedLayer::Stroke(line) => {
                if let Some(c) = o.stroke {
                    line.stroke.paint = Paint::from(c);
                }
            }
            ResolvedLayer::Marker(m) => {
                if let Some(c) = o.fill {
                    m.fill = Paint::from(c);
                }
                if let (Some(c), Some(s)) = (o.stroke, m.stroke.as_mut()) {
                    s.paint = Paint::from(c);
                }
            }
            ResolvedLayer::SvgMarker(m) => {
                if o.fill.is_some() {
                    m.fill = o.fill;
                }
                if o.stroke.is_some() {
                    m.stroke = o.stroke;
                }
            }
            ResolvedLayer::Pattern(_) | ResolvedLayer::Knockout { .. } | ResolvedLayer::Label => {}
        }
    }
    Cow::Owned(symbol)
}

/// The offset of `o` as a group translation, in points; `None` for none.
/// In a turned scene (#895) it is turned by `turn_deg` degrees clockwise,
/// the view's rotation negated, so that once the scene is turned it lies
/// along the frame box's axes as given (ADR 0015: a view rotation moves a
/// geo-anchored item with the map but does not turn its offset).
pub(super) fn offset_of(o: Option<&FeatureOverride>, turn_deg: Option<f64>) -> Option<[f32; 2]> {
    let [dx, dy] = o?.offset_pt?;
    if dx == 0.0 && dy == 0.0 {
        return None;
    }
    let [dx, dy] = match turn_deg {
        Some(deg) => {
            let [a, b, c, d, ..] = carto_core::art::transform::rotation(deg);
            [a * dx + c * dy, b * dx + d * dy]
        }
        None => [dx, dy],
    };
    Some([dx as f32, dy as f32])
}

/// Draw one feature's items into `group` with `push`: straight in, or,
/// with an `offset`, in a group of their own translated by it (points, y
/// down, ADR 0015), which is left out when it holds nothing.
pub(super) fn push_moved(
    group: &mut Group,
    offset: Option<[f32; 2]>,
    push: impl FnOnce(&mut Group) -> Result<(), RenderError>,
) -> Result<(), RenderError> {
    let Some([dx, dy]) = offset else {
        return push(group);
    };
    let mut moved = Group {
        transform: [1.0, 0.0, 0.0, 1.0, dx, dy],
        ..Group::default()
    };
    debug_assert_ne!(moved.transform, IDENTITY_TRANSFORM);
    push(&mut moved)?;
    if !moved.is_empty() {
        group.push(Item::Group(moved));
    }
    Ok(())
}

/// What a feature's rule gives it (#876): the rule that draws it on top
/// (the last in rule order whose scale range and filter take it) and the
/// colours that rule resolves for it, before any override.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RuleSymbol {
    /// The rule's name; `None` when no rule draws the feature at the scale.
    pub rule: Option<String>,
    /// The colour of its first fill, hatch or marker fill.
    pub fill: Option<Color>,
    /// The colour of its first stroke or marker outline.
    pub stroke: Option<Color>,
}

/// The [`RuleSymbol`] of feature `rowid` of table-backed vector layer
/// `layer` at the scale `vp` gives (`map_scale_denominator`), read with
/// each rule's own query restricted to that row and resolved through
/// [`SymbolTemplate`], as the scene does. The default for a layer that does
/// not read a table.
pub fn rule_symbol(
    db: &Database,
    project: &carto_core::Project,
    layer: &Layer,
    vp: &Viewport,
    rowid: i64,
) -> Result<RuleSymbol, RenderError> {
    rule_symbol_with_geometry(db, project, layer, vp, rowid, None)
}

/// Resolve the drawing rule using the same projection and edited path as its
/// map/frame draw, including features moved across the projection domain.
pub fn rule_symbol_with_geometry(
    db: &Database,
    project: &carto_core::Project,
    layer: &Layer,
    vp: &Viewport,
    rowid: i64,
    geometry: Option<&carto_core::feature_override::GeometryOverride>,
) -> Result<RuleSymbol, RenderError> {
    let LayerKind::Vector {
        source:
            VectorSource::Table {
                table,
                geometry_column,
                crs,
                ..
            },
        style,
        ..
    } = &layer.kind
    else {
        return Ok(RuleSymbol::default());
    };
    let source_crs = crs.to_auth_string();
    let target_crs = project.crs.to_auth_string();
    let selection = format!("rowid = {rowid}");
    let source = TableSource {
        table,
        geometry_column,
        crs: &source_crs,
        generalized: None,
        extra_where: Some(&selection),
        feature_id_column: None,
        tile_geometry: false,
    };
    let params = RenderParams {
        target_crs: &target_crs,
        scale_denominator: map_scale_denominator(project, vp),
        view_bbox: vp.extent,
        window: None,
    };
    let edits = carto_data::style_query::RepresentationQuery::for_table(
        db,
        &source,
        geometry.into_iter().map(|g| (rowid, g)),
    )?;
    let assets = Assets::new();
    let mut warnings = Vec::new();
    let mut found = RuleSymbol::default();
    for rule in style
        .rules
        .iter()
        .filter(|r| r.applies_at(params.scale_denominator))
    {
        let (rows, slots) = query_rule(
            db,
            &layer.name,
            rule,
            &source,
            &params,
            edits.as_ref(),
            &mut warnings,
        )?;
        let Some(row) = rows.first() else {
            continue;
        };
        let mut template = SymbolTemplate::new(&rule.symbol, &slots, &assets);
        let symbol = template.resolve(&row.values);
        let mut fill = None;
        let mut stroke = None;
        for layer in &symbol.layers {
            let (f, s) = match layer {
                ResolvedLayer::Fill(p) => (Some(p.color), None),
                ResolvedLayer::Hatch(h) => (Some(h.color), None),
                ResolvedLayer::Stroke(l) => (None, Some(l.stroke.paint.color)),
                ResolvedLayer::Marker(m) => {
                    (Some(m.fill.color), m.stroke.as_ref().map(|s| s.paint.color))
                }
                ResolvedLayer::SvgMarker(m) => (m.fill, m.stroke),
                ResolvedLayer::Pattern(_)
                | ResolvedLayer::Knockout { .. }
                | ResolvedLayer::Label => (None, None),
            };
            fill = fill.or(f);
            stroke = stroke.or(s);
        }
        found = RuleSymbol {
            rule: Some(rule.name.clone()),
            fill,
            stroke,
        };
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    //! Synthetic squares (owner decision D-3): A, B and C side by side, keyed
    //! by their `code` column, filled grey, outlined black and labelled.
    use std::sync::Arc;

    use carto_core::art::{ArtKind, ArtNode, FrameView, Page};
    use carto_core::display_list::{DisplayList, PathItem, TextItem};
    use carto_core::feature_override::FeatureScope;
    use carto_core::{Bbox, Crs, Project, VectorStyle};
    use carto_terrain::TerrainReadControl;

    use super::*;
    use crate::export_admission::ExportSceneAdmission;
    use crate::page::{PageCompileOptions, compile_page};
    use crate::scene::{SceneOptions, build_export_scene, build_scene};

    const SQUARES: &str = r#"{"type":"FeatureCollection","features":[
      {"type":"Feature","properties":{"code":"A"},"geometry":{"type":"Polygon","coordinates":[[[0,0],[4,0],[4,4],[0,4],[0,0]]]}},
      {"type":"Feature","properties":{"code":"B"},"geometry":{"type":"Polygon","coordinates":[[[6,0],[10,0],[10,4],[6,4],[6,0]]]}},
      {"type":"Feature","properties":{"code":"C"},"geometry":{"type":"Polygon","coordinates":[[[12,0],[16,0],[16,4],[12,4],[12,0]]]}}
    ]}"#;

    const STYLE: &str = r##"{"rules": [{"name": "square", "symbol": {"layers": [
      {"type": "fill", "color": "#808080"},
      {"type": "stroke", "color": "#000000", "width": 1},
      {"type": "label", "text": {"sql": "code"}, "size": 10}]}}]}"##;

    const RED: Color = Color::rgb(0xcc, 0, 0);
    const BLUE: Color = Color::rgb(0, 0, 0xff);

    #[test]
    fn duplicated_geometry_key_looks_up_only_drawn_appearances_under_the_export_budget() {
        use carto_core::feature_override::{GeometryOverride, SourcePath};
        let Ok(mut db) = Database::open_in_memory() else {
            return;
        };
        db.execute_batch("CREATE TABLE codes AS SELECT 'A' AS code FROM range(50000)")
            .unwrap();
        let mut layer = Layer::vector(
            "Codes",
            VectorSource::Table {
                table: "codes".into(),
                geometry_column: "geom".into(),
                crs: Crs::WGS84,
                derived: None,
            },
            VectorStyle::default(),
        );
        layer.feature_overrides.key_column = Some("code".into());
        layer.feature_overrides.set(
            FeatureScope::Layer,
            "A",
            Some(FeatureOverride {
                fill: Some(RED),
                geometry: Some(GeometryOverride {
                    base_hash: "0".repeat(64),
                    crs: Crs::WGS84,
                    path: SourcePath::Point([0., 1.]),
                }),
                ..Default::default()
            }),
        );
        assert_eq!(
            db.feature_key_counts("codes", Some("code"), &["A"])
                .unwrap(),
            [("A".into(), 0, 50_000)]
        );
        db.set_export_row_limit(TerrainReadControl::new(64 << 20).unwrap(), 12_288);
        let mut warnings = Vec::new();
        let mut values = by_rowid(&db, &layer, "codes", false, &mut warnings).unwrap();
        assert!(values.paths.is_empty() && values.appearance.is_empty());
        assert_eq!(warnings.len(), 1);
        values
            .resolve_visible_duplicates(&db, "codes", Some("code"), [7, 49_999].into_iter())
            .unwrap();
        assert_eq!(values.appearance.len(), 2);
        assert_eq!(values.appearance[&7].fill, Some(RED));
        let error = values
            .resolve_visible_duplicates(&db, "codes", Some("code"), 0..128)
            .unwrap_err();
        assert!(error.to_string().contains("row/IR budget"));
        assert_eq!(values.appearance.len(), 2);
    }

    fn database() -> Option<Database> {
        let db = match Database::open_in_memory() {
            Ok(db) => db,
            Err(e) => {
                eprintln!("skipped: spatial extension unavailable ({e})");
                return None;
            }
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("squares.geojson");
        std::fs::write(&path, SQUARES).unwrap();
        db.import_vector(&path, "squares").unwrap();
        Some(db)
    }

    fn project(symbol_levels: bool) -> Project {
        let mut style = VectorStyle::from_json(STYLE).unwrap();
        style.symbol_levels = symbol_levels;
        let layer = Layer::vector(
            "Squares",
            VectorSource::Table {
                table: "squares".into(),
                geometry_column: "geom".into(),
                crs: Crs::WGS84,
                derived: None,
            },
            style,
        );
        let mut p = Project::new("Overrides");
        p.crs = Crs::WGS84;
        p.layers.push(layer);
        p
    }

    fn set(p: &mut Project, scope: FeatureScope, key: &str, o: FeatureOverride) {
        let overrides = &mut p.layers[0].feature_overrides;
        overrides.key_column = Some("code".into());
        overrides.set(scope, key, Some(o));
    }

    fn overridden(symbol_levels: bool) -> Project {
        let mut p = project(symbol_levels);
        set(
            &mut p,
            FeatureScope::Layer,
            "A",
            FeatureOverride {
                fill: Some(RED),
                stroke: Some(BLUE),
                ..FeatureOverride::default()
            },
        );
        set(
            &mut p,
            FeatureScope::Layer,
            "B",
            FeatureOverride {
                hidden: true,
                ..FeatureOverride::default()
            },
        );
        set(
            &mut p,
            FeatureScope::Layer,
            "C",
            FeatureOverride {
                offset_pt: Some([5.0, -3.0]),
                ..FeatureOverride::default()
            },
        );
        p
    }

    fn view() -> Viewport {
        Viewport::fit(Bbox::new(-2.0, -6.0, 18.0, 10.0), 400, 320)
    }

    /// Every path drawn for a feature, with the translation of the groups
    /// it is in.
    fn feature_paths(dl: &DisplayList) -> Vec<(i64, [f32; 2], &PathItem)> {
        fn walk<'a>(g: &'a Group, at: [f32; 2], out: &mut Vec<(i64, [f32; 2], &'a PathItem)>) {
            let at = [at[0] + g.transform[4], at[1] + g.transform[5]];
            for item in &g.items {
                match item {
                    Item::Group(child) => walk(child, at, out),
                    Item::Path(p) => {
                        if let Some(f) = p.feature {
                            out.push((f.feature_id, at, p));
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&dl.root, [0.0, 0.0], &mut out);
        out
    }

    fn labels(dl: &DisplayList) -> Vec<(String, [f32; 2])> {
        fn walk(g: &Group, out: &mut Vec<(String, [f32; 2])>) {
            for item in &g.items {
                match item {
                    Item::Group(child) => walk(child, out),
                    Item::Text(TextItem { text, origin, .. }) => out.push((text.clone(), *origin)),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        walk(&dl.root, &mut out);
        out
    }

    fn colours(
        paths: &[(i64, [f32; 2], &PathItem)],
        id: i64,
    ) -> Vec<(Option<Color>, Option<Color>)> {
        paths
            .iter()
            .filter(|(f, ..)| *f == id)
            .map(|(_, _, p)| {
                (
                    p.fill.as_ref().map(|f| f.color),
                    p.stroke.as_ref().map(|s| s.paint.color),
                )
            })
            .collect()
    }

    fn export(db: &Database, p: &Project) -> DisplayList {
        let admission = Arc::new(ExportSceneAdmission::new(
            TerrainReadControl::new(1 << 20).unwrap(),
            256 << 20,
        ));
        build_export_scene(Some(db), p, &view(), SceneOptions::default(), admission).unwrap()
    }

    /// Recolour, hide and move, in the canvas's scene and in an export's,
    /// with and without symbol levels: A takes the override's fill and
    /// stroke, B and its label are gone, C's paths sit in a group moved by
    /// exactly (5, −3) pt while its label stays put; the geometry of every
    /// path is the plain scene's.
    #[test]
    fn overrides_recolour_hide_and_move_features_in_the_scene_and_the_export() {
        let Some(db) = database() else {
            return;
        };
        for symbol_levels in [false, true] {
            let plain = build_scene(&db, &project(symbol_levels), &view()).unwrap();
            let plain_paths = feature_paths(&plain);
            assert!(
                colours(&plain_paths, 0)
                    .iter()
                    .all(|c| c.0 != Some(RED) && c.1 != Some(BLUE))
            );
            let p = overridden(symbol_levels);
            for dl in [build_scene(&db, &p, &view()).unwrap(), export(&db, &p)] {
                assert!(dl.warnings.is_empty(), "{:?}", dl.warnings);
                let paths = feature_paths(&dl);
                let a = colours(&paths, 0);
                assert!(!a.is_empty());
                assert!(a.iter().any(|c| c.0 == Some(RED)), "{a:?}");
                assert!(a.iter().any(|c| c.1 == Some(BLUE)), "{a:?}");
                assert!(
                    a.iter()
                        .all(|c| c.0.is_none_or(|f| f == RED) && c.1.is_none_or(|s| s == BLUE))
                );
                assert!(paths.iter().all(|(f, ..)| *f != 1), "B is hidden");
                let moved: Vec<_> = paths.iter().filter(|(f, ..)| *f == 2).collect();
                assert!(!moved.is_empty());
                for (_, at, path) in &moved {
                    assert_eq!(*at, [5.0, -3.0], "symbol_levels {symbol_levels}");
                    let original = plain_paths
                        .iter()
                        .find(|(f, _, q)| *f == 2 && q.fill.is_some() == path.fill.is_some())
                        .unwrap();
                    assert_eq!(original.1, [0.0, 0.0]);
                    assert_eq!(original.2.path, path.path, "the geometry is not rewritten");
                }
                let names: Vec<_> = labels(&dl);
                let plain_labels = labels(&plain);
                assert!(names.iter().all(|(t, _)| t != "B"), "{names:?}");
                let c = names.iter().find(|(t, _)| t == "C").unwrap();
                let plain_c = plain_labels.iter().find(|(t, _)| t == "C").unwrap();
                assert_eq!(c, plain_c, "a moved symbol's label stays put");
            }
        }
    }

    /// #895: in a scene turned 30° (a turned map frame's), C's offset of
    /// (5, −3) pt is turned back by the view's rotation, so once the scene
    /// is turned it lies along the box's axes exactly as given (ADR 0015's
    /// geo-anchored rule); its geometry is the plain scene's.
    #[test]
    fn a_turned_scene_keeps_an_offset_along_the_box_axes() {
        let Some(db) = database() else {
            return;
        };
        let turn = crate::SceneTurn {
            transform: carto_core::art::transform::rotation(30.0),
            box_pt: [400.0, 320.0],
            view_deg: 30.0,
            page_deg: 0.0,
        };
        let options = SceneOptions {
            turn: Some(turn),
            ..SceneOptions::default()
        };
        let dl = crate::build_scene_with(&db, &overridden(false), &view(), options).unwrap();
        let paths = feature_paths(&dl);
        let moved: Vec<_> = paths.iter().filter(|(f, ..)| *f == 2).collect();
        assert!(!moved.is_empty());
        let [a, b, c, d, ..] = turn.transform;
        for (_, at, _) in &moved {
            let [x, y] = at.map(f64::from);
            let on_box = [a * x + c * y, b * x + d * y];
            assert!(
                (on_box[0] - 5.0).abs() < 1e-5 && (on_box[1] + 3.0).abs() < 1e-5,
                "{at:?} → {on_box:?}"
            );
        }
        // Unturned, offset_of gives the offset as given.
        let o = FeatureOverride {
            offset_pt: Some([5.0, -3.0]),
            ..FeatureOverride::default()
        };
        assert_eq!(offset_of(Some(&o), None), Some([5.0, -3.0]));
        assert_eq!(
            offset_of(Some(&FeatureOverride::default()), Some(30.0)),
            None
        );
    }

    /// No override, or one whose key names no row, draws exactly the plain
    /// scene; a key column the table lacks draws it too, with a warning.
    #[test]
    fn without_a_matching_override_the_scene_is_unchanged() {
        let Some(db) = database() else {
            return;
        };
        let base = project(false);
        let plain = build_scene(&db, &base, &view()).unwrap();
        let mut p = base.clone();
        set(
            &mut p,
            FeatureScope::Layer,
            "ZZZ",
            FeatureOverride {
                fill: Some(RED),
                ..FeatureOverride::default()
            },
        );
        assert_eq!(build_scene(&db, &p, &view()).unwrap(), plain);
        p.layers[0].feature_overrides.key_column = Some("gone".into());
        let dl = build_scene(&db, &p, &view()).unwrap();
        assert_eq!(dl.root, plain.root);
        assert_eq!(dl.warnings.len(), 1, "{:?}", dl.warnings);
        assert!(dl.warnings[0].contains("“gone”"), "{:?}", dl.warnings);
    }

    /// A frame-local override draws in its frame only: not in the other
    /// frame on the page, not in the map's scene and not in its export.
    #[test]
    fn a_frame_local_override_reaches_neither_the_map_nor_another_frame() {
        let Some(db) = database() else {
            return;
        };
        let mut p = project(false);
        let frame = |name: &str| {
            let mut node = ArtNode::new(
                name,
                ArtKind::Frame {
                    w: 288.0,
                    h: 216.0,
                    view: FrameView::fixed([8.0, 2.0], 10_000_000.0),
                    clip: true,
                },
            );
            node.transform = [1.0, 0.0, 0.0, 1.0, 20.0, 20.0];
            node
        };
        let (one, two) = (frame("One"), frame("Two"));
        let one_id = one.id;
        let mut page = Page::new("Page", [595.0, 842.0]);
        page.items = vec![one, two];
        let page_id = page.id;
        p.pages.push(page);
        set(
            &mut p,
            FeatureScope::Frame(one_id),
            "A",
            FeatureOverride {
                fill: Some(RED),
                ..FeatureOverride::default()
            },
        );
        let dl = compile_page(&p, Some(&db), page_id, &PageCompileOptions::default()).unwrap();
        let in_frame = |i: usize| {
            let Item::Group(g) = &dl.root.items[i] else {
                panic!("a frame group")
            };
            let frame_dl = DisplayList {
                root: g.clone(),
                warnings: Vec::new(),
            };
            feature_paths(&frame_dl)
                .iter()
                .filter(|(f, ..)| *f == 0)
                .filter_map(|(_, _, p)| p.fill.as_ref().map(|f| f.color))
                .collect::<Vec<_>>()
        };
        assert_eq!(in_frame(0), [RED], "the frame draws its override");
        assert!(!in_frame(1).is_empty());
        assert!(!in_frame(1).contains(&RED), "the other frame does not");
        for map in [build_scene(&db, &p, &view()).unwrap(), export(&db, &p)] {
            let fills = colours(&feature_paths(&map), 0);
            assert!(!fills.is_empty());
            assert!(fills.iter().all(|c| c.0 != Some(RED)), "{fills:?}");
        }
    }

    /// The rule value `feature.override.get` reports: the colours the rule
    /// resolves for one row, overrides aside.
    #[test]
    fn rule_symbol_reports_the_rule_colours_of_one_row() {
        let Some(db) = database() else {
            return;
        };
        let mut p = overridden(false);
        let got = rule_symbol(&db, &p, &p.layers[0], &view(), 0).unwrap();
        assert_eq!(
            got,
            RuleSymbol {
                rule: Some("square".into()),
                fill: Some(Color::rgb(0x80, 0x80, 0x80)),
                stroke: Some(Color::BLACK),
            }
        );
        let style = r##"{"rules": [{"name": "by code", "symbol": {"layers": [
          {"type": "fill", "color": {"sql": "CASE code WHEN 'B' THEN '#00ff00' ELSE '#123456' END"}}]}}]}"##;
        if let LayerKind::Vector { style: s, .. } = &mut p.layers[0].kind {
            *s = carto_core::VectorStyle::from_json(style).unwrap();
        }
        let b = rule_symbol(&db, &p, &p.layers[0], &view(), 1).unwrap();
        assert_eq!(b.fill, Some(Color::rgb(0, 0xff, 0)));
        assert_eq!(b.stroke, None);
        let none = rule_symbol(&db, &p, &p.layers[0], &view(), 99).unwrap();
        assert_eq!(none, RuleSymbol::default());
    }
}
