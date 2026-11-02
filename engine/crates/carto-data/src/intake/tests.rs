use super::*;
use std::{fs, io::Write, path::Path};
use zip::{ZipWriter, write::SimpleFileOptions};

fn zip_file(path: &Path, entries: &[(&str, &[u8])]) {
    let file = fs::File::create(path).unwrap();
    let mut archive = ZipWriter::new(file);
    for &(name, data) in entries {
        archive
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        archive.write_all(data).unwrap();
    }
    archive.finish().unwrap();
}

#[test]
fn frozen_csv_preserves_text_and_sha256_after_external_replacement() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sites.csv");
    fs::write(&path, b"id,note\n0012,original\n").unwrap();
    let frozen =
        FrozenIntake::open(&path, dir.path(), IntakeLimits::default(), &mut || true).unwrap();
    fs::write(path, b"id,note\n1234,replaced\n").unwrap();
    let report = frozen.inspect(&mut || true).unwrap();
    assert_eq!(report.members.len(), 1);
    let source = &report.datasets[0];
    assert_eq!(source.driver, "CSV");
    assert!(source.diagnostics.is_empty(), "{source:?}");
    let table = &source.tables[0];
    assert!(table.geometries.is_empty());
    assert_eq!(table.fields[0].name, "id");
    assert_eq!(table.fields[0].data_type, "String");
    let file = frozen.dataset_path("sites.csv").unwrap();
    assert_eq!(
        fs::read_to_string(file).unwrap(),
        "id,note\n0012,original\n"
    );
}

#[test]
fn zipped_collections_validate_sidecars_paths_budgets_and_cancel_before_publication() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("collection.zip");
    let dataset = b"id,name\n023,North\n";
    let baseline = IntakeLimits::default();
    zip_file(
        &path,
        &[
            ("regions/sites.csv", dataset),
            ("regions/sites.prj", b"local"),
        ],
    );
    let frozen = FrozenIntake::open(&path, dir.path(), baseline, &mut || true).unwrap();
    assert_eq!(frozen.datasets, ["regions/sites.csv"]);
    assert_eq!(frozen.members.len(), 2);
    assert!(
        FrozenIntake::open(
            &path,
            dir.path(),
            IntakeLimits {
                members: 1,
                ..baseline
            },
            &mut || true
        )
        .is_err()
    );
    assert!(FrozenIntake::open(&path, dir.path(), baseline, &mut || false).is_err());
    for entries in [
        vec![("../escape.csv", dataset.as_slice())],
        vec![
            ("a/sites.csv", dataset.as_slice()),
            ("A/SITES.csv", dataset.as_slice()),
        ],
        vec![("incomplete.shp", dataset.as_slice())],
    ] {
        zip_file(&path, &entries);
        assert!(
            FrozenIntake::open(&path, dir.path(), baseline, &mut || true).is_err(),
            "{entries:?}"
        );
    }
    assert!(!dir.path().join("escape.csv").exists());
}

