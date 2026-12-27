//! The style library (PLAN §3.2): named colour ramps, swatches and style
//! presets, the opinionated defaults a new layer starts from.
//!
//! The data lives in JSON files under `assets/` and is compiled in, so
//! there is no I/O here: each kind is parsed once, on first use, and the
//! tests check every file parses and validates. The ramps are what the
//! `color_ramp(name, t)` style SQL macro reads; the presets are what
//! [`default_style_for`] picks from when a layer is imported, and what
//! `apply_style_preset` applies.

use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use crate::style::{
    Color, Expr, FillSymbol, HatchSymbol, LabelSymbol, MarkerShape, MarkerSymbol, PatternSymbol,
    StrokeSymbol, SymbolLayer, VectorStyle,
};

/// What a colour ramp is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RampKind {
    /// Low to high: one hue or a perceptual run of hues.
    Sequential,
    /// Two hues diverging from a light midpoint.
    Diverging,
    /// Distinct colours for categories, in no order.
    Qualitative,
}

impl RampKind {
    pub fn as_str(self) -> &'static str {
        match self {
            RampKind::Sequential => "sequential",
            RampKind::Diverging => "diverging",
            RampKind::Qualitative => "qualitative",
        }
    }
}

/// A named colour ramp: evenly spaced stops, at least two.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ColorRamp {
    /// Unique ignoring case; `color_ramp` matches it ignoring case.
    pub name: String,
    pub kind: RampKind,
    /// Where the colours come from: `matplotlib`, `ColorBrewer`, or
    /// `Better Cartography` for the original thematic and elevation sets.
    pub source: String,
    pub stops: Vec<Color>,
}

/// A named colour from the swatch palette, in a group such as `Water`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Swatch {
    pub group: String,
    pub name: String,
    pub color: Color,
}

/// The kind of geometry a preset is made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PresetGeometry {
    Polygon,
    Line,
    Point,
}

impl PresetGeometry {
    pub fn as_str(self) -> &'static str {
        match self {
            PresetGeometry::Polygon => "polygon",
            PresetGeometry::Line => "line",
            PresetGeometry::Point => "point",
        }
    }

    /// The preset geometry for a geometry type name, ignoring case: one of
    /// the library's own names ([`as_str`](Self::as_str): `polygon`, `line`,
    /// `point`), or a DuckDB/GDAL (OGC) type name such as `MULTIPOLYGON` or
    /// `LINESTRING Z`, polygons, lines and points by name. Anything else
    /// (unknown, a collection, none) is polygon.
    pub fn of_type(geometry_type: Option<&str>) -> Self {
        let Some(t) = geometry_type.map(|t| t.trim().to_ascii_uppercase()) else {
            return PresetGeometry::Polygon;
        };
        if t == "LINE" {
            PresetGeometry::Line
        } else if t.contains("POLYGON") {
            PresetGeometry::Polygon
        } else if t.contains("LINESTRING") {
            PresetGeometry::Line
        } else if t.contains("POINT") {
            PresetGeometry::Point
        } else {
            PresetGeometry::Polygon
        }
    }
}

/// A complete vector style with a name, for one kind of geometry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct StylePreset {
    /// Stable identifier, the file name: `water`, `rivers`.
    pub id: String,
    pub name: String,
    pub description: String,
    pub geometry: PresetGeometry,
    /// Lower-case words that pick this preset for a layer whose name has
    /// one of them (see [`default_style_for`]).
    #[serde(rename = "match")]
    pub match_words: Vec<String>,
    pub style: VectorStyle,
    /// Optional thematic companion. Rebinding preserves the receiving
    /// layer's template and manual labels. No SQL runs while opening a preset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thematic: Option<crate::thematic::ThematicSpec>,
}

