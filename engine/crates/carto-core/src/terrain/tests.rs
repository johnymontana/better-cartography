use super::*;
use crate::{Bbox, Crs, RasterSource};
use serde_json::json;
use uuid::Uuid;

fn id(value: u128) -> TerrainNodeId {
    TerrainNodeId(Uuid::from_u128(value))
}
fn input(value: u128) -> TerrainInput {
    TerrainInput::Node { id: id(value) }
}
fn node(value: u128, operation: TerrainOperation) -> TerrainNode {
    TerrainNode {
        id: id(value),
        enabled: true,
        bypass: None,
        operation,
    }
}

/// Two independent shade branches, the original elevation, and a mask all
/// contribute to the final color. Reverse authoring order to exercise DAG
/// validation independently of the storage/list order.
fn branched_pipeline() -> TerrainPipeline {
    let original = TerrainInput::OriginalElevation;
    use TerrainOperation::*;
    let mut nodes = vec![
        node(
            1,
            GaussianV1 {
                elevation: original,
                sigma_m: 15.0,
                truncate_sigma: 3.0,
            },
        ),
        node(
            2,
            Classic {
                elevation: input(1),
                algorithm: ClassicAlgorithm::HornLambertV1,
                azimuth_deg: 315.0,
                altitude_deg: 45.0,
                z_factor: 1.0,
            },
        ),
        node(
            3,
            Multidirectional {
                elevation: original,
                algorithm: MultidirectionalAlgorithm::MarkV1,
                altitude_deg: 45.0,
                z_factor: 1.0,
            },
        ),
        node(
            4,
            CombineShadeV1 {
                inputs: vec![
                    WeightedShade {
                        input: input(2),
                        weight: 3.0,
                    },
                    WeightedShade {
                        input: input(3),
                        weight: 1.0,
                    },
                ],
            },
        ),
        node(
            5,
            AerialPerspectiveV1 {
                shade: input(4),
                elevation: original,
                range_m: [-50.0, 3000.0],
                strength: 0.3,
                brightness: 0.2,
            },
        ),
        node(
            6,
            CurveV1 {
                shade: input(5),
                points: vec![[0.0, 0.1], [0.5, 0.55], [1.0, 0.95]],
            },
        ),
        node(
            7,
            ElevationMaskV1 {
                elevation: original,
                range_m: [-10.0, 0.0],
            },
        ),
        node(
            8,
            TintV1 {
                elevation: original,
                reference_m: 0.0,
                stepped: false,
                stops: vec![
                    TerrainTintStop {
                        elevation_m: -50.0,
                        srgb: [0.0, 0.2, 0.8, 0.5],
                    },
                    TerrainTintStop {
                        elevation_m: 3000.0,
                        srgb: [1.0, 1.0, 1.0, 1.0],
                    },
                ],
            },
        ),
        node(9, ShadeToColorV1 { shade: input(6) }),
        node(
            10,
            BlendV1 {
                bottom: input(8),
                top: input(9),
                mask: Some(input(7)),
                mode: TerrainBlend::Multiply,
                opacity: 0.7,
            },
        ),
    ];
    nodes.reverse();
    TerrainPipeline {
        version: PIPELINE_VERSION,
        nodes,
        output: input(10),
    }
}
fn document() -> TerrainDocument {
    let manifest = ManagedTerrainFile {
        path: "assets/terrain/dependencies.json".into(),
        sha256: "cd".repeat(32),
        bytes: 123,
    };
    TerrainDocument {
        version: TERRAIN_VERSION,
        sources: vec![TerrainSource {
            id: TerrainSourceId(Uuid::from_u128(100)),
            location: TerrainLocation::LinkedFile {
                path: "fixtures/alps.tif".into(),
            },
            revision: Some(SourceRevision::Sha256 {
                value: "ab".repeat(32),
            }),
            horizontal_crs: Some(Crs::WGS84),
            geo_transform: Some([8.0, 0.001, 0.0, 47.0, 0.0, -0.001]),
            size: Some([512, 512]),
            band: TerrainBand {
                band: 1,
                sample_type: Some(TerrainSampleType::Float64),
                scale: 0.5,
                offset: -100.0,
                nodata: TerrainNodata::Value(-9999.0),
                vertical_unit: VerticalUnit::Metres,
                vertical_reference: VerticalReference::Unknown,
            },
            preparation: Some(PreparedTerrainSource {
                dependency_manifest: manifest.clone(),
                horizontal_operation: ResolvedHorizontalOperation {
                    source_crs: Crs::WGS84,
                    processing_crs: Crs::Epsg { code: 32632 },
                    pipeline: "+proj=pipeline +step +inv +proj=utm +zone=32 +ellps=WGS84 +step +proj=unitconvert +xy_in=rad +xy_out=deg".into(),
                    area_of_interest_wgs84: Bbox::new(8.0, 46.0, 9.0, 47.0),
                    source_epoch: None,
                    processing_epoch: None,
                    proj_version: "test-pinned".into(),
                    proj_db_sha256: "ef".repeat(32),
                    grids: vec![],
                },
                acquisition_zoom: None,
            }),
            provenance: TerrainProvenance {
                dataset: "synthetic-alps".into(),
                provider: "test".into(),
                license: "CC0".into(),
                attribution: "Analytical fixture".into(),
                source_url: Some("https://example.test/fixture.tif".into()),
                acquired_at: None,
                assumptions: vec![],
            },
        }],
        preprocessing: Some(TerrainPreprocessing {
            resampling: TerrainResampling::FootprintCubicV1(FootprintCubicV1 { max_axis_samples: 256, max_contributors: 65536, max_stencil_residual_px: 0.05 }),
            void_fill: None,
        }),
        processing: Some(TerrainProcessing {
            grid: ProcessingGrid {
                crs: Crs::Epsg { code: 32632 },
                origin: [500000.0, 5200000.0],
                resolution_m: 15.0,
                width: 512,
                height: 512,
            },
            selection: ProcessingSelection::Explicit,
        }),
        map_scale_denominator: Some(100000.0),
        pipeline: branched_pipeline(),
        source_managed_files: vec![manifest.clone()],
        retouch: vec![],
        managed_files: vec![manifest],
        legacy_notes: vec![],
        legacy: None,
    }
}

