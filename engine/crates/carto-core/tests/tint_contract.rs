use carto_core::terrain::*;

fn graph() -> TerrainPipeline {
    let id = TerrainNodeId(uuid::Uuid::from_u128(1));
    TerrainPipeline {
        version: 1,
        output: TerrainInput::Node { id },
        nodes: vec![TerrainNode {
            id,
            enabled: true,
            bypass: None,
            operation: TerrainOperation::TintV1 {
                elevation: TerrainInput::OriginalElevation,
                stops: vec![
                    TerrainTintStop {
                        elevation_m: -125.125,
                        srgb: [0., 0.25, 1., 0.5],
                    },
                    TerrainTintStop {
                        elevation_m: 0.,
                        srgb: [0.2, 0.5, 0.1, 1.],
                    },
                    TerrainTintStop {
                        elevation_m: 4200.75,
                        srgb: [1.; 4],
                    },
                ],
                stepped: false,
                reference_m: 0.1234567890123456,
            },
        }],
    }
}
#[test]
fn tint_contract_preserves_physical_stops_reference_and_working_color_version() {
    let p = graph();
    p.validate().unwrap();
    assert_eq!(p.nodes[0].operation.algorithm_id(), "linear-srgb-tint/1");
    assert_eq!(
        p.nodes[0].operation.typed_inputs(),
        vec![(TerrainInput::OriginalElevation, TerrainValueType::Elevation)]
    );
    assert_eq!(p.nodes[0].operation.output_type(), TerrainValueType::Color);
    let json = serde_json::to_string(&p).unwrap();
    assert_eq!(serde_json::from_str::<TerrainPipeline>(&json).unwrap(), p);
    let schema = serde_json::to_value(schemars::schema_for!(TerrainPipeline)).unwrap();
    jsonschema::validator_for(&schema)
        .unwrap()
        .validate(&serde_json::to_value(&p).unwrap())
        .unwrap();
}
#[test]
fn tint_contract_rejects_duplicate_nonfinite_unordered_and_invalid_colors() {
    for case in 0..8 {
        let mut p = graph();
        let TerrainOperation::TintV1 {
            stops, reference_m, ..
        } = &mut p.nodes[0].operation
        else {
            panic!()
        };
        match case {
            0 => stops[1].elevation_m = stops[0].elevation_m,
            1 => stops.swap(0, 1),
            2 => stops[0].elevation_m = f64::NAN,
            3 => *reference_m = f64::INFINITY,
            4 => stops[0].srgb[3] = -0.1,
            5 => stops[1].srgb[0] = 1.1,
            6 => stops[1].srgb[2] = f64::NAN,
            _ => stops.truncate(1),
        }
        let errors = p.validate().unwrap_err();
        assert!(
            errors
                .iter()
                .any(|e| e.code == TerrainErrorCode::InvalidParameter
                    && e.message.contains("strictly increasing finite metre stops")),
            "{errors:?}"
        );
    }
}

fn modulation_graph(strength: f64) -> TerrainPipeline {
    let mut p = graph();
    let color = TerrainInput::Node { id: p.nodes[0].id };
    let shade_id = TerrainNodeId(uuid::Uuid::from_u128(2));
    let output_id = TerrainNodeId(uuid::Uuid::from_u128(3));
    p.nodes.push(TerrainNode {
        id: shade_id,
        enabled: true,
        bypass: None,
        operation: TerrainOperation::Classic {
            elevation: TerrainInput::OriginalElevation,
            algorithm: ClassicAlgorithm::HornLambertV1,
            azimuth_deg: 315.,
            altitude_deg: 45.,
            z_factor: 1.,
        },
    });
    p.nodes.push(TerrainNode {
        id: output_id,
        enabled: true,
        bypass: None,
        operation: TerrainOperation::ModulateColorV1 {
            color,
            shade: TerrainInput::Node { id: shade_id },
            strength,
        },
    });
    p.output = TerrainInput::Node { id: output_id };
    p
}
#[test]
fn modulation_contract_preserves_typed_branches_even_at_zero_strength() {
    for strength in [0., 0.5, 1.] {
        let p = modulation_graph(strength);
        let validated = p.validate().unwrap();
        assert_eq!(validated.order.len(), 3);
        let op = &p.nodes[2].operation;
        assert_eq!(op.algorithm_id(), "premultiplied-color-shade-modulation/1");
        assert_eq!(op.output_type(), TerrainValueType::Color);
        assert_eq!(
            op.typed_inputs(),
            vec![
                (
                    TerrainInput::Node { id: p.nodes[0].id },
                    TerrainValueType::Color
                ),
                (
                    TerrainInput::Node { id: p.nodes[1].id },
                    TerrainValueType::ScalarShade
                ),
            ]
        );
        let json = serde_json::to_string(&p).unwrap();
        assert!(json.contains("modulate_color_v1"));
        assert_eq!(serde_json::from_str::<TerrainPipeline>(&json).unwrap(), p);
        let schema = serde_json::to_value(schemars::schema_for!(TerrainPipeline)).unwrap();
        jsonschema::validator_for(&schema)
            .unwrap()
            .validate(&serde_json::to_value(&p).unwrap())
            .unwrap();
    }
}
#[test]
fn modulation_contract_rejects_invalid_strength_and_swapped_types() {
    for strength in [f64::NAN, f64::NEG_INFINITY, f64::INFINITY, -0.1, 1.1] {
        assert!(
            modulation_graph(strength)
                .validate()
                .unwrap_err()
                .iter()
                .any(|e| e.code == TerrainErrorCode::InvalidParameter)
        );
    }
    for strength in [0., 1.] {
        let mut p = modulation_graph(strength);
        let TerrainOperation::ModulateColorV1 { color, shade, .. } = &mut p.nodes[2].operation
        else {
            panic!()
        };
        std::mem::swap(color, shade);
        assert!(
            p.validate()
                .unwrap_err()
                .iter()
                .any(|e| e.code == TerrainErrorCode::WrongInputType)
        );
    }
}
