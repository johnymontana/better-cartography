//! JSON Schemas for the documents this crate reads: `project.json`, a
//! layer's style, and a style preset file. They are derived from the serde
//! types with `schemars`, so the files under `schemas/` at the repository
//! root describe current writes (Project also migrates legacy v1 reads). A test
//! fails when they are stale, and `cargo run -p carto-core --example schemas` rewrites them.
//!
//! A schema checks shape, not meaning: what [`VectorStyle::validate`] checks
//! on top of serde (constant widths that are not negative, SQL that is not
//! empty) is not in it.
//!
//! [`VectorStyle::validate`]: crate::style::VectorStyle::validate

use schemars::{JsonSchema, Schema};

use crate::library::StylePreset;
use crate::project::Project;
use crate::style::VectorStyle;

/// Provisional distribution schemas and their reference algorithms.
#[path = "published/mod.rs"]
pub mod published;

/// The schemas of measurement requests, exported records and processing diagnostics.
pub fn measurement() -> Schema {
    root::<crate::measurement::MeasurementSchema>()
}

/// Request and review contracts for fixing classification thresholds.
pub fn thematic() -> Schema {
    root::<crate::thematic::ThematicSchema>()
}

/// Scale-dependent shared-boundary simplification.
pub fn coverage() -> Schema {
    root::<crate::coverage::CoverageSchema>()
}

/// Local geographic edit commands, preview receipts and comparison reports.
pub fn editable() -> Schema {
    root::<crate::editable::EditSchema>()
}

/// The schema of `project.json` in a `.bcarto` package.
pub fn project() -> Schema {
    root::<Project>()
}

/// The schema of a vector layer's style, as `carto style get|set` and the
/// agent's style tools read and write it.
pub fn style() -> Schema {
    root::<VectorStyle>()
}

/// The schema of a style preset file (`carto-core/assets/presets/*.json`).
pub fn preset() -> Schema {
    root::<StylePreset>()
}

/// Current versioned terrain settings, independent of a containing layer.
pub fn terrain() -> Schema {
    root::<crate::terrain::TerrainDocument>()
}

/// A versioned reusable terrain pipeline preset.
pub fn terrain_preset() -> Schema {
    root::<crate::terrain::TerrainPreset>()
}

/// An agent eval task, `evals/tasks/*.yaml` (#498).
pub fn eval_task() -> Schema {
    root::<crate::eval::EvalTask>()
}

/// An eval fixture recipe, `evals/fixtures/*.fixture.yaml` (#498).
pub fn eval_fixture() -> Schema {
    root::<crate::eval::FixtureRecipe>()
}

/// Generates one schema.
pub type Generate = fn() -> Schema;

/// Each schema file under `schemas/` and what generates it.
pub const FILES: [(&str, Generate); 11] = [
    ("project.schema.json", project),
    ("measurement.schema.json", measurement),
    ("thematic.schema.json", thematic),
    ("editable.schema.json", editable),
    ("coverage.schema.json", coverage),
    ("style.schema.json", style),
    ("preset.schema.json", preset),
    ("terrain.schema.json", terrain),
    ("terrain-preset.schema.json", terrain_preset),
    ("eval-task.schema.json", eval_task),
    ("eval-fixture.schema.json", eval_fixture),
];

/// A schema as it is written to its file: pretty-printed, with a final
/// newline.
pub fn to_file_contents(schema: &Schema) -> String {
    let mut s = serde_json::to_string_pretty(schema).expect("a schema serializes");
    s.push('\n');
    s
}