#[test]
fn prepared_terrain_float_bits_survive_json_and_repeated_package_roundtrips() {
    // Native Save As -> Open -> Duplicate exposed this real Mattertal AOI.
    // Without serde_json's float_roundtrip, parsing its saved decimal changes
    // 0x401e91fb9c2aa117 to 0x401e91fb9c2aa118 (one ULP), altering identity.
    let longitude = f64::from_bits(0x401e_91fb_9c2a_a117);
    let mut terrain = document();
    terrain.sources[0]
        .preparation
        .as_mut()
        .unwrap()
        .horizontal_operation
        .area_of_interest_wgs84 = Bbox::new(
        7.499675454381094,
        46.09380846519061,
        longitude,
        46.23646402261351,
    );
    terrain.sources[0].band.scale = longitude;
    terrain.sources[0].band.offset = -longitude;
    terrain.validate_storage().unwrap();
    let expected_key = terrain
        .cache_key_material(
            GridWindow {
                x: 0,
                y: 0,
                width: 8,
                height: 8,
            },
            TerrainQuality::Final,
            "float-roundtrip-test",
        )
        .unwrap();
    let assert_metadata = |loaded: &TerrainDocument| {
        let source = &loaded.sources[0];
        assert_eq!(
            source
                .preparation
                .as_ref()
                .unwrap()
                .horizontal_operation
                .area_of_interest_wgs84
                .max_x
                .to_bits(),
            longitude.to_bits()
        );
        assert_eq!(source.band.scale.to_bits(), longitude.to_bits());
        assert_eq!(source.band.offset.to_bits(), (-longitude).to_bits());
        assert_eq!(
            loaded
                .cache_key_material(
                    GridWindow {
                        x: 0,
                        y: 0,
                        width: 8,
                        height: 8,
                    },
                    TerrainQuality::Final,
                    "float-roundtrip-test",
                )
                .unwrap(),
            expected_key
        );
    };
    let direct: TerrainDocument =
        serde_json::from_str(&serde_json::to_string(&terrain).unwrap()).unwrap();
    assert_metadata(&direct);

    let mut project = crate::Project::new("Exact terrain metadata");
    project.layers.push(crate::Layer::new(
        "Terrain",
        crate::LayerKind::Terrain { document: terrain },
    ));
    let mut json = project.to_json().unwrap();
    let package = tempfile::tempdir().unwrap();
    for _ in 0..3 {
        // Project's version gate passes through serde_json::Value as well as
        // typed terrain deserialization; both paths must preserve the bits.
        let reopened = crate::Project::from_json(&json).unwrap();
        assert_eq!(reopened, project);
        crate::package::save(&reopened, package.path()).unwrap();
        let loaded = crate::package::load(package.path()).unwrap();
        let crate::LayerKind::Terrain { document } = &loaded.layers[0].kind else {
            panic!("terrain layer missing after package roundtrip");
        };
        assert_metadata(document);
        assert_eq!(loaded, project);
        let next = loaded.to_json().unwrap();
        assert_eq!(next, json);
        json = next;
    }
}

#[test]
fn integer_nodata_roundtrips_without_a_floating_point_intermediate() {
    for (nodata, expected) in [
        (
            TerrainNodata::Int64(i64::MIN),
            json!({"type":"int64", "value":"-9223372036854775808"}),
        ),
        (
            TerrainNodata::Int64(i64::MAX),
            json!({"type":"int64", "value":"9223372036854775807"}),
        ),
        (
            TerrainNodata::UInt64(u64::MAX),
            json!({"type":"uint64", "value":"18446744073709551615"}),
        ),
    ] {
        assert_eq!(serde_json::to_value(nodata).unwrap(), expected);
        assert_eq!(
            serde_json::from_value::<TerrainNodata>(expected).unwrap(),
            nodata
        );
    }
    for value in [
        json!({"type":"uint64", "value":18446744073709551615u64}),
        json!({"type":"int64", "value":"+1"}),
        json!({"type":"uint64", "value":"01"}),
        json!({"type":"int64", "value":"9223372036854775808"}),
    ] {
        assert!(serde_json::from_value::<TerrainNodata>(value).is_err());
    }
    let mut d = document();
    d.sources[0].band.sample_type = Some(TerrainSampleType::UInt64);
    d.sources[0].band.nodata = TerrainNodata::UInt64(u64::MAX);
    d.validate_storage().unwrap();
    d.sources[0].band.nodata = TerrainNodata::Value(u64::MAX as f64);
    has(d.validate_storage(), TerrainErrorCode::InvalidParameter);
}

#[test]
fn terrain_v1_migration_preserves_data_but_requires_explicit_preparation() {
    let mut old = document();
    old.preprocessing = None;
    old.sources[0].preparation = None;
    old.sources[0].band.sample_type = None;
    let mut json = serde_json::to_value(&old).unwrap();
    json["version"] = json!(1);
    json.as_object_mut().unwrap().remove("source_managed_files");
    json.as_object_mut().unwrap().remove("retouch");
    json.as_object_mut().unwrap().remove("preprocessing");
    json["sources"][0]
        .as_object_mut()
        .unwrap()
        .remove("preparation");
    json["sources"][0]["band"]
        .as_object_mut()
        .unwrap()
        .remove("sample_type");
    let migrated: TerrainDocument = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(migrated, old);
    migrated.validate_storage().unwrap();
    has(
        migrated.validate_for_execution(0.0, inspect),
        TerrainErrorCode::MissingPreparation,
    );
    assert_eq!(
        serde_json::to_value(&migrated).unwrap()["version"],
        TERRAIN_VERSION
    );
    json["preprocessing"] = serde_json::to_value(document().preprocessing).unwrap();
    assert!(serde_json::from_value::<TerrainDocument>(json).is_err());
}

#[test]
fn prepared_identity_changes_cache_and_must_match_inventory_and_crs() {
    let d = document();
    let key = |d: &TerrainDocument| {
        d.cache_key_material(
            GridWindow {
                x: 0,
                y: 0,
                width: 8,
                height: 8,
            },
            TerrainQuality::Final,
            "test-v1",
        )
        .unwrap()
    };
    let original = key(&d);
    let mut changed = d.clone();
    let TerrainResampling::FootprintCubicV1(policy) =
        &mut changed.preprocessing.as_mut().unwrap().resampling;
    policy.max_stencil_residual_px = 0.1;
    assert_ne!(key(&changed), original);
    let mut changed = d.clone();
    changed.sources[0]
        .preparation
        .as_mut()
        .unwrap()
        .horizontal_operation
        .proj_db_sha256 = "01".repeat(32);
    assert_ne!(key(&changed), original);
    let mut changed = d.clone();
    changed.sources[0]
        .preparation
        .as_mut()
        .unwrap()
        .dependency_manifest
        .sha256 = "02".repeat(32);
    has(
        changed.validate_storage(),
        TerrainErrorCode::UnsafeReference,
    );
    changed.managed_files[0].sha256 = "02".repeat(32);
    changed.source_managed_files[0].sha256 = "02".repeat(32);
    assert_ne!(key(&changed), original);
    changed.sources[0]
        .preparation
        .as_mut()
        .unwrap()
        .horizontal_operation
        .processing_crs = Crs::WGS84;
    has(changed.validate_storage(), TerrainErrorCode::InvalidCrs);
}