#[test]
fn local_matrix_exposes_build_and_geographic_geometry_dimension() {
    let matrix = intake_matrix();
    assert_eq!(matrix.version, 2);
    assert!(
        matrix
            .adapters
            .iter()
            .any(|a| a.format == IntakeFormat::Xlsx && a.available)
    );
    assert!(
        matrix
            .adapters
            .iter()
            .any(|a| a.format == IntakeFormat::GeoJson && a.available)
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lookouts.geojson");
    fs::write(&path,r#"{"type":"FeatureCollection","features":[{"type":"Feature","geometry":{"type":"Point","coordinates":[-114.2,46.9,1732]},"properties":{"site_id":"00042"}}]}"#).unwrap();
    let frozen =
        FrozenIntake::open(&path, dir.path(), IntakeLimits::default(), &mut || true).unwrap();
    let preview = frozen.inspect(&mut || true).unwrap();
    let table = &preview.datasets[0].tables[0];
    assert_eq!(table.fields[0].data_type, "String");
    let geometry = &table.geometries[0];
    assert!(geometry.has_z);
    assert!(!geometry.has_m);
    assert_eq!(
        geometry.crs.as_ref().unwrap().authority.as_deref(),
        Some("EPSG:4979")
    );
}
#[test]
fn selected_text_ids_and_nulls_survive_xy_table_and_cancelled_copy_cleans_scratch() {
    use gdal::{Dataset, vector::LayerAccess};
    let dir = tempfile::tempdir().unwrap();
    let stage = tempfile::tempdir().unwrap();
    let csv = dir.path().join("sites.tsv");
    fs::write(
        &csv,
        "id\tx\ty\tnote\n0012\t-114\t47\tmaintained\n0045\t-115\t46\t\n",
    )
    .unwrap();
    let frozen =
        FrozenIntake::open(&csv, stage.path(), IntakeLimits::default(), &mut || true).unwrap();
    let report = frozen.inspect(&mut || true).unwrap();
    let mut selection = TableSelection {
        read_policy: None,
        member: "sites.tsv".into(),
        layer: report.datasets[0].tables[0].name.clone(),
        fields: Some(vec![SelectedField {
            name: "id".into(),
            policy: FieldPolicy::Preserve,
        }]),
        missing_crs: None,
        geometry: GeometrySelection::Xy {
            x: "x".into(),
            y: "y".into(),
        },
    };
    assert!(
        frozen
            .prepare_table(&selection, stage.path(), &mut |_| true)
            .is_err()
    );
    selection.missing_crs = Some("EPSG:4326".into());
    assert!(
        frozen
            .prepare_table(&selection, stage.path(), &mut |rows| rows < 1)
            .is_err()
    );
    assert_eq!(fs::read_dir(stage.path()).unwrap().count(), 1);
    let out = frozen
        .prepare_table(&selection, stage.path(), &mut |_| true)
        .unwrap();
    assert_eq!(out.manifest.rows, 2);
    let db = Dataset::open(out.path()).unwrap();
    let mut layer = db.layer_by_name("intake").unwrap();
    assert_eq!(layer.defn().fields().count(), 1);
    assert_eq!(
        layer.spatial_ref().unwrap().authority().unwrap(),
        "EPSG:4326"
    );
    let mut features = layer.features();
    let feature = features.next().unwrap();
    assert_eq!(feature.field_as_string(0).unwrap().unwrap(), "0012");
    assert_eq!(
        feature.geometry_by_index(0).unwrap().get_point(0),
        (-114., 47., 0.)
    );
    assert_eq!(
        features
            .next()
            .unwrap()
            .field_as_string(0)
            .unwrap()
            .unwrap(),
        "0045"
    );
}

#[test]
fn local_gpkg_attribute_and_missing_geometry_remain_distinct() {
    use gdal::{
        Dataset, DriverManager,
        vector::{Feature, FieldDefn, LayerAccess, LayerOptions, OGRFieldType, OGRwkbGeometryType},
    };
    let dir = tempfile::tempdir().unwrap();
    let stage = tempfile::tempdir().unwrap();
    let gpkg = dir.path().join("records.gpkg");
    {
        let mut d = DriverManager::get_driver_by_name("GPKG")
            .unwrap()
            .create_vector_only(&gpkg)
            .unwrap();
        for (name, ty) in [
            ("notes", OGRwkbGeometryType::wkbNone),
            ("sites", OGRwkbGeometryType::wkbPointZM),
        ] {
            let layer = d
                .create_layer(LayerOptions {
                    name,
                    ty,
                    ..Default::default()
                })
                .unwrap();
            FieldDefn::new("code", OGRFieldType::OFTString)
                .unwrap()
                .add_to_layer(&layer)
                .unwrap();
            let mut f = Feature::new(layer.defn()).unwrap();
            f.set_field_null(0).unwrap();
            f.create(&layer).unwrap();
        }
    }
    let frozen =
        FrozenIntake::open(&gpkg, stage.path(), IntakeLimits::default(), &mut || true).unwrap();
    let report = frozen.inspect(&mut || true).unwrap();
    assert_eq!(report.datasets[0].tables.len(), 2);
    for (name, spatial) in [("notes", false), ("sites", true)] {
        let selected = TableSelection {
            read_policy: None,
            member: "records.gpkg".into(),
            layer: name.into(),
            fields: None,
            missing_crs: spatial.then(|| "EPSG:4326".into()),
            geometry: GeometrySelection::Declared,
        };
        let out = frozen
            .prepare_table(&selected, stage.path(), &mut |_| true)
            .unwrap();
        assert_eq!(out.manifest.geometry.is_some(), spatial);
        let db = Dataset::open(out.path()).unwrap();
        let mut layer = db.layer_by_name("intake").unwrap();
        assert_eq!(layer.defn().geom_fields().count(), usize::from(spatial));
        let row = layer.features().next().unwrap();
        assert!(row.field(0).unwrap().is_none());
        if spatial {
            assert!(row.geometry_by_index(0).is_err());
        }
    }
}

#[test]
fn raster_band_order_affine_nodata_and_cancellation_round_trip() {
    use gdal::{Dataset, DriverManager, raster::Buffer, spatial_ref::SpatialRef};
    let dir = tempfile::tempdir().unwrap();
    let stage = tempfile::tempdir().unwrap();
    let tif = dir.path().join("bands.tif");
    let transform = [500000., 10., 1., 5200000., 2., -10.];
    {
        let mut dataset = DriverManager::get_driver_by_name("GTiff")
            .unwrap()
            .create_with_band_type::<i16, _>(&tif, 17, 13, 2)
            .unwrap();
        dataset
            .set_spatial_ref(&SpatialRef::from_epsg(32612).unwrap())
            .unwrap();
        dataset.set_geo_transform(&transform).unwrap();
        for n in 1..=2 {
            let mut band = dataset.rasterband(n).unwrap();
            band.set_no_data_value(Some(-9999.)).unwrap();
            band.write(
                (0, 0),
                (17, 13),
                &mut Buffer::new((17, 13), vec![(n * 7) as i16; 17 * 13]),
            )
            .unwrap();
        }
    }
    let frozen = FrozenIntake::open(&tif, stage.path(), Default::default(), &mut || true).unwrap();
    let selection = RasterSelection {
        member: "bands.tif".into(),
        display: RasterDisplay::NumericBands,
        bands: Some(vec![2, 1]),
        missing_crs: None,
    };
    assert!(
        frozen
            .prepare_raster(&selection, stage.path(), &mut |x| x == 0.)
            .is_err()
    );
    assert_eq!(fs::read_dir(stage.path()).unwrap().count(), 1);
    let saved = frozen
        .prepare_raster(&selection, stage.path(), &mut |_| true)
        .unwrap();
    assert_eq!(saved.manifest.transform, transform);
    assert_eq!(saved.manifest.uncompressed_bytes, 884);
    let image = Dataset::open(saved.path()).unwrap();
    let read = |n| {
        image
            .rasterband(n)
            .unwrap()
            .read_as::<i16>((7, 6), (1, 1), (1, 1), None)
            .unwrap()
            .data()[0]
    };
    assert_eq!((read(1), read(2)), (14, 7));
    assert_eq!(image.rasterband(1).unwrap().no_data_value(), Some(-9999.));
    assert!(
        frozen
            .prepare_raster_bounded(&selection, stage.path(), 883, &mut |_| true)
            .is_err()
    );
    fs::write(
        tif.with_extension("prj"),
        SpatialRef::from_epsg(4326).unwrap().to_wkt().unwrap(),
    )
    .unwrap();
    let inconsistent =
        FrozenIntake::open(&tif, stage.path(), Default::default(), &mut || true).unwrap();
    let conflict = inconsistent.inspect(&mut || true).unwrap();
    assert!(conflict.datasets[0].raster.is_none());
    assert!(conflict.datasets[0].diagnostics[0].contains("different coordinate reference systems"));
    assert!(
        inconsistent
            .prepare_raster(&selection, stage.path(), &mut |_| true)
            .is_err()
    );
}

#[test]
fn raster_auxiliary_metadata_is_qualified_before_gdal_opens_it() {
    use gdal::DriverManager;
    let dir = tempfile::tempdir().unwrap();
    let stage = tempfile::tempdir().unwrap();
    let tif = dir.path().join("unplaced.tif");
    DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<u8, _>(&tif, 10, 12, 1)
        .unwrap()
        .close()
        .unwrap();
    let freeze = || FrozenIntake::open(&tif, stage.path(), Default::default(), &mut || true);
    let initial = freeze().unwrap();
    let select = RasterSelection {
        member: "unplaced.tif".into(),
        display: RasterDisplay::Preserve,
        bands: None,
        missing_crs: Some("EPSG:4326".into()),
    };
    assert!(
        initial
            .prepare_raster(&select, stage.path(), &mut |_| true)
            .err()
            .unwrap()
            .to_string()
            .contains("map transform")
    );
    let aux = dir.path().join("unplaced.tif.aux.xml");
    fs::write(&aux,"<PAMDataset><GeoTransform>-117,0.01,0,47,0,-0.01</GeoTransform><SRS>EPSG:4326</SRS></PAMDataset>").unwrap();
    let p = freeze().unwrap().inspect(&mut || true).unwrap();
    assert_eq!(p.members.len(), 2);
    let r = p.datasets[0].raster.as_ref().unwrap();
    assert_eq!(
        r.crs.as_ref().unwrap().authority.as_deref(),
        Some("EPSG:4326")
    );
    assert_eq!(r.transform, Some([-117., 0.01, 0., 47., 0., -0.01]));
    fs::write(&aux,"<PAMDataset><SourceDataset>/vsicurl/https://example.invalid/probe</SourceDataset></PAMDataset>").unwrap();
    assert!(freeze().is_err());
}

#[test]
fn unqualified_gpkg_extension_is_described_and_refused_before_rows_are_imported() {
    use gdal::{
        DriverManager,
        vector::{LayerOptions, OGRwkbGeometryType, sql::Dialect},
    };
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("local.gpkg");
    {
        let mut db = DriverManager::get_driver_by_name("GPKG")
            .unwrap()
            .create_vector_only(&p)
            .unwrap();
        db.create_layer(LayerOptions {
            name: "sites",
            ty: OGRwkbGeometryType::wkbPoint,
            ..Default::default()
        })
        .unwrap();
        db.execute_sql("CREATE TABLE IF NOT EXISTS gpkg_extensions (table_name TEXT, column_name TEXT, extension_name TEXT, definition TEXT, scope TEXT)",None,Dialect::DEFAULT).unwrap();
        db.execute_sql("INSERT INTO gpkg_extensions VALUES('sites',NULL,'example_terrain','https://example.invalid/terrain','read-write')",None,Dialect::DEFAULT).unwrap();
    }
    let frozen = FrozenIntake::open(&p, dir.path(), Default::default(), &mut || true).unwrap();
    let preview = frozen.inspect(&mut || true).unwrap();
    assert!(preview.datasets[0].tables.is_empty());
    assert!(
        preview.datasets[0]
            .diagnostics
            .iter()
            .any(|s| s.contains("example_terrain"))
    );
    let selected = TableSelection {
        read_policy: None,
        member: "local.gpkg".into(),
        layer: "sites".into(),
        fields: None,
        missing_crs: None,
        geometry: Default::default(),
    };
    assert!(
        frozen
            .prepare_table(&selected, dir.path(), &mut |_| true)
            .is_err()
    );
}

#[test]
fn duckdb_keeps_declared_zm_source_fid_and_nullable_attributes() {
    use gdal::{
        DriverManager,
        spatial_ref::SpatialRef,
        vector::{
            Feature, FieldDefn, Geometry, LayerAccess, LayerOptions, OGRFieldType,
            OGRwkbGeometryType,
        },
    };
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("samples.gpkg");
    {
        let mut d = DriverManager::get_driver_by_name("GPKG")
            .unwrap()
            .create_vector_only(&p)
            .unwrap();
        let srs = SpatialRef::from_epsg(4326).unwrap();
        let l = d
            .create_layer(LayerOptions {
                name: "sites",
                ty: OGRwkbGeometryType::wkbPointZM,
                srs: Some(&srs),
                options: Some(&["FID=site_key"]),
            })
            .unwrap();
        FieldDefn::new("code", OGRFieldType::OFTString)
            .unwrap()
            .add_to_layer(&l)
            .unwrap();
        for (id, geom) in [(108, Some("POINT ZM (-114 46 712 19)")), (805, None)] {
            let mut f = Feature::new(l.defn()).unwrap();
            unsafe {
                assert_eq!(gdal_sys::OGR_F_SetFID(f.c_feature(), id), 0);
            }
            if let Some(wkt) = geom {
                f.set_geometry(Geometry::from_wkt(wkt).unwrap()).unwrap();
                f.set_field_string(0, "0012").unwrap();
            }
            f.create(&l).unwrap();
        }
    }
    let frozen = FrozenIntake::open(&p, dir.path(), Default::default(), &mut || true).unwrap();
    let inspection = frozen.inspect(&mut || true).unwrap();
    assert!(
        inspection.datasets[0].tables[0]
            .fields
            .iter()
            .any(|f| f.name == "site_key" && f.primary_identifier)
    );
    let select = TableSelection {
        read_policy: None,
        member: "samples.gpkg".into(),
        layer: "sites".into(),
        geometry: Default::default(),
        missing_crs: None,
        fields: None,
    };
    let stage = frozen
        .prepare_table(&select, dir.path(), &mut |_| true)
        .unwrap();
    let db = crate::Database::open_in_memory().unwrap();
    stage.copy_into(&db, "lookouts").unwrap();
    let hit=db.run(|c|c.query_row("SELECT code, ST_X(geom), ST_Y(geom), ST_Z(geom), ST_M(geom) FROM lookouts WHERE site_key=108",[],|r|Ok((r.get::<_,String>(0)?,r.get::<_,f64>(1)?,r.get::<_,f64>(2)?,r.get::<_,f64>(3)?,r.get::<_,f64>(4)?)))).unwrap();
    assert_eq!(hit, ("0012".into(), -114., 46., 712., 19.));
    let nil = db
        .run(|c| {
            c.query_row(
                "SELECT geom IS NULL AND code IS NULL FROM lookouts WHERE site_key=805",
                [],
                |r| r.get::<_, bool>(0),
            )
        })
        .unwrap();
    assert!(nil);
}

#[test]
fn available_vector_adapters_preserve_text_ids_and_coordinates_in_the_document_database() {
    use gdal::{
        DriverManager,
        spatial_ref::SpatialRef,
        vector::{
            Feature, FieldDefn, Geometry, LayerAccess, LayerOptions, OGRFieldType,
            OGRwkbGeometryType,
        },
    };
    let dir = tempfile::tempdir().unwrap();
    let db = crate::Database::open_in_memory().unwrap();
    let srs = SpatialRef::from_epsg(4326).unwrap();
    for (n, (driver, ext)) in [
        ("ESRI Shapefile", "shp"),
        ("GeoJSON", "geojson"),
        ("Parquet", "parquet"),
    ]
    .into_iter()
    .enumerate()
    {
        let Ok(drv) = DriverManager::get_driver_by_name(driver) else {
            assert!(
                intake_matrix()
                    .adapters
                    .iter()
                    .any(|a| a.driver == driver && !a.available)
            );
            continue;
        };
        let file = dir.path().join(format!("sites_{n}.{ext}"));
        {
            let mut d = drv.create_vector_only(&file).unwrap();
            let l = d
                .create_layer(LayerOptions {
                    name: &format!("sites_{n}"),
                    ty: OGRwkbGeometryType::wkbPoint,
                    srs: Some(&srs),
                    options: None,
                })
                .unwrap();
            FieldDefn::new("code", OGRFieldType::OFTString)
                .unwrap()
                .add_to_layer(&l)
                .unwrap();
            let mut f = Feature::new(l.defn()).unwrap();
            f.set_field_string(0, "0012").unwrap();
            f.set_geometry(Geometry::from_wkt("POINT(-114 46)").unwrap())
                .unwrap();
            f.create(&l).unwrap();
        }
        let frozen =
            FrozenIntake::open(&file, dir.path(), Default::default(), &mut || true).unwrap();
        let report = frozen.inspect(&mut || true).unwrap();
        let data = &report.datasets[0];
        assert!(
            data.diagnostics.is_empty(),
            "{driver} {:?}",
            data.diagnostics
        );
        let selected = TableSelection {
            read_policy: None,
            member: data.member.clone(),
            layer: data.tables[0].name.clone(),
            fields: Some(vec![SelectedField {
                name: "code".into(),
                policy: FieldPolicy::Preserve,
            }]),
            missing_crs: None,
            geometry: GeometrySelection::Declared,
        };
        let table = format!("result_{n}");
        frozen
            .prepare_table(&selected, dir.path(), &mut |_| true)
            .unwrap()
            .copy_into(&db, &table)
            .unwrap();
        let (code, x, y): (String, f64, f64) = db
            .run(|c| {
                c.query_row(
                    &format!("SELECT code,ST_X(geom),ST_Y(geom) FROM {table}"),
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
            })
            .unwrap();
        assert_eq!((code.as_str(), x, y), ("0012", -114., 46.), "{driver}");
    }
}

#[test]
fn schema_preview_requires_consent_to_store_nested_json_as_text() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("nested.geojson");
    fs::write(&file,r#"{"type":"FeatureCollection","features":[{"type":"Feature","geometry":{"type":"Point","coordinates":[-114,46]},"properties":{"evidence":{"original_id":"0012","rank":4}}}]}"#).unwrap();
    let source = FrozenIntake::open(&file, dir.path(), Default::default(), &mut || true).unwrap();
    let inspection = source.inspect(&mut || true).unwrap();
    let table = &inspection.datasets[0].tables[0];
    assert!(
        table
            .warnings
            .iter()
            .any(|message| message.contains("evidence") && message.contains("JSON"))
    );
    let mut params = TableSelection {
        read_policy: None,
        member: "nested.geojson".into(),
        layer: table.name.clone(),
        fields: None,
        missing_crs: None,
        geometry: Default::default(),
    };
    assert!(
        source
            .prepare_table(&params, dir.path(), &mut |_| true)
            .is_err()
    );
    params.fields = Some(vec![SelectedField {
        name: "evidence".into(),
        policy: FieldPolicy::Text,
    }]);
    let staged = source
        .prepare_table(&params, dir.path(), &mut |_| true)
        .unwrap();
    let db = crate::Database::open_in_memory().unwrap();
    staged.copy_into(&db, "lookouts").unwrap();
    let text: String = db
        .conn()
        .query_row("SELECT evidence FROM lookouts", [], |row| row.get(0))
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&text).unwrap(),
        serde_json::json!({"original_id":"0012","rank":4})
    );
}

#[test]
fn parquet_decimal_is_refused_before_gdal_can_round_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("precise.parquet");
    let c =
        duckdb::Connection::open_in_memory_with_flags(crate::runtime::offline_config().unwrap())
            .unwrap();
    c.execute_batch(&format!("LOAD parquet; COPY (SELECT 123456789012345678.123456789012::DECIMAL(32,12) AS exact_height) TO {} (FORMAT PARQUET)",crate::quote_literal(file.to_str().unwrap()))).unwrap();
    let frozen = FrozenIntake::open(&file, dir.path(), Default::default(), &mut || true).unwrap();
    let report = frozen.inspect(&mut || true).unwrap();
    assert!(report.datasets[0].tables.is_empty());
    let detail = report.datasets[0].diagnostics.join(" ");
    assert!(
        detail.contains("exact_height") && detail.contains("precision"),
        "{detail}"
    );
}