/// The preset files in matching order: within a geometry, the first preset
/// with a matching word wins, so `admin` comes before `water` (a countries
/// layer "without lakes" is still countries). `land`, `line` and `point`
/// are each geometry's default.
const PRESET_FILES: [(&str, &str); 15] = [
    ("admin", include_str!("../assets/presets/admin.json")),
    ("water", include_str!("../assets/presets/water.json")),
    ("land", include_str!("../assets/presets/land.json")),
    ("rivers", include_str!("../assets/presets/rivers.json")),
    (
        "boundaries",
        include_str!("../assets/presets/boundaries.json"),
    ),
    ("roads", include_str!("../assets/presets/roads.json")),
    ("line", include_str!("../assets/presets/line.json")),
    ("places", include_str!("../assets/presets/places.json")),
    ("point", include_str!("../assets/presets/point.json")),
    (
        "world-regions",
        include_str!("../assets/presets/world-regions.json"),
    ),
    (
        "watershed-area",
        include_str!("../assets/presets/watershed-area.json"),
    ),
    (
        "population-circles",
        include_str!("../assets/presets/population-circles.json"),
    ),
    (
        "trail-guide",
        include_str!("../assets/presets/trail-guide.json"),
    ),
    (
        "road-guide",
        include_str!("../assets/presets/road-guide.json"),
    ),
    (
        "boundary-guide",
        include_str!("../assets/presets/boundary-guide.json"),
    ),
];

const RAMPS_JSON: &str = include_str!("../assets/ramps.json");
const SWATCHES_JSON: &str = include_str!("../assets/swatches.json");

static RAMPS: LazyLock<Vec<ColorRamp>> = LazyLock::new(|| {
    serde_json::from_str(RAMPS_JSON).expect("assets/ramps.json is checked by the tests")
});

static SWATCHES: LazyLock<Vec<Swatch>> = LazyLock::new(|| {
    serde_json::from_str(SWATCHES_JSON).expect("assets/swatches.json is checked by the tests")
});

static PRESETS: LazyLock<Vec<StylePreset>> = LazyLock::new(|| {
    PRESET_FILES
        .iter()
        .map(|(id, json)| {
            serde_json::from_str(json)
                .unwrap_or_else(|e| panic!("assets/presets/{id}.json is invalid: {e}"))
        })
        .collect()
});

/// Every colour ramp, in the library's order.
pub fn ramps() -> &'static [ColorRamp] {
    &RAMPS
}

/// The ramp called `name`, ignoring case.
pub fn ramp(name: &str) -> Option<&'static ColorRamp> {
    ramps().iter().find(|r| r.name.eq_ignore_ascii_case(name))
}

/// Every swatch, grouped, in the library's order.
pub fn swatches() -> &'static [Swatch] {
    &SWATCHES
}

/// Every style preset, in matching order.
pub fn presets() -> &'static [StylePreset] {
    &PRESETS
}

/// The preset with this id, exactly.
pub fn preset(id: &str) -> Option<&'static StylePreset> {
    presets().iter().find(|p| p.id == id)
}

/// The default preset of each geometry, whose style equals
/// `VectorStyle::default_polygon`, `default_line` or `default_point`.
fn geometry_default(geometry: PresetGeometry) -> &'static StylePreset {
    let id = match geometry {
        PresetGeometry::Polygon => "land",
        PresetGeometry::Line => "line",
        PresetGeometry::Point => "point",
    };
    preset(id).expect("the library has each geometry's default preset")
}

/// The words of a layer name: lower-cased, split on `_`, `-`, whitespace and
/// digits, so `ne_110m_rivers_lake_centerlines` is `ne`, `m`, `rivers`,
/// `lake`, `centerlines`.
fn name_words(name: &str) -> Vec<String> {
    name.to_lowercase()
        .split(|c: char| c == '_' || c == '-' || c.is_whitespace() || c.is_ascii_digit())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// The preset a new layer gets: among the presets for its geometry (see
/// [`PresetGeometry::of_type`]), the first with a match word among the
/// words of `name`, else the geometry's default (`land`, `line`, `point`).
pub fn preset_for(name: &str, geometry_type: Option<&str>) -> &'static StylePreset {
    preset_for_geometry(name, PresetGeometry::of_type(geometry_type))
}

