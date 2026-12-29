//! WMS/WMTS capabilities, describe and plan refinement (#348), against the
//! committed `ogc-imagery/` fixtures; no network.

use std::collections::BTreeMap;

use carto_catalog::{
    AreaKind, Blocker, CredentialRef, ImageryAxisOrder, LicenceStatus, OgcImageryRequest,
    OgcImageryStorageMode, PlanRequest, RESULT_LIVE_SERVICE_LINK, RESULT_SERVICE_IMAGE,
    ServiceKind, Stage,
};
use carto_core::Bbox;
use carto_data::http::HttpResponse;
use carto_testkit::catalog::fixtures::service_document;

use super::*;
use crate::catalog_service::describe_imagery_with;
use crate::{ServiceLicence, Session, SessionError};

/// A fetch answering `documents` (URL → body) with 200 and an ETag.
pub(crate) fn fetch_of(
    documents: Vec<(String, Vec<u8>)>,
) -> impl FnMut(&str, usize) -> Result<HttpResponse, SessionError> {
    move |url: &str, _limit: usize| {
        let bytes = documents
            .iter()
            .find(|(u, _)| u == url)
            .map(|(_, b)| b.clone())
            .ok_or_else(|| SessionError::Other(format!("no fixture for {url}")))?;
        let mut headers = BTreeMap::new();
        headers.insert("etag".into(), vec!["\"caps\"".into()]);
        Ok(HttpResponse {
            request_bytes: 0,
            header_bytes: 0,
            status: 200,
            headers,
            bytes,
        })
    }
}

pub(crate) fn wms_description(base: &str, version: &str) -> ServiceDescription {
    let doc = service_document(&format!("ogc-imagery/wms-{version}-capabilities.xml"), base);
    let url = imagery_capabilities_url(base, ServiceKind::Wms, Some(version));
    let mut fetch = fetch_of(vec![(url, doc)]);
    describe_imagery_with(
        base,
        ServiceKind::Wms,
        Some(version),
        "2026-10-22",
        &mut fetch,
    )
    .unwrap()
}

pub(crate) fn wmts_description(base: &str) -> ServiceDescription {
    let doc = service_document("ogc-imagery/wmts-capabilities.xml", base);
    let url = imagery_capabilities_url(base, ServiceKind::Wmts, None);
    let mut fetch = fetch_of(vec![(url, doc)]);
    describe_imagery_with(base, ServiceKind::Wmts, None, "2026-10-22", &mut fetch).unwrap()
}

fn layer<'a>(d: &'a ServiceDescription, name: &str) -> &'a carto_catalog::DatasetDescriptor {
    d.datasets
        .iter()
        .find(|x| x.service.as_ref().unwrap().collection == name)
        .unwrap_or_else(|| panic!("no {name} in {:?}", d.unsupported))
}

fn imagery(d: &carto_catalog::DatasetDescriptor) -> &OgcImageryLayer {
    d.service.as_ref().unwrap().ogc_imagery.as_ref().unwrap()
}

