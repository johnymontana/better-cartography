//! Public ArcGIS REST feature access. A portal result grants no network
//! access. The host confirms both destinations, then we re-read the item,
//! bind its owner and edition and probe the actual layer. Never follow links
//! from a response or try an edit operation.
use super::*;
use carto_catalog::ArcgisLayer;
use serde_json::Value;
use std::collections::BTreeSet;

pub(crate) const MAX_IDS: usize = 50_000;
pub(crate) const MAX_BATCH: u32 = 64;
pub(crate) const MAX_REQUESTS: usize = 1024;
pub(crate) const PAGE_BYTES: usize = 8 * 1024 * 1024;
const FEATURES: &str = "Only public 2D point, line or polygon layers with Query, an object ID, a known CRS and GeoJSON output are supported.";
const CHANGED: &str =
    "ArcGIS item, owner, edition or destination changed. Search again and review the item.";
const NO_ACCESS: &str = "ArcGIS requires a connection or the token expired. Only anonymous public layers are supported. Never paste a key or token.";
const PRICE: &str = "This item requires credits, payment or restricted access. Only public no-charge queries are supported.";

pub use carto_catalog::ArcgisItemRequest as ItemRequest;

fn refused(reason: &str) -> SessionError {
    invalid("/arcgis", "unsupported", reason)
}

pub(crate) fn response(r: &HttpResponse) -> Result<Value, SessionError> {
    let unavail =
        || refused("ArcGIS service unavailable. Keep the portal result and retry inspection.");
    let body: Option<Value> = serde_json::from_slice(&r.bytes).ok();
    let error = body.as_ref().and_then(|b| b.get("error"));
    let auth = |code: u64| matches!(code, 401 | 403 | 498 | 499);
    if auth(r.status as u64) || error.and_then(|e| e["code"].as_u64()).is_some_and(auth) {
        return Err(refused(NO_ACCESS));
    }
    if r.status == 503 {
        return Err(refused(
            "ArcGIS service unavailable (HTTP 503). Keep the item and retry.",
        ));
    }
    if r.status != 200 || r.headers.contains_key("content-range") || error.is_some() {
        return Err(unavail());
    }
    body.filter(Value::is_object).ok_or_else(unavail)
}

pub(crate) fn looks_like_layer(url: &str) -> bool {
    url.split(['?', '#'])
        .next()
        .unwrap_or_default()
        .split('/')
        .any(|s| s.eq_ignore_ascii_case("FeatureServer") || s.eq_ignore_ascii_case("MapServer"))
}

fn endpoint(url: &str, chosen: Option<u32>) -> Result<(String, String, u32), SessionError> {
    if url.len() > 1024 || url.contains(['?', '#', '\\']) {
        return Err(refused(
            "Give the public layer URL without tokens, queries or fragments.",
        ));
    }
    let mut base = canonical_service_url(url)?;
    let is_server = |v: &str| {
        ["FeatureServer", "MapServer"]
            .iter()
            .any(|s| s.eq_ignore_ascii_case(v))
    };
    let end = base.rsplit('/').next().unwrap_or_default();
    if is_server(end) {
        let choice = chosen.ok_or_else(|| {
            refused("This item lists a whole service. Enter a numeric layer ID to inspect.")
        })?;
        base.push_str(&format!("/{choice}"));
    }
    let (service, id) = base.rsplit_once('/').ok_or_else(|| refused(FEATURES))?;
    let server = service.rsplit('/').next().unwrap_or_default().to_owned();
    if !is_server(&server) {
        return Err(refused(
            "Image only or unsupported service. A rendered map cannot establish feature access.",
        ));
    }
    let n = id.parse::<u32>().map_err(|_| refused(FEATURES))?;
    if n.to_string() != id || chosen.is_some_and(|v| v != n) {
        return Err(refused(CHANGED));
    }
    Ok((base, server, n))
}

