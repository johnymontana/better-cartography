use carto_core::terrain::*;

fn pipeline(operation: TerrainOperation) -> TerrainPipeline {
    let id = TerrainNodeId(uuid::Uuid::from_u128(1));
    let output = TerrainNodeId(uuid::Uuid::from_u128(2));
    TerrainPipeline {
        version: PIPELINE_VERSION,
        output: TerrainInput::Node { id: output },
        nodes: vec![
            TerrainNode {
                id,
                enabled: true,
                bypass: None,
                operation: TerrainOperation::Classic {
                    elevation: TerrainInput::OriginalElevation,
                    algorithm: ClassicAlgorithm::HornLambertV1,
                    azimuth_deg: 315.,
                    altitude_deg: 45.,
                    z_factor: 1.,
                },
            },
            TerrainNode {
                id: output,
                enabled: true,
                bypass: None,
                operation,
            },
        ],
    }
}
fn shade() -> TerrainInput {
    TerrainInput::Node {
        id: TerrainNodeId(uuid::Uuid::from_u128(1)),
    }
}

#[test]
fn tone_settings_are_versioned_typed_and_roundtrip() {
    for operation in [
        TerrainOperation::LevelsV1 {
            shade: shade(),
            input_range: [0.1, 0.9],
            gamma: 2.,
            output_range: [0.05, 0.95],
        },
        TerrainOperation::ClampShadeV1 {
            shade: shade(),
            range: [0.2, 0.8],
        },
        TerrainOperation::BlurShadeV1 {
            shade: shade(),
            sigma_m: 30.,
            truncate_sigma: 3.,
        },
        TerrainOperation::UnsharpShadeV1 {
            shade: shade(),
            sigma_m: 30.,
            truncate_sigma: 3.,
            amount: 1.5,
        },
    ] {
        assert_eq!(operation.output_type(), TerrainValueType::ScalarShade);
        assert_eq!(
            operation.typed_inputs(),
            vec![(shade(), TerrainValueType::ScalarShade)]
        );
        let p = pipeline(operation);
        p.validate().unwrap();
        assert_eq!(
            serde_json::from_str::<TerrainPipeline>(&serde_json::to_string(&p).unwrap()).unwrap(),
            p
        );
        let schema = serde_json::to_value(schemars::schema_for!(TerrainPipeline)).unwrap();
        jsonschema::validator_for(&schema)
            .unwrap()
            .validate(&serde_json::to_value(&p).unwrap())
            .unwrap();
    }
}
#[test]
fn invalid_ranges_and_wrong_input_types_are_rejected_before_execution() {
    for operation in [
        TerrainOperation::LevelsV1 {
            shade: shade(),
            input_range: [0.5, 0.5],
            gamma: 1.,
            output_range: [0., 1.],
        },
        TerrainOperation::LevelsV1 {
            shade: shade(),
            input_range: [0., 1.],
            gamma: 0.,
            output_range: [0., 1.],
        },
        TerrainOperation::LevelsV1 {
            shade: shade(),
            input_range: [0., 1.],
            gamma: 10.01,
            output_range: [0., 1.],
        },
        TerrainOperation::LevelsV1 {
            shade: shade(),
            input_range: [-1., 1.],
            gamma: 1.,
            output_range: [0., 1.],
        },
        TerrainOperation::LevelsV1 {
            shade: shade(),
            input_range: [0., 1.],
            gamma: 1.,
            output_range: [0.9, 0.1],
        },
        TerrainOperation::ClampShadeV1 {
            shade: shade(),
            range: [0.9, 0.1],
        },
        TerrainOperation::ClampShadeV1 {
            shade: shade(),
            range: [f64::NAN, 1.],
        },
        TerrainOperation::BlurShadeV1 {
            shade: shade(),
            sigma_m: 0.,
            truncate_sigma: 3.,
        },
        TerrainOperation::UnsharpShadeV1 {
            shade: shade(),
            sigma_m: 30.,
            truncate_sigma: 3.,
            amount: f64::INFINITY,
        },
        TerrainOperation::CurveV1 {
            shade: shade(),
            points: vec![[0.5, 0.], [0.5, 1.]],
        },
        TerrainOperation::AerialPerspectiveV1 {
            shade: shade(),
            elevation: shade(),
            range_m: [0., 1000.],
            strength: 0.2,
            brightness: 1.,
        },
        TerrainOperation::LevelsV1 {
            shade: TerrainInput::OriginalElevation,
            input_range: [0., 1.],
            gamma: 1.,
            output_range: [0., 1.],
        },
    ] {
        assert!(pipeline(operation).validate().is_err());
    }
    assert!(
        pipeline(TerrainOperation::ClampShadeV1 {
            shade: shade(),
            range: [0.5, 0.5]
        })
        .validate()
        .is_ok()
    );
    assert!(
        pipeline(TerrainOperation::LevelsV1 {
            shade: shade(),
            input_range: [0., 1.],
            gamma: 1.,
            output_range: [0.5, 0.5]
        })
        .validate()
        .is_ok()
    );
}