#[test]
fn wms_layers_inherit_crs_styles_and_dimensions() {
    let base = "https://maps.example.org/wms";
    for version in ["1.1.1", "1.3.0"] {
        let d = wms_description(base, version);
        assert_eq!(d.kind, ServiceKind::Wms);
        assert_eq!(d.version, version);
        // Only named layers are datasets; the group is not.
        let names: Vec<&str> = d
            .datasets
            .iter()
            .map(|x| x.service.as_ref().unwrap().collection.as_str())
            .collect();
        assert_eq!(names, ["fx:relief", "fx:contours"], "{version}");
        let relief = layer(&d, "fx:relief");
        let r = imagery(relief);
        // CRSs are added from the parent; AUTO is refused, not dropped silently.
        let codes: Vec<&str> = r.crs.iter().map(|c| c.code.as_str()).collect();
        if version == "1.3.0" {
            assert_eq!(codes, ["EPSG:4326", "OGC:CRS84", "EPSG:2056", "EPSG:31467"]);
            assert_eq!(r.unsupported_crs, ["AUTO2:42001"]);
            assert_eq!((r.max_width, r.max_height), (Some(256), Some(256)));
            assert_eq!(r.min_scale_denominator, Some(1000.0));
        } else {
            assert_eq!(codes, ["EPSG:4326", "EPSG:2056", "EPSG:31467"]);
            assert_eq!(r.unsupported_crs, ["AUTO:42001"]);
            assert_eq!(r.max_width, None);
        }
        // Styles are added: the parent's first.
        let styles: Vec<&str> = r.styles.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(styles, ["default", "grey"]);
        assert!(r.styles[0].is_default && r.styles[1].legend_url.is_some());
        // Dimensions: the child's replace the parent's when it has them.
        let dims: Vec<(&str, Option<&str>)> = r
            .dimensions
            .iter()
            .map(|d| (d.name.as_str(), d.default.as_deref()))
            .collect();
        assert_eq!(
            dims,
            [("time", Some("2026-01-01")), ("elevation", Some("0"))],
            "{version}"
        );
        let contours = imagery(layer(&d, "fx:contours"));
        let dims: Vec<(&str, Option<&str>)> = contours
            .dimensions
            .iter()
            .map(|d| (d.name.as_str(), d.default.as_deref()))
            .collect();
        assert_eq!(dims, [("time", Some("2025-01-01"))]);
        // Attribution: inherited, then replaced by the child's.
        let a = r.attribution.as_ref().unwrap();
        assert_eq!(a.title.as_deref(), Some("Fixture Survey"));
        assert_eq!(
            a.logo_url.as_deref(),
            Some("https://example.invalid/logo.png")
        );
        assert_eq!(
            contours.attribution.as_ref().unwrap().title.as_deref(),
            Some("Contour Office")
        );
        assert!(relief.attribution_required);
        assert_eq!(
            relief.licence.attribution.as_deref(),
            Some("Fixture Survey")
        );
        // Bounding boxes in x,y in both versions (1.3.0's EPSG:31467 box
        // is written northing first).
        let gk = r.crs.iter().find(|c| c.code == "EPSG:31467").unwrap();
        assert_eq!(gk.axis_order, ImageryAxisOrder::NorthEast);
        assert_eq!(
            gk.bbox,
            Some([3_300_000.0, 5_000_000.0, 3_600_000.0, 5_300_000.0])
        );
        let lv95 = r.crs.iter().find(|c| c.code == "EPSG:2056").unwrap();
        assert_eq!(
            lv95.bbox,
            Some([2_485_000.0, 1_075_000.0, 2_834_000.0, 1_296_000.0])
        );
        // A raster dataset with no features, columns or key.
        assert_eq!(
            relief.geometry,
            carto_catalog::Geometry::Raster { bands: 4 }
        );
        assert!(relief.columns.is_empty() && relief.feature_key.is_none());
        assert!(relief.id.starts_with("wms.fx_relief-"));
        // PNG and JPEG only: image/tiff is not offered.
        assert_eq!(r.formats, ["image/png", "image/jpeg"]);
        // AccessConstraints and Fees "none": licence check, not varies.
        assert_eq!(relief.licence.status, LicenceStatus::Check);
        assert_eq!(r.access_constraints.as_deref(), Some("none"));
        assert_eq!(relief.release.verified_on.as_deref(), Some("2026-10-22"));
        assert_eq!(r.get_map_url.as_deref(), Some(base));
        assert_eq!(
            relief.network.sends,
            "HTTPS GET GetMap requests with the area's bounding box in the service CRS"
        );
    }
}

#[test]
fn wms_1_1_1_and_1_3_0_describe_the_same_layer() {
    let base = "https://maps.example.org/wms";
    let old = wms_description(base, "1.1.1");
    let new = wms_description(base, "1.3.0");
    let (a, b) = (layer(&old, "fx:relief"), layer(&new, "fx:relief"));
    assert_eq!(a.id, b.id);
    assert_eq!(a.coverage, b.coverage);
    assert_eq!(
        a.coverage,
        carto_catalog::Coverage::Bounds(GeographicBounds {
            west: 5.9,
            south: 45.8,
            east: 10.5,
            north: 47.9
        })
    );
    let common = |l: &OgcImageryLayer| -> Vec<(String, Option<[f64; 4]>)> {
        l.crs
            .iter()
            .filter(|c| c.code != "OGC:CRS84")
            .map(|c| (c.code.clone(), c.bbox))
            .collect()
    };
    assert_eq!(common(imagery(a)), common(imagery(b)));
}

