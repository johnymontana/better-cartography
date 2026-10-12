use carto_core::terrain::*;

fn node(operation: TerrainOperation) -> TerrainNode {
    TerrainNode {
        id: TerrainNodeId::new(),
        enabled: true,
        bypass: None,
        operation,
    }
}
fn graph(nodes: Vec<TerrainNode>) -> TerrainPipeline {
    TerrainPipeline {
        version: PIPELINE_VERSION,
        output: TerrainInput::Node {
            id: nodes.last().unwrap().id,
        },
        nodes,
    }
}
fn filters() -> [TerrainOperation; 3] {
    [
        TerrainOperation::GaussianV1 {
            elevation: TerrainInput::OriginalElevation,
            sigma_m: 15.0,
            truncate_sigma: 3.0,
        },
        TerrainOperation::BilateralV1 {
            elevation: TerrainInput::OriginalElevation,
            spatial_sigma_m: 15.0,
            range_sigma_m: 20.0,
            truncate_sigma: 3.0,
        },
        TerrainOperation::PeronaMalikV1 {
            elevation: TerrainInput::OriginalElevation,
            diffusion_sigma_m: 60.0,
            gradient_threshold: 0.8,
        },
    ]
}
#[test]
fn physical_filter_parameters_roundtrip_without_pixel_radius_or_display_context() {
    let schema = serde_json::to_value(schemars::schema_for!(TerrainOperation)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    for operation in filters() {
        let json = serde_json::to_value(&operation).unwrap();
        validator.validate(&json).unwrap();
        assert_eq!(
            serde_json::from_value::<TerrainOperation>(json.clone()).unwrap(),
            operation
        );
        assert_eq!(operation.output_type(), TerrainValueType::Elevation);
        assert_eq!(
            operation.typed_inputs(),
            vec![(TerrainInput::OriginalElevation, TerrainValueType::Elevation)]
        );
        assert!(!operation.depends_on_map_scale());
        graph(vec![node(operation)]).validate().unwrap();
        let mut future = json;
        future["type"] = "bilateral_v999".into();
        assert!(serde_json::from_value::<TerrainOperation>(future).is_err());
    }
}
#[test]
fn all_invalid_physical_parameters_and_wrong_typed_filter_edges_are_rejected() {
    for value in [0.0, -1.0, f64::NAN, f64::NEG_INFINITY, f64::INFINITY] {
        for operation in [
            TerrainOperation::BilateralV1 {
                elevation: TerrainInput::OriginalElevation,
                spatial_sigma_m: value,
                range_sigma_m: 20.0,
                truncate_sigma: 3.0,
            },
            TerrainOperation::BilateralV1 {
                elevation: TerrainInput::OriginalElevation,
                spatial_sigma_m: 15.0,
                range_sigma_m: value,
                truncate_sigma: 3.0,
            },
            TerrainOperation::BilateralV1 {
                elevation: TerrainInput::OriginalElevation,
                spatial_sigma_m: 15.0,
                range_sigma_m: 20.0,
                truncate_sigma: value,
            },
            TerrainOperation::PeronaMalikV1 {
                elevation: TerrainInput::OriginalElevation,
                diffusion_sigma_m: value,
                gradient_threshold: 0.8,
            },
            TerrainOperation::PeronaMalikV1 {
                elevation: TerrainInput::OriginalElevation,
                diffusion_sigma_m: 60.0,
                gradient_threshold: value,
            },
        ] {
            assert!(graph(vec![node(operation)]).validate().is_err());
        }
    }
    let shade = node(TerrainOperation::Classic {
        elevation: TerrainInput::OriginalElevation,
        algorithm: ClassicAlgorithm::HornLambertV1,
        azimuth_deg: 315.0,
        altitude_deg: 45.0,
        z_factor: 1.0,
    });
    for mut operation in filters() {
        match &mut operation {
            TerrainOperation::GaussianV1 { elevation, .. }
            | TerrainOperation::BilateralV1 { elevation, .. }
            | TerrainOperation::PeronaMalikV1 { elevation, .. } => {
                *elevation = TerrainInput::Node { id: shade.id }
            }
            _ => unreachable!(),
        }
        assert!(
            graph(vec![shade.clone(), node(operation)])
                .validate()
                .is_err()
        );
    }
}
#[test]
fn scale_blend_is_a_versioned_two_shade_input_operation_with_ordered_positive_anchors() {
    let shade = node(TerrainOperation::Classic {
        elevation: TerrainInput::OriginalElevation,
        algorithm: ClassicAlgorithm::HornLambertV1,
        azimuth_deg: 315.0,
        altitude_deg: 45.0,
        z_factor: 1.0,
    });
    let input = TerrainInput::Node { id: shade.id };
    let operation = TerrainOperation::ScaleBlendShadeV1 {
        fine: input,
        coarse: input,
        scale_anchors: [25_000.0, 500_000.0],
    };
    assert_eq!(operation.algorithm_id(), "log-scale-shade-blend/1");
    assert!(operation.depends_on_map_scale());
    assert_eq!(
        operation.typed_inputs(),
        vec![
            (input, TerrainValueType::ScalarShade),
            (input, TerrainValueType::ScalarShade)
        ]
    );
    let valid = graph(vec![shade.clone(), node(operation)]);
    valid.validate().unwrap();
    let encoded = serde_json::to_value(&valid).unwrap();
    assert_eq!(
        serde_json::from_value::<TerrainPipeline>(encoded.clone()).unwrap(),
        valid
    );
    let schema = serde_json::to_value(schemars::schema_for!(TerrainPipeline)).unwrap();
    jsonschema::validator_for(&schema)
        .unwrap()
        .validate(&encoded)
        .unwrap();
    for anchors in [
        [0.0, 2.0],
        [-1.0, 2.0],
        [2.0, 2.0],
        [3.0, 2.0],
        [1.0, f64::INFINITY],
        [f64::NAN, 2.0],
    ] {
        assert!(
            graph(vec![
                shade.clone(),
                node(TerrainOperation::ScaleBlendShadeV1 {
                    fine: input,
                    coarse: input,
                    scale_anchors: anchors
                })
            ])
            .validate()
            .is_err()
        );
    }
    // Even an endpoint weight zero at runtime must not excuse a wrong graph type.
    assert!(
        graph(vec![
            shade,
            node(TerrainOperation::ScaleBlendShadeV1 {
                fine: input,
                coarse: TerrainInput::OriginalElevation,
                scale_anchors: [25_000.0, 500_000.0]
            })
        ])
        .validate()
        .is_err()
    );
}