#[test]
fn preparation_rejects_unbounded_numbers_and_unsafe_operation_resources() {
    let mut d = document();
    let TerrainResampling::FootprintCubicV1(policy) =
        &mut d.preprocessing.as_mut().unwrap().resampling;
    policy.max_stencil_residual_px = f64::NAN;
    has(d.validate_storage(), TerrainErrorCode::InvalidParameter);
    let mut d = document();
    d.sources[0]
        .preparation
        .as_mut()
        .unwrap()
        .horizontal_operation
        .pipeline = "+proj=hgridshift +grids=/tmp/private/grid.tif".into();
    has(d.validate_storage(), TerrainErrorCode::InvalidParameter);
    let fill = BoundedIdwV1 {
        max_hole_area_m2: 100.0,
        max_hole_radius_m: 10.0,
        search_radius_m: 20.0,
        power: 2.0,
        min_neighbors: 1,
        max_neighbors: 8,
    };
    fill.validate().unwrap();
    assert!(
        BoundedIdwV1 {
            search_radius_m: f64::MAX,
            ..fill
        }
        .validate()
        .is_err()
    );
    assert!(
        BoundedIdwV1 {
            min_neighbors: 9,
            ..fill
        }
        .validate()
        .is_err()
    );
}

#[test]
fn dependency_manifest_preserves_order_missing_members_and_exact_revisions() {
    let revision = SourceRevision::Sha256 {
        value: "ab".repeat(32),
    };
    let member = TerrainDependency {
        key: "root".into(),
        parent: None,
        location: TerrainLocation::Https {
            url: "https://example.test/0/0/0.png".into(),
        },
        tile: Some(TerrainTileAddress {
            zoom: 0,
            x: 0,
            y: 0,
        }),
        state: TerrainDependencyState::Missing { http_status: 404 },
        provenance: TerrainProvenance::default(),
    };
    let mut manifest = TerrainDependencyManifest {
        version: 1,
        source_id: TerrainSourceId::new(),
        root_revision: revision,
        members: vec![
            member.clone(),
            TerrainDependency {
                key: "child".into(),
                parent: Some("root".into()),
                ..member
            },
        ],
    };
    manifest.validate().unwrap();
    let json = serde_json::to_string(&manifest).unwrap();
    assert_eq!(
        serde_json::from_str::<TerrainDependencyManifest>(&json).unwrap(),
        manifest
    );
    manifest.members.reverse();
    assert!(manifest.validate().is_err());
    manifest.members.reverse();
    manifest.members[0].state = TerrainDependencyState::Missing { http_status: 500 };
    assert!(manifest.validate().is_err());
}
fn inspect(crs: &Crs) -> Result<TerrainCrsFacts, String> {
    match crs {
        Crs::Epsg { code: 4326 } => Ok(TerrainCrsFacts {
            projected: false,
            metres_per_unit: None,
        }),
        Crs::Epsg {
            code: 32632 | 32732,
        } => Ok(TerrainCrsFacts {
            projected: true,
            metres_per_unit: Some(1.0),
        }),
        _ => Err("unknown test CRS".into()),
    }
}
fn operation(pipeline: &mut TerrainPipeline, value: u128) -> &mut TerrainOperation {
    &mut pipeline
        .nodes
        .iter_mut()
        .find(|n| n.id == id(value))
        .unwrap()
        .operation
}
fn has<T: std::fmt::Debug>(result: Result<T, Vec<TerrainDiagnostic>>, code: TerrainErrorCode) {
    let errors = result.unwrap_err();
    assert!(
        errors.iter().any(|e| e.code == code),
        "expected {code:?}, got {errors:?}"
    );
    assert!(
        errors
            .iter()
            .all(|e| !e.path.is_empty() && !e.message.is_empty())
    );
}

#[test]
fn branches_original_elevation_mask_and_color_have_stable_typed_order() {
    let d = document();
    d.validate_storage().unwrap();
    let plan = d.validate_for_execution(0.0, inspect).unwrap();
    assert_eq!(plan.order, (1..=10).map(id).collect::<Vec<_>>());
    assert_eq!(plan.output_types[&id(1)], TerrainValueType::Elevation);
    assert_eq!(plan.output_types[&id(4)], TerrainValueType::ScalarShade);
    assert_eq!(plan.output_types[&id(7)], TerrainValueType::Mask);
    assert_eq!(plan.output_types[&id(10)], TerrainValueType::Color);
    let mut reordered = d.pipeline.clone();
    reordered.nodes.rotate_left(3);
    assert_eq!(reordered.validate().unwrap(), plan);
    let json = serde_json::to_string(&d).unwrap();
    let back: TerrainDocument = serde_json::from_str(&json).unwrap();
    assert_eq!(back, d);
    assert_eq!(back.validate_for_execution(0.0, inspect).unwrap(), plan);
    let value = serde_json::to_value(&back).unwrap();
    jsonschema::validator_for(&crate::schema::terrain().to_value())
        .unwrap()
        .validate(&value)
        .unwrap();
    let preset = TerrainPreset {
        version: PRESET_VERSION,
        id: "branched-relief".into(),
        revision: 1,
        pipeline: back.pipeline.clone(),
        map_scale_denominator: back.map_scale_denominator.unwrap(),
    };
    preset.validate().unwrap();
    let value = serde_json::to_value(&preset).unwrap();
    jsonschema::validator_for(&crate::schema::terrain_preset().to_value())
        .unwrap()
        .validate(&value)
        .unwrap();
    assert_eq!(
        serde_json::from_value::<TerrainPreset>(value).unwrap(),
        preset
    );
}

#[test]
fn cyclic_dangling_duplicate_and_mistyped_inputs_are_distinct_errors() {
    let mut p = branched_pipeline();
    *operation(&mut p, 1) = TerrainOperation::GaussianV1 {
        elevation: input(1),
        sigma_m: 1.0,
        truncate_sigma: 3.0,
    };
    has(p.validate(), TerrainErrorCode::Cycle);
    let mut p = branched_pipeline();
    p.output = input(999);
    has(p.validate(), TerrainErrorCode::DanglingInput);
    let mut p = branched_pipeline();
    p.nodes.push(p.nodes[0].clone());
    has(p.validate(), TerrainErrorCode::DuplicateId);
    let mut p = branched_pipeline();
    if let TerrainOperation::BlendV1 { mask, .. } = operation(&mut p, 10) {
        *mask = Some(input(2));
    }
    has(p.validate(), TerrainErrorCode::WrongInputType);
    let mut d = document();
    d.pipeline.output = TerrainInput::OriginalElevation;
    has(
        d.validate_for_execution(0.0, inspect),
        TerrainErrorCode::WrongInputType,
    );
}