#[test]
fn wmts_top_left_corner_follows_supported_crs_axes() {
    let base = "https://tiles.example.org/wmts";
    let d = wmts_description(base);
    assert_eq!((d.kind, d.version.as_str()), (ServiceKind::Wmts, "1.0.0"));
    let relief = layer(&d, "fx:relief");
    let r = imagery(relief);
    let set = |id: &str| {
        r.tile_matrix_sets
            .iter()
            .find(|s| s.identifier == id)
            .unwrap()
    };
    // EPSG:4326 writes the corner lat/lon ("90 -180"); stored x,y.
    assert_eq!(set("EPSG4326").crs.axis_order, ImageryAxisOrder::NorthEast);
    assert_eq!(set("EPSG4326").matrices[0].top_left, [-180.0, 90.0]);
    // CRS84 writes it lon/lat ("-180 90"): the same corner.
    assert_eq!(set("WorldCRS84Quad").crs.code, "OGC:CRS84");
    assert_eq!(set("WorldCRS84Quad").matrices[0].top_left, [-180.0, 90.0]);
    // LV95 is east first: 2420000 1350000.
    assert_eq!(set("lv95").matrices[0].top_left, [2_420_000.0, 1_350_000.0]);
    assert_eq!(set("lv95").crs.code, "EPSG:2056");
    // Cell sizes from the scale denominators (0.28 mm pixels).
    assert!((set("lv95").matrices[0].cell_size - 100.0).abs() < 1e-9);
    assert!((set("lv95").matrices[1].cell_size - 10.0).abs() < 1e-9);
    assert!((set("WorldCRS84Quad").matrices[1].cell_size - 360.0 / (1024.0 * 256.0)).abs() < 1e-10);
    assert!((set("GoogleMapsCompatible").matrices[0].cell_size - 156_543.033_928_041).abs() < 1e-6);
    assert_eq!(
        set("GoogleMapsCompatible").well_known_scale_set.as_deref(),
        Some("urn:ogc:def:wkss:OGC:1.0:GoogleMapsCompatible")
    );
    assert_eq!(set("WorldCRS84Quad").limits[0].min_col, 533);
    // Each ResourceURL keeps the format it serves.
    let template = |ext: &str| {
        format!(
            "{base}/tile/{{Style}}/{{Time}}/{{TileMatrixSet}}/{{TileMatrix}}/{{TileRow}}/{{TileCol}}.{ext}"
        )
    };
    assert_eq!(
        r.resource_urls,
        [
            carto_catalog::ImageryResourceUrl {
                format: "image/png".into(),
                template: template("png"),
            },
            carto_catalog::ImageryResourceUrl {
                format: "image/jpeg".into(),
                template: template("jpg"),
            },
        ]
    );
    assert_eq!(
        r.tile_template("image/jpeg"),
        Some(template("jpg").as_str())
    );
    assert_eq!(r.tile_template("IMAGE/PNG"), Some(template("png").as_str()));
    assert_eq!(
        r.get_tile_url.as_deref(),
        Some(format!("{base}/kvp").as_str())
    );
    assert_eq!(r.dimensions[0].name, "time");
    assert_eq!(r.dimensions[0].extent, "2025-01-01,2026-01-01");
    // Restrictive terms: licence varies with the text in its note.
    assert_eq!(relief.licence.status, LicenceStatus::Varies);
    assert_eq!(
        relief.licence.note.as_deref(),
        Some("AccessConstraints: Internal use only; no stored copies")
    );
    assert_eq!(
        relief.network.sends,
        "HTTPS GET GetTile requests with the area's bounding box in the service CRS"
    );
}