fn root<T: JsonSchema>() -> Schema {
    schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<T>()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde_json::{Value, json};

    use super::*;
    use crate::display_list::BlendMode;
    use crate::geo::Crs;
    use crate::library;
    use crate::project::{Layer, LayerKind, RasterSource, VectorSource};
    use crate::style::{
        Arrows, Color, Expr, FillSymbol, GradientShape, GradientSpec, LabelFont, LabelHalo,
        LabelObstacle, LabelSymbol, LineCap, LineJoin, MarkerPlacement, MarkerShape, MarkerSymbol,
        Placement, Rule, StopSpec, StrokeSymbol, SvgMarkerSymbol, Symbol, SymbolLayer,
    };
    use crate::terrain::{
        LegacyTerrainNode as TerrainNode, LegacyTerrainPipeline as TerrainPipeline, TerrainDocument,
    };

    fn schemas_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../schemas")
    }

    fn validator(schema: Schema) -> jsonschema::Validator {
        jsonschema::validator_for(&schema.to_value()).expect("the schema compiles")
    }

    fn errors(v: &jsonschema::Validator, doc: &Value) -> Vec<String> {
        v.iter_errors(doc)
            .map(|e| format!("{} at {}", e, e.instance_path()))
            .collect()
    }

    #[test]
    fn committed_schemas_are_up_to_date() {
        for (file, schema) in FILES {
            let path = schemas_dir().join(file);
            let committed = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
            assert!(
                committed == to_file_contents(&schema()),
                "schemas/{file} is stale: run `cargo run -p carto-core --example schemas` \
                 from engine/ and commit the result"
            );
        }
    }

    #[test]
    fn bundled_presets_validate() {
        let presets = validator(preset());
        let styles = validator(style());
        for p in library::presets() {
            let doc = serde_json::to_value(p).unwrap();
            assert_eq!(errors(&presets, &doc), Vec::<String>::new(), "{}", p.id);
            assert_eq!(
                errors(&styles, &doc["style"]),
                Vec::<String>::new(),
                "{}",
                p.id
            );
        }
    }

    #[test]
    fn bundled_preset_files_validate_as_written() {
        let presets = validator(preset());
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/presets");
        let mut n = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let doc: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap())
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert_eq!(
                errors(&presets, &doc),
                Vec::<String>::new(),
                "{}",
                path.display()
            );
            n += 1;
        }
        assert_eq!(n, library::presets().len());
    }

    /// A style with every symbol layer, placement and optional field set.
    fn full_style() -> VectorStyle {
        fn sql<T>(s: &str) -> Expr<T> {
            Expr::Sql { sql: s.into() }
        }
        VectorStyle {
            rules: vec![
                Rule {
                    name: "big".into(),
                    filter: Some("pop > 1e6".into()),
                    min_scale: Some(1_000.0),
                    max_scale: Some(5e7),
                    symbol: Symbol {
                        layers: vec![
                            SymbolLayer::Fill(FillSymbol {
                                color: sql("color_ramp('viridis', pop / 1e7)"),
                                gradient: Some(GradientSpec {
                                    kind: GradientShape::Linear { angle_deg: 90.0 },
                                    stops: vec![
                                        StopSpec {
                                            offset: 0.0,
                                            color: Color::WHITE.into(),
                                        },
                                        StopSpec {
                                            offset: 1.0,
                                            color: sql("color_ramp('viridis', pop / 1e7)"),
                                        },
                                    ],
                                }),
                            }),
                            SymbolLayer::Stroke(StrokeSymbol {
                                color: Color::rgba(1, 2, 3, 4).into(),
                                width: sql("2"),
                                dash: Some(vec![2.0, 1.0]),
                                gradient: Some(GradientSpec {
                                    kind: GradientShape::Radial,
                                    stops: vec![
                                        StopSpec {
                                            offset: 0.25,
                                            color: Color::BLACK.into(),
                                        },
                                        StopSpec {
                                            offset: 0.75,
                                            color: Color::rgba(1, 2, 3, 4).into(),
                                        },
                                    ],
                                }),
                                cap: LineCap::Butt,
                                join: LineJoin::Bevel,
                                offset: sql("1.5"),
                                smooth: 2,
                                arrows: Some(Arrows {
                                    start: true,
                                    ..Default::default()
                                }),
                            }),
                            SymbolLayer::Marker(MarkerSymbol {
                                shape: MarkerShape::Triangle,
                                size: 6.0.into(),
                                fill: Color::WHITE.into(),
                                stroke: Some(StrokeSymbol::default()),
                                rotation: Expr::Sql {
                                    sql: "bearing".into(),
                                },
                                placement: MarkerPlacement::Interval {
                                    spacing: 12.0,
                                    align: true,
                                    offset: 3.0,
                                },
                                offset: sql("-3"),
                                smooth: 2,
                            }),
                            SymbolLayer::SvgMarker(SvgMarkerSymbol {
                                rotation: sql("bearing"),
                                offset: 3.0.into(),
                                smooth: 2,
                                placement: MarkerPlacement::Vertices,
                                fill: Some(Color::WHITE.into()),
                                stroke: Some(sql("'#000000'")),
                                ..SvgMarkerSymbol::new("pin.svg", 14.0.into())
                            }),
                            SymbolLayer::Label(LabelSymbol {
                                font: LabelFont {
                                    family: Some("Avenir Next".into()),
                                    weight: 700,
                                    italic: true,
                                },
                                halo: Some(LabelHalo::new(Color::WHITE, 1.5)),
                                placement: Some(Placement::Point {
                                    offset: 3.0,
                                    leader: Some(12.0),
                                    leader_color: Some(Color::BLACK),
                                    leader_width: 1.0,
                                }),
                                priority: sql("pop"),
                                ..LabelSymbol::new(sql("NAME"))
                            }),
                        ],
                    },
                },
                Rule {
                    name: "lines".into(),
                    filter: None,
                    min_scale: None,
                    max_scale: None,
                    symbol: Symbol {
                        layers: vec![
                            SymbolLayer::Label(LabelSymbol {
                                placement: Some(Placement::Line {
                                    repeat: Some(200.0),
                                    upright: false,
                                }),
                                ..LabelSymbol::new("Main St".to_string().into())
                            }),
                            SymbolLayer::Label(LabelSymbol {
                                placement: Some(Placement::Polygon { follow_shape: true }),
                                ..LabelSymbol::new(sql("NAME"))
                            }),
                        ],
                    },
                },
            ],
            symbol_levels: true,
            obstacle: LabelObstacle::Outline,
            generalize: false,
        }
    }

    #[test]
    fn every_style_shape_validates() {
        let styles = validator(style());
        for obstacle in [
            LabelObstacle::Off,
            LabelObstacle::Full,
            LabelObstacle::Outline,
        ] {
            let doc = serde_json::to_value(VectorStyle {
                obstacle,
                ..full_style()
            })
            .unwrap();
            assert_eq!(errors(&styles, &doc), Vec::<String>::new());
        }
    }

    #[test]
    fn every_project_shape_validates() {
        let mut p = Project::new("Everything");
        p.crs = Crs::Proj {
            definition: "+proj=eqearth".into(),
        };
        let mut countries = Layer::vector(
            "Countries",
            VectorSource::Table {
                table: "countries".into(),
                geometry_column: "geom".into(),
                crs: Crs::WGS84,
                derived: None,
            },
            full_style(),
        );
        countries.blend = BlendMode::Multiply;
        countries.locked = true;
        countries.min_scale = Some(1e3);
        countries.max_scale = Some(1e8);
        let rivers = Layer::vector(
            "Rivers",
            VectorSource::File {
                path: "rivers.shp".into(),
                layer: Some("rivers".into()),
                crs: Some(Crs::WGS84),
            },
            VectorStyle::default_line(),
        );
        let raster = Layer::new(
            "Imagery",
            LayerKind::Raster {
                source: RasterSource::File {
                    path: "image.tif".into(),
                    managed: None,
                },
                style: crate::style::RasterStyle::default_for(4, Some(4)),
            },
        );
        let terrain = Layer::new(
            "Relief",
            LayerKind::Terrain {
                document: TerrainDocument::from_legacy(
                    RasterSource::File {
                        path: "dem.tif".into(),
                        managed: None,
                    },
                    TerrainPipeline {
                        nodes: vec![
                            TerrainNode::Generalize { radius_px: 1.0 },
                            TerrainNode::Hillshade {
                                azimuth_deg: 315.0,
                                altitude_deg: 45.0,
                                z_factor: 1.0,
                            },
                            TerrainNode::Multidirectional {
                                altitude_deg: 45.0,
                                z_factor: 1.0,
                            },
                            TerrainNode::AerialPerspective { strength: 0.5 },
                            TerrainNode::Curve {
                                points: vec![[0.0, 0.0], [1.0, 1.0]],
                            },
                        ],
                    },
                ),
            },
        );
        p.layers = vec![
            Layer::group("Base", vec![raster, terrain]),
            countries,
            rivers,
        ];
        // A page with guides and a filled, stroked, locked rectangle (#837).
        let mut page = crate::art::Page::new("Sheet", crate::art::PageSize::A4.size_pt(true));
        page.margins_pt = [10.0, 10.0, 10.0, 10.0];
        page.bleed_pt = 9.0;
        page.guides.push(crate::art::Guide {
            axis: crate::art::GuideAxis::Horizontal,
            position_pt: 20.0,
        });
        let mut rect = crate::art::ArtNode::new(
            "Box",
            crate::art::ArtKind::Rect {
                w: 10.0,
                h: 5.0,
                corner: 1.0,
            },
        );
        rect.locked = true;
        rect.appearance = crate::art::Appearance::fill(crate::art::Paint::solid(Color::WHITE))
            .with_stroke(Some(crate::art::Stroke::solid(Color::BLACK, 0.5)));
        page.items.push(rect);
        p.pages.push(page);
        let doc: Value = serde_json::from_str(&p.to_json().unwrap()).unwrap();
        assert_eq!(errors(&validator(project()), &doc), Vec::<String>::new());
        let mut bad = doc.clone();
        bad["pages"][0]["items"][0]["kind"]["type"] = "spiral".into();
        assert!(!validator(project()).is_valid(&bad), "an unknown kind");
        let mut bad = doc;
        bad["pages"][0]["items"][0]["appearance"]["fill"]["type"] = "pattern".into();
        assert!(!validator(project()).is_valid(&bad), "an unknown paint");
    }

    #[test]
    fn schemas_reject_what_serde_rejects() {
        let styles = validator(style());
        let rule = |layer: Value| json!({"rules": [{"name": "r", "symbol": {"layers": [layer]}}]});
        let bad = [
            rule(json!({"type": "fill", "color": "red"})),
            rule(json!({"type": "fill", "color": "#12345"})),
            rule(json!({"type": "hatch", "color": "#123"})),
            rule(json!({"type": "stroke", "color": "#123"})),
            rule(json!({"type": "marker", "shape": "hexagon", "size": 4, "fill": "#123"})),
            rule(
                json!({"type": "marker", "shape": "bar", "size": 4, "fill": "#123",
                        "placement": {"type": "interval", "align": true}}),
            ),
            rule(
                json!({"type": "marker", "shape": "bar", "size": 4, "fill": "#123",
                        "placement": {"type": "along"}}),
            ),
            rule(json!({"type": "label", "text": "x", "placement": {"type": "curved"}})),
            json!({"rules": [], "obstacle": "inside"}),
            json!({"rules": [{"name": "r"}]}),
        ];
        for doc in bad {
            assert!(
                serde_json::from_value::<VectorStyle>(doc.clone()).is_err(),
                "serde accepts {doc}"
            );
            assert!(
                !styles.is_valid(&doc),
                "the schema accepts {doc}, which serde rejects"
            );
        }
        // The font weight range is VectorStyle::validate's, not serde's.
        let weight = rule(json!({"type": "label", "text": "x", "font": {"weight": 0}}));
        assert!(VectorStyle::from_json(&weight.to_string()).is_err());
        assert!(!styles.is_valid(&weight));

        // What serde accepts, the schema does too: short colours with
        // whitespace, labels that leave their defaults out.
        let ok = rule(json!({"type": "label", "text": {"sql": "NAME"}, "color": " #abc "}));
        assert!(serde_json::from_value::<VectorStyle>(ok.clone()).is_ok());
        assert_eq!(errors(&styles, &ok), Vec::<String>::new());

        let projects = validator(project());
        let mut p: Value = serde_json::from_str(&Project::new("p").to_json().unwrap()).unwrap();
        p["layers"] = json!([{"id": "not-a-layer", "name": "x", "type": "vector"}]);
        assert!(!projects.is_valid(&p));
    }
}
