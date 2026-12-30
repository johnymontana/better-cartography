//! Connect a Service for map imagery (#348): WMS 1.1.1/1.3.0 and WMTS
//! 1.0.0 GetCapabilities read into one raster dataset per named layer, and
//! the plan refinement that resolves a layer's style, CRS, format,
//! dimensions, resolution and storage into the exact requests the job
//! sends.
//!
//! The fixed decisions, repeated here so they do not drift:
//!
//! - Bundled descriptors ship with the app and search works offline. A WMS
//!   or WMTS descriptor is made only by an explicit describe
//!   ([`describe_imagery`], from `catalog_service::describe_with`), kept in
//!   the session only, with `release.verified_on` the retrieval date.
//! - Paid or unresolved Fees leave the named layers available only for
//!   inspection. For other services a licence starts as `check` or `varies`,
//!   blocking Add until the user records it (`catalog.service_licence.set`).
//! - The area is frozen at plan time as EPSG:4326 `lon_lat`; it is turned
//!   into the service CRS ([`carto_data::layer_window`]) and axis order
//!   only when a request is built (`acquisition::ogc_imagery`).
//! - Requested and delivered detail stay distinct: `requested_detail` is
//!   "requested <r> <unit>/px in <CRS>"; the snapshot's `delivered_detail`
//!   is the service's pixel size, not an authoritative ground resolution.
//! - An unknown estimate stays unknown with a reason: download bytes depend
//!   on the service's compression; imagery has no features.
//! - Credentials are opaque references; user-entered services carry none
//!   (a service asking for sign-in is refused at describe).
//! - No lock or History transaction spans network or decode work.
//!
//! The subset read, and nothing else: WMS `WMT_MS_Capabilities` 1.1.1
//! (`SRS`, `LatLonBoundingBox`, `BoundingBox SRS=` always x,y, `Dimension`
//! and `Extent`) and `WMS_Capabilities` 1.3.0 (`CRS`,
//! `EX_GeographicBoundingBox`, `BoundingBox CRS=` in that CRS's axis
//! order, `Dimension` with its extent as text, `MaxWidth`/`MaxHeight`),
//! both with `AccessConstraints`/`Fees` and `Attribution`; the layer tree's
//! inheritance (CRSs and styles are added from parents, bounding boxes,
//! dimensions and attribution replaced by the child). Only a layer with a
//! Name is a dataset. WMTS 1.0.0 `Contents/Layer` with its TileMatrixSets
//! (corners in the set's `SupportedCRS` axis order, normalised to x/y),
//! `ResourceURL resourceType="tile"` and the KVP `GetTile`. Formats are
//! `image/png` and `image/jpeg` only. A GetMap, ResourceURL or GetTile on
//! another authority than the URL pasted is refused (plain http on the
//! same host is upgraded to https).

use carto_catalog::{
    AcquisitionPlan, Blocker, Coverage, CredentialNeed, DatasetDescriptor, Estimate,
    GeographicBounds, Geometry, ImageryAttribution, ImageryAxisOrder, ImageryCrs, ImageryDimension,
    ImageryResourceUrl, ImageryStyle, Licence, LicenceStatus, NetworkDisclosure, OgcImageryLayer,
    OgcImageryPlan, OgcImageryStorage, OgcImageryStorageMode, PlanRequest,
    RESULT_LIVE_SERVICE_LINK, RESULT_SERVICE_IMAGE, Release, ResolvedAsset, ServiceAxisOrder,
    ServiceDescription, ServiceEndpoint, ServiceKind, Stage, TileMatrix, TileMatrixLimits,
    TileMatrixSetFacts, UnsupportedCollection, cache_key, imagery_storage, select_tile_matrix,
    service_product_id, tile_range, wms_chunks,
};

use crate::catalog_service::{
    CAPABILITIES_LIMIT, Fetch, ServiceFault, authority_of, check_response, document_asset,
    fee_notice,
    intake::{licence_href, public_path},
    invalid, parse_xml, without_query,
};
use crate::{Session, SessionError};

/// Most named layers described per service; the rest are listed as
/// unsupported, with the remedy.
pub(crate) const MAX_IMAGERY_LAYERS: usize = 200;
/// The largest image one plan asks for, either side.
pub(crate) const MAX_IMAGE_SIDE: u32 = 8192;
/// The most requests one plan sends.
pub(crate) const MAX_IMAGERY_REQUESTS: u64 = 1024;
/// The default image's long side.
pub(crate) const DEFAULT_LONG_SIDE: u32 = 2048;
/// The largest GetMap this build sends, either side, whatever MaxWidth says.
pub(crate) const MAX_GETMAP_SIDE: u32 = 2048;
/// The WMTS standard's pixel size, in metres (0.28 mm).
const STANDARD_PIXEL_M: f64 = 0.00028;

/// What one WMS layer offers after inheritance.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WmsLayer {
    pub name: Option<String>,
    pub title: Option<String>,
    pub abstract_: Option<String>,
    pub keywords: Vec<String>,
    /// As advertised, inherited ones first.
    pub crs: Vec<String>,
    /// `(identifier, [minx, miny, maxx, maxy] as written)`.
    pub bboxes: Vec<(String, [f64; 4])>,
    pub geographic: Option<GeographicBounds>,
    pub styles: Vec<ImageryStyle>,
    pub dimensions: Vec<ImageryDimension>,
    pub attribution: Option<ImageryAttribution>,
    pub opaque: bool,
    pub min_scale: Option<f64>,
    pub max_scale: Option<f64>,
}

/// What a WMS capabilities document says.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WmsCapabilities {
    pub version: String,
    pub title: Option<String>,
    pub access_constraints: Option<String>,
    pub fees: Option<String>,
    pub fee_notice: Option<&'static str>,
    pub max_width: Option<u32>,
    pub max_height: Option<u32>,
    pub formats: Vec<String>,
    pub get_map_url: Option<String>,
    /// Every layer of the tree, depth first, inheritance applied.
    pub layers: Vec<WmsLayer>,
}

/// What a WMTS capabilities document says.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WmtsCapabilities {
    pub title: Option<String>,
    pub access_constraints: Option<String>,
    pub fees: Option<String>,
    pub fee_notice: Option<&'static str>,
    pub get_tile_url: Option<String>,
    pub layers: Vec<WmtsLayer>,
    /// By identifier; corners as written, normalised later.
    pub sets: Vec<WmtsSet>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WmtsLayer {
    pub identifier: String,
    pub title: Option<String>,
    pub abstract_: Option<String>,
    pub keywords: Vec<String>,
    pub geographic: Option<GeographicBounds>,
    pub styles: Vec<ImageryStyle>,
    pub formats: Vec<String>,
    pub dimensions: Vec<ImageryDimension>,
    /// `(set, limits)`.
    pub links: Vec<(String, Vec<TileMatrixLimits>)>,
    /// `(format, template)` of `resourceType="tile"` ResourceURLs.
    pub templates: Vec<(String, String)>,
}

/// `(identifier, scale, corner as written, tile w, h, matrix w, h)`.
pub(crate) type WmtsMatrixRow = (String, f64, [f64; 2], u32, u32, u32, u32);

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WmtsSet {
    pub identifier: String,
    pub supported_crs: String,
    pub well_known_scale_set: Option<String>,
    /// `(identifier, scale, corner as written, tile w, h, matrix w, h)`.
    pub matrices: Vec<WmtsMatrixRow>,
}

type Node<'a, 'i> = roxmltree::Node<'a, 'i>;

fn kids<'a, 'i>(node: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children()
        .filter(move |n| n.is_element() && n.tag_name().name() == name)
}

fn kid<'a, 'i>(node: Node<'a, 'i>, name: &'static str) -> Option<Node<'a, 'i>> {
    kids(node, name).next()
}

fn text(node: Option<Node<'_, '_>>) -> Option<String> {
    node.and_then(|n| n.text())
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

fn href(node: Option<Node<'_, '_>>) -> Option<String> {
    node?
        .attributes()
        .find(|a| a.name() == "href")
        .map(|a| a.value().trim().to_string())
        .filter(|v| !v.is_empty())
}

fn number(value: Option<&str>) -> Option<f64> {
    value?.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Only `image/png` (and `image/png; mode=8bit`) and `image/jpeg`.
pub(crate) fn supported_format(format: &str) -> bool {
    let f = format.trim().to_ascii_lowercase();
    f == "image/png" || f == "image/jpeg" || f.starts_with("image/png;")
}

/// The image type a format names, for comparing with what arrives.
pub(crate) fn format_family(format: &str) -> &'static str {
    if format.trim().to_ascii_lowercase().starts_with("image/jpeg") {
        "image/jpeg"
    } else {
        "image/png"
    }
}

fn document(bytes: &[u8]) -> Result<roxmltree::Document<'_>, String> {
    let text =
        std::str::from_utf8(bytes).map_err(|_| "the capabilities are not UTF-8".to_string())?;
    parse_xml(text).map_err(|e| format!("the capabilities are not well-formed XML: {e}"))
}