#[test]
fn imagery_describe_refuses_foreign_hosts_and_formats() {
    let base = "https://maps.example.org/wms";
    let doc = String::from_utf8(service_document(
        "ogc-imagery/wms-1.3.0-capabilities.xml",
        base,
    ))
    .unwrap();
    // A GetMap on another host is refused, not followed.
    let foreign = doc.replace(
        "xlink:href=\"https://maps.example.org/wms?\"",
        "xlink:href=\"https://evil.example.net/wms?\"",
    );
    assert_ne!(foreign, doc);
    let caps_url = imagery_capabilities_url(base, ServiceKind::Wms, Some("1.3.0"));
    let mut fetch = fetch_of(vec![(caps_url.clone(), foreign.into_bytes())]);
    let d = describe_imagery_with(
        base,
        ServiceKind::Wms,
        Some("1.3.0"),
        "2026-10-22",
        &mut fetch,
    )
    .unwrap();
    assert!(d.datasets.is_empty());
    assert!(
        d.unsupported[0].reason.contains("evil.example.net")
            && d.unsupported[0].reason.contains("another host"),
        "{:?}",
        d.unsupported
    );
    // Plain http on the same host is upgraded to https.
    assert_eq!(
        same_authority(base, "http://maps.example.org/wms?").as_deref(),
        Some("https://maps.example.org/wms?")
    );
    assert_eq!(
        same_authority(base, "https://user@maps.example.org/wms"),
        None
    );
    for path in [
        "/key/token%3Dprivate",
        "/v=1/tile?signature=private",
        "/tile?key=private",
        "/tile?%6Bey=private",
        "/tile?time={Time}&sIg=private",
        "/tile?time={Time}%26key%3Dprivate",
        "/tile?other=private",
        "/tile/key%3Dprivate",
        "/public#private",
    ] {
        assert!(same_authority(base, &format!("{base}{path}")).is_none());
    }
    // No PNG or JPEG: unsupported with the formats listed.
    let tiff_only = doc.replace("<Format>image/png</Format><Format>image/jpeg</Format>", "");
    let mut fetch = fetch_of(vec![(caps_url.clone(), tiff_only.into_bytes())]);
    let d = describe_imagery_with(
        base,
        ServiceKind::Wms,
        Some("1.3.0"),
        "2026-10-22",
        &mut fetch,
    )
    .unwrap();
    assert!(
        d.unsupported[0].reason.contains("no PNG or JPEG"),
        "{:?}",
        d.unsupported
    );
    // WMS 1.0.0 and a DTD are refused.
    let old = doc.replace("version=\"1.3.0\"", "version=\"1.0.0\"");
    let mut fetch = fetch_of(vec![(caps_url.clone(), old.into_bytes())]);
    let e = describe_imagery_with(
        base,
        ServiceKind::Wms,
        Some("1.3.0"),
        "2026-10-22",
        &mut fetch,
    )
    .unwrap_err()
    .to_string();
    assert!(e.contains("WMS 1.0.0 is not supported"), "{e}");
    let dtd = doc.replacen(
        "<WMS_Capabilities",
        "<!DOCTYPE x [<!ENTITY a \"b\">]><WMS_Capabilities",
        1,
    );
    let mut fetch = fetch_of(vec![(caps_url, dtd.into_bytes())]);
    assert!(
        describe_imagery_with(
            base,
            ServiceKind::Wms,
            Some("1.3.0"),
            "2026-10-22",
            &mut fetch
        )
        .is_err()
    );
}

/// A WMTS plan's format must have a tile address: a ResourceURL serving
/// it, or the KVP GetTile. A template of another format is not one.
#[test]
fn map_service_wmts_resource_query_keeps_only_public_protocol_parameters() {
    let base = "https://tiles.example.org/wmts";
    let doc =
        String::from_utf8(service_document("ogc-imagery/wmts-capabilities.xml", base)).unwrap();
    let caps = imagery_capabilities_url(base, ServiceKind::Wmts, None);
    for key in ["key", "sig", "%6Bey", "client_secret"] {
        let private = doc.replace(".png\"", &format!(".png?{key}=private\""));
        assert_ne!(doc, private);
        let mut fetch = fetch_of(vec![(caps.clone(), private.into_bytes())]);
        let result =
            describe_imagery_with(base, ServiceKind::Wmts, None, "2026-10-22", &mut fetch).unwrap();
        assert!(!result.datasets.iter().any(|layer| {
            layer
                .service
                .as_ref()
                .is_some_and(|service| service.collection == "fx:relief")
        }));
        assert!(!serde_json::to_string(&result).unwrap().contains("=private"));
    }
    assert!(
        same_authority(
            base,
            &format!("{base}/tile?Time={{Time}}&TileCol={{TileCol}}")
        )
        .is_some()
    );
}