#[test]
fn disabled_nodes_need_an_explicit_type_correct_acyclic_bypass() {
    let mut p = branched_pipeline();
    let n = p.nodes.iter_mut().find(|n| n.id == id(1)).unwrap();
    n.enabled = false;
    has(p.validate(), TerrainErrorCode::WrongInputType);
    p.nodes.iter_mut().find(|n| n.id == id(1)).unwrap().bypass =
        Some(TerrainInput::OriginalElevation);
    p.validate().unwrap();
    p.nodes.iter_mut().find(|n| n.id == id(1)).unwrap().bypass = Some(input(2));
    has(p.validate(), TerrainErrorCode::WrongInputType);
    p.nodes.iter_mut().find(|n| n.id == id(1)).unwrap().bypass = Some(input(1));
    has(p.validate(), TerrainErrorCode::Cycle);
}

#[test]
fn typed_nonfinite_and_invalid_node_parameters_fail_before_serialization() {
    let bad = [
        (
            1,
            TerrainOperation::GaussianV1 {
                elevation: TerrainInput::OriginalElevation,
                sigma_m: f64::NAN,
                truncate_sigma: 3.0,
            },
        ),
        (
            2,
            TerrainOperation::Classic {
                elevation: input(1),
                algorithm: ClassicAlgorithm::HornLambertV1,
                azimuth_deg: f64::INFINITY,
                altitude_deg: 45.0,
                z_factor: 1.0,
            },
        ),
        (
            3,
            TerrainOperation::Multidirectional {
                elevation: TerrainInput::OriginalElevation,
                algorithm: MultidirectionalAlgorithm::MarkV1,
                altitude_deg: 91.0,
                z_factor: 1.0,
            },
        ),
        (
            4,
            TerrainOperation::CombineShadeV1 {
                inputs: vec![WeightedShade {
                    input: input(2),
                    weight: 0.0,
                }],
            },
        ),
        (
            5,
            TerrainOperation::AerialPerspectiveV1 {
                shade: input(4),
                elevation: TerrainInput::OriginalElevation,
                range_m: [1.0, 1.0],
                strength: 0.2,
                brightness: 0.2,
            },
        ),
        (
            6,
            TerrainOperation::CurveV1 {
                shade: input(5),
                points: vec![[0.5, 0.2], [0.5, 0.8]],
            },
        ),
        (
            8,
            TerrainOperation::TintV1 {
                elevation: TerrainInput::OriginalElevation,
                reference_m: 0.0,
                stepped: false,
                stops: vec![
                    TerrainTintStop {
                        elevation_m: f64::NEG_INFINITY,
                        srgb: [0.0, 0.0, 0.0, 1.0],
                    },
                    TerrainTintStop {
                        elevation_m: 1.0,
                        srgb: [1.0; 4],
                    },
                ],
            },
        ),
        (
            10,
            TerrainOperation::BlendV1 {
                bottom: input(8),
                top: input(9),
                mask: None,
                mode: TerrainBlend::Normal,
                opacity: 1.01,
            },
        ),
    ];
    for (n, bad_operation) in bad {
        let mut d = document();
        *operation(&mut d.pipeline, n) = bad_operation;
        has(d.validate_storage(), TerrainErrorCode::InvalidParameter);
    }
}

#[test]
fn grid_corner_centres_halo_and_extent_are_unambiguous() {
    let grid = ProcessingGrid {
        crs: Crs::Epsg { code: 32632 },
        origin: [100.25, 200.75],
        resolution_m: 2.0,
        width: 3,
        height: 2,
    };
    grid.validate().unwrap();
    assert_eq!(grid.center(0, 0).unwrap(), [101.25, 199.75]);
    assert_eq!(grid.center(2, 1).unwrap(), [105.25, 197.75]);
    assert_eq!(grid.center(-1, -1).unwrap(), [99.25, 201.75]);
    assert_eq!(
        grid.extent().unwrap(),
        Bbox::new(100.25, 196.75, 106.25, 200.75)
    );
    assert_eq!(
        GridWindow {
            x: -2,
            y: -2,
            width: 8,
            height: 6
        }
        .checked_cells(),
        Some(48)
    );
    assert_eq!(
        GridWindow {
            x: i64::MAX,
            y: 0,
            width: 1,
            height: 1
        }
        .checked_cells(),
        None
    );
    assert_eq!(
        GridWindow {
            x: 0,
            y: 0,
            width: 0,
            height: 1
        }
        .checked_cells(),
        None
    );
}

#[test]
fn invalid_or_unrepresentable_grids_are_rejected_without_allocation() {
    let base = document().processing.unwrap().grid;
    for (width, height, resolution, origin) in [
        (0, 1, 1.0, [0.0, 0.0]),
        (1, 0, 1.0, [0.0, 0.0]),
        (1, 1, 0.0, [0.0, 0.0]),
        (1, 1, f64::INFINITY, [0.0, 0.0]),
        (1, 1, 1.0, [f64::NAN, 0.0]),
        (u64::MAX, 2, 1.0, [0.0, 0.0]),
        (1, 1, 1.0, [1e30, 1e30]),
        (1u64 << 40, 1u64 << 40, 1.0, [0.0, 0.0]),
    ] {
        let grid = ProcessingGrid {
            width,
            height,
            resolution_m: resolution,
            origin,
            ..base.clone()
        };
        assert_eq!(
            grid.validate().unwrap_err().code,
            TerrainErrorCode::InvalidGrid
        );
    }
}