pub(crate) fn read(
    url: &str,
    limit: usize,
    limits: &AcquisitionLimits,
    cancel: &AtomicBool,
) -> Result<HttpResponse, SessionError> {
    let request = HttpRequest {
        url,
        range: None,
        if_match: None,
        bearer: None,
        limit,
        timeout: limits.request_timeout,
    };
    carto_data::http::fetch_one(&request, cancel).map_err(|e| match e {
        HttpError::Cancelled => SessionError::Cancelled,
        _ => refused(
            "ArcGIS unavailable or the metadata exceeded the inspection limit. Retry the item.",
        ),
    })
}

pub fn inspect(
    request: &ItemRequest,
    limits: &AcquisitionLimits,
    cancel: &AtomicBool,
) -> Result<ServiceDescription, SessionError> {
    inspect_with(request, &mut |url, limit| read(url, limit, limits, cancel))
}

/// A portal listing and its layer can advertise different restrictions.
/// Check both before following the item or issuing any feature query.
pub(crate) fn restricted(data: &Value) -> bool {
    if data.get("access").is_some_and(|v| v != "public")
        || ["premium", "requiresSubscription", "requiresCredits", "paid"]
            .iter()
            .any(|key| data.get(*key).is_some_and(|v| v != false))
    {
        return true;
    }
    let Some(keywords) = data.get("typeKeywords") else {
        return false;
    };
    let Some(keywords) = keywords.as_array() else {
        return true;
    };
    keywords.iter().any(|v| {
        v.as_str().is_none_or(|word| {
            let word = word.to_ascii_lowercase();
            ["premium", "subscriber", "requires credits"]
                .iter()
                .any(|s| word.contains(s))
                || word.trim() == "paid"
        })
    })
}

fn inspect_with(
    request: &ItemRequest,
    fetch: &mut Fetch<'_>,
) -> Result<ServiceDescription, SessionError> {
    let item = &request.item_id;
    if item.len() != 32
        || !item.bytes().all(|c| c.is_ascii_hexdigit())
        || request.owner.is_empty()
        || request.owner.len() > 128
        || !request
            .owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        || request.modified.parse::<u64>().is_err()
        || request.fields.len() > 128
    {
        return Err(refused(CHANGED));
    }
    let url = format!("https://www.arcgis.com/sharing/rest/content/items/{item}?f=json");
    let data = response(&fetch(&url, CAPABILITIES_LIMIT)?)?;
    if data["id"] != *item
        || data["owner"] != request.owner
        || data["modified"]
            .as_u64()
            .is_none_or(|v| v.to_string() != request.modified)
    {
        return Err(refused(CHANGED));
    }
    inspect_item(request, &data, fetch)
}

/// The caller has checked the item ID, edition and publisher. Curated
/// sources can bind the owner by digest and display a public credit instead
/// of recording a personal account name.
pub(crate) fn inspect_item(
    request: &ItemRequest,
    data: &Value,
    fetch: &mut Fetch<'_>,
) -> Result<ServiceDescription, SessionError> {
    if data["access"] != "public" || restricted(data) {
        return Err(refused(PRICE));
    }
    let (base, server, n) = endpoint(
        data["url"].as_str().ok_or_else(|| refused(FEATURES))?,
        request.layer_id,
    )?;
    let parsed = url::Url::parse(&base).map_err(|_| refused(CHANGED))?;
    let host = parsed.domain().ok_or_else(|| refused(CHANGED))?;
    if parsed.scheme() != "https"
        || parsed.port().is_some()
        || host != request.host
        || !host.contains('.')
        || host.ends_with(".local")
        || host.ends_with(".localhost")
    {
        return Err(refused(CHANGED));
    }
    let mut description = describe((base, server, n), Some(request), fetch)?;
    // Portal and service names frequently differ (USFS "Trails" resolves
    // to "Trans_Trail_NFS_Publish"). Retain bounded inert search words.
    if let Some(title) = data["title"].as_str().filter(|t| {
        t.len() <= 160
            && !private_text(t)
            && t.chars()
                .all(|c| c.is_alphanumeric() || " _-().,".contains(c))
    }) {
        for d in &mut description.datasets {
            d.keywords.push(title.into());
        }
    }
    Ok(description)
}