#[test]
fn geojson_text_and_xy_keep_missing_null_empty_zero_distinct() {
    use gdal::{Dataset, vector::LayerAccess};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sites.geojson");
    fs::write(
        &path,
        r#"{"type":"FeatureCollection","features":[
      {"type":"Feature","geometry":null,"properties":{"count":17,"code":"known","x":1,"y":2}},
      {"type":"Feature","geometry":null,"properties":{}},
      {"type":"Feature","geometry":null,"properties":{"count":null,"code":null,"x":null,"y":null}},
      {"type":"Feature","geometry":null,"properties":{"count":0,"code":"","x":0,"y":0}}
    ]}"#,
    )
    .unwrap();
    let frozen =
        FrozenIntake::open(&path, dir.path(), IntakeLimits::default(), &mut || true).unwrap();
    let selection = TableSelection {
        read_policy: Default::default(),
        member: "sites.geojson".into(),
        layer: "sites".into(),
        fields: Some(
            ["count", "code"]
                .map(|name| SelectedField {
                    name: name.into(),
                    policy: FieldPolicy::Text,
                })
                .to_vec(),
        ),
        missing_crs: Some("EPSG:4326".into()),
        geometry: GeometrySelection::Xy {
            x: "x".into(),
            y: "y".into(),
        },
    };
    let staged = frozen
        .prepare_table(&selection, dir.path(), &mut |_| true)
        .unwrap();
    let db = Dataset::open(staged.path()).unwrap();
    let mut layer = db.layer_by_name("intake").unwrap();
    let actual: Vec<_> = layer
        .features()
        .map(|f| {
            (
                f.field_as_string(0).unwrap(),
                f.field_as_string(1).unwrap(),
                !unsafe { gdal_sys::OGR_F_GetGeometryRef(f.c_feature()) }.is_null(),
            )
        })
        .collect();
    assert_eq!(
        actual,
        [
            (Some("17".into()), Some("known".into()), true),
            (None, None, false),
            (None, None, false),
            (Some("0".into()), Some("".into()), true)
        ]
    );
}