#[test]
fn wmts_format_without_a_tile_address_is_refused_at_plan_time() {
    let base = "https://tiles.example.org/wmts";
    let doc =
        String::from_utf8(service_document("ogc-imagery/wmts-capabilities.xml", base)).unwrap();
    // Without the KVP GetTile and the JPEG ResourceURL, JPEG has none.
    let start = doc.find("<ows:OperationsMetadata>").unwrap();
    let end = doc.find("</ows:OperationsMetadata>").unwrap() + "</ows:OperationsMetadata>".len();
    let mut png_only = doc.clone();
    png_only.replace_range(start..end, "");
    let jpeg = format!(
        "<ResourceURL format=\"image/jpeg\" resourceType=\"tile\" template=\"{base}/tile/{{Style}}/\
         {{Time}}/{{TileMatrixSet}}/{{TileMatrix}}/{{TileRow}}/{{TileCol}}.jpg\"/>"
    );
    assert!(
        png_only.contains(&jpeg),
        "the fixture has a JPEG ResourceURL"
    );
    let png_only = png_only.replace(&jpeg, "");
    let url = imagery_capabilities_url(base, ServiceKind::Wmts, None);
    let mut fetch = fetch_of(vec![(url, png_only.into_bytes())]);
    let d = describe_imagery_with(base, ServiceKind::Wmts, None, "2026-10-22", &mut fetch).unwrap();
    let r = imagery(layer(&d, "fx:relief"));
    assert_eq!(r.formats, ["image/png", "image/jpeg"]);
    assert_eq!(r.get_tile_url, None);
    assert_eq!(r.resource_urls.len(), 1);
    let (s, id) = planned_session(
        "EPSG:2056",
        Bbox::new(2_600_000.0, 1_199_000.0, 2_602_000.0, 1_200_000.0),
        d,
        "fx:relief",
        true,
    );
    let asked = |format: &str| OgcImageryRequest {
        format: Some(format.into()),
        tile_matrix_set: Some("lv95".into()),
        resolution: Some(10.0),
        ..Default::default()
    };
    match s.catalog_plan(request(&id, Some(asked("image/jpeg")))) {
        Err(SessionError::Validation(p)) => {
            assert_eq!(p[0].path, "/ogc_imagery/format");
            assert_eq!(
                p[0].message,
                "fx:relief has no tile address in image/jpeg: its ResourceURLs serve image/png and \
                 it has no KVP GetTile"
            );
        }
        other => panic!("{other:?}"),
    }
    // PNG has its template.
    let plan = s
        .catalog_plan(request(&id, Some(asked("image/png"))))
        .unwrap();
    assert_eq!(plan.ogc_imagery.unwrap().format, "image/png");
    // With the KVP GetTile back, JPEG goes through it (FORMAT=image/jpeg).
    let kvp_doc = doc.replace(&jpeg, "");
    assert_ne!(kvp_doc, doc);
    let url = imagery_capabilities_url(base, ServiceKind::Wmts, None);
    let mut fetch = fetch_of(vec![(url, kvp_doc.into_bytes())]);
    let d = describe_imagery_with(base, ServiceKind::Wmts, None, "2026-10-22", &mut fetch).unwrap();
    let r = imagery(layer(&d, "fx:relief"));
    assert_eq!(r.tile_template("image/jpeg"), None);
    assert!(r.get_tile_url.is_some());
    let (s, id) = planned_session(
        "EPSG:2056",
        Bbox::new(2_600_000.0, 1_199_000.0, 2_602_000.0, 1_200_000.0),
        d,
        "fx:relief",
        true,
    );
    let plan = s
        .catalog_plan(request(&id, Some(asked("image/jpeg"))))
        .unwrap();
    assert_eq!(plan.ogc_imagery.unwrap().format, "image/jpeg");
}

#[test]
fn imagery_urls_route_to_wms_and_wmts_and_bare_urls_keep_ogc_wfs() {
    assert_eq!(
        imagery_kind_hint(
            "https://wms.geo.admin.ch/?SERVICE=WMS&REQUEST=GetCapabilities&VERSION=1.3.0"
        ),
        Some(ServiceKind::Wms)
    );
    assert_eq!(
        imagery_version_hint(
            "https://wms.geo.admin.ch/?SERVICE=WMS&REQUEST=GetCapabilities&VERSION=1.3.0"
        )
        .as_deref(),
        Some("1.3.0")
    );
    assert_eq!(
        imagery_kind_hint("https://wmts.geo.admin.ch/EPSG/2056/1.0.0/WMTSCapabilities.xml"),
        Some(ServiceKind::Wmts)
    );
    assert_eq!(imagery_kind_hint("https://example.org/geoserver/wfs"), None);
    assert_eq!(
        imagery_kind_hint("https://example.org/ows?service=wfs&request=GetCapabilities"),
        None
    );
    // The REST path is kept as the capabilities URL; KVP is built.
    assert_eq!(
        imagery_capabilities_url(
            "https://wmts.geo.admin.ch/EPSG/2056/1.0.0/WMTSCapabilities.xml",
            ServiceKind::Wmts,
            None
        ),
        "https://wmts.geo.admin.ch/EPSG/2056/1.0.0/WMTSCapabilities.xml"
    );
    assert_eq!(
        imagery_capabilities_url("https://a.example/wms", ServiceKind::Wms, Some("1.1.1")),
        "https://a.example/wms?SERVICE=WMS&REQUEST=GetCapabilities&VERSION=1.1.1"
    );
}

// ---------------------------------------------------------------------------
// Plans

/// A session in `crs` viewing `extent`, with the description added and a
/// licence recorded for `name` (optionally permitting stored copies).
pub(crate) fn planned_session(
    crs: &str,
    extent: Bbox,
    description: ServiceDescription,
    name: &str,
    permits_storage: bool,
) -> (Session, String) {
    let mut s = Session::new("Imagery");
    s.set_crs(crs).unwrap();
    s.set_view_extent(extent).unwrap();
    let id = layer(&description, name).id.clone();
    s.catalog_add_service(description).unwrap();
    s.set_service_licence(
        &id,
        ServiceLicence {
            publication: None,
            name: "Fixture terms".into(),
            attribution: "Fixture Survey".into(),
            url: None,
            note: None,
            permits_storage,
        },
    )
    .unwrap();
    (s, id)
}