pub(super) fn describe_url(
    url: &str,
    limits: &AcquisitionLimits,
    cancel: &AtomicBool,
) -> Result<ServiceDescription, SessionError> {
    describe(endpoint(url, None)?, None, &mut |at, limit| {
        read(at, limit, limits, cancel)
    })
}

pub(crate) fn metadata(base: &str) -> String {
    format!("{base}?f=json")
}
pub(crate) fn count_url(base: &str, area: &str) -> String {
    format!("{base}/query?f=json&where=1%3D1&returnCountOnly=true{area}")
}
pub(crate) fn ids_url(base: &str, area: &str) -> String {
    format!("{base}/query?f=json&where=1%3D1&returnIdsOnly=true{area}")
}
pub(crate) fn feature_url(base: &str, fields: &str, ids: &str) -> String {
    format!(
        "{base}/query?f=geojson&objectIds={ids}&outFields={fields}&returnGeometry=true&outSR=4326&returnZ=false&returnM=false"
    )
}

/// A hosted FeatureServer may explicitly label the requested WGS84
/// coordinates. Reject other CRS declarations and links before import.
pub(crate) fn geographic_collection(v: &Value) -> bool {
    v["type"] == "FeatureCollection"
        && v.get("crs").is_none_or(|crs| {
            crs["type"] == "name"
                && matches!(
                    crs["properties"]["name"].as_str(),
                    Some("EPSG:4326" | "urn:ogc:def:crs:OGC:1.3:CRS84")
                )
        })
}

pub(crate) fn exceeded(v: &Value) -> bool {
    [
        v.get("exceededTransferLimit"),
        v["properties"].get("exceededTransferLimit"),
    ]
    .into_iter()
    .flatten()
    .any(|v| v != false)
}

pub(crate) fn count(v: &Value) -> Result<u64, SessionError> {
    v["count"]
        .as_u64()
        .filter(|_| !exceeded(v))
        .ok_or_else(|| refused("ArcGIS returned an incomplete feature count."))
}

fn field(column: &Value) -> Result<Column, SessionError> {
    let name = column["name"].as_str().ok_or_else(|| refused(FEATURES))?;
    let data_type = column["type"].as_str().ok_or_else(|| refused(FEATURES))?;
    if name.is_empty()
        || name.len() > 128
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.".contains(&b))
        || matches!(
            name.to_lowercase().as_str(),
            "geometry" | "geom" | "ogc_fid" | "rowid" | "fid"
        )
    {
        return Err(refused(
            "A field name is unsupported. Select fewer fields and inspect again.",
        ));
    }
    let kind = data_type
        .strip_prefix("esriFieldType")
        .ok_or_else(|| refused(FEATURES))?;
    if !matches!(
        kind,
        "OID"
            | "GlobalID"
            | "GUID"
            | "String"
            | "Integer"
            | "SmallInteger"
            | "BigInteger"
            | "Double"
            | "Single"
            | "Date"
    ) {
        return Err(refused(
            "A field type is unsupported. Select fewer fields and inspect again.",
        ));
    }
    let mut doc = if kind == "Date" {
        Some("Raw ArcGIS date in Unix milliseconds".into())
    } else {
        None
    };
    if let Some(values) = column["domain"]["codedValues"].as_array() {
        let mut labels = vec![];
        for v in values.iter().take(16) {
            let label = v["name"].as_str().unwrap_or_default();
            if !private_text(label)
                && label.len() <= 80
                && !label.chars().any(char::is_control)
                && (v["code"].is_number()
                    || v["code"]
                        .as_str()
                        .is_some_and(|s| s.len() <= 40 && !private_text(s)))
            {
                labels.push(format!("{} = {label}", v["code"]));
            }
        }
        doc = Some(format!(
            "Raw codes (showing {} of {}): {}",
            labels.len(),
            values.len(),
            labels.join(", ")
        ));
    }
    Ok(Column {
        name: name.into(),
        data_type: data_type.into(),
        doc,
    })
}