#[test]
fn geojson_numbers_are_checked_before_schema_inference_or_text_conversion() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sites.geojson");
    for (literal, accepted) in [
        ("18446744073709551615", false),
        ("9007199254740993", false),
        ("0.123456789012345678901234", false),
        ("1e-400", false),
        ("1e400", false),
        ("9007199254740992", true),
        ("-114.0156250", true),
        ("0.100e-3", true),
        (r#""18446744073709551615""#, true),
    ] {
        fs::write(
            &path,
            format!(r#"{{"type":"Feature","geometry":null,"properties":{{"raw":{literal}}}}}"#),
        )
        .unwrap();
        let frozen =
            FrozenIntake::open(&path, dir.path(), IntakeLimits::default(), &mut || true).unwrap();
        let report = frozen.inspect(&mut || true).unwrap();
        let selection = TableSelection {
            read_policy: Default::default(),
            member: "sites.geojson".into(),
            layer: "sites".into(),
            fields: Some(vec![SelectedField {
                name: "raw".into(),
                policy: FieldPolicy::Text,
            }]),
            missing_crs: None,
            geometry: GeometrySelection::AttributeTable,
        };
        assert_eq!(
            report.datasets[0].diagnostics.is_empty(),
            accepted,
            "{literal}: {:?}",
            report.datasets[0].diagnostics
        );
        let prepared = frozen.prepare_table(&selection, dir.path(), &mut |_| true);
        if accepted {
            prepared.unwrap();
        } else {
            assert!(report.datasets[0].tables.is_empty());
            assert!(prepared.err().unwrap().to_string().contains("precision"));
        }
    }
}
