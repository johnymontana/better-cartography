use super::*;
use crate::LayerId;
fn id(n: u128) -> TerrainNodeId {
    TerrainNodeId(uuid::Uuid::from_u128(n))
}
fn input(n: u128) -> TerrainInput {
    TerrainInput::Node { id: id(n) }
}
fn node(n: u128, operation: TerrainOperation) -> TerrainNode {
    TerrainNode {
        id: id(n),
        enabled: true,
        bypass: None,
        operation,
    }
}
fn pipeline() -> TerrainPipeline {
    use TerrainOperation::*;
    TerrainPipeline {
        version: PIPELINE_VERSION,
        output: input(9),
        nodes: vec![
            node(
                1,
                ElevationMaskV1 {
                    elevation: TerrainInput::OriginalElevation,
                    range_m: [-20., 0.],
                },
            ),
            node(
                2,
                VectorMaskV1 {
                    layer: LayerId::new(),
                    filter: Some("kind = 'lake'".into()),
                },
            ),
            node(3, InvertMaskV1 { mask: input(1) }),
            node(
                4,
                CombineMaskV1 {
                    left: input(2),
                    right: input(3),
                    mode: TerrainMaskCombine::Intersection,
                },
            ),
            node(
                5,
                FeatherMaskV1 {
                    mask: input(4),
                    sigma_m: 3.,
                },
            ),
            node(
                6,
                Classic {
                    elevation: TerrainInput::OriginalElevation,
                    algorithm: ClassicAlgorithm::LegacyHornLambertV0,
                    azimuth_deg: 315.,
                    altitude_deg: 45.,
                    z_factor: 1.,
                },
            ),
            node(
                7,
                FlattenShadeV1 {
                    shade: input(6),
                    mask: input(5),
                },
            ),
            node(9, ShadeToColorV1 { shade: input(7) }),
        ],
    }
}
#[test]
fn versioned_masks_roundtrip_and_schema_keep_typed_edges_and_unresolved_layer_ids() {
    let p = pipeline();
    let valid = p.validate().unwrap();
    for i in 1..=5 {
        assert_eq!(valid.output_types[&id(i)], TerrainValueType::Mask);
    }
    assert_eq!(valid.output_types[&id(7)], TerrainValueType::ScalarShade);
    let preset = TerrainPreset {
        version: PRESET_VERSION,
        id: "masked water".into(),
        revision: 1,
        pipeline: p,
        map_scale_denominator: 25000.,
    };
    preset.validate().unwrap();
    let value = serde_json::to_value(&preset).unwrap();
    jsonschema::validator_for(&crate::schema::terrain_preset().to_value())
        .unwrap()
        .validate(&value)
        .unwrap();
    let back: TerrainPreset = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(back, preset);
    let mut future = value;
    assert_eq!(
        future["pipeline"]["nodes"][1]["operation"]["type"],
        "vector_mask_v1"
    );
    future["pipeline"]["nodes"][1]["operation"]["type"] = serde_json::json!("vector_mask_v999");
    assert!(serde_json::from_value::<TerrainPreset>(future).is_err());
}
#[test]
fn masks_reject_wrong_types_cycles_bad_references_and_nonfinite_feather() {
    let base = pipeline();
    for bad in [
        TerrainOperation::InvertMaskV1 {
            mask: TerrainInput::OriginalElevation,
        },
        TerrainOperation::InvertMaskV1 { mask: input(999) },
        TerrainOperation::InvertMaskV1 { mask: input(3) },
        TerrainOperation::FeatherMaskV1 {
            mask: input(1),
            sigma_m: -1.,
        },
        TerrainOperation::FeatherMaskV1 {
            mask: input(1),
            sigma_m: f64::NAN,
        },
        TerrainOperation::FeatherMaskV1 {
            mask: input(1),
            sigma_m: f64::INFINITY,
        },
        TerrainOperation::VectorMaskV1 {
            layer: LayerId(uuid::Uuid::nil()),
            filter: None,
        },
        TerrainOperation::VectorMaskV1 {
            layer: LayerId::new(),
            filter: Some(" ".into()),
        },
    ] {
        let mut p = base.clone();
        p.nodes[2].operation = bad;
        assert!(p.validate().is_err());
    }
    let mut p = base.clone();
    p.nodes[4].operation = TerrainOperation::FeatherMaskV1 {
        mask: input(4),
        sigma_m: 0.,
    };
    p.validate().unwrap();
    p.nodes[6].operation = TerrainOperation::FlattenShadeV1 {
        shade: input(2),
        mask: input(5),
    };
    assert!(p.validate().is_err());
}

#[test]
fn physical_masks_keep_degree_contracts_explicit_and_reject_ambiguous_sectors() {
    let mut p = pipeline();
    p.nodes.extend([
        node(
            10,
            TerrainOperation::SlopeDegreesV1 {
                elevation: TerrainInput::OriginalElevation,
            },
        ),
        node(
            11,
            TerrainOperation::AspectDegreesV1 {
                elevation: TerrainInput::OriginalElevation,
            },
        ),
        node(
            12,
            TerrainOperation::SlopeMaskV1 {
                slope: input(10),
                range_deg: [0., 30.],
            },
        ),
        node(
            13,
            TerrainOperation::AspectMaskV1 {
                slope: input(10),
                aspect: input(11),
                range: TerrainAspectRange::Sector {
                    start_deg: 350.,
                    end_deg: 10.,
                },
                flat: TerrainFlatAspect::Exclude,
            },
        ),
    ]);
    p.validate().unwrap();
    let json = serde_json::to_value(&p).unwrap();
    assert_eq!(serde_json::from_value::<TerrainPipeline>(json).unwrap(), p);
    for range in [
        TerrainAspectRange::Sector {
            start_deg: 0.,
            end_deg: 0.,
        },
        TerrainAspectRange::Sector {
            start_deg: 360.,
            end_deg: 10.,
        },
        TerrainAspectRange::Sector {
            start_deg: 1.,
            end_deg: f64::NAN,
        },
    ] {
        let mut bad = p.clone();
        if let TerrainOperation::AspectMaskV1 { range: target, .. } =
            &mut bad.nodes.last_mut().unwrap().operation
        {
            *target = range;
        }
        assert!(bad.validate().is_err());
    }
    let last = p.nodes.last_mut().unwrap();
    if let TerrainOperation::AspectMaskV1 { slope, .. } = &mut last.operation {
        *slope = input(6);
    }
    assert!(
        p.validate().is_err(),
        "a shade is not a physical slope field"
    );
}