fn preset_for_geometry(name: &str, geometry: PresetGeometry) -> &'static StylePreset {
    let words = name_words(name);
    presets()
        .iter()
        .filter(|p| p.geometry == geometry)
        .find(|p| p.match_words.iter().any(|m| words.contains(m)))
        .unwrap_or_else(|| geometry_default(geometry))
}

/// The style a new layer called `name` gets, for a table whose
/// `geometry_column` holds features of `geometry_types` (DuckDB/GDAL type
/// names, as `SELECT DISTINCT ST_GeometryType(..)` gives them; none counts
/// as polygons).
///
/// When the types are all one kind of geometry (see
/// [`PresetGeometry::of_type`]: `POLYGON` and `MULTIPOLYGON` are both
/// polygons) it is the style of [`preset_for`], [fitted](fit_preset) to the
/// layer's `columns`. A table of more than one kind, points and polygons
/// say, gets the fitted preset of each kind it holds, polygons under lines
/// under points, each rule [filtered](geometry_filter) to its kind's
/// features: otherwise a polygon preset's outline would also draw along the
/// lines, and a point preset's label would name every polygon. The mixed
/// style takes the bottom kind's label obstacle, and symbol levels when any
/// kind's preset has them.
pub fn default_style_for(
    name: &str,
    geometry_types: &[&str],
    geometry_column: &str,
    columns: &[&str],
) -> VectorStyle {
    let mut kinds: Vec<PresetGeometry> = geometry_types
        .iter()
        .map(|t| PresetGeometry::of_type(Some(t)))
        .collect();
    kinds.sort_by_key(|k| draw_order(*k));
    kinds.dedup();
    let style_of = |kind: PresetGeometry| fit_preset(preset_for_geometry(name, kind), columns);
    match kinds.as_slice() {
        [] => style_of(PresetGeometry::Polygon),
        [kind] => style_of(*kind),
        kinds => {
            let mut mixed = VectorStyle {
                obstacle: style_of(kinds[0]).obstacle,
                ..Default::default()
            };
            for &kind in kinds {
                let style = style_of(kind);
                mixed.symbol_levels |= style.symbol_levels;
                let filter = geometry_filter(kind, geometry_column);
                let plural = kind_plural(kind);
                mixed.rules.extend(style.rules.into_iter().map(|mut rule| {
                    rule.name = if rule.name == "default" {
                        plural.to_string()
                    } else {
                        format!("{plural} {}", rule.name)
                    };
                    rule.filter = Some(match rule.filter.take() {
                        Some(f) if !f.trim().is_empty() => format!("({f}\n) AND {filter}"),
                        _ => filter.clone(),
                    });
                    rule
                }));
            }
            mixed
        }
    }
}

/// Polygons at the bottom, then lines, then points on top.
fn draw_order(kind: PresetGeometry) -> u8 {
    match kind {
        PresetGeometry::Polygon => 0,
        PresetGeometry::Line => 1,
        PresetGeometry::Point => 2,
    }
}

fn kind_plural(kind: PresetGeometry) -> &'static str {
    match kind {
        PresetGeometry::Polygon => "polygons",
        PresetGeometry::Line => "lines",
        PresetGeometry::Point => "points",
    }
}

/// A rule filter that keeps the features in `geometry_column` of one kind:
/// points and multipoints, linestrings and multilinestrings, or, for
/// polygons, everything else, so that a geometry collection (which
/// [`PresetGeometry::of_type`] counts as a polygon) is drawn by the polygon
/// rules as a polygon layer would draw it.
pub fn geometry_filter(kind: PresetGeometry, geometry_column: &str) -> String {
    const POINTS: &str = "'POINT', 'MULTIPOINT'";
    const LINES: &str = "'LINESTRING', 'MULTILINESTRING'";
    let g = quote_identifier(geometry_column);
    let geometry_type = format!("CAST(ST_GeometryType({g}) AS VARCHAR)");
    match kind {
        PresetGeometry::Polygon => format!("{geometry_type} NOT IN ({POINTS}, {LINES})"),
        PresetGeometry::Line => format!("{geometry_type} IN ({LINES})"),
        PresetGeometry::Point => format!("{geometry_type} IN ({POINTS})"),
    }
}