fn describe(
    (base, server, n): (String, String, u32),
    item: Option<&ItemRequest>,
    fetch: &mut Fetch<'_>,
) -> Result<ServiceDescription, SessionError> {
    let raw = fetch(&metadata(&base), CAPABILITIES_LIMIT)?;
    let data = response(&raw)?;
    if restricted(&data) {
        return Err(refused(PRICE));
    }
    let has = |key: &str, expected: &str| {
        data[key]
            .as_str()
            .unwrap_or_default()
            .split(',')
            .any(|s| s.trim().eq_ignore_ascii_case(expected))
    };
    if data["id"] != n || data["type"] != "Feature Layer" || !has("capabilities", "Query") {
        return Err(refused(
            "Image only or query unavailable. No verified feature layer at this ID.",
        ));
    }
    // Some MapServer metadata omits flags that are false. In that
    // case the 2D query probe and per-feature dimensional checks still
    // apply. Never reinterpret an explicit Z/M declaration.
    let absent = |key: &str| server.eq_ignore_ascii_case("MapServer") && data.get(key).is_none();
    let dimensions = if absent("hasZ") || absent("hasM") {
        "Source Z/M flags incomplete. Only 2D output is requested."
    } else {
        "No Z or M values."
    };
    if !has("supportedQueryFormats", "geoJSON")
        || (!absent("hasZ") && data["hasZ"] != false)
        || (!absent("hasM") && data["hasM"] != false)
        || data["hasCurves"] == true
        || data["uniqueIdField"]["isSystemMaintained"] == false
    {
        return Err(refused(FEATURES));
    }
    let geometry = match data["geometryType"].as_str() {
        Some("esriGeometryPoint") => Geometry::Points,
        Some("esriGeometryPolyline") => Geometry::Lines,
        Some("esriGeometryPolygon") => Geometry::Polygons,
        _ => return Err(refused(FEATURES)),
    };
    let sr = &data["extent"]["spatialReference"];
    let wkid = sr["latestWkid"]
        .as_u64()
        .or_else(|| sr["wkid"].as_u64())
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0)
        .ok_or_else(|| refused(FEATURES))?;
    let max = data["maxRecordCount"]
        .as_u64()
        .filter(|v| *v > 0)
        .ok_or_else(|| refused(FEATURES))?;
    let fields = data["fields"]
        .as_array()
        .filter(|v| v.len() <= 2048)
        .ok_or_else(|| refused(FEATURES))?;
    let ident = |kind: &str, declared: &str| -> Result<Option<String>, SessionError> {
        let mut names = fields
            .iter()
            .filter(|f| f["type"] == kind)
            .map(|f| f["name"].as_str().unwrap_or_default());
        let first = names.next();
        if names.next().is_some()
            || data[declared]
                .as_str()
                .filter(|v| !v.is_empty())
                .is_some_and(|v| Some(v) != first)
        {
            return Err(refused(FEATURES));
        }
        Ok(first.map(str::to_owned))
    };
    let object_id = ident("esriFieldTypeOID", "objectIdField")?.ok_or_else(|| refused(FEATURES))?;
    let global_id = ident("esriFieldTypeGlobalID", "globalIdField")?;
    let selected = item.map(|i| i.fields.as_slice()).unwrap_or_default();
    let mut names = BTreeSet::new();
    let mut columns = vec![];
    for f in fields {
        let name = f["name"].as_str().ok_or_else(|| refused(FEATURES))?;
        // A MapServer can list computed expressions, such as
        // st_length(shape), alongside the raw queryable columns.
        let derived = ["shapeLengthFieldName", "shapeAreaFieldName"]
            .iter()
            .any(|k| data["geometryProperties"][*k] == name);
        if (derived && name.contains('(') && f["type"] == "esriFieldTypeDouble")
            || f["type"] == "esriFieldTypeGeometry"
            || (!selected.is_empty()
                && name != object_id
                && Some(name) != global_id.as_deref()
                && !selected.iter().any(|v| v == name))
        {
            continue;
        }
        if !names.insert(name.to_lowercase()) {
            return Err(refused(FEATURES));
        }
        columns.push(field(f)?);
    }
    let fields = columns
        .iter()
        .map(|c| c.name.as_str())
        .collect::<Vec<_>>()
        .join(",");
    if fields.len() > 2000
        || columns.len() > 128
        || selected
            .iter()
            .any(|s| !columns.iter().any(|c| &c.name == s))
    {
        return Err(refused(
            "Choose up to 128 existing fields with at most 2,000 bytes of field names.",
        ));
    }
    let matched = count(&response(&fetch(&count_url(&base, ""), SCHEMA_LIMIT)?)?)?;
    let no_ids = response(&fetch(
        &format!("{base}/query?f=json&where=1%3D0&returnIdsOnly=true"),
        SCHEMA_LIMIT,
    )?)?;
    if exceeded(&no_ids)
        || no_ids["objectIdFieldName"] != object_id
        || !no_ids
            .get("objectIds")
            .is_some_and(|v| v.is_null() || v.as_array().is_some_and(|a| a.is_empty()))
    {
        return Err(refused("The service did not verify object ID queries."));
    }
    let probe = response(&fetch(
        &format!(
            "{base}/query?f=geojson&where=1%3D0&outFields={fields}&returnGeometry=true&outSR=4326&returnZ=false&returnM=false"
        ),
        SCHEMA_LIMIT,
    )?)?;
    if exceeded(&probe)
        || !geographic_collection(&probe)
        || probe["features"].as_array().is_none_or(|a| !a.is_empty())
    {
        return Err(refused("This service did not verify 2D GeoJSON output."));
    }
    let layer = ArcgisLayer {
        layer_id: n,
        server,
        object_id,
        global_id,
        wkid,
        item_id: item.map(|i| i.item_id.clone()),
        owner: item.map(|i| i.owner.clone()),
    };
    let today = utc_today();
    let title = data["name"]
        .as_str()
        .filter(|s| s.len() <= 128 && !private_text(s) && !s.chars().any(char::is_control))
        .unwrap_or("ArcGIS features")
        .to_string();
    let mut asset = document_asset(&base, &raw);
    asset.etag = None;
    asset.last_modified = None;
    let conformance = vec!["Query".into(), "returnIdsOnly".into(), "GeoJSON".into()];
    let page_size = max.min(MAX_BATCH as u64) as u32;
    let mut d = descriptor(
        &ServiceFacts {
            kind: ServiceKind::Arcgis,
            url: &base,
            title: layer.owner.as_deref(),
            retrieved_on: &today,
            capabilities: &asset,
            conformance: &conformance,
        },
        CollectionFacts {
            name: n.to_string(),
            title: Some(title.clone()),
            summary: Some(format!(
                "Read-only {} layer {n}. Local editable copy. Native WKID {wkid}, 2D output in EPSG:4326. {dimensions} Public queries only. Verify costs and terms. Up to {MAX_IDS} IDs and {MAX_REQUESTS} requests. Edits during transfer can be missed.",
                layer.server
            )),
            keywords: vec![
                "ArcGIS".into(),
                layer.server.clone(),
                layer.owner.clone().unwrap_or_default(),
            ],
            bbox: None,
            geometry,
            columns,
            has_ids: false,
            number_matched: Some(matched),
            licence: None,
            output_format: "application/geo+json".into(),
            srs_name: Some("4326".into()),
            bbox_crs: CRS84.into(),
            bbox_axis_order: ServiceAxisOrder::LonLat,
            paging: true,
            page_size,
        },
    );
    d.network.sends = format!(
        "Public GET queries with bounds, IDs and selected fields. No credentials. No charge approval. Up to {MAX_REQUESTS} requests of {page_size} features each."
    );
    let selection = sha256_hex(&serde_json::to_vec(&(
        &layer,
        &fields,
        item.map(|i| &i.modified),
    ))?);
    d.release.id.push_str(&format!("-{}", &selection[..16]));
    d.feature_key = layer.global_id.as_ref().map(|key| FeatureKey {
        column: key.clone(),
        scope: format!(
            "{} {} {} {fields}",
            base,
            layer.item_id.as_deref().unwrap_or_default(),
            layer.owner.as_deref().unwrap_or_default()
        ),
        stability: "Global ID only. Object IDs may be reassigned.".into(),
    });
    if matched == 0 {
        d.unavailable = Some(
            "Verified query, but the layer is empty. Inspect again after data is published.".into(),
        );
    }
    if let Some(s) = d.service.as_mut() {
        s.arcgis = Some(layer);
    }
    Ok(ServiceDescription {
        service_url: base,
        kind: ServiceKind::Arcgis,
        version: "REST".into(),
        title: Some(title),
        retrieved_on: today,
        licence_text: None,
        output_formats: vec!["GeoJSON".into()],
        datasets: vec![d],
        unsupported: vec![],
    })
}