#[test]
fn automatic_crs_is_bounded_and_explicit_crs_uses_native_facts() {
    assert_eq!(
        suggest_processing_crs(Bbox::new(8.0, 46.0, 9.0, 47.0)).unwrap(),
        Crs::Epsg { code: 32632 }
    );
    assert_eq!(
        suggest_processing_crs(Bbox::new(8.0, -47.0, 9.0, -46.0)).unwrap(),
        Crs::Epsg { code: 32732 }
    );
    for bounds in [
        Bbox::new(5.9, 46.0, 6.1, 47.0),
        Bbox::new(8.0, -1.0, 9.0, 1.0),
        Bbox::new(8.0, 83.0, 9.0, 85.0),
        Bbox::new(-170.0, 46.0, 170.0, 47.0),
        Bbox::new(8.0, 44.0, 9.0, 48.0),
        Bbox::new(f64::INFINITY, 0.0, f64::INFINITY, 1.0),
        Bbox::new(f64::NEG_INFINITY, 0.0, f64::NEG_INFINITY, 1.0),
        Bbox::new(f64::NAN, 0.0, 9.0, 1.0),
        Bbox::new(1e300, 0.0, 1e300, 1.0),
        Bbox::new(-1e300, 0.0, -1e300, 1.0),
    ] {
        assert_eq!(
            suggest_processing_crs(bounds).unwrap_err().code,
            TerrainErrorCode::InvalidCrs
        );
    }
    let d = document();
    for facts in [
        TerrainCrsFacts {
            projected: false,
            metres_per_unit: Some(1.0),
        },
        TerrainCrsFacts {
            projected: true,
            metres_per_unit: Some(0.3048),
        },
        TerrainCrsFacts {
            projected: true,
            metres_per_unit: None,
        },
    ] {
        has(
            d.validate_for_execution(0.0, |_| Ok(facts)),
            TerrainErrorCode::InvalidCrs,
        );
    }
    has(
        d.validate_for_execution(0.0, |_| Err("definition missing".into())),
        TerrainErrorCode::InvalidCrs,
    );
    let mut d = document();
    d.processing.as_mut().unwrap().selection = ProcessingSelection::AutoUtm {
        aoi_wgs84: Bbox::new(8.0, 46.0, 9.0, 47.0),
    };
    d.processing.as_mut().unwrap().grid.crs = Crs::Epsg { code: 32631 };
    has(d.validate_storage(), TerrainErrorCode::InvalidCrs);
}

#[test]
fn managed_references_are_relative_durable_and_content_addressed() {
    let valid = ManagedTerrainFile {
        path: "assets/terrain/source/elevation.tif".into(),
        sha256: "ab".repeat(32),
        bytes: 1024,
    };
    valid.validate().unwrap();
    for path in [
        "/tmp/dem.tif",
        "../dem.tif",
        "assets/terrain/../dem.tif",
        "assets/terrain//dem.tif",
        "assets/terrain/./dem.tif",
        "cache/terrain/dem.tif",
        "assets/terrain/C:dem.tif",
        "assets/terrain/dir\\dem.tif",
    ] {
        let file = ManagedTerrainFile {
            path: path.into(),
            ..valid.clone()
        };
        assert_eq!(
            file.validate().unwrap_err().code,
            TerrainErrorCode::UnsafeReference,
            "{path}"
        );
    }
    for (hash, bytes) in [
        ("bad".into(), 1024),
        ("z".repeat(64), 1024),
        ("ab".repeat(32), 0),
    ] {
        assert!(
            ManagedTerrainFile {
                sha256: hash,
                bytes,
                ..valid.clone()
            }
            .validate()
            .is_err()
        );
    }
    let mut d = document();
    d.managed_files = vec![valid.clone(), valid];
    has(d.validate_storage(), TerrainErrorCode::UnsafeReference);
}

#[test]
fn sources_reject_credentials_and_nonphysical_metadata() {
    for url in [
        "https://user:secret@example.test/a.tif",
        "https://example.test/a.tif?token=secret",
        "https://example.test/a.tif#secret",
        "http://example.test/a.tif",
        "https:///a.tif",
    ] {
        let mut d = document();
        d.sources[0].location = TerrainLocation::Https { url: url.into() };
        has(d.validate_storage(), TerrainErrorCode::UnsafeReference);
    }
    let wrapped = "/vsicurl?url=https%3A%2F%2Fx%2Fdem%3Ftoken%3Dsecret";
    let mut d = document();
    d.sources[0].location = TerrainLocation::LinkedFile {
        path: wrapped.into(),
    };
    has(d.validate_storage(), TerrainErrorCode::UnsafeReference);
    let legacy = TerrainDocument::from_legacy(
        RasterSource::File {
            path: wrapped.into(),
        },
        LegacyTerrainPipeline::classic(),
    );
    has(legacy.validate_storage(), TerrainErrorCode::UnsafeReference);
    let mut d = document();
    d.sources[0].provenance.source_url = Some("https://example.test/?secret=x".into());
    has(d.validate_storage(), TerrainErrorCode::UnsafeReference);
    let mut d = document();
    d.sources.push(d.sources[0].clone());
    has(d.validate_storage(), TerrainErrorCode::DuplicateId);
    for affine in [
        [0.0, 1.0, 2.0, 0.0, 2.0, 4.0],
        [0.0, f64::NAN, 0.0, 0.0, 0.0, -1.0],
        [0.0, 1e308, 0.0, 0.0, 0.0, -1e308],
    ] {
        let mut d = document();
        d.sources[0].geo_transform = Some(affine);
        has(d.validate_storage(), TerrainErrorCode::InvalidGrid);
    }
    for sentinel in [f64::NAN, f64::INFINITY] {
        let mut d = document();
        d.sources[0].band.nodata = TerrainNodata::Value(sentinel);
        has(d.validate_storage(), TerrainErrorCode::InvalidParameter);
    }
}

#[test]
fn new_documents_cannot_omit_required_metadata_or_claim_unknown_units() {
    let mut variants = Vec::new();
    let mut d = document();
    d.processing = None;
    variants.push((d, TerrainErrorCode::MissingProcessing));
    let mut d = document();
    d.map_scale_denominator = None;
    variants.push((d, TerrainErrorCode::MissingProcessing));
    let mut d = document();
    d.sources[0].revision = None;
    variants.push((d, TerrainErrorCode::MissingSourceMetadata));
    let mut d = document();
    d.sources[0].horizontal_crs = None;
    variants.push((d, TerrainErrorCode::MissingSourceMetadata));
    let mut d = document();
    d.sources[0].geo_transform = None;
    variants.push((d, TerrainErrorCode::MissingSourceMetadata));
    let mut d = document();
    d.sources[0].size = None;
    variants.push((d, TerrainErrorCode::MissingSourceMetadata));
    let mut d = document();
    d.sources[0].band.vertical_unit = VerticalUnit::Unknown;
    variants.push((d, TerrainErrorCode::UnknownUnits));
    for (d, code) in variants {
        has(d.validate_storage(), code);
    }
}