pub(crate) fn request(id: &str, imagery: Option<OgcImageryRequest>) -> PlanRequest {
    PlanRequest {
        area_rule: Default::default(),
        dataset_id: id.into(),
        area: AreaKind::MapExtent,
        clip: true,
        layer_name: None,
        credential: CredentialRef::None,
        zoom: None,
        ogc_imagery: imagery,
        service_options: None,
    }
}

/// An area in Switzerland, lon/lat.
pub(crate) const SWISS: [f64; 4] = [7.40, 46.90, 7.50, 46.95];

#[test]
fn imagery_plan_resolves_defaults_and_refuses_bad_options() {
    let base = "https://maps.example.org/wms";
    let (s, id) = planned_session(
        "EPSG:2056",
        Bbox::new(2_600_000.0, 1_199_000.0, 2_602_000.0, 1_200_000.0),
        wms_description(base, "1.3.0"),
        "fx:relief",
        false,
    );
    let plan = s.catalog_plan(request(&id, None)).unwrap();
    assert!(plan.acquirable, "{:?}", plan.blockers);
    assert_eq!(plan.result, RESULT_SERVICE_IMAGE);
    let i = plan.ogc_imagery.as_ref().unwrap();
    // The map's CRS is offered: it is the default.
    assert_eq!(i.crs.code, "EPSG:2056");
    assert_eq!(i.style, "default");
    assert_eq!(i.format, "image/png");
    assert!(
        i.transparent.eq(&false),
        "an opaque layer is asked for opaque"
    );
    // 2048 px on the long side by default.
    assert_eq!(i.width.max(i.height), 2048);
    // 256 px chunks (MaxWidth/MaxHeight), plus GetCapabilities.
    let chunks = u64::from(i.width.div_ceil(256)) * u64::from(i.height.div_ceil(256));
    assert_eq!(i.requests, chunks + 1);
    assert_eq!(plan.estimates.requests.value, Some(chunks + 1));
    assert_eq!(plan.estimates.features.value, None);
    assert_eq!(
        plan.estimates.features.reason.as_deref(),
        Some("imagery has no features")
    );
    assert_eq!(
        plan.estimates.download_bytes.reason.as_deref(),
        Some("depends on the service's compression")
    );
    assert_eq!(
        plan.estimates.disk_bytes.value,
        Some(u64::from(i.width) * u64::from(i.height) * 4)
    );
    assert!(plan.estimates.all_explained());
    assert!(
        plan.requested_detail
            .as_deref()
            .unwrap()
            .starts_with("requested ")
            && plan
                .requested_detail
                .as_deref()
                .unwrap()
                .ends_with(" metre/px in EPSG:2056"),
        "{:?}",
        plan.requested_detail
    );
    assert_eq!(i.elevation.as_deref(), Some("0"));
    assert_eq!(i.time.as_deref(), Some("2026-01-01"));
    let stages: Vec<&str> = plan.stages.iter().map(Stage::as_str).collect();
    assert_eq!(
        stages,
        [
            "resolve_release",
            "download",
            "verify",
            "clip_write",
            "add_layer"
        ]
    );
    assert!(plan.is_consistent());
    // Bad options are problems at /ogc_imagery/<field>.
    for (asked, field) in [
        (
            OgcImageryRequest {
                style: Some("sepia".into()),
                ..Default::default()
            },
            "style",
        ),
        (
            OgcImageryRequest {
                crs: Some("EPSG:3857".into()),
                ..Default::default()
            },
            "crs",
        ),
        (
            OgcImageryRequest {
                format: Some("image/tiff".into()),
                ..Default::default()
            },
            "format",
        ),
        (
            OgcImageryRequest {
                elevation: Some("50".into()),
                ..Default::default()
            },
            "elevation",
        ),
        (
            OgcImageryRequest {
                time: Some("1999-01-01".into()),
                ..Default::default()
            },
            "time",
        ),
        (
            OgcImageryRequest {
                resolution: Some(-1.0),
                ..Default::default()
            },
            "resolution",
        ),
        (
            OgcImageryRequest {
                tile_matrix_set: Some("lv95".into()),
                ..Default::default()
            },
            "tile_matrix_set",
        ),
    ] {
        match s.catalog_plan(request(&id, Some(asked))) {
            Err(SessionError::Validation(p)) => {
                assert_eq!(
                    p[0].path,
                    format!("/ogc_imagery/{field}"),
                    "{}",
                    p[0].message
                )
            }
            other => panic!("{field}: {other:?}"),
        }
    }
    // A listed elevation is accepted; ogc_imagery on another dataset is refused.
    let ok = s
        .catalog_plan(request(
            &id,
            Some(OgcImageryRequest {
                elevation: Some("100".into()),
                ..Default::default()
            }),
        ))
        .unwrap();
    assert_eq!(ok.ogc_imagery.unwrap().elevation.as_deref(), Some("100"));
    match s.catalog_plan(request(
        "natural-earth.ne_110m_admin_0_countries",
        Some(OgcImageryRequest::default()),
    )) {
        Err(SessionError::Validation(p)) => assert_eq!(p[0].path, "/ogc_imagery"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn imagery_plan_id_changes_with_options_and_keeps_old_ids() {
    let base = "https://maps.example.org/wms";
    let (s, id) = planned_session(
        "EPSG:2056",
        Bbox::new(2_600_000.0, 1_199_000.0, 2_602_000.0, 1_200_000.0),
        wms_description(base, "1.3.0"),
        "fx:relief",
        false,
    );
    let a = s.catalog_plan(request(&id, None)).unwrap();
    let b = s
        .catalog_plan(request(
            &id,
            Some(OgcImageryRequest {
                style: Some("grey".into()),
                ..Default::default()
            }),
        ))
        .unwrap();
    let c = s
        .catalog_plan(request(
            &id,
            Some(OgcImageryRequest {
                resolution: Some(5.0),
                ..Default::default()
            }),
        ))
        .unwrap();
    assert_ne!(a.plan_id, b.plan_id);
    assert_ne!(a.plan_id, c.plan_id);
    assert_eq!(a.plan_id, a.expected_id());
    // Without imagery the id is the one #51 defined.
    let mut plain = a.clone();
    plain.ogc_imagery = None;
    assert_eq!(
        plain.expected_id(),
        carto_catalog::plan_id_with(
            &a.dataset_id,
            &a.release.id,
            &a.area,
            a.clip,
            &a.layer_name,
            a.zoom
        )
    );
    // The id covers the imagery request: a hand edit is refused.
    let mut edited = a.clone();
    edited.ogc_imagery.as_mut().unwrap().style = "grey".into();
    assert!(!edited.is_consistent());
}

#[test]
fn imagery_plan_blocks_an_oversized_area_with_remedy() {
    let base = "https://maps.example.org/wms";
    let (s, id) = planned_session(
        "EPSG:2056",
        Bbox::new(2_600_000.0, 1_199_000.0, 2_602_000.0, 1_200_000.0),
        wms_description(base, "1.3.0"),
        "fx:relief",
        false,
    );
    let plan = s
        .catalog_plan(request(
            &id,
            Some(OgcImageryRequest {
                resolution: Some(0.1),
                ..Default::default()
            }),
        ))
        .unwrap();
    assert!(!plan.acquirable);
    let reason = plan
        .blockers
        .iter()
        .map(|b| b.reason())
        .collect::<Vec<_>>()
        .join("; ");
    assert!(reason.contains("choose a coarser resolution"), "{reason}");
}

#[test]
fn restrictive_terms_default_to_live_link() {
    let base = "https://tiles.example.org/wmts";
    let d = wmts_description(base);
    let extent = Bbox::new(SWISS[0], SWISS[1], SWISS[2], SWISS[3]);
    // A licence that does not say stored copies are permitted: live.
    let (s, id) = planned_session("EPSG:4326", extent, d.clone(), "fx:relief", false);
    let plan = s.catalog_plan(request(&id, None)).unwrap();
    assert!(plan.acquirable, "{:?}", plan.blockers);
    assert_eq!(plan.result, RESULT_LIVE_SERVICE_LINK);
    let i = plan.ogc_imagery.as_ref().unwrap();
    assert_eq!(i.storage.mode, OgcImageryStorageMode::Live);
    assert!(
        i.storage
            .basis
            .contains("Internal use only; no stored copies"),
        "{}",
        i.storage.basis
    );
    let stages: Vec<&str> = plan.stages.iter().map(Stage::as_str).collect();
    assert_eq!(stages, ["resolve_release", "verify", "add_layer"]);
    // Asking to store is blocked with the evidence needed.
    let stored = s
        .catalog_plan(request(
            &id,
            Some(OgcImageryRequest {
                storage: Some(OgcImageryStorageMode::Materialize),
                ..Default::default()
            }),
        ))
        .unwrap();
    assert!(!stored.acquirable);
    assert!(matches!(
        &stored.blockers[..],
        [Blocker::LicenceVaries { evidence_needed }]
            if evidence_needed.contains("record a licence that permits them, or add a live link")
    ));
    // A licence recorded as permitting copies: stored.
    let (s, id) = planned_session("EPSG:4326", extent, d, "fx:relief", true);
    let plan = s.catalog_plan(request(&id, None)).unwrap();
    assert_eq!(plan.result, RESULT_SERVICE_IMAGE);
    assert!(
        plan.ogc_imagery
            .as_ref()
            .unwrap()
            .storage
            .basis
            .contains("the licence the user recorded"),
        "{:?}",
        plan.ogc_imagery
    );
    let d = s.catalog().describe(&id).unwrap();
    assert!(
        d.licence
            .restrictions
            .iter()
            .any(|r| r == carto_catalog::STORAGE_PERMITTED_BY_USER)
    );
}

#[test]
fn wmts_lv95_and_crs84_quad_tiles_cover_the_area() {
    let base = "https://tiles.example.org/wmts";
    let d = wmts_description(base);
    // LV95 in its own CRS: the map CRS picks the lv95 set.
    let (s, id) = planned_session(
        "EPSG:2056",
        Bbox::new(2_600_000.0, 1_199_000.0, 2_602_000.0, 1_200_000.0),
        d.clone(),
        "fx:relief",
        true,
    );
    let plan = s
        .catalog_plan(request(
            &id,
            Some(OgcImageryRequest {
                resolution: Some(10.0),
                ..Default::default()
            }),
        ))
        .unwrap();
    assert!(plan.acquirable, "{:?}", plan.blockers);
    let i = plan.ogc_imagery.as_ref().unwrap();
    assert_eq!(i.tile_matrix_set.as_deref(), Some("lv95"));
    assert_eq!(i.tile_matrix.as_deref(), Some("24"));
    assert_eq!(i.pixel_size, 10.0);
    let stages: Vec<&str> = plan.stages.iter().map(Stage::as_str).collect();
    assert_eq!(
        stages,
        [
            "resolve_release",
            "list_tiles",
            "download",
            "verify",
            "clip_write",
            "add_layer"
        ]
    );
    // The tiles: 2560 m spans from (2420000, 1350000).
    let tiles = plan.estimates.tiles.as_ref().unwrap().value.unwrap();
    let e = i.extent;
    let cols = ((e[2] - 2_420_000.0) / 2560.0).ceil() - ((e[0] - 2_420_000.0) / 2560.0).floor();
    let rows = ((1_350_000.0 - e[1]) / 2560.0).ceil() - ((1_350_000.0 - e[3]) / 2560.0).floor();
    assert_eq!(tiles, (cols * rows) as u64);
    // CRS84 quad in lon/lat, limits respected; finer than the finest is
    // coarser and says so.
    let (s, id) = planned_session(
        "EPSG:4326",
        Bbox::new(SWISS[0], SWISS[1], SWISS[2], SWISS[3]),
        d,
        "fx:relief",
        true,
    );
    let plan = s
        .catalog_plan(request(
            &id,
            Some(OgcImageryRequest {
                tile_matrix_set: Some("WorldCRS84Quad".into()),
                resolution: Some(0.0001),
                ..Default::default()
            }),
        ))
        .unwrap();
    let i = plan.ogc_imagery.as_ref().unwrap();
    assert_eq!(i.crs.code, "OGC:CRS84");
    assert_eq!(i.tile_matrix.as_deref(), Some("10"));
    assert!(
        plan.requested_detail
            .as_deref()
            .unwrap()
            .contains("is coarser"),
        "{:?}",
        plan.requested_detail
    );
    // Matrix 9 is limited to col 533, row 122.
    let plan9 = s
        .catalog_plan(request(
            &id,
            Some(OgcImageryRequest {
                tile_matrix_set: Some("WorldCRS84Quad".into()),
                resolution: Some(0.002),
                ..Default::default()
            }),
        ))
        .unwrap();
    let i9 = plan9.ogc_imagery.as_ref().unwrap();
    assert_eq!(i9.tile_matrix.as_deref(), Some("9"));
    let limited = carto_catalog::tile_range(
        &carto_catalog::TileMatrix {
            identifier: "9".into(),
            scale_denominator: 0.0,
            cell_size: i9.pixel_size,
            top_left: [-180.0, 90.0],
            tile_width: 256,
            tile_height: 256,
            matrix_width: 1024,
            matrix_height: 512,
        },
        i9.extent,
        None,
    )
    .unwrap();
    assert_eq!(limited, (533, 122, 533, 122));
}