/// A WMS 1.1.1 or 1.3.0 capabilities document. Another version is refused.
pub(crate) fn parse_wms_capabilities(bytes: &[u8]) -> Result<WmsCapabilities, String> {
    let doc = document(bytes)?;
    let root = doc.root_element();
    let version = match root.tag_name().name() {
        "WMS_Capabilities" => root.attribute("version").unwrap_or("1.3.0").to_string(),
        "WMT_MS_Capabilities" => root.attribute("version").unwrap_or("1.1.1").to_string(),
        other => {
            return Err(format!(
                "the answer to GetCapabilities is a {other}, not a WMS capabilities document"
            ));
        }
    };
    if version != "1.1.1" && version != "1.3.0" {
        return Err(format!(
            "WMS {version} is not supported; this build reads WMS 1.1.1 and 1.3.0"
        ));
    }
    let v13 = version == "1.3.0";
    let service = kid(root, "Service");
    let capability = kid(root, "Capability").ok_or("the capabilities have no Capability")?;
    let get_map = kid(capability, "Request").and_then(|r| kid(r, "GetMap"));
    let formats = get_map
        .map(|g| kids(g, "Format").filter_map(|f| text(Some(f))).collect())
        .unwrap_or_default();
    let get_map_url = get_map
        .and_then(|g| kid(g, "DCPType"))
        .and_then(|d| kid(d, "HTTP"))
        .and_then(|h| kid(h, "Get"))
        .and_then(|g| href(kid(g, "OnlineResource")));
    let mut layers = Vec::new();
    if let Some(top) = kid(capability, "Layer") {
        let root_layer = WmsLayer {
            name: None,
            title: None,
            abstract_: None,
            keywords: Vec::new(),
            crs: Vec::new(),
            bboxes: Vec::new(),
            geographic: None,
            styles: Vec::new(),
            dimensions: Vec::new(),
            attribution: None,
            opaque: false,
            min_scale: None,
            max_scale: None,
        };
        wms_layer(top, &root_layer, v13, &mut layers, 0);
    }
    let size = |name: &'static str| {
        text(service.and_then(|s| kid(s, name)))
            .and_then(|t| t.parse::<u32>().ok())
            .filter(|v| *v > 0)
    };
    Ok(WmsCapabilities {
        version,
        title: text(service.and_then(|s| kid(s, "Title"))),
        access_constraints: text(service.and_then(|s| kid(s, "AccessConstraints"))),
        fees: text(service.and_then(|s| kid(s, "Fees"))),
        fee_notice: fee_notice(root),
        max_width: size("MaxWidth"),
        max_height: size("MaxHeight"),
        formats,
        get_map_url,
        layers,
    })
}

/// One `<Layer>` and its children, depth first, with the WMS inheritance
/// rules (1.3.0 §7.2.4.8, 1.1.1 §7.1.4.6): CRS/SRS and Style are added to
/// the parent's; a BoundingBox replaces the parent's for the same CRS, a
/// Dimension the parent's of the same name; Attribution and the scale
/// range are replaced by the child's when it has them.
fn wms_layer(
    node: Node<'_, '_>,
    parent: &WmsLayer,
    v13: bool,
    out: &mut Vec<WmsLayer>,
    depth: usize,
) {
    if depth > 32 || out.len() > 10_000 {
        return;
    }
    let crs_tag = if v13 { "CRS" } else { "SRS" };
    let mut crs = parent.crs.clone();
    for c in kids(node, crs_tag).filter_map(|n| text(Some(n))) {
        // WMS 1.1.1 allows several SRSs in one element, space-separated.
        for one in c.split_whitespace() {
            if !crs.iter().any(|k| k == one) {
                crs.push(one.to_string());
            }
        }
    }
    let mut styles = parent.styles.clone();
    for s in kids(node, "Style") {
        let Some(name) = text(kid(s, "Name")) else {
            continue;
        };
        if styles.iter().any(|x| x.name == name) {
            continue;
        }
        styles.push(ImageryStyle {
            name,
            title: text(kid(s, "Title")),
            legend_url: kid(s, "LegendURL")
                .and_then(|l| href(kid(l, "OnlineResource")))
                .as_deref()
                .and_then(licence_href),
            is_default: false,
        });
    }
    let bboxes: Vec<(String, [f64; 4])> = kids(node, "BoundingBox")
        .filter_map(|b| {
            let code = b.attribute(crs_tag)?.trim().to_string();
            let v = [
                number(b.attribute("minx"))?,
                number(b.attribute("miny"))?,
                number(b.attribute("maxx"))?,
                number(b.attribute("maxy"))?,
            ];
            Some((code, v))
        })
        .collect();
    let geographic = if v13 {
        kid(node, "EX_GeographicBoundingBox").and_then(|g| {
            let v = |n: &'static str| number(text(kid(g, n)).as_deref());
            let b = GeographicBounds {
                west: v("westBoundLongitude")?,
                south: v("southBoundLatitude")?,
                east: v("eastBoundLongitude")?,
                north: v("northBoundLatitude")?,
            };
            b.is_valid().then_some(b)
        })
    } else {
        kid(node, "LatLonBoundingBox").and_then(|g| {
            let b = GeographicBounds {
                west: number(g.attribute("minx"))?,
                south: number(g.attribute("miny"))?,
                east: number(g.attribute("maxx"))?,
                north: number(g.attribute("maxy"))?,
            };
            b.is_valid().then_some(b)
        })
    };
    let dimensions = wms_dimensions(node, v13);
    let attribution = kid(node, "Attribution").map(|a| ImageryAttribution {
        title: text(kid(a, "Title")),
        url: href(kid(a, "OnlineResource"))
            .as_deref()
            .and_then(licence_href),
        logo_url: kid(a, "LogoURL")
            .and_then(|l| href(kid(l, "OnlineResource")))
            .as_deref()
            .and_then(licence_href),
    });
    let scale = |v13_name: &'static str| {
        if v13 {
            number(text(kid(node, v13_name)).as_deref())
        } else {
            None
        }
    };
    let layer = WmsLayer {
        name: text(kid(node, "Name")),
        title: text(kid(node, "Title")),
        abstract_: text(kid(node, "Abstract")),
        keywords: kid(node, "KeywordList")
            .map(|k| kids(k, "Keyword").filter_map(|n| text(Some(n))).collect())
            .unwrap_or_default(),
        crs,
        bboxes: {
            let mut merged: Vec<(String, [f64; 4])> = parent
                .bboxes
                .iter()
                .filter(|(c, _)| !bboxes.iter().any(|(k, _)| k == c))
                .cloned()
                .collect();
            merged.extend(bboxes);
            merged
        },
        geographic: geographic.or(parent.geographic),
        styles,
        dimensions: {
            let mut merged: Vec<ImageryDimension> = parent
                .dimensions
                .iter()
                .filter(|d| !dimensions.iter().any(|k| k.name == d.name))
                .cloned()
                .collect();
            merged.extend(dimensions);
            merged
        },
        attribution: attribution.or_else(|| parent.attribution.clone()),
        opaque: node
            .attribute("opaque")
            .map(|o| o == "1" || o.eq_ignore_ascii_case("true"))
            .unwrap_or(parent.opaque),
        min_scale: scale("MinScaleDenominator").or(parent.min_scale),
        max_scale: scale("MaxScaleDenominator").or(parent.max_scale),
    };
    out.push(layer.clone());
    for child in kids(node, "Layer") {
        wms_layer(child, &layer, v13, out, depth + 1);
    }
}