#[test]
fn unit_conversion_does_not_guess_datum_or_conflate_zero_with_nodata() {
    assert_eq!(VerticalUnit::Metres.metres_per_unit(), Some(1.0));
    assert_eq!(
        VerticalUnit::InternationalFeet.metres_per_unit(),
        Some(0.3048)
    );
    assert!(
        (VerticalUnit::UsSurveyFeet.metres_per_unit().unwrap() - 1200.0 / 3937.0).abs() < 1e-14
    );
    assert_eq!(VerticalUnit::Unknown.metres_per_unit(), None);
    let mut d = document();
    d.sources[0].band.vertical_unit = VerticalUnit::InternationalFeet;
    for nodata in [
        TerrainNodata::None,
        TerrainNodata::Nan,
        TerrainNodata::Value(0.0),
        TerrainNodata::Value(-100.0),
    ] {
        d.sources[0].band.nodata = nodata;
        d.validate_for_execution(0.0, inspect).unwrap();
        assert_eq!(
            d.sources[0].band.vertical_reference,
            VerticalReference::Unknown
        );
    }
}

#[test]
fn unknown_versions_and_rotation_are_not_silently_accepted() {
    let d = document();
    for rotation in [1.0, 360.0, f64::NAN] {
        has(
            d.validate_for_execution(rotation, inspect),
            TerrainErrorCode::UnsupportedRotation,
        );
    }
    let mut d = document();
    d.version = 999;
    has(d.validate_storage(), TerrainErrorCode::UnsupportedVersion);
    let mut p = branched_pipeline();
    p.version = 999;
    has(p.validate(), TerrainErrorCode::UnsupportedVersion);
    let mut value = serde_json::to_value(document()).unwrap();
    value["version"] = json!(999);
    assert!(serde_json::from_value::<TerrainDocument>(value).is_err());
    let mut value = serde_json::to_value(branched_pipeline()).unwrap();
    value["version"] = json!(999);
    assert!(serde_json::from_value::<TerrainPipeline>(value).is_err());
    let preset = TerrainPreset {
        version: PRESET_VERSION,
        id: "fixture".into(),
        revision: 1,
        pipeline: branched_pipeline(),
        map_scale_denominator: 100000.0,
    };
    let mut value = serde_json::to_value(preset).unwrap();
    value["version"] = json!(999);
    assert!(serde_json::from_value::<TerrainPreset>(value).is_err());
    let mut value = serde_json::to_value(branched_pipeline()).unwrap();
    value["nodes"][0]["operation"]["type"] = json!("future_blend_v999");
    assert!(serde_json::from_value::<TerrainPipeline>(value).is_err());
}

#[test]
fn legacy_lists_are_preserved_and_migration_is_deterministic_without_io() {
    let lists = [
        json!([]),
        json!([{"type":"hillshade","azimuth_deg":315.0,"altitude_deg":45.0,"z_factor":1.0}]),
        json!([{"type":"multidirectional","altitude_deg":45.0,"z_factor":2.0}]),
        json!([{"type":"generalize","radius_px":2.0}, {"type":"hillshade","azimuth_deg":300.0,"altitude_deg":40.0,"z_factor":1.2},
            {"type":"multidirectional","altitude_deg":35.0,"z_factor":1.0}, {"type":"aerial_perspective","strength":0.4},
            {"type":"curve","points":[[0.0,0.1],[1.0,0.9]]}, {"type":"generalize","radius_px":0.5}]),
    ];
    for nodes in lists {
        let legacy: LegacyTerrainPipeline =
            serde_json::from_value(json!({"nodes": nodes})).unwrap();
        let source = RasterSource::File {
            path: "does-not-exist/old-dem.tif".into(),
        };
        let first = TerrainDocument::from_legacy(source.clone(), legacy.clone());
        let second = TerrainDocument::from_legacy(source, legacy.clone());
        assert_eq!(first, second);
        assert_eq!(first.legacy.as_ref(), Some(&legacy));
        first.validate_storage().unwrap();
        assert!(first.processing.is_none());
        assert!(first.validate_for_execution(0.0, inspect).is_err());
        let back: TerrainDocument =
            serde_json::from_str(&serde_json::to_string(&first).unwrap()).unwrap();
        assert_eq!(first, back);
        back.validate_storage().unwrap();
    }
}

#[test]
fn known_legacy_shades_keep_their_algorithm_identity() {
    for (node, expected) in [
        (
            json!({"type":"hillshade","azimuth_deg":315.0,"altitude_deg":45.0,"z_factor":1.0}),
            "legacy-horn-lambert/0",
        ),
        (
            json!({"type":"multidirectional","altitude_deg":45.0,"z_factor":1.0}),
            "legacy-equal-four/0",
        ),
    ] {
        let legacy = serde_json::from_value(json!({"nodes":[node]})).unwrap();
        let d = TerrainDocument::from_legacy(
            RasterSource::File {
                path: "old.tif".into(),
            },
            legacy,
        );
        assert!(
            d.pipeline
                .nodes
                .iter()
                .any(|n| n.operation.algorithm_id() == expected)
        );
        assert!(
            d.pipeline
                .nodes
                .iter()
                .any(|n| n.operation.algorithm_id() == "linear-grey/1")
        );
    }
}

#[test]
fn managed_source_inventory_and_revision_must_agree() {
    let file = ManagedTerrainFile {
        path: "assets/terrain/dem.tif".into(),
        sha256: "ab".repeat(32),
        bytes: 4096,
    };
    let mut d = document();
    d.sources[0].location = TerrainLocation::Managed { file: file.clone() };
    assert!(
        d.validate_storage().is_err(),
        "missing managed inventory entry"
    );
    d.managed_files.push(file.clone());
    d.source_managed_files.push(file.clone());
    d.validate_storage().unwrap();
    let mut bad = d.clone();
    bad.managed_files
        .iter_mut()
        .find(|f| f.path == file.path)
        .unwrap()
        .sha256 = "cd".repeat(32);
    assert!(
        bad.validate_storage().is_err(),
        "reference hash must match inventory"
    );
    let mut bad = d.clone();
    bad.managed_files
        .iter_mut()
        .find(|f| f.path == file.path)
        .unwrap()
        .bytes += 1;
    assert!(
        bad.validate_storage().is_err(),
        "reference byte length must match inventory"
    );
    let mut bad = d;
    bad.sources[0].revision = Some(SourceRevision::Sha256 {
        value: "ef".repeat(32),
    });
    assert!(
        bad.validate_storage().is_err(),
        "revision must describe managed content"
    );
}

#[test]
fn legacy_exception_cannot_admit_partly_edited_or_forged_incomplete_metadata() {
    let d = TerrainDocument::from_legacy(
        RasterSource::File {
            path: "unavailable.tif".into(),
        },
        LegacyTerrainPipeline::classic(),
    );
    d.validate_storage().unwrap();
    let mut forged = d.clone();
    forged.legacy = None;
    assert!(forged.validate_storage().is_err());
    let mut edited = d.clone();
    edited.sources[0].band.vertical_unit = VerticalUnit::Metres;
    assert!(edited.validate_storage().is_err());
    let mut edited = d;
    edited.pipeline.nodes[0].enabled = false;
    assert!(edited.validate_storage().is_err());
}

