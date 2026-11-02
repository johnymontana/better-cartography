use super::*;
fn one(input: &str, edit: GeographicEdit) -> Geometry {
    let original = create_geometry(input).unwrap();
    let output = edit_geometry(&original, &edit).unwrap();
    assert_eq!(output.len(), 1);
    Geometry::from_wkb(&output[0]).unwrap()
}
#[test]
fn measured_route_inserts_interpolated_ordinates_and_splits_without_loss() {
    let line = "LINESTRING ZM (0 0 200 7,10 10 400 11,20 0 500 23)";
    let inserted = one(
        line,
        GeographicEdit::InsertVertex {
            path: VertexPath::default(),
            segment: 0,
            fraction: 0.25,
        },
    );
    assert_eq!(dims(&inserted), (true, true));
    assert_eq!(inserted.get_point_zm(1), (2.5, 2.5, 250., 8.));
    let parts = edit_geometry(
        &inserted.iso_wkb().unwrap(),
        &GeographicEdit::SplitLine { vertex: 1 },
    )
    .unwrap();
    assert_eq!(parts.len(), 2);
    let a = Geometry::from_wkb(&parts[0]).unwrap();
    let b = Geometry::from_wkb(&parts[1]).unwrap();
    assert_eq!(a.get_point_zm(1), b.get_point_zm(0));
    assert_eq!(b.get_point_zm(2), (20., 0., 500., 23.));
    let moved = one(
        "POINT M (5 9 103)",
        GeographicEdit::MoveVertex {
            path: VertexPath::default(),
            vertex: 0,
            xy: [7., 11.],
        },
    );
    assert_eq!(dims(&moved), (false, true));
    assert_eq!(moved.get_point_zm(0), (7., 11., 0., 103.));
}
#[test]
fn ring_and_component_edits_keep_unedited_parts_and_reject_invalid_changes() {
    let poly = "MULTIPOLYGON (((0 0,9 0,9 9,0 9,0 0)),((10 0,18 0,18 8,10 8,10 0)))";
    let holed = one(
        poly,
        GeographicEdit::AddRing {
            part: Some(1),
            line_wkt: "LINESTRING (11 1,11 3,13 3,13 1,11 1)".into(),
        },
    );
    assert_eq!(holed.area(), 141.);
    let shape = one(
        &holed.iso_wkt().unwrap(),
        GeographicEdit::MoveVertex {
            path: VertexPath {
                part: Some(1),
                ring: Some(1),
            },
            vertex: 0,
            xy: [11.5, 1.],
        },
    );
    let ring = shape.get_geometry(1);
    assert_eq!(
        ring.get_geometry(1).get_point(0),
        ring.get_geometry(1).get_point(4)
    );
    let restored = one(
        &shape.iso_wkt().unwrap(),
        GeographicEdit::RemoveRing {
            part: Some(1),
            ring: 1,
        },
    );
    assert_eq!(restored.iso_wkb().unwrap(), create_geometry(poly).unwrap());
    let removed = one(poly, GeographicEdit::RemovePart { part: 1 });
    let added = one(
        &removed.iso_wkt().unwrap(),
        GeographicEdit::AddPart {
            part_wkt: "POLYGON ((10 0,18 0,18 8,10 8,10 0))".into(),
        },
    );
    assert_eq!(added.iso_wkb().unwrap(), create_geometry(poly).unwrap());
    assert!(
        edit_geometry(
            &create_geometry(poly).unwrap(),
            &GeographicEdit::AddRing {
                part: Some(1),
                line_wkt: "LINESTRING(30 3,31 3,31 4,30 3)".into()
            }
        )
        .is_err()
    );
    assert!(
        edit_geometry(
            &create_geometry(poly).unwrap(),
            &GeographicEdit::RemoveRing {
                part: Some(0),
                ring: 0
            }
        )
        .is_err()
    );
}
#[test]
fn merged_polygons_use_the_actual_union_and_refuse_implicit_dimension_loss() {
    let first = create_geometry("POLYGON((0 0,2 0,2 2,0 2,0 0))").unwrap();
    let other = create_geometry("POLYGON((1 1,3 1,3 3,1 3,1 1))").unwrap();
    let merged = Geometry::from_wkb(&merge_polygons(&first, &other).unwrap()).unwrap();
    assert_eq!(merged.area(), 7.);
    let z = create_geometry("POLYGON Z((0 0 1,2 0 2,2 2 4,0 0 1))").unwrap();
    assert!(merge_polygons(&z, &first).is_err());
}