fn flag(value: Option<&str>) -> bool {
    value.is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

/// A layer's dimensions: 1.3.0 `Dimension` with its extent as text; 1.1.1
/// `Dimension` (units) plus `Extent` (default and values) by name.
fn wms_dimensions(node: Node<'_, '_>, v13: bool) -> Vec<ImageryDimension> {
    let mut out: Vec<ImageryDimension> = Vec::new();
    for d in kids(node, "Dimension") {
        let Some(name) = d.attribute("name") else {
            continue;
        };
        out.push(ImageryDimension {
            name: name.trim().to_lowercase(),
            units: d
                .attribute("units")
                .map(str::to_owned)
                .filter(|u| !u.is_empty()),
            default: if v13 {
                d.attribute("default").map(str::to_owned)
            } else {
                None
            },
            extent: if v13 {
                text(Some(d)).unwrap_or_default()
            } else {
                String::new()
            },
            multiple_values: flag(d.attribute("multipleValues")),
            nearest_value: flag(d.attribute("nearestValue")),
            current: flag(d.attribute("current")),
        });
    }
    if !v13 {
        for e in kids(node, "Extent") {
            let Some(name) = e.attribute("name") else {
                continue;
            };
            let name = name.trim().to_lowercase();
            let entry = match out.iter_mut().find(|d| d.name == name) {
                Some(d) => d,
                None => {
                    out.push(ImageryDimension {
                        name: name.clone(),
                        units: None,
                        default: None,
                        extent: String::new(),
                        multiple_values: false,
                        nearest_value: false,
                        current: false,
                    });
                    out.last_mut().expect("just pushed")
                }
            };
            entry.default = e.attribute("default").map(str::to_owned);
            entry.extent = text(Some(e)).unwrap_or_default();
            entry.multiple_values |= flag(e.attribute("multipleValues"));
            entry.nearest_value |= flag(e.attribute("nearestValue"));
            entry.current |= flag(e.attribute("current"));
        }
    }
    out
}

/// A WMTS 1.0.0 capabilities document.
pub(crate) fn parse_wmts_capabilities(bytes: &[u8]) -> Result<WmtsCapabilities, String> {
    let doc = document(bytes)?;
    let root = doc.root_element();
    if root.tag_name().name() != "Capabilities" {
        return Err(format!(
            "the answer to GetCapabilities is a {}, not a WMTS Capabilities document",
            root.tag_name().name()
        ));
    }
    let version = root.attribute("version").unwrap_or("1.0.0");
    if version != "1.0.0" {
        return Err(format!(
            "WMTS {version} is not supported; this build reads WMTS 1.0.0"
        ));
    }
    let ident = kid(root, "ServiceIdentification");
    let get_tile_url = kid(root, "OperationsMetadata").and_then(|o| {
        kids(o, "Operation")
            .find(|op| op.attribute("name") == Some("GetTile"))?
            .descendants()
            .filter(|n| n.is_element() && n.tag_name().name() == "Get")
            .find(|g| {
                // A Get without an encoding constraint, or one allowing KVP.
                let values: Vec<String> = g
                    .descendants()
                    .filter(|n| n.is_element() && n.tag_name().name() == "Value")
                    .filter_map(|v| text(Some(v)))
                    .collect();
                values.is_empty() || values.iter().any(|v| v.eq_ignore_ascii_case("KVP"))
            })
            .and_then(|g| href(Some(g)))
    });
    let contents = kid(root, "Contents").ok_or("the capabilities have no Contents")?;
    let mut layers = Vec::new();
    for l in kids(contents, "Layer") {
        let Some(identifier) = text(kid(l, "Identifier")) else {
            continue;
        };
        let geographic = kid(l, "WGS84BoundingBox").and_then(|b| {
            let corner = |name: &'static str| -> Option<(f64, f64)> {
                let t = text(kid(b, name))?;
                let mut it = t.split_whitespace().map(|v| v.parse::<f64>());
                Some((it.next()?.ok()?, it.next()?.ok()?))
            };
            let ((w, s), (e, n)) = (corner("LowerCorner")?, corner("UpperCorner")?);
            let g = GeographicBounds {
                west: w,
                south: s,
                east: e,
                north: n,
            };
            g.is_valid().then_some(g)
        });
        let styles = kids(l, "Style")
            .filter_map(|s| {
                Some(ImageryStyle {
                    name: text(kid(s, "Identifier"))?,
                    title: text(kid(s, "Title")),
                    legend_url: kid(s, "LegendURL")
                        .and_then(|u| u.attribute("href"))
                        .and_then(licence_href),
                    is_default: flag(s.attribute("isDefault")),
                })
            })
            .collect();
        let dimensions = kids(l, "Dimension")
            .filter_map(|d| {
                let values: Vec<String> = kids(d, "Value").filter_map(|v| text(Some(v))).collect();
                Some(ImageryDimension {
                    name: text(kid(d, "Identifier"))?.to_lowercase(),
                    units: text(kid(d, "UOM")),
                    default: text(kid(d, "Default")),
                    extent: values.join(","),
                    multiple_values: false,
                    nearest_value: false,
                    current: text(kid(d, "Current"))
                        .is_some_and(|c| c.eq_ignore_ascii_case("true")),
                })
            })
            .collect();
        let links = kids(l, "TileMatrixSetLink")
            .filter_map(|link| {
                let set = text(kid(link, "TileMatrixSet"))?;
                let limits = kid(link, "TileMatrixSetLimits")
                    .map(|ls| {
                        kids(ls, "TileMatrixLimits")
                            .filter_map(|m| {
                                let n = |name: &'static str| {
                                    text(kid(m, name)).and_then(|t| t.parse::<u32>().ok())
                                };
                                Some(TileMatrixLimits {
                                    tile_matrix: text(kid(m, "TileMatrix"))?,
                                    min_row: n("MinTileRow")?,
                                    max_row: n("MaxTileRow")?,
                                    min_col: n("MinTileCol")?,
                                    max_col: n("MaxTileCol")?,
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                Some((set, limits))
            })
            .collect();
        let templates = kids(l, "ResourceURL")
            .filter(|r| r.attribute("resourceType") == Some("tile"))
            .filter_map(|r| {
                Some((
                    r.attribute("format")?.to_string(),
                    r.attribute("template")?.trim().to_string(),
                ))
            })
            .collect();
        layers.push(WmtsLayer {
            identifier,
            title: text(kid(l, "Title")),
            abstract_: text(kid(l, "Abstract")),
            keywords: kid(l, "Keywords")
                .map(|k| kids(k, "Keyword").filter_map(|n| text(Some(n))).collect())
                .unwrap_or_default(),
            geographic,
            styles,
            formats: kids(l, "Format").filter_map(|f| text(Some(f))).collect(),
            dimensions,
            links,
            templates,
        });
    }
    let sets = kids(contents, "TileMatrixSet")
        .filter_map(|s| {
            let matrices = kids(s, "TileMatrix")
                .filter_map(|m| {
                    let u =
                        |name: &'static str| text(kid(m, name)).and_then(|t| t.parse::<u32>().ok());
                    let corner = text(kid(m, "TopLeftCorner"))?;
                    let mut it = corner.split_whitespace().map(|v| v.parse::<f64>());
                    let corner = [it.next()?.ok()?, it.next()?.ok()?];
                    Some((
                        text(kid(m, "Identifier"))?,
                        number(text(kid(m, "ScaleDenominator")).as_deref())?,
                        corner,
                        u("TileWidth")?,
                        u("TileHeight")?,
                        u("MatrixWidth")?,
                        u("MatrixHeight")?,
                    ))
                })
                .collect();
            Some(WmtsSet {
                identifier: text(kid(s, "Identifier"))?,
                supported_crs: text(kid(s, "SupportedCRS"))?,
                well_known_scale_set: text(kid(s, "WellKnownScaleSet")),
                matrices,
            })
        })
        .collect();
    Ok(WmtsCapabilities {
        title: text(ident.and_then(|i| kid(i, "Title"))),
        access_constraints: text(ident.and_then(|i| kid(i, "AccessConstraints"))),
        fees: text(ident.and_then(|i| kid(i, "Fees"))),
        fee_notice: fee_notice(root),
        get_tile_url,
        layers,
        sets,
    })
}

/// A CRS as this build reads it, with its bounding box (x/y), or why not.
pub(crate) fn imagery_crs(identifier: &str, bbox: Option<[f64; 4]>) -> Result<ImageryCrs, String> {
    let c = carto_data::ogc_crs(identifier).map_err(|e| e.to_string())?;
    Ok(ImageryCrs {
        identifier: identifier.trim().to_string(),
        code: c.code,
        axis_order: match c.axis_order {
            carto_data::OgcAxisOrder::EastNorth => ImageryAxisOrder::EastNorth,
            carto_data::OgcAxisOrder::NorthEast => ImageryAxisOrder::NorthEast,
        },
        unit: c.unit,
        metres_per_unit: c.metres_per_unit,
        bbox,
    })
}

/// `[a, b]` in `order` as `[x, y]`.
fn xy(order: ImageryAxisOrder, a: f64, b: f64) -> [f64; 2] {
    match order {
        ImageryAxisOrder::EastNorth => [a, b],
        ImageryAxisOrder::NorthEast => [b, a],
    }
}

/// `url` (an OnlineResource, a template, a GetTile href) on the service's
/// own authority. Templates can include non-secret query dimensions; http on the same host is upgraded to
/// https (unless the service itself is plain http to this Mac). `None`
/// when it names another authority.
pub(crate) fn same_authority(service: &str, url: &str) -> Option<String> {
    let service_scheme = service.split_once("://")?.0;
    let (scheme, rest) = url.trim().split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?.to_ascii_lowercase();
    if authority.contains('@') || authority != authority_of(service) {
        return None;
    }
    let path_and_more = &rest[authority.len()..];
    if !public_path(path_and_more) || path_and_more.contains('#') {
        return None;
    }
    // ResourceURL templates are retained for later requests. Only public
    // protocol fields may survive in a query, including percent-encoded keys.
    if let Some((_, query)) = path_and_more.split_once('?')
        && url::form_urlencoded::parse(query.as_bytes()).any(|(name, value)| {
            !matches!(
                name.to_ascii_lowercase().as_str(),
                "service"
                    | "version"
                    | "request"
                    | "layer"
                    | "style"
                    | "format"
                    | "tilematrixset"
                    | "tilematrix"
                    | "tilerow"
                    | "tilecol"
                    | "time"
                    | "elevation"
            ) || value.contains(['?', '#', '&', '=', ';'])
        })
    {
        return None;
    }
    let scheme = match (scheme.to_ascii_lowercase().as_str(), service_scheme) {
        ("https", _) => "https",
        ("http", "http") => "http",
        ("http", _) => "https",
        _ => return None,
    };
    Some(format!("{scheme}://{authority}{path_and_more}"))
}

/// One imagery layer, ready to become a descriptor.
struct LayerFacts {
    name: String,
    title: Option<String>,
    summary: Option<String>,
    keywords: Vec<String>,
    geographic: Option<GeographicBounds>,
    layer: OgcImageryLayer,
    default_format: String,
    default_crs: ImageryCrs,
}

struct ServiceFacts<'a> {
    kind: ServiceKind,
    url: &'a str,
    version: &'a str,
    title: Option<&'a str>,
    retrieved_on: &'a str,
    capabilities: &'a ResolvedAsset,
}

fn licence_text(access: Option<&str>, fees: Option<&str>) -> Option<String> {
    let none = |t: &str| {
        ["none", "no", "unknown", "n/a"].contains(&t.trim().to_ascii_lowercase().as_str())
    };
    let terms: Vec<String> = [("AccessConstraints", access), ("Fees", fees)]
        .into_iter()
        .filter_map(|(k, v)| v.filter(|v| !none(v)).map(|v| format!("{k}: {}", v.trim())))
        .collect();
    (!terms.is_empty()).then(|| terms.join("; "))
}

fn imagery_descriptor(service: &ServiceFacts<'_>, f: LayerFacts) -> DatasetDescriptor {
    let product = service_product_id(service.url, &f.name);
    let provider_id = service.kind.provider_id();
    let host = authority_of(service.url);
    let caps = service.capabilities;
    let digest = caps.sha256.as_deref().unwrap_or_default();
    let terms = licence_text(
        f.layer.access_constraints.as_deref(),
        f.layer.fees.as_deref(),
    );
    let (status, note) = match &terms {
        Some(text) => (LicenceStatus::Varies, Some(text.clone())),
        None => (
            LicenceStatus::Check,
            Some(
                "the service's terms of use were not reviewed; enter the licence you checked"
                    .into(),
            ),
        ),
    };
    let attribution = f.layer.attribution.as_ref().and_then(|a| a.title.clone());
    let detail = match (f.layer.min_scale_denominator, f.layer.max_scale_denominator) {
        (None, None) => None,
        (lo, hi) => Some(format!(
            "drawn by the service between scales 1:{} and 1:{}",
            lo.map_or("any".into(), |v| format!("{v}")),
            hi.map_or("any".into(), |v| format!("{v}"))
        )),
    };
    let mut keywords = vec![
        service.kind.title().to_lowercase(),
        "service".into(),
        "imagery".into(),
        f.name.clone(),
    ];
    keywords.extend(f.keywords.iter().cloned());
    keywords.dedup();
    DatasetDescriptor {
        natural_earth: None,
        boundary: None,
        id: format!("{provider_id}.{product}"),
        provider_id: provider_id.into(),
        provider_name: match service.title {
            Some(title) => format!("{title} ({host})"),
            None => host.clone(),
        },
        product,
        title: f.title.unwrap_or_else(|| f.name.clone()),
        summary: f.summary.unwrap_or_else(|| {
            format!(
                "{} {} layer {} of {}",
                service.kind.title(),
                service.version,
                f.name,
                service.url
            )
        }),
        geometry: Geometry::Raster { bands: 4 },
        coverage: match f.geographic {
            Some(b) => Coverage::Bounds(b),
            None => Coverage::Described("the service does not state the layer's extent".into()),
        },
        release: Release {
            id: format!("capabilities-{}", &digest[..digest.len().min(16)]),
            date: Some(service.retrieved_on.into()),
            pinned: false,
            verified_on: Some(service.retrieved_on.into()),
            note: Some(format!(
                "a live service has no release: the capabilities read on {} (ETag {}, \
                 Last-Modified {})",
                service.retrieved_on,
                caps.etag.as_deref().unwrap_or("none"),
                caps.last_modified.as_deref().unwrap_or("none"),
            )),
        },
        licence: Licence {
            publication: None,
            status,
            name: None,
            url: None,
            attribution,
            checked_on: None,
            restrictions: Vec::new(),
            note,
        },
        attribution_required: f.layer.attribution.is_some(),
        columns: Vec::new(),
        sample_rows: Vec::new(),
        elevation: None,
        detail,
        source_location: service.url.into(),
        network: NetworkDisclosure {
            destination_host: host,
            sends: format!(
                "HTTPS GET {} requests with the area's bounding box in the service CRS",
                if service.kind == ServiceKind::Wmts {
                    "GetTile"
                } else {
                    "GetMap"
                }
            ),
            can_reveal_area: true,
        },
        credential: CredentialNeed::None,
        feature_key: None,
        keywords,
        estimate_basis: "the plan's resolution and the area give the image size and the \
                         request count; the service's compression sets the bytes"
            .into(),
        pinned_assets: Vec::new(),
        feature_count: None,
        xyz: None,
        parts: None,
        part_index: Vec::new(),
        service: Some(ServiceEndpoint {
            arcgis: None,
            kind: service.kind,
            service_url: service.url.into(),
            version: service.version.into(),
            collection: f.name,
            output_format: f.default_format,
            srs_name: Some(f.default_crs.code.clone()),
            bbox_crs: f.default_crs.code.clone(),
            bbox_axis_order: match f.default_crs.axis_order {
                ImageryAxisOrder::EastNorth => ServiceAxisOrder::LonLat,
                ImageryAxisOrder::NorthEast => ServiceAxisOrder::LatLon,
            },
            paging: false,
            page_size: 0,
            conformance: Vec::new(),
            number_matched: None,
            capabilities: caps.clone(),
            ogc_imagery: Some(f.layer),
            stac: None,
        }),
        unavailable: None,
    }
}

/// The `VERSION` a pasted WMS GetCapabilities URL asks for, when it is one
/// this build reads.
pub(crate) fn imagery_version_hint(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url.trim()).ok()?;
    parsed
        .query_pairs()
        .find(|(k, _)| k.eq_ignore_ascii_case("version"))
        .map(|(_, v)| v.trim().to_string())
        .filter(|v| v == "1.1.1" || v == "1.3.0")
}

/// Whether the URL pasted names a WMS or WMTS (#348): a query
/// `SERVICE=WMS|WMTS`, or a path ending in `/WMTSCapabilities.xml`.
pub(crate) fn imagery_kind_hint(url: &str) -> Option<ServiceKind> {
    let parsed = url::Url::parse(url.trim()).ok()?;
    for (k, v) in parsed.query_pairs() {
        if k.eq_ignore_ascii_case("service") {
            if v.eq_ignore_ascii_case("wms") {
                return Some(ServiceKind::Wms);
            }
            if v.eq_ignore_ascii_case("wmts") {
                return Some(ServiceKind::Wmts);
            }
        }
    }
    parsed
        .path()
        .to_ascii_lowercase()
        .ends_with("/wmtscapabilities.xml")
        .then_some(ServiceKind::Wmts)
}

/// The GetCapabilities request of a WMS or WMTS at `canonical`.
pub(crate) fn imagery_capabilities_url(
    canonical: &str,
    kind: ServiceKind,
    version: Option<&str>,
) -> String {
    match kind {
        ServiceKind::Wmts if canonical.to_ascii_lowercase().ends_with(".xml") => {
            canonical.to_string()
        }
        ServiceKind::Wmts => {
            format!("{canonical}?SERVICE=WMTS&REQUEST=GetCapabilities&VERSION=1.0.0")
        }
        _ => match version {
            Some(v) => format!("{canonical}?SERVICE=WMS&REQUEST=GetCapabilities&VERSION={v}"),
            None => format!("{canonical}?SERVICE=WMS&REQUEST=GetCapabilities"),
        },
    }
}

/// Describe a WMS or WMTS at `canonical`: one raster descriptor per named
/// layer (at most [`MAX_IMAGERY_LAYERS`]). See the module documentation.
pub(crate) fn describe_imagery(
    canonical: &str,
    kind: ServiceKind,
    version: Option<&str>,
    only: Option<&str>,
    today: &str,
    fetch: &mut Fetch<'_>,
    index: Option<&mut crate::catalog_service::intake::Index>,
) -> Result<ServiceDescription, ServiceFault> {
    let url = imagery_capabilities_url(canonical, kind, version);
    let response = fetch(&url, CAPABILITIES_LIMIT)?;
    check_response(&url, &response)?;
    let capabilities = document_asset(&url, &response);
    let malformed = |what: String| ServiceFault::Malformed {
        location: canonical.into(),
        what,
    };
    let unsupported_version = |e: String| {
        if e.starts_with("WMS ") || e.starts_with("WMTS ") {
            ServiceFault::Unsupported(e)
        } else {
            malformed(e)
        }
    };
    let mut indexed = false;
    let mut description = match kind {
        ServiceKind::Wmts => {
            let mut caps = parse_wmts_capabilities(&response.bytes).map_err(unsupported_version)?;
            // Add Source is a bounded index, not permission to expand the
            // CRS/matrix trees of hundreds of layers into descriptors.
            if let Some(index) = index
                && only.is_none()
                && caps.layers.len() > 64
            {
                for layer in caps.layers.drain(..) {
                    indexed = true;
                    index.list(layer.identifier, layer.title);
                }
            }
            describe_wmts(canonical, only, today, &capabilities, caps)
        }
        _ => {
            let mut caps = parse_wms_capabilities(&response.bytes).map_err(unsupported_version)?;
            if let Some(index) = index
                && only.is_none()
                && caps.layers.iter().filter(|l| l.name.is_some()).count() > 64
            {
                for layer in caps.layers.drain(..) {
                    if let Some(name) = layer.name {
                        indexed = true;
                        index.list(name, layer.title);
                    }
                }
            }
            describe_wms(canonical, only, today, &capabilities, caps)
        }
    };
    if indexed {
        // The capabilities had layers, but descriptor expansion was deferred.
        description.unsupported.clear();
    }
    Ok(description)
}

fn split_crs(
    advertised: &[String],
    bboxes: &[(String, [f64; 4])],
    v13: bool,
) -> (Vec<ImageryCrs>, Vec<String>) {
    let mut supported = Vec::new();
    let mut unsupported = Vec::new();
    for identifier in advertised {
        match imagery_crs(identifier, None) {
            Ok(mut c) => {
                // 1.1.1 boxes are always x,y; 1.3.0 boxes follow the CRS.
                c.bbox = bboxes
                    .iter()
                    .find(|(id, _)| id == identifier)
                    .map(|(_, v)| {
                        if v13 && c.axis_order == ImageryAxisOrder::NorthEast {
                            [v[1], v[0], v[3], v[2]]
                        } else {
                            *v
                        }
                    });
                if !supported.iter().any(|s: &ImageryCrs| s.code == c.code) {
                    supported.push(c);
                }
            }
            Err(_) => unsupported.push(identifier.clone()),
        }
    }
    (supported, unsupported)
}

fn describe_wms(
    base: &str,
    only: Option<&str>,
    today: &str,
    capabilities: &ResolvedAsset,
    caps: WmsCapabilities,
) -> ServiceDescription {
    let v13 = caps.version == "1.3.0";
    let facts = ServiceFacts {
        kind: ServiceKind::Wms,
        url: base,
        version: &caps.version,
        title: caps.title.as_deref(),
        retrieved_on: today,
        capabilities,
    };
    let formats: Vec<String> = caps
        .formats
        .iter()
        .filter(|f| supported_format(f))
        .cloned()
        .collect();
    let get_map = caps
        .get_map_url
        .as_deref()
        .map(|u| (u, same_authority(base, u)));
    let mut datasets = Vec::new();
    let mut unsupported = Vec::new();
    let named = caps
        .layers
        .iter()
        .filter_map(|l| l.name.clone().map(|n| (n, l)))
        .filter(|(n, _)| only.is_none_or(|o| o == n));
    for (i, (name, layer)) in named.enumerate() {
        let skip = |reason: String| UnsupportedCollection {
            name: name.clone(),
            reason,
        };
        if let Some(notice) = caps.fee_notice {
            unsupported.push(skip(notice.into()));
            continue;
        }
        if i >= MAX_IMAGERY_LAYERS {
            unsupported.push(skip(format!(
                "not described: this build describes the first {MAX_IMAGERY_LAYERS} named \
                 layers of a service"
            )));
            continue;
        }
        let get_map_url = match &get_map {
            None => None,
            Some((_, Some(same))) => Some(without_query(same)),
            Some((given, None)) => {
                unsupported.push(skip(format!(
                    "its GetMap address {} is on another host than {}; it is not followed",
                    licence_href(given).unwrap_or_else(|| "withheld".into()),
                    authority_of(base)
                )));
                continue;
            }
        };
        if formats.is_empty() {
            unsupported.push(skip(format!(
                "the service offers no PNG or JPEG GetMap format (it lists: {})",
                caps.formats.join(", ")
            )));
            continue;
        }
        let (crs, unsupported_crs) = split_crs(&layer.crs, &layer.bboxes, v13);
        let Some(default_crs) = preferred_crs(&crs).cloned() else {
            unsupported.push(skip(format!(
                "none of its CRSs is supported ({}): AUTO:…, compound or unknown CRS is not \
                 supported",
                layer.crs.join(", ")
            )));
            continue;
        };
        let mut styles = layer.styles.clone();
        if let Some(first) = styles.first_mut() {
            first.is_default = true;
        }
        let default_format = formats
            .iter()
            .find(|f| format_family(f) == "image/png")
            .unwrap_or(&formats[0])
            .clone();
        datasets.push(imagery_descriptor(
            &facts,
            LayerFacts {
                name: name.clone(),
                title: layer.title.clone(),
                summary: layer.abstract_.clone(),
                keywords: layer.keywords.clone(),
                geographic: layer.geographic,
                default_format,
                default_crs,
                layer: OgcImageryLayer {
                    layer: name.clone(),
                    crs,
                    unsupported_crs,
                    formats: formats.clone(),
                    styles,
                    dimensions: layer.dimensions.clone(),
                    max_width: caps.max_width,
                    max_height: caps.max_height,
                    opaque: layer.opaque,
                    min_scale_denominator: layer.min_scale,
                    max_scale_denominator: layer.max_scale,
                    attribution: layer.attribution.clone(),
                    access_constraints: caps.access_constraints.clone(),
                    fees: caps.fees.clone(),
                    get_map_url: get_map_url.or_else(|| Some(base.to_string())),
                    tile_matrix_sets: Vec::new(),
                    resource_urls: Vec::new(),
                    get_tile_url: None,
                },
            },
        ));
    }
    let named_count = caps.layers.iter().filter(|l| l.name.is_some()).count();
    if named_count == 0 {
        unsupported.push(UnsupportedCollection {
            name: base.into(),
            reason:
                "the capabilities list no layer with a Name; only named layers can be requested"
                    .into(),
        });
    }
    ServiceDescription {
        service_url: base.into(),
        kind: ServiceKind::Wms,
        version: caps.version.clone(),
        title: caps.title.clone(),
        retrieved_on: today.into(),
        licence_text: caps
            .fee_notice
            .map(str::to_owned)
            .or_else(|| licence_text(caps.access_constraints.as_deref(), caps.fees.as_deref())),
        output_formats: formats,
        datasets,
        unsupported,
    }
}

/// CRS:84 or EPSG:4326 first, else the first: what a descriptor names as
/// its default (the plan prefers the map's CRS).
fn preferred_crs(crs: &[ImageryCrs]) -> Option<&ImageryCrs> {
    crs.iter()
        .find(|c| c.code == "OGC:CRS84")
        .or_else(|| crs.iter().find(|c| c.code == "EPSG:4326"))
        .or_else(|| crs.first())
}

fn describe_wmts(
    base: &str,
    only: Option<&str>,
    today: &str,
    capabilities: &ResolvedAsset,
    caps: WmtsCapabilities,
) -> ServiceDescription {
    let facts = ServiceFacts {
        kind: ServiceKind::Wmts,
        url: base,
        version: "1.0.0",
        title: caps.title.as_deref(),
        retrieved_on: today,
        capabilities,
    };
    let kvp = caps
        .get_tile_url
        .as_deref()
        .map(|u| (u, same_authority(base, u)));
    let mut datasets = Vec::new();
    let mut unsupported = Vec::new();
    let mut all_formats: Vec<String> = Vec::new();
    for (i, layer) in caps
        .layers
        .iter()
        .filter(|l| only.is_none_or(|o| o == l.identifier))
        .enumerate()
    {
        let skip = |reason: String| UnsupportedCollection {
            name: layer.identifier.clone(),
            reason,
        };
        if let Some(notice) = caps.fee_notice {
            unsupported.push(skip(notice.into()));
            continue;
        }
        if i >= MAX_IMAGERY_LAYERS {
            unsupported.push(skip(format!(
                "not described: this build describes the first {MAX_IMAGERY_LAYERS} layers of \
                 a service"
            )));
            continue;
        }
        let formats: Vec<String> = layer
            .formats
            .iter()
            .filter(|f| supported_format(f))
            .cloned()
            .collect();
        if formats.is_empty() {
            unsupported.push(skip(format!(
                "it offers no PNG or JPEG tiles (it lists: {})",
                layer.formats.join(", ")
            )));
            continue;
        }
        let mut templates = Vec::new();
        let mut foreign = None;
        for (format, template) in &layer.templates {
            match same_authority(base, template) {
                Some(template) if supported_format(format) => templates.push(ImageryResourceUrl {
                    format: format.trim().to_string(),
                    template,
                }),
                Some(_) => {}
                None => foreign = Some(template.clone()),
            }
        }
        let get_tile_url = match &kvp {
            Some((_, Some(same))) => Some(without_query(same)),
            Some((given, None)) => {
                foreign.get_or_insert_with(|| given.to_string());
                None
            }
            None => None,
        };
        if let Some(other) = foreign {
            unsupported.push(skip(format!(
                "its tile address {} is on another host than {} or contains private parameters; it is not followed",
                licence_href(&other).unwrap_or_else(|| "withheld".into()),
                authority_of(base)
            )));
            continue;
        }
        // The default: PNG where a tile address serves it, else a format
        // one does (a ResourceURL in it, or the KVP GetTile for any).
        let addressable = |f: &String| {
            get_tile_url.is_some()
                || templates
                    .iter()
                    .any(|r: &ImageryResourceUrl| r.format.eq_ignore_ascii_case(f))
        };
        let default_format = formats
            .iter()
            .filter(|f| addressable(f))
            .find(|f| format_family(f) == "image/png")
            .or_else(|| formats.iter().find(|f| addressable(f)))
            .unwrap_or(&formats[0])
            .clone();
        if templates.is_empty() && get_tile_url.is_none() {
            unsupported.push(skip(
                "it has neither a tile ResourceURL nor a KVP GetTile".into(),
            ));
            continue;
        }
        let mut sets = Vec::new();
        let mut refused = Vec::new();
        for (set_id, limits) in &layer.links {
            let Some(set) = caps.sets.iter().find(|s| &s.identifier == set_id) else {
                refused.push(format!("{set_id} (not listed)"));
                continue;
            };
            let crs = match imagery_crs(&set.supported_crs, None) {
                Ok(c) => c,
                Err(_) => {
                    refused.push(set.supported_crs.clone());
                    continue;
                }
            };
            if set.matrices.is_empty() {
                refused.push(format!("{set_id} (no matrices)"));
                continue;
            }
            // TopLeftCorner is in SupportedCRS axis order: EPSG:4326's is
            // "lat lon" (90 -180), CRS84's "lon lat" (-180 90). Here it
            // becomes x (east), y (north).
            let matrices = set
                .matrices
                .iter()
                .map(|(id, scale, corner, tw, th, mw, mh)| TileMatrix {
                    identifier: id.clone(),
                    scale_denominator: *scale,
                    cell_size: scale * STANDARD_PIXEL_M / crs.metres_per_unit,
                    top_left: xy(crs.axis_order, corner[0], corner[1]),
                    tile_width: *tw,
                    tile_height: *th,
                    matrix_width: *mw,
                    matrix_height: *mh,
                })
                .collect();
            sets.push(TileMatrixSetFacts {
                identifier: set_id.clone(),
                crs,
                well_known_scale_set: set.well_known_scale_set.clone(),
                matrices,
                limits: limits.clone(),
            });
        }
        let Some(first) = sets.first() else {
            unsupported.push(skip(format!(
                "none of its tile matrix sets is supported ({}): AUTO:…, compound or unknown \
                 CRS is not supported",
                refused.join(", ")
            )));
            continue;
        };
        let default_crs = first.crs.clone();
        let mut crs: Vec<ImageryCrs> = Vec::new();
        for s in &sets {
            if !crs.iter().any(|c| c.code == s.crs.code) {
                crs.push(s.crs.clone());
            }
        }
        let mut styles = layer.styles.clone();
        if !styles.iter().any(|s| s.is_default)
            && let Some(first) = styles.first_mut()
        {
            first.is_default = true;
        }
        for f in &formats {
            if !all_formats.contains(f) {
                all_formats.push(f.clone());
            }
        }
        datasets.push(imagery_descriptor(
            &facts,
            LayerFacts {
                name: layer.identifier.clone(),
                title: layer.title.clone(),
                summary: layer.abstract_.clone(),
                keywords: layer.keywords.clone(),
                geographic: layer.geographic,
                default_format,
                default_crs,
                layer: OgcImageryLayer {
                    layer: layer.identifier.clone(),
                    crs,
                    unsupported_crs: refused,
                    formats,
                    styles,
                    dimensions: layer.dimensions.clone(),
                    max_width: None,
                    max_height: None,
                    opaque: false,
                    min_scale_denominator: None,
                    max_scale_denominator: None,
                    attribution: None,
                    access_constraints: caps.access_constraints.clone(),
                    fees: caps.fees.clone(),
                    get_map_url: None,
                    tile_matrix_sets: sets,
                    resource_urls: templates,
                    get_tile_url,
                },
            },
        ));
    }
    ServiceDescription {
        service_url: base.into(),
        kind: ServiceKind::Wmts,
        version: "1.0.0".into(),
        title: caps.title.clone(),
        retrieved_on: today.into(),
        licence_text: caps
            .fee_notice
            .map(str::to_owned)
            .or_else(|| licence_text(caps.access_constraints.as_deref(), caps.fees.as_deref())),
        output_formats: all_formats,
        datasets,
        unsupported,
    }
}

// ---------------------------------------------------------------------------
// Plan refinement

fn field_problem(field: &str, message: impl Into<String>) -> SessionError {
    invalid(&format!("/ogc_imagery/{field}"), "unsupported", message)
}

/// Whether `value` is allowed by a dimension's extent: a value of a list,
/// or inside an ISO 8601 interval `start/end[/period]` (compared as text,
/// which orders ISO dates and times of one form) or a numeric one.
pub(crate) fn dimension_allows(dimension: &ImageryDimension, value: &str) -> bool {
    let value = value.trim();
    if dimension.extent.trim().is_empty() {
        return true;
    }
    if dimension.current && value.eq_ignore_ascii_case("current") {
        return true;
    }
    dimension.extent.split(',').map(str::trim).any(|item| {
        let parts: Vec<&str> = item.split('/').collect();
        match parts.as_slice() {
            [one] => *one == value,
            [start, end] | [start, end, _] => {
                match (
                    start.parse::<f64>(),
                    end.parse::<f64>(),
                    value.parse::<f64>(),
                ) {
                    (Ok(a), Ok(b), Ok(v)) => a <= v && v <= b,
                    _ => {
                        let end = if end.eq_ignore_ascii_case("present")
                            || end.eq_ignore_ascii_case("now")
                        {
                            "9999"
                        } else {
                            end
                        };
                        *start <= value && value <= end
                    }
                }
            }
            _ => false,
        }
    })
}

/// The resolved dimension value: the request's (checked), else the
/// dimension's default; `None` when the layer has no such dimension.
fn dimension_value(
    layer: &OgcImageryLayer,
    name: &str,
    asked: Option<&str>,
) -> Result<Option<String>, SessionError> {
    let dimension = layer.dimensions.iter().find(|d| d.name == name);
    match (dimension, asked.map(str::trim).filter(|v| !v.is_empty())) {
        (None, None) => Ok(None),
        (None, Some(_)) => Err(field_problem(
            name,
            format!("{} has no {name} dimension", layer.layer),
        )),
        (Some(d), Some(v)) if dimension_allows(d, v) => Ok(Some(v.to_string())),
        (Some(d), Some(v)) => Err(field_problem(
            name,
            format!("{v} is not in the layer's {name} extent ({})", d.extent),
        )),
        (Some(d), None) => Ok(d.default.clone().or_else(|| {
            d.extent
                .split(',')
                .map(str::trim)
                .find(|v| !v.is_empty() && !v.contains('/'))
                .map(str::to_owned)
        })),
    }
}

/// The CRS a request names, matched by identifier or by code.
fn find_crs<'a>(crs: &'a [ImageryCrs], asked: &str) -> Option<&'a ImageryCrs> {
    let code = carto_data::ogc_crs(asked).ok().map(|c| c.code);
    crs.iter()
        .find(|c| c.identifier.eq_ignore_ascii_case(asked.trim()) || Some(&c.code) == code.as_ref())
}

/// The frozen area's envelope in `crs`, x/y, unpadded; `None` when it
/// does not map. The rectangle read in the map CRS is used as it is when
/// the service CRS is the map's (so a stored image lines up with the map's
/// own frame); otherwise the lon/lat bounds' edges are sampled (17 points
/// a side) and mapped into the service CRS.
pub(crate) fn area_extent(area: &carto_catalog::Area, crs: &ImageryCrs) -> Option<[f64; 4]> {
    let definition = if crs.code == "OGC:CRS84" {
        "EPSG:4326"
    } else {
        crs.code.as_str()
    };
    let same = |a: &str| {
        a == definition
            || carto_data::ogc_crs(a).is_ok_and(|c| {
                c.code == crs.code || (c.code == "EPSG:4326" && crs.code == "OGC:CRS84")
            })
    };
    let e = if same(&area.source_crs) {
        let s = area.source_extent;
        [s.min_x, s.min_y, s.max_x, s.max_y]
    } else {
        let b = area.bounds;
        let mut points = Vec::with_capacity(64);
        for k in 0..=16 {
            let t = f64::from(k) / 16.0;
            let x = b.west + t * (b.east - b.west);
            let y = b.south + t * (b.north - b.south);
            points.extend([[x, b.south], [x, b.north], [b.west, y], [b.east, y]]);
        }
        let mapped = carto_data::transform_points(&points, carto_catalog::AREA_CRS, definition);
        let mut e = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        for p in mapped {
            let [x, y] = p?;
            e = [e[0].min(x), e[1].min(y), e[2].max(x), e[3].max(y)];
        }
        e
    };
    (e.iter().all(|v| v.is_finite()) && e[0] < e[2] && e[1] < e[3]).then_some(e)
}

/// `n` as a short decimal (for messages and detail strings).
pub(crate) fn short(n: f64) -> String {
    let s = format!("{n:.6}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" {
        "0".into()
    } else {
        s.into()
    }
}

impl Session {
    /// Resolve `request.ogc_imagery` against a WMS/WMTS plan's descriptor
    /// (#348): style, CRS, format, dimensions, resolution, tile matrix set,
    /// storage and the exact image size and request count. Another
    /// provider's plan is returned untouched; `ogc_imagery` on one is
    /// refused. See the module documentation.
    pub(crate) fn refine_imagery_plan(
        &self,
        request: &PlanRequest,
        mut plan: AcquisitionPlan,
    ) -> Result<AcquisitionPlan, SessionError> {
        let descriptor = self.catalog().describe(&plan.dataset_id).cloned();
        let endpoint = descriptor.as_ref().and_then(|d| d.service.as_ref());
        let (Some(descriptor), Some(endpoint), Some(layer)) = (
            descriptor.as_ref(),
            endpoint.filter(|e| e.kind.is_imagery()),
            endpoint.and_then(|e| e.ogc_imagery.as_ref()),
        ) else {
            if request.ogc_imagery.is_some() {
                return Err(invalid(
                    "/ogc_imagery",
                    "unsupported",
                    format!(
                        "{} is not a WMS or WMTS dataset; ogc_imagery applies only to those",
                        plan.dataset_id
                    ),
                ));
            }
            return Ok(plan);
        };
        let asked = request.ogc_imagery.clone().unwrap_or_default();
        let wmts = endpoint.kind == ServiceKind::Wmts;
        // Style: a listed name, "" for the service default.
        let style = match asked.style.as_deref() {
            None => layer
                .styles
                .iter()
                .find(|s| s.is_default)
                .map(|s| s.name.clone())
                .unwrap_or_default(),
            Some("") if !wmts || layer.styles.is_empty() => String::new(),
            Some(s) if layer.styles.iter().any(|x| x.name == s) => s.to_string(),
            Some(s) => {
                return Err(field_problem(
                    "style",
                    format!(
                        "{s} is not a style of {}; it lists {}",
                        layer.layer,
                        layer
                            .styles
                            .iter()
                            .map(|x| x.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                ));
            }
        };
        let format = match asked.format.as_deref() {
            None => endpoint.output_format.clone(),
            Some(f) => layer
                .formats
                .iter()
                .find(|x| x.eq_ignore_ascii_case(f))
                .cloned()
                .ok_or_else(|| {
                    field_problem(
                        "format",
                        format!(
                            "{f} is not offered; the layer lists {}",
                            layer.formats.join(", ")
                        ),
                    )
                })?,
        };
        // A WMTS tile in that format: a ResourceURL serving it, else the
        // KVP GetTile, which takes FORMAT=. Another format's template is
        // never used for it.
        if wmts && layer.tile_template(&format).is_none() && layer.get_tile_url.is_none() {
            return Err(field_problem(
                "format",
                format!(
                    "{} has no tile address in {format}: its ResourceURLs serve {} and it has \
                     no KVP GetTile",
                    layer.layer,
                    layer
                        .resource_urls
                        .iter()
                        .map(|r| r.format.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            ));
        }
        let map_crs = self.crs();
        // CRS and (WMTS) tile matrix set.
        let (crs, set) = if wmts {
            let set = match (asked.tile_matrix_set.as_deref(), asked.crs.as_deref()) {
                (Some(id), _) => layer
                    .tile_matrix_sets
                    .iter()
                    .find(|s| s.identifier == id)
                    .ok_or_else(|| {
                        field_problem(
                            "tile_matrix_set",
                            format!(
                                "{id} is not linked to {}; it lists {}",
                                layer.layer,
                                layer
                                    .tile_matrix_sets
                                    .iter()
                                    .map(|s| s.identifier.as_str())
                                    .collect::<Vec<_>>()
                                    .join(", ")
                            ),
                        )
                    })?,
                (None, Some(c)) => {
                    let wanted = find_crs(&layer.crs, c).ok_or_else(|| {
                        field_problem("crs", format!("{c} is not offered by {}", layer.layer))
                    })?;
                    layer
                        .tile_matrix_sets
                        .iter()
                        .find(|s| s.crs.code == wanted.code)
                        .expect("a set per CRS")
                }
                (None, None) => layer
                    .tile_matrix_sets
                    .iter()
                    .find(|s| s.crs.code == map_crs)
                    .unwrap_or(&layer.tile_matrix_sets[0]),
            };
            if let Some(c) = asked.crs.as_deref()
                && find_crs(std::slice::from_ref(&set.crs), c).is_none()
            {
                return Err(field_problem(
                    "crs",
                    format!("{c} is not the CRS of tile matrix set {}", set.identifier),
                ));
            }
            (set.crs.clone(), Some(set))
        } else {
            if asked.tile_matrix_set.is_some() {
                return Err(field_problem(
                    "tile_matrix_set",
                    "a WMS layer has no tile matrix sets",
                ));
            }
            let crs = match asked.crs.as_deref() {
                Some(c) => find_crs(&layer.crs, c).ok_or_else(|| {
                    field_problem(
                        "crs",
                        format!(
                            "{c} is not offered by {}; it lists {}",
                            layer.layer,
                            layer
                                .crs
                                .iter()
                                .map(|x| x.identifier.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    )
                })?,
                None => layer
                    .crs
                    .iter()
                    .find(|c| c.code == map_crs)
                    .or_else(|| preferred_crs(&layer.crs))
                    .expect("a described layer has a CRS"),
            };
            (crs.clone(), None)
        };
        let time = dimension_value(layer, "time", asked.time.as_deref())?;
        let elevation = dimension_value(layer, "elevation", asked.elevation.as_deref())?;
        let transparent = asked.transparent.unwrap_or(!layer.opaque);
        // Storage, by the terms (bounded preflight, not legal advice).
        let allowed = imagery_storage(descriptor);
        let mut storage = allowed.clone();
        if let Some(mode) = asked.storage.filter(|m| *m != allowed.mode) {
            storage = OgcImageryStorage {
                mode,
                basis: match mode {
                    OgcImageryStorageMode::Live => {
                        format!("a live link was asked for ({})", allowed.basis)
                    }
                    OgcImageryStorageMode::Materialize => allowed.basis.clone(),
                },
            };
        }
        let mut blockers = Vec::new();
        if storage.mode == OgcImageryStorageMode::Materialize
            && allowed.mode == OgcImageryStorageMode::Live
        {
            blockers.push(Blocker::LicenceVaries {
                evidence_needed: format!(
                    "{}; record a licence that permits them, or add a live link",
                    allowed.basis
                ),
            });
        }
        if storage.mode == OgcImageryStorageMode::Live
            && !matches!(descriptor.credential, CredentialNeed::None)
        {
            return Err(field_problem(
                "storage",
                "a live link to a service that needs a credential is not supported",
            ));
        }
        let Some(extent) = area_extent(&plan.area, &crs) else {
            return Ok(plan.with_area_unsupported(format!(
                "the area does not map into {}, the service CRS",
                crs.code
            )));
        };
        let long = (extent[2] - extent[0]).max(extent[3] - extent[1]);
        let chosen = if let Some(id) = &asked.tile_matrix {
            let set = set.ok_or_else(|| {
                field_problem("tile_matrix", "Only WMTS layers offer tile matrices")
            })?;
            let mut matches = set.matrices.iter().filter(|m| &m.identifier == id);
            let matrix = matches.next().ok_or_else(|| {
                field_problem(
                    "tile_matrix",
                    "Choose an advertised matrix in the selected set.",
                )
            })?;
            if matches.next().is_some() {
                return Err(field_problem(
                    "tile_matrix",
                    "This matrix identifier is ambiguous.",
                ));
            }
            Some(matrix)
        } else {
            None
        };
        let requested_resolution = match asked.resolution {
            Some(r) if r.is_finite() && r > 0.0 => r,
            Some(r) => {
                return Err(field_problem(
                    "resolution",
                    format!("{r} is not a positive number of CRS units per pixel"),
                ));
            }
            None => chosen.map_or(long / f64::from(DEFAULT_LONG_SIDE), |m| m.cell_size),
        };
        let (pixel_size, tile_matrix, out_extent, width, height, data_requests) = match set {
            Some(set) => {
                let m = chosen.unwrap_or_else(|| select_tile_matrix(set, requested_resolution));
                let limits = set.limits.iter().find(|l| l.tile_matrix == m.identifier);
                let range = tile_range(m, extent, limits);
                let Some((c0, r0, c1, r1)) = range else {
                    return Ok(plan.with_area_unsupported(format!(
                        "the layer has no tiles of matrix {} in the area",
                        m.identifier
                    )));
                };
                let (cell, [tlx, tly]) = (m.cell_size, m.top_left);
                // The output window: the area snapped outward to whole pixels.
                let px0 = ((extent[0] - tlx) / cell).floor();
                let px1 = ((extent[2] - tlx) / cell).ceil();
                let py0 = ((tly - extent[3]) / cell).floor();
                let py1 = ((tly - extent[1]) / cell).ceil();
                let ext = [
                    tlx + px0 * cell,
                    tly - py1 * cell,
                    tlx + px1 * cell,
                    tly - py0 * cell,
                ];
                let n = u64::from(c1 - c0 + 1) * u64::from(r1 - r0 + 1);
                (
                    cell,
                    Some(m.identifier.clone()),
                    ext,
                    (px1 - px0) as u64,
                    (py1 - py0) as u64,
                    n,
                )
            }
            None => {
                let r = requested_resolution;
                // A tolerance, so an exact fit is not a pixel more.
                let w = ((extent[2] - extent[0]) / r - 1e-9).ceil().max(1.0);
                let h = ((extent[3] - extent[1]) / r - 1e-9).ceil().max(1.0);
                let ext = [extent[0], extent[3] - h * r, extent[0] + w * r, extent[3]];
                let max_w = layer
                    .max_width
                    .unwrap_or(MAX_GETMAP_SIDE)
                    .min(MAX_GETMAP_SIDE);
                let max_h = layer
                    .max_height
                    .unwrap_or(MAX_GETMAP_SIDE)
                    .min(MAX_GETMAP_SIDE);
                let n = if w <= f64::from(MAX_IMAGE_SIDE) && h <= f64::from(MAX_IMAGE_SIDE) {
                    wms_chunks(w as u32, h as u32, max_w, max_h).len() as u64
                } else {
                    (w / f64::from(max_w)).ceil() as u64 * (h / f64::from(max_h)).ceil() as u64
                };
                (r, None, ext, w as u64, h as u64, n)
            }
        };
        let live = storage.mode == OgcImageryStorageMode::Live;
        let too_big = width > u64::from(MAX_IMAGE_SIDE) || height > u64::from(MAX_IMAGE_SIDE);
        if !live && (too_big || data_requests > MAX_IMAGERY_REQUESTS) {
            blockers.push(Blocker::AreaUnsupported {
                reason: format!(
                    "the area at {} {}/px is {width}×{height} pixels in {} requests; at most \
                     {MAX_IMAGE_SIDE}×{MAX_IMAGE_SIDE} in {MAX_IMAGERY_REQUESTS} — choose a coarser \
                     resolution",
                    short(requested_resolution),
                    crs.unit,
                    data_requests
                ),
            });
        }
        let (width, height) = (
            width.min(u64::from(u32::MAX)) as u32,
            height.min(u64::from(u32::MAX)) as u32,
        );
        let requests = if live { 2 } else { data_requests + 1 };
        let key = cache_key(
            &endpoint.service_url,
            &endpoint.version,
            &layer.layer,
            &style,
            &crs.code,
            &format,
            time.as_deref(),
            elevation.as_deref(),
            set.map(|s| s.identifier.as_str()),
            transparent,
            &plan.credential,
        );
        let mut detail = format!(
            "requested {} {}/px in {}",
            short(requested_resolution),
            crs.unit,
            crs.code
        );
        if wmts && pixel_size > requested_resolution * (1.0 + 1e-9) {
            detail.push_str(&format!(
                "; the finest tile matrix ({}) is coarser, {} {}/px",
                tile_matrix.as_deref().unwrap_or_default(),
                short(pixel_size),
                crs.unit
            ));
        }
        let imagery = OgcImageryPlan {
            kind: endpoint.kind,
            endpoint: endpoint.service_url.clone(),
            version: endpoint.version.clone(),
            layer: layer.layer.clone(),
            style,
            crs: crs.clone(),
            format,
            transparent,
            time,
            elevation,
            requested_resolution,
            tile_matrix_set: set.map(|s| s.identifier.clone()),
            tile_matrix,
            pixel_size,
            extent: out_extent,
            width,
            height,
            requests,
            storage,
            keep_partial: asked.keep_partial,
            cache_key: key,
        };
        plan.result = if live {
            RESULT_LIVE_SERVICE_LINK
        } else {
            RESULT_SERVICE_IMAGE
        }
        .into();
        plan.stages = if live {
            vec![Stage::ResolveRelease, Stage::Verify, Stage::AddLayer]
        } else if wmts {
            vec![
                Stage::ResolveRelease,
                Stage::ListTiles,
                Stage::Download,
                Stage::Verify,
                Stage::ClipWrite,
                Stage::AddLayer,
            ]
        } else {
            vec![
                Stage::ResolveRelease,
                Stage::Download,
                Stage::Verify,
                Stage::ClipWrite,
                Stage::AddLayer,
            ]
        };
        plan.requested_detail = Some(detail);
        plan.estimates.requests = Estimate::known_with(
            requests,
            if live {
                "the capabilities read again and one probe request; the map then reads the \
                 service as it is viewed"
                    .to_string()
            } else {
                format!(
                    "GetCapabilities read again, then {data_requests} {} request(s)",
                    if wmts { "GetTile" } else { "GetMap" }
                )
            },
        );
        plan.estimates.tiles = wmts.then(|| {
            if live {
                Estimate::unknown("a live link reads the tiles of the views drawn")
            } else {
                Estimate::known(data_requests)
            }
        });
        plan.estimates.disk_bytes = if live {
            Estimate::unknown("a live link uses the network and stores no image or tile cache")
        } else {
            Estimate::known_with(
                u64::from(width) * u64::from(height) * 4,
                format!("at most {width}×{height}×4 bytes before compression"),
            )
        };
        for b in blockers {
            if !plan.blockers.contains(&b) {
                plan.blockers.push(b);
            }
        }
        plan.acquirable = plan.blockers.is_empty();
        plan.ogc_imagery = Some(imagery);
        plan.plan_id = plan.expected_id();
        Ok(plan)
    }
}

#[cfg(test)]
#[path = "catalog_imagery_tests.rs"]
pub(crate) mod tests;