#[test]
fn runtime_validity_distinguishes_zero_negative_elevation_black_and_filled_cells() {
    let mut tile = TerrainTile {
        window: GridWindow {
            x: -1,
            y: 0,
            width: 3,
            height: 1,
        },
        values: TerrainValues::Elevation(vec![0.0, -50.0, f32::NAN]),
        valid: vec![true, true, false],
        filled: vec![false, true, false],
    };
    tile.validate().unwrap();
    tile.valid[2] = true;
    assert!(
        tile.validate().is_err(),
        "valid NaN is not physical elevation"
    );
    tile.valid[2] = false;
    tile.filled[2] = true;
    assert!(
        tile.validate().is_err(),
        "filled implies valid computational support"
    );
    tile.filled[2] = false;
    tile.values = TerrainValues::ScalarShade(vec![0.0, 1.0, f32::NAN]);
    tile.validate().unwrap();
    tile.values = TerrainValues::Mask(vec![0.0, 0.5, f32::NAN]);
    tile.validate().unwrap();
    tile.values = TerrainValues::Color(vec![[0.0, 0.0, 0.0, 1.0], [0.0; 4], [f32::NAN; 4]]);
    tile.validate().unwrap();
    tile.values = TerrainValues::Color(vec![[1.0, 0.0, 0.0, 0.5], [0.0; 4], [f32::NAN; 4]]);
    assert!(
        tile.validate().is_err(),
        "valid colors must be premultiplied"
    );
    tile.values = TerrainValues::Elevation(vec![0.0]);
    assert!(
        tile.validate().is_err(),
        "value/mask/window lengths must agree"
    );
}

#[test]
fn unchecked_grid_queries_cannot_overflow_or_lose_cell_identity() {
    let grid = document().processing.unwrap().grid;
    assert!(grid.center(i64::MAX, 0).is_err());
    assert!(grid.center(0, i64::MIN).is_err());
    let bad = ProcessingGrid {
        resolution_m: f64::INFINITY,
        ..grid
    };
    assert!(bad.extent().is_err());
    assert!(bad.center(0, 0).is_err());
}

#[test]
fn cache_material_tracks_content_scale_window_quality_and_producer() {
    let d = document();
    let window = GridWindow {
        x: -3,
        y: 20,
        width: 64,
        height: 64,
    };
    let key = d
        .cache_key_material(window, TerrainQuality::Final, "fixture-v1")
        .unwrap();
    let back: TerrainDocument = serde_json::from_str(&serde_json::to_string(&d).unwrap()).unwrap();
    assert_eq!(
        back.cache_key_material(window, TerrainQuality::Final, "fixture-v1")
            .unwrap(),
        key
    );
    let mut revised = d.clone();
    revised.sources[0].revision = Some(SourceRevision::Sha256 {
        value: "cd".repeat(32),
    });
    assert_ne!(
        revised
            .cache_key_material(window, TerrainQuality::Final, "fixture-v1")
            .unwrap(),
        key
    );
    let mut scaled = d.clone();
    scaled.map_scale_denominator = Some(250000.0);
    assert_ne!(
        scaled
            .cache_key_material(window, TerrainQuality::Final, "fixture-v1")
            .unwrap(),
        key
    );
    assert_ne!(
        d.cache_key_material(
            GridWindow { x: -2, ..window },
            TerrainQuality::Final,
            "fixture-v1"
        )
        .unwrap(),
        key
    );
    assert_ne!(
        d.cache_key_material(window, TerrainQuality::Preview, "fixture-v1")
            .unwrap(),
        key
    );
    assert_ne!(
        d.cache_key_material(window, TerrainQuality::Final, "fixture-v2")
            .unwrap(),
        key
    );
    has(
        d.cache_key_material(window, TerrainQuality::Final, ""),
        TerrainErrorCode::InvalidParameter,
    );
    has(
        d.cache_key_material(
            GridWindow { width: 0, ..window },
            TerrainQuality::Final,
            "fixture-v1",
        ),
        TerrainErrorCode::InvalidParameter,
    );
}

#[test]
fn acquisition_and_document_share_location_and_prepared_source_guards() {
    let tile = |zoom, size| TerrainLocation::TerrainTiles {
        template: "https://example.org/{z}/{x}/{y}.png".into(),
        encoding: TerrainEncoding::Terrarium,
        min_zoom: 0,
        max_zoom: zoom,
        tile_size: size,
    };
    for (zoom, size, accepted) in [
        (22, 4096, true),
        (0, 1, true),
        (23, 256, false),
        (22, 0, false),
        (22, 1000, false),
        (22, 8192, false),
    ] {
        let location = tile(zoom, size);
        assert_eq!(location.validate().is_ok(), accepted);
        let mut doc = document();
        doc.sources[0].location = location;
        doc.sources[0]
            .preparation
            .as_mut()
            .unwrap()
            .acquisition_zoom = Some(0);
        assert_eq!(doc.validate_storage().is_ok(), accepted);
    }
    let mut doc = document();
    let grid = &doc.processing.as_ref().unwrap().grid;
    assert!(
        doc.sources[0]
            .validate_prepared(grid, &doc.managed_files)
            .is_ok()
    );
    assert!(doc.sources[0].validate_prepared(grid, &[]).is_err());
    doc.sources[0].band.sample_type = None;
    assert!(
        doc.sources[0]
            .validate_prepared(grid, &doc.managed_files)
            .is_err()
    );
    doc.sources[0].band.sample_type = Some(TerrainSampleType::Float32);
    doc.sources[0].geo_transform = Some([0.0, 1e308, 0.0, 0.0, 0.0, 1e308]);
    assert!(
        doc.sources[0]
            .validate_prepared(grid, &doc.managed_files)
            .is_err()
    );
    assert!(doc.validate_storage().is_err());
}

