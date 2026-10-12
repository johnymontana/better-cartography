use carto_core::terrain::*;

#[test]
fn degree_operations_roundtrip_with_explicit_units_and_unknown_versions_fail() {
    for operation in [
        TerrainOperation::SlopeDegreesV1 {
            elevation: TerrainInput::OriginalElevation,
        },
        TerrainOperation::AspectDegreesV1 {
            elevation: TerrainInput::OriginalElevation,
        },
    ] {
        let encoded = serde_json::to_value(&operation).unwrap();
        assert_eq!(
            serde_json::from_value::<TerrainOperation>(encoded.clone()).unwrap(),
            operation
        );
        let schema = serde_json::to_value(schemars::schema_for!(TerrainOperation)).unwrap();
        jsonschema::validator_for(&schema)
            .unwrap()
            .validate(&encoded)
            .unwrap();
        let mut future = encoded;
        future["type"] = "slope_degrees_v999".into();
        assert!(serde_json::from_value::<TerrainOperation>(future).is_err());
    }
}

#[test]
fn degree_runtime_ranges_are_not_normalized_shades_and_invalid_fill_is_rejected() {
    let tile = |values, valid, filled| TerrainTile {
        window: GridWindow {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        },
        values,
        valid: vec![valid],
        filled: vec![filled],
    };
    assert!(
        tile(TerrainValues::SlopeDegrees(vec![90.0]), true, false)
            .validate()
            .is_ok()
    );
    assert!(
        tile(TerrainValues::AspectDegrees(vec![359.0]), true, true)
            .validate()
            .is_ok()
    );
    for value in [-1.0, 90.01, f32::NAN, f32::INFINITY] {
        assert!(
            tile(TerrainValues::SlopeDegrees(vec![value]), true, false)
                .validate()
                .is_err()
        );
    }
    for value in [-1.0, 360.0, f32::NAN, f32::INFINITY] {
        assert!(
            tile(TerrainValues::AspectDegrees(vec![value]), true, false)
                .validate()
                .is_err()
        );
    }
    assert!(
        tile(TerrainValues::AspectDegrees(vec![0.0]), false, false)
            .validate()
            .is_ok()
    );
    assert!(
        tile(TerrainValues::AspectDegrees(vec![0.0]), false, true)
            .validate()
            .is_err()
    );
}
