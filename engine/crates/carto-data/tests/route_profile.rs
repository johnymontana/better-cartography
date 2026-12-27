use carto_core::{
    LayerId, art::route_profile::*, raster_preparation::RasterSampling,
    raster_sampling::MissingSample, terrain::VerticalUnit,
};
use carto_data::{
    Database,
    derived_vector::extract::profile::RouteInput,
    raster::{crs_wkt, write_float32_geotiff},
};
use carto_terrain::TerrainReadControl;
use std::sync::Arc;

#[test]
fn route_profile_distances_preserve_track_breaks_nodata_and_units() {
    let db = Database::open_local_candidate(None).unwrap();
    db.execute_batch("CREATE TABLE hike AS SELECT '0001' AS code, ST_GeomFromText('MULTILINESTRING((0 0,0.002 0,0.004 0),(0.010 0,0.012 0))') AS geom").unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("heights.tif");
    let row = [
        10., 15., -9999., 13., 10., 12., 14., 16., 18., 19., 20., 30., 25.,
    ];
    write_float32_geotiff(
        &path,
        13,
        2,
        [-0.0005, 0.001, 0., 0.0005, 0., -0.001],
        &crs_wkt("EPSG:4326").unwrap(),
        &[row, row].concat(),
        -9999.,
    )
    .unwrap();
    let step = 6_378_137. * 0.001_f64.to_radians();
    let mut input = RouteInput {
        table: "hike".into(),
        geometry: "geom".into(),
        crs: "EPSG:4326".into(),
        source: ProfileSource {
            route: LayerId::new(),
            key_column: "code".into(),
            key: "0001".into(),
            dem: LayerId::new(),
            band: 1,
            interpolation: RasterSampling::Nearest,
            interval_m: step,
            missing_unit: Some(VerticalUnit::Metres),
        },
    };
    let token = Arc::default();
    let control = TerrainReadControl::with_cancellation(96 << 20, Arc::clone(&token)).unwrap();
    let read = |input: &RouteInput| input.analyze(&db, &path, "f".repeat(64), 1, &control);
    let result = read(&input).unwrap();
    let p = result.positions;
    assert_eq!(p.len(), 8);
    assert_eq!(p[2].gap, Some(MissingSample::Nodata));
    assert_eq!(p[4].distance_m, p[5].distance_m);
    let m = metrics(&p, true).unwrap();
    assert!((m.length_m - 6. * step).abs() < 1e-7);
    assert_eq!(
        (m.segments, m.missing, m.ascent_m, m.descent_m),
        (2, 1, Some(15.), Some(8.))
    );
    input.source.interpolation = RasterSampling::Bilinear;
    input.source.interval_m = step / 2.;
    let half = read(&input).unwrap();
    assert!((half.positions[1].elevation_m.unwrap() - 12.5).abs() < 1e-8);
    assert!(half.positions[3].gap.is_some());
    input.source.missing_unit = Some(VerticalUnit::InternationalFeet);
    let feet = read(&input).unwrap();
    assert!((feet.positions[0].elevation_m.unwrap() - 3.048).abs() < 1e-9);
    input.source.missing_unit = None;
    assert!(read(&input).is_err());
    input.source.missing_unit = Some(VerticalUnit::Metres);
    input.source.interval_m = 0.1;
    assert!(read(&input).is_err());
    input.source.interval_m = step;
    input.source.key = "1".into();
    assert!(read(&input).is_err());
    input.source.key = "0001".into();
    token.store(true, std::sync::atomic::Ordering::Release);
    assert!(read(&input).is_err());
}