#[test]
fn illumination_parameters_and_nested_quality_are_durable_and_strict() {
    let original = TerrainInput::OriginalElevation;
    let local = TerrainOperation::LocalCurvatureLightV1 {
        elevation: original,
        radius_m: 90.0,
        curvature_scale_per_m: 0.001,
        azimuth_deg: -45.0,
        altitude_deg: 45.0,
        z_factor: 1.0,
        max_turn_deg: -30.0,
        strength: 0.75,
    };
    let sky = TerrainOperation::HorizonSkyViewV1 {
        elevation: original,
        radius_m: 300.0,
        preview: TerrainHorizonSamplingV1 {
            directions: 8,
            sample_spacing_m: 60.0,
        },
        final_sampling: TerrainHorizonSamplingV1 {
            directions: 32,
            sample_spacing_m: 30.0,
        },
    };
    let pipeline = TerrainPipeline {
        version: PIPELINE_VERSION,
        nodes: vec![
            node(1, local),
            node(2, sky),
            node(
                3,
                TerrainOperation::CombineShadeV1 {
                    inputs: vec![
                        WeightedShade {
                            input: input(1),
                            weight: 1.0,
                        },
                        WeightedShade {
                            input: input(2),
                            weight: 1.0,
                        },
                    ],
                },
            ),
            node(4, TerrainOperation::ShadeToColorV1 { shade: input(3) }),
        ],
        output: input(4),
    };
    pipeline.validate().unwrap();
    let encoded = serde_json::to_string(&pipeline).unwrap();
    let restored: TerrainPipeline = serde_json::from_str(&encoded).unwrap();
    assert_eq!(pipeline, restored);
    for bad in [f64::NAN, f64::INFINITY, 0.0, -1.0] {
        let mut invalid = pipeline.clone();
        let TerrainOperation::LocalCurvatureLightV1 {
            curvature_scale_per_m,
            ..
        } = &mut invalid.nodes[0].operation
        else {
            panic!()
        };
        *curvature_scale_per_m = bad;
        assert!(invalid.validate().is_err());
    }
    for (directions, spacing) in [
        (12, 30.0),
        (32, 40.0),
        (4, 30.0),
        (68, 30.0),
        (32, 0.0),
        (32, f64::NAN),
    ] {
        let mut invalid = pipeline.clone();
        let TerrainOperation::HorizonSkyViewV1 { final_sampling, .. } =
            &mut invalid.nodes[1].operation
        else {
            panic!()
        };
        *final_sampling = TerrainHorizonSamplingV1 {
            directions,
            sample_spacing_m: spacing,
        };
        assert!(invalid.validate().is_err());
    }
    let mut wrong_type = pipeline;
    let TerrainOperation::HorizonSkyViewV1 { elevation, .. } = &mut wrong_type.nodes[1].operation
    else {
        panic!()
    };
    *elevation = input(1);
    assert!(
        wrong_type
            .validate()
            .unwrap_err()
            .iter()
            .any(|e| e.code == TerrainErrorCode::WrongInputType)
    );
    assert!(
        serde_json::from_str::<TerrainPipeline>(
            &encoded.replace("horizon_sky_view_v1", "horizon_sky_view_v999")
        )
        .is_err()
    );
}

#[test]
fn terrain_v3_separates_creative_inventory_and_refuses_downgrade() {
    let current = document();
    let mut old = serde_json::to_value(&current).unwrap();
    old["version"] = json!(2);
    old.as_object_mut().unwrap().remove("source_managed_files");
    old.as_object_mut().unwrap().remove("retouch");
    let migrated: TerrainDocument = serde_json::from_value(old).unwrap();
    assert_eq!(migrated, current);
    assert_eq!(migrated.source_managed_files, migrated.managed_files);
    let mut downgrade = serde_json::to_value(current).unwrap();
    downgrade["version"] = json!(2);
    assert!(serde_json::from_value::<TerrainDocument>(downgrade).is_err());
}
#[test]
fn retouch_assets_need_exact_role_inventory_and_typed_registry() {
    let mut document = document();
    let grid = document.processing.as_ref().unwrap().grid.clone();
    let edits = TerrainRetouchId::new();
    let node = TerrainNodeId::new();
    document.retouch.push(TerrainRetouchLayer {
        id: edits,
        kind: TerrainRetouchKind::Mask,
        grid,
        enabled: true,
        manifest: None,
        resources: vec![],
    });
    document.pipeline.nodes.push(TerrainNode {
        id: node,
        enabled: true,
        bypass: None,
        operation: TerrainOperation::PaintedMaskV1 { edits },
    });
    document.validate_storage().unwrap();
    let physical = document.source_managed_files.clone();
    let file = ManagedTerrainFile {
        path: "assets/terrain/art.bin".into(),
        sha256: "12".repeat(32),
        bytes: 123,
    };
    document.retouch[0].manifest = Some(file.clone());
    document.retouch[0].resources.push(file.clone());
    assert!(document.validate_storage().is_err());
    document.managed_files.push(file);
    document.validate_storage().unwrap();
    assert_eq!(document.source_managed_files, physical);
    document.retouch[0].kind = TerrainRetouchKind::Shade;
    assert!(document.validate_storage().is_err());
    document.retouch[0].kind = TerrainRetouchKind::Mask;
    let preset = TerrainPreset {
        version: PRESET_VERSION,
        id: "must-not-copy-foreign-art".into(),
        revision: 1,
        pipeline: document.pipeline,
        map_scale_denominator: 25000.,
    };
    assert!(preset.validate().is_err());
}

#[test]
fn retouch_grid_changes_require_review_even_at_one_ulp_and_disabled_art_is_retained() {
    let mut document = document();
    let grid = document.processing.as_ref().unwrap().grid.clone();
    let layer = TerrainRetouchLayer {
        id: TerrainRetouchId::new(),
        kind: TerrainRetouchKind::Mask,
        grid: grid.clone(),
        enabled: true,
        manifest: None,
        resources: vec![],
    };
    assert_eq!(
        layer.grid_compatibility(&grid),
        TerrainRetouchCompatibility::CompatibleSameGrid
    );
    document.retouch.push(layer.clone());
    document.validate_for_execution(0., inspect).unwrap();
    for change in 0..4 {
        let mut proposed = grid.clone();
        match change {
            0 => proposed.origin[0] = f64::from_bits(proposed.origin[0].to_bits() + 1),
            1 => proposed.resolution_m = f64::from_bits(proposed.resolution_m.to_bits() + 1),
            2 => proposed.width += 1,
            _ => proposed.crs = Crs::Epsg { code: 2056 },
        }
        assert!(matches!(
            layer.grid_compatibility(&proposed),
            TerrainRetouchCompatibility::GridChanged { .. }
        ));
    }
    document.processing.as_mut().unwrap().grid.resolution_m *= 2.;
    assert!(
        document
            .validate_for_execution(0., inspect)
            .unwrap_err()
            .iter()
            .any(|e| e.path.starts_with("retouch"))
    );
    document.retouch[0].enabled = false;
    document.validate_for_execution(0., inspect).unwrap();
    assert_eq!(
        document.retouch[0].grid, grid,
        "disabling never relabels the artwork lattice"
    );
}