impl Session {
    /// Never infer access from a portal title or a map image.
    pub fn catalog_arcgis_access(
        &self,
        terms: &str,
    ) -> Result<carto_catalog::ArcgisAccess, SessionError> {
        use carto_catalog::ArcgisAccess;
        let words = terms.to_lowercase();
        if words.trim().is_empty()
            || words.len() > 160
            || !words
                .chars()
                .all(|c| c.is_alphanumeric() || " _-.".contains(c))
        {
            return Err(refused(
                "Use publisher and layer words without links or tokens.",
            ));
        }
        let mut matches = self.catalog().descriptors().filter_map(|d| {
            let endpoint = d.service.as_ref()?;
            let layer = endpoint.arcgis.as_ref()?;
            let haystack =
                format!("{} {} {}", d.provider_name, d.title, d.keywords.join(" ")).to_lowercase();
            words
                .split_whitespace()
                .all(|w| haystack.contains(w))
                .then_some((d, endpoint, layer))
        });
        if let Some((d, endpoint, layer)) = matches.next()
            && matches.next().is_none()
        {
            return Ok(ArcgisAccess{
                status:d.unavailable.clone().unwrap_or_else(||"Verified at inspection. Only a local copy can be edited. Review terms before Add.".into()),
                dataset_id:Some(d.id.clone()),layer:Some(layer.clone()),capabilities:endpoint.conformance.clone(),retrieved_on:d.release.date.clone()
            });
        }
        Ok(ArcgisAccess{status:"Unavailable. No single verified query layer matches in this session. Use Catalog → Search online → ArcGIS → Inspect layer.".into(),dataset_id:None,layer:None,capabilities:vec![],retrieved_on:None})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn reply(v: &Value) -> HttpResponse {
        HttpResponse {
            status: 200,
            bytes: serde_json::to_vec(v).unwrap(),
            headers: Default::default(),
            header_bytes: 0,
            request_bytes: 0,
        }
    }
    #[test]
    fn arcgis_hosted_layer_accepts_only_geographic_output() {
        let mut page = json!({"type":"FeatureCollection","features":[],
            "crs":{"type":"name","properties":{"name":"EPSG:4326"}}});
        assert!(geographic_collection(&page));
        page["crs"]["properties"]["name"] = json!("EPSG:3857");
        assert!(!geographic_collection(&page));
        page["crs"] = json!({"type":"link"});
        assert!(!geographic_collection(&page));
    }
    #[test]
    fn arcgis_replays_portal_and_query_probes() {
        let request = ItemRequest {
            item_id: "a".repeat(32),
            modified: "1234".into(),
            owner: "USFS".into(),
            host: "data.example.gov".into(),
            layer_id: None,
            fields: vec!["CLASS".into()],
        };
        let item = json!({"type":"Feature Service","id":request.item_id,"owner":"USFS","modified":1234,"access":"public","url":"https://data.example.gov/trails/MapServer/0"});
        let mut fixture: Value = serde_json::from_str(include_str!(
            "../../../../../testdata/catalog-arcgis/replay.json"
        ))
        .unwrap();
        fixture["/query?f=json&where=1%3D0&returnIdsOnly=true"]["objectIds"] = Value::Null;
        let mut layer = fixture["?f=json"].clone();
        // Either document can declare a charge or subscription. Refuse at
        // that document, even if the other one claims public access.
        for (key, value) in [
            ("access", json!("private")),
            ("requiresSubscription", json!(true)),
            ("requiresCredits", json!(true)),
            ("typeKeywords", json!(["Requires Credits"])),
            ("premium", json!(true)),
            ("paid", json!(true)),
        ] {
            for on_item in [true, false] {
                let mut requests = 0;
                let error = inspect_with(&request, &mut |url, _| {
                    requests += 1;
                    let portal = url.starts_with("https://www.arcgis.com/");
                    assert!(portal || url.ends_with("/MapServer/0?f=json"));
                    let mut data = if portal { item.clone() } else { layer.clone() };
                    if portal == on_item {
                        data[key] = value.clone();
                    }
                    Ok(reply(&data))
                })
                .unwrap_err();
                assert!(error.to_string().contains(PRICE));
                assert_eq!(requests, if on_item { 1 } else { 2 });
            }
        }
        let inspect = |data: &Value, meta: &Value| {
            inspect_with(&request, &mut |url, _| {
                let response = if url.starts_with("https://www.arcgis.com/") {
                    data
                } else {
                    let path = url
                        .strip_prefix("https://data.example.gov/trails/MapServer/0")
                        .unwrap();
                    if path == "?f=json" {
                        meta
                    } else {
                        assert!(!url.contains("UPDATED"));
                        &fixture[path.replace("CLASS&", "CLASS,UPDATED&")]
                    }
                };
                Ok(reply(response))
            })
        };
        let mut usfs = layer.clone();
        usfs.as_object_mut().unwrap().remove("hasZ");
        usfs.as_object_mut().unwrap().remove("hasM");
        usfs["geometryProperties"] = json!({"shapeLengthFieldName":"st_length(shape)"});
        usfs["fields"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"st_length(shape)","type":"esriFieldTypeDouble"}));
        assert!(
            inspect(&item, &usfs).unwrap().datasets[0]
                .summary
                .contains("Z/M flags incomplete")
        );
        let description = inspect(&item, &layer).unwrap();
        let d = &description.datasets[0];
        let details = d.service.as_ref().unwrap().arcgis.as_ref().unwrap();
        assert_eq!(details.owner.as_deref(), Some("USFS"));
        assert_eq!(details.server, "MapServer");
        assert_eq!(details.layer_id, 0);
        assert_eq!(d.columns.len(), 3);
        assert!(d.columns[2].doc.as_ref().unwrap().contains("1 = Path"));
        let mut other = item.clone();
        for (key, v) in [
            ("owner", json!("other")),
            ("url", json!("https://elsewhere.example.gov/MapServer/0")),
            (
                "url",
                json!("https://data.example.gov/trails/MapServer/0?token=secret"),
            ),
            ("premium", json!(true)),
        ] {
            other[key] = v;
            assert!(
                !inspect(&other, &layer)
                    .unwrap_err()
                    .to_string()
                    .contains("secret")
            );
            other = item.clone();
        }
        for (key, v) in [
            ("capabilities", json!("Map")),
            ("hasM", json!(true)),
            ("hasZ", json!(true)),
            ("geometryType", json!("esriGeometryMultipatch")),
            ("supportedQueryFormats", json!("JSON")),
        ] {
            layer[key] = v;
            assert!(inspect(&item, &layer).is_err());
            layer = fixture["?f=json"].clone();
        }
        let mut partial = reply(&json!({"count": 1}));
        partial
            .headers
            .insert("content-range".into(), vec!["bytes 0-10/99".into()]);
        assert!(response(&partial).is_err());
        for code in [400, 498, 499] {
            let error = response(&reply(
                &json!({"error":{"code":code,"message":"token=secret"}}),
            ))
            .unwrap_err();
            assert!(!error.to_string().contains("secret"));
            if code != 400 {
                assert!(error.to_string().contains("expired"));
            }
        }
    }
}