/// A preset's style for a layer with these `columns`. The `places`
/// preset's label text is the first column called `name`, else `name_en`
/// (ignoring case), and the label is left out when there is neither; its
/// priority is a `pop_max` column (ignoring case) when there is one, else
/// 0. Other presets' styles are used as they are.
pub fn fit_preset(preset: &StylePreset, columns: &[&str]) -> VectorStyle {
    let mut style = preset.style.clone();
    if preset.id != "places" {
        return style;
    }
    let text = label_column(columns);
    let priority = column(columns, "pop_max");
    for rule in &mut style.rules {
        rule.symbol.layers.retain_mut(|layer| {
            let SymbolLayer::Label(label) = layer else {
                return true;
            };
            let Some(text) = &text else {
                return false;
            };
            label.text = Expr::Sql { sql: text.clone() };
            label.priority = match &priority {
                Some(p) => Expr::Sql { sql: p.clone() },
                None => Expr::Constant(0.0),
            };
            true
        });
    }
    style
}

/// The first of `columns` called `wanted`, ignoring case, as SQL.
fn column(columns: &[&str], wanted: &str) -> Option<String> {
    columns
        .iter()
        .find(|c| c.eq_ignore_ascii_case(wanted))
        .map(|c| quote_identifier(c))
}

/// The column a label's text comes from: `name`, else `name_en` (ignoring
/// case), as SQL; `None` when there is neither.
fn label_column(columns: &[&str]) -> Option<String> {
    column(columns, "name").or_else(|| column(columns, "name_en"))
}

/// The kinds of symbol layer, for [`new_symbol_layer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolLayerKind {
    Fill,
    Knockout,
    Hatch,
    Pattern,
    Stroke,
    Marker,
    Label,
}

/// The text a new label gets on a layer without a name column.
pub const NEW_LABEL_TEXT: &str = "Label";

/// A new symbol layer of `kind` with the defaults, for a layer with these
/// `columns` (what the style inspector's "+" adds): a fill in the default
/// polygon colour, a solid black 1 pt stroke ([`StrokeSymbol::default`]),
/// the default point marker (a 6 pt red circle with a white outline), or a
/// label with [`LabelSymbol::new`]'s defaults whose text is the layer's name
/// column as [`fit_preset`] picks it, else the constant [`NEW_LABEL_TEXT`].
pub fn new_symbol_layer(kind: SymbolLayerKind, columns: &[&str]) -> SymbolLayer {
    match kind {
        SymbolLayerKind::Fill => SymbolLayer::Fill(FillSymbol {
            color: Color::rgb(0xcf, 0xd8, 0xdc).into(),
            gradient: None,
        }),
        SymbolLayerKind::Hatch => SymbolLayer::Hatch(HatchSymbol {
            color: Color::rgb(0x60, 0x7d, 0x8b).into(),
            width: 0.5.into(),
            spacing: 4.0,
            angle_deg: 45.0,
            cross: false,
            background: None,
        }),
        SymbolLayerKind::Pattern => SymbolLayer::Pattern(PatternSymbol {
            asset: "pattern.png".into(),
            scale: 1.0,
            opacity: 1.0,
        }),
        SymbolLayerKind::Knockout => SymbolLayer::Knockout(crate::style::KnockoutSymbol {
            width_pt: Expr::Constant(4.0),
            feather_pt: 0.0,
        }),
        SymbolLayerKind::Stroke => SymbolLayer::Stroke(StrokeSymbol::default()),
        SymbolLayerKind::Marker => SymbolLayer::Marker(MarkerSymbol {
            shape: MarkerShape::Circle,
            size: 6.0.into(),
            fill: Color::rgb(0xe5, 0x39, 0x35).into(),
            stroke: Some(StrokeSymbol {
                color: Color::WHITE.into(),
                ..StrokeSymbol::default()
            }),
            ..MarkerSymbol::new(MarkerShape::Circle, 6.0.into(), Color::BLACK.into())
        }),
        SymbolLayerKind::Label => {
            SymbolLayer::Label(LabelSymbol::new(match label_column(columns) {
                Some(sql) => Expr::Sql { sql },
                None => Expr::Constant(NEW_LABEL_TEXT.to_string()),
            }))
        }
    }
}

