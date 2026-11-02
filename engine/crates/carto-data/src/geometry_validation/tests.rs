use super::*;
use gdal::vector::Geometry;
fn wkb(wkt: &str) -> Vec<u8> {
    Geometry::from_wkt(wkt).unwrap().wkb().unwrap()
}
fn rows(input: &[(&str, &str)]) -> Vec<(String, Option<Vec<u8>>)> {
    input
        .iter()
        .map(|(k, w)| ((*k).into(), Some(wkb(w))))
        .collect()
}
fn worker() -> TerrainReadControl {
    TerrainReadControl::new(64 << 20).unwrap()
}
#[test]
fn reports_the_feature_position_and_repair_consequences_without_discarding_parts() {
    let data = rows(&[
        ("a", "POLYGON((0 0,4 4,0 4,4 0,0 0))"),
        ("b", "LINESTRING(1 1,1 1)"),
        (
            "c",
            "POLYGON((0 0,0 10,10 10,10 0,0 0),(21 21,22 21,22 22,21 22,21 21))",
        ),
        ("d", "POLYGON EMPTY"),
    ]);
    let originals = data.clone();
    let checked = check_geometries(&data, Some(0.), true, &worker()).unwrap();
    assert_eq!(data, originals);
    assert_eq!(checked.report.individual_invalid, 3);
    assert!(matches!(
        checked.report.coverage,
        CoverageStatus::NotApplicable { .. }
    ));
    assert!(checked.report.findings.iter().any(|d| d.source_key == "a"
        && d.code == FindingCode::SelfIntersection
        && d.location == Some([2., 2., 2., 2.])));
    assert!(
        checked
            .report
            .findings
            .iter()
            .any(|d| d.source_key == "c" && d.code == FindingCode::HoleOutsideShell)
    );
    assert!(
        checked
            .report
            .findings
            .iter()
            .any(|d| d.source_key == "d" && d.code == FindingCode::EmptyGeometry)
    );
    let changes = &checked.report.repairs;
    assert_eq!(
        (
            changes[0].before.planar_area,
            changes[0].after.planar_area,
            changes[0].after.components
        ),
        (0., 8., 2)
    );
    assert_eq!(changes[0].after.family, "MultiPolygon");
    assert_eq!(
        (
            changes[1].before.family.as_str(),
            changes[1].after.family.as_str()
        ),
        ("LineString", "Point")
    );
    assert_eq!(changes[2].after.planar_area, 101.);
    assert_eq!(checked.replacements.len(), 3);
    for bytes in checked.replacements.values() {
        assert!(Geometry::from_wkb(bytes).unwrap().is_valid());
    }
}
#[test]
fn shared_edges_overlap_gap_and_duplicates_are_separate_from_individual_validity() {
    const A: &str = "POLYGON((0 0,2 0,2 3,0 3,0 0))";
    let test = |b, width| {
        check_geometries(&rows(&[("a", A), ("b", b)]), Some(width), false, &worker())
            .unwrap()
            .report
    };
    let valid = test("POLYGON((2 0,4 0,4 3,2 3,2 0))", 0.);
    assert!(matches!(
        valid.coverage,
        CoverageStatus::Checked { valid: true, .. }
    ));
    assert!(valid.findings.is_empty());
    let overlap = test("POLYGON((1 0,4 0,4 3,1 3,1 0))", 0.);
    assert_eq!(overlap.individual_invalid, 0);
    assert_eq!(overlap.findings.len(), 2);
    assert!(
        overlap
            .findings
            .iter()
            .all(|f| f.code == FindingCode::CoverageMismatch && f.location.is_some())
    );
    let gap = "POLYGON((2.1 0,4 0,4 3,2.1 3,2.1 0))";
    assert!(test(gap, 0.05).findings.is_empty());
    let narrow = test(gap, 0.2);
    assert_eq!(narrow.findings.len(), 2);
    assert!(
        narrow
            .findings
            .iter()
            .all(|f| f.code == FindingCode::CoverageNarrowGap)
    );
    let duplicates = test(A, 0.);
    assert_eq!(
        duplicates
            .findings
            .iter()
            .filter(|f| f.code == FindingCode::DuplicateWkb)
            .map(|f| f.source_key.as_str())
            .collect::<Vec<_>>(),
        ["a", "b"]
    );
}
#[test]
fn refuses_unsafe_ordinate_repair_and_cancellation_and_keeps_null_distinct() {
    let data = rows(&[("z", "LINESTRING Z(1 2 3,1 2 4)")]);
    assert!(check_geometries(&data, None, true, &worker()).is_err());
    assert_eq!(
        check_geometries(&data, None, false, &worker())
            .unwrap()
            .report
            .individual_invalid,
        1
    );
    let null = check_geometries(&[("k".into(), None)], Some(0.), true, &worker()).unwrap();
    assert_eq!(null.report.findings[0].code, FindingCode::MissingGeometry);
    assert!(null.replacements.is_empty());
    let ctl = worker();
    ctl.cancel();
    assert!(check_geometries(&data, None, false, &ctl).is_err());
}