/// A column name as SQL: bare when it is a plain identifier, else quoted.
fn quote_identifier(name: &str) -> String {
    let plain = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if plain {
        name.to_string()
    } else {
        format!("\"{}\"", name.replace('"', "\"\""))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn new_symbol_layers_have_the_defaults() {
        let SymbolLayer::Stroke(stroke) = new_symbol_layer(SymbolLayerKind::Stroke, &[]) else {
            panic!("a stroke");
        };
        assert_eq!(stroke, StrokeSymbol::default());
        let SymbolLayer::Label(label) =
            new_symbol_layer(SymbolLayerKind::Label, &["geom", "Name_EN", "name"])
        else {
            panic!("a label");
        };
        assert_eq!(label, LabelSymbol::new(Expr::Sql { sql: "name".into() }));
        let SymbolLayer::Label(label) = new_symbol_layer(SymbolLayerKind::Label, &["geom"]) else {
            panic!("a label");
        };
        assert_eq!(label.text, Expr::Constant(NEW_LABEL_TEXT.to_string()));
        // Each is a valid style on its own.
        for kind in [
            SymbolLayerKind::Fill,
            SymbolLayerKind::Hatch,
            SymbolLayerKind::Pattern,
            SymbolLayerKind::Stroke,
            SymbolLayerKind::Marker,
            SymbolLayerKind::Label,
        ] {
            let style = VectorStyle::simple(crate::style::Symbol {
                layers: vec![new_symbol_layer(kind, &["NAME"])],
            });
            style.validate().unwrap_or_else(|e| panic!("{kind:?}: {e}"));
        }
    }

    #[test]
    fn ramps_parse_and_are_valid() {
        let ramps = ramps();
        assert!(ramps.len() >= 36, "{} ramps", ramps.len());
        let mut names = HashSet::new();
        for r in ramps {
            assert!(
                names.insert(r.name.to_lowercase()),
                "ramp {} is not unique ignoring case",
                r.name
            );
            assert!(
                r.stops.len() >= 2,
                "ramp {} has fewer than two stops",
                r.name
            );
            assert!(
                r.stops.iter().all(|c| c.a == 255),
                "ramp {} has a translucent stop",
                r.name
            );
        }
        for name in [
            "viridis",
            "magma",
            "inferno",
            "plasma",
            "cividis",
            "blues",
            "RdBu",
            "Spectral",
            "Set3",
            "Paired",
            "hypsometric",
            "bathymetric",
            "hypsometric-muted",
        ] {
            assert!(ramp(name).is_some(), "no ramp {name}");
        }
        assert_eq!(ramp("rdbu").unwrap().kind, RampKind::Diverging);
        assert_eq!(ramp("Set3").unwrap().stops.len(), 12);
        assert_eq!(ramp("RdBu").unwrap().stops.len(), 11);
        assert!(ramp("nope").is_none());
    }

    /// The ramps `color_ramp` had before the library, stop for stop.
    #[test]
    fn the_original_ramps_are_unchanged() {
        let hex = |name: &str| -> Vec<String> {
            ramp(name)
                .unwrap()
                .stops
                .iter()
                .map(Color::to_hex)
                .collect()
        };
        assert_eq!(
            hex("viridis"),
            [
                "#440154", "#472d7b", "#3b528b", "#2c728e", "#21908c", "#27ad81", "#5dc863",
                "#aadc32", "#fde725"
            ]
        );
        assert_eq!(
            hex("magma"),
            [
                "#000004", "#1d1147", "#51127c", "#822681", "#b63679", "#e65164", "#fb8861",
                "#fec287", "#fcfdbf"
            ]
        );
        assert_eq!(
            hex("blues"),
            [
                "#f7fbff", "#deebf7", "#c6dbef", "#9ecae1", "#6baed6", "#4292c6", "#2171b5",
                "#08519c", "#08306b"
            ]
        );
        assert_eq!(
            hex("greens"),
            [
                "#f7fcf5", "#e5f5e0", "#c7e9c0", "#a1d99b", "#74c476", "#41ab5d", "#238b45",
                "#006d2c", "#00441b"
            ]
        );
    }

    #[test]
    fn swatches_parse_and_are_unique() {
        let swatches = swatches();
        assert!(swatches.len() >= 35, "{} swatches", swatches.len());
        let groups: HashSet<_> = swatches.iter().map(|s| s.group.as_str()).collect();
        for group in [
            "Water",
            "Land",
            "Vegetation",
            "Roads",
            "Boundaries",
            "Text",
            "Neutrals",
        ] {
            assert!(groups.contains(group), "no swatch group {group}");
        }
        let mut names = HashSet::new();
        for s in swatches {
            assert!(
                names.insert((s.group.as_str(), s.name.to_lowercase())),
                "swatch {}/{} is not unique",
                s.group,
                s.name
            );
        }
    }

    /// Every preset parses, validates and is written the way it serializes,
    /// so the files keep a stable key order and diff well.
    #[test]
    fn presets_parse_validate_and_are_canonical() {
        let mut ids = HashSet::new();
        for (file, json) in PRESET_FILES {
            let preset: StylePreset = serde_json::from_str(json).unwrap();
            assert_eq!(preset.id, file, "the id is the file name");
            assert!(ids.insert(preset.id.clone()), "duplicate preset {file}");
            preset.style.validate().unwrap();
            if let Some(spec) = &preset.thematic {
                spec.validate().unwrap();
                if let Some(palette) = &spec.palette {
                    assert_eq!(ramp(&palette.name), Some(palette));
                }
            }
            assert!(!preset.style.rules.is_empty(), "{file} has no rules");
            for word in &preset.match_words {
                assert_eq!(*word, word.to_lowercase(), "{file}: match word {word}");
                assert_eq!(
                    name_words(word),
                    std::slice::from_ref(word),
                    "{file}: match word {word}"
                );
            }
            let canonical = serde_json::to_string_pretty(&preset).unwrap() + "\n";
            assert_eq!(
                json, canonical,
                "assets/presets/{file}.json is not canonical"
            );
        }
        assert!(presets().len() >= 8);
    }

    const KINDS: [PresetGeometry; 3] = [
        PresetGeometry::Polygon,
        PresetGeometry::Line,
        PresetGeometry::Point,
    ];

    #[test]
    fn of_type_reads_the_library_names() {
        for kind in KINDS {
            assert_eq!(PresetGeometry::of_type(Some(kind.as_str())), kind);
            let upper = kind.as_str().to_ascii_uppercase();
            assert_eq!(PresetGeometry::of_type(Some(&upper)), kind);
            assert_eq!(preset_for("x", Some(kind.as_str())).geometry, kind);
        }
        assert_eq!(PresetGeometry::of_type(Some("line")), PresetGeometry::Line);
    }

    #[test]
    fn of_type_reads_the_ogc_names() {
        let cases: &[(&str, PresetGeometry)] = &[
            ("POINT", PresetGeometry::Point),
            ("MULTIPOINT", PresetGeometry::Point),
            ("POINT Z", PresetGeometry::Point),
            ("LINESTRING", PresetGeometry::Line),
            ("MULTILINESTRING", PresetGeometry::Line),
            ("LineString", PresetGeometry::Line),
            ("LINESTRING ZM", PresetGeometry::Line),
            ("POLYGON", PresetGeometry::Polygon),
            ("MULTIPOLYGON", PresetGeometry::Polygon),
            ("multipolygon", PresetGeometry::Polygon),
            ("GEOMETRYCOLLECTION", PresetGeometry::Polygon),
            ("GEOMETRY", PresetGeometry::Polygon),
            ("", PresetGeometry::Polygon),
        ];
        for (name, kind) in cases {
            assert_eq!(PresetGeometry::of_type(Some(name)), *kind, "{name}");
        }
        assert_eq!(PresetGeometry::of_type(None), PresetGeometry::Polygon);
    }

    #[test]
    fn the_geometry_defaults_are_the_built_in_defaults() {
        assert_eq!(
            preset("land").unwrap().style,
            VectorStyle::default_polygon()
        );
        assert_eq!(preset("line").unwrap().style, VectorStyle::default_line());
        assert_eq!(preset("point").unwrap().style, VectorStyle::default_point());
    }

    #[test]
    fn preset_for_matches_names_within_the_geometry() {
        let cases: &[(&str, Option<&str>, &str)] = &[
            (
                "ne_110m_rivers_lake_centerlines",
                Some("LINESTRING"),
                "rivers",
            ),
            (
                "ne_110m_rivers_lake_centerlines",
                Some("MULTILINESTRING"),
                "rivers",
            ),
            ("ne_110m_lakes", Some("POLYGON"), "water"),
            ("ne_110m_lakes", Some("MULTIPOLYGON"), "water"),
            ("ne_110m_admin_0_countries", Some("MULTIPOLYGON"), "admin"),
            (
                "ne_10m_admin_0_countries_lakes",
                Some("MULTIPOLYGON"),
                "admin",
            ),
            (
                "ne_110m_admin_0_boundary_lines_land",
                Some("LINESTRING"),
                "boundaries",
            ),
            ("ne_110m_populated_places", Some("POINT"), "places"),
            ("ne_110m_land", Some("POLYGON"), "land"),
            ("Ocean", None, "water"),
            ("roads-2024", Some("LINESTRING"), "roads"),
            ("City streets", Some("MULTILINESTRING"), "roads"),
            // A word must match whole: "rivers" is not in "riverside".
            ("riverside", Some("LINESTRING"), "line"),
            // The geometry rules: lakes as points are points.
            ("lakes", Some("POINT"), "point"),
            ("parcels", Some("POLYGON"), "land"),
            ("parcels", Some("GEOMETRYCOLLECTION"), "land"),
            ("tracks", Some("LINESTRING"), "line"),
            ("trees", Some("MULTIPOINT"), "point"),
        ];
        for (name, geometry, id) in cases {
            assert_eq!(
                preset_for(name, *geometry).id,
                *id,
                "{name} as {geometry:?}"
            );
        }
    }

    fn label(style: &VectorStyle) -> Option<&crate::style::LabelSymbol> {
        style.rules[0].symbol.layers.iter().find_map(|l| match l {
            SymbolLayer::Label(l) => Some(l),
            _ => None,
        })
    }

    #[test]
    fn default_style_for_fits_places_to_their_columns() {
        let style = default_style_for(
            "ne_110m_populated_places",
            &["POINT"],
            "geom",
            &["geom", "NAME", "POP_MAX"],
        );
        let l = label(&style).unwrap();
        assert_eq!(l.text.sql(), Some("NAME"));
        assert_eq!(l.priority.sql(), Some("POP_MAX"));

        // Lower-case columns, `name` before `name_en`, no population.
        let style = default_style_for("towns", &["POINT"], "geom", &["name_en", "name", "geom"]);
        let l = label(&style).unwrap();
        assert_eq!(l.text.sql(), Some("name"));
        assert_eq!(l.priority, Expr::Constant(0.0));

        let style = default_style_for("towns", &["POINT"], "geom", &["NAME_EN", "pop_max"]);
        assert_eq!(label(&style).unwrap().text.sql(), Some("NAME_EN"));
        assert_eq!(label(&style).unwrap().priority.sql(), Some("pop_max"));

        // No name: the marker only.
        let style = default_style_for("cities", &["POINT"], "geom", &["geom", "id"]);
        assert!(label(&style).is_none());
        assert_eq!(style.rules[0].symbol.layers.len(), 1);
        style.validate().unwrap();

        // Other presets are the preset's style as is.
        let style = default_style_for("ne_110m_lakes", &["POLYGON"], "geom", &["name"]);
        assert_eq!(style, preset("water").unwrap().style);
        assert!(style.obstacle.blocks_fills());
    }

    /// Types of one kind, or none, give that kind's preset unfiltered.
    #[test]
    fn default_style_for_one_kind_is_the_preset() {
        let land = preset("land").unwrap().style.clone();
        for types in [
            &["POLYGON", "MULTIPOLYGON"][..],
            &["GEOMETRYCOLLECTION"],
            &[],
        ] {
            assert_eq!(default_style_for("parcels", types, "geom", &[]), land);
        }
        assert_eq!(
            default_style_for("trees", &["MULTIPOINT", "POINT"], "geom", &[]),
            preset("point").unwrap().style
        );
    }

    /// A table of several kinds gets each kind's fitted preset, polygons
    /// first, each rule filtered to its kind.
    #[test]
    fn default_style_for_mixed_kinds_draws_each_kind() {
        let style = default_style_for(
            "lakes and places",
            &["POINT", "MULTIPOLYGON", "POLYGON", "LINESTRING"],
            "the geom",
            &["the geom", "name"],
        );
        style.validate().unwrap();
        let names: Vec<_> = style.rules.iter().map(|r| r.name.as_str()).collect();
        let filters: Vec<_> = style.rules.iter().map(|r| r.filter.as_deref()).collect();
        assert_eq!(names, ["polygons", "lines", "points"]);
        let g = r#"CAST(ST_GeometryType("the geom") AS VARCHAR)"#;
        assert_eq!(
            filters,
            [
                Some(format!(
                    "{g} NOT IN ('POINT', 'MULTIPOINT', 'LINESTRING', 'MULTILINESTRING')"
                )),
                Some(format!("{g} IN ('LINESTRING', 'MULTILINESTRING')")),
                Some(format!("{g} IN ('POINT', 'MULTIPOINT')")),
            ]
            .iter()
            .map(Option::as_deref)
            .collect::<Vec<_>>()
        );
        // Each kind's preset for the name: lakes are water, places are
        // labelled by their name; the water's obstacle is the layer's.
        let symbols: Vec<_> = style.rules.iter().map(|r| &r.symbol).collect();
        assert_eq!(symbols[0], &preset("water").unwrap().style.rules[0].symbol);
        assert_eq!(symbols[1], &preset("line").unwrap().style.rules[0].symbol);
        let places = fit_preset(preset("places").unwrap(), &["name"]);
        assert_eq!(symbols[2], &places.rules[0].symbol);
        assert_eq!(style.obstacle, preset("water").unwrap().style.obstacle);
    }

    #[test]
    fn identifiers_are_quoted_when_needed() {
        assert_eq!(quote_identifier("NAME"), "NAME");
        assert_eq!(quote_identifier("name_en"), "name_en");
        assert_eq!(quote_identifier("Name (en)"), "\"Name (en)\"");
        assert_eq!(quote_identifier("1st"), "\"1st\"");
        assert_eq!(quote_identifier("a\"b"), "\"a\"\"b\"");
    }
}
