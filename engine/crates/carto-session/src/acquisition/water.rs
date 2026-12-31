//! Bounded, public service pages. A job owns the complete traversal and
//! local join. No cursor, response body or arbitrary provider property is
//! copied into a plan, diagnostic or document.
use super::{
    AcquisitionFailure, ogc_features,
    pinned_files::Client,
    runner::{AcquisitionRunner, Delivered, StageContext, without_query},
};
use crate::SessionError;
use carto_catalog::{
    AcquisitionPlan, Completeness, DatasetDescriptor, ResolvedAsset, Stage, water::*,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use url::Url;

pub(super) struct WaterRunner;
type Result<T> = std::result::Result<T, SessionError>;
type Records = BTreeMap<String, Value>;

fn invalid() -> SessionError {
    AcquisitionFailure::Verify {
        reason: "The water service returned an incomplete page, conflicting identity, invalid units or an unexpected schema. No layer was added.".into(),
    }
    .into()
}

fn field<'a>(row: &'a Value, name: &str) -> Result<&'a str> {
    row[name]
        .as_str()
        .filter(|v| {
            !v.is_empty()
                && v.len() <= 256
                && !v.chars().any(char::is_control)
                && !v.contains(['?', '=', '@'])
                && !v.contains("://")
        })
        .ok_or_else(invalid)
}

fn id(row: &Value, name: &str) -> Result<String> {
    let text = field(row, name)?;
    if text.len() > 96
        || !text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_{}.".contains(&b))
    {
        return Err(invalid());
    }
    Ok(text.to_owned())
}

fn coordinates(v: &Value) -> bool {
    let Some(a) = v.as_array() else {
        return false;
    };
    if a.first().is_some_and(Value::is_array) {
        return a.iter().all(coordinates);
    }
    (2..=3).contains(&a.len())
        && a[0].as_f64().is_some_and(|n| n.abs() <= 180.)
        && a[1].as_f64().is_some_and(|n| n.abs() <= 90.)
        && a.iter().all(Value::is_number)
}

fn geometry(f: &Value, types: &[&str]) -> Result<Value> {
    let g = &f["geometry"];
    if f["type"] != "Feature"
        || !types.contains(&field(g, "type")?)
        || !coordinates(&g["coordinates"])
    {
        return Err(invalid());
    }
    // Keep only reviewed members. A GeoJSON foreign member can contain
    // arbitrary text, credentials or another unbounded object.
    Ok(json!({"type":g["type"],"coordinates":g["coordinates"]}))
}

fn insert(rows: &mut Records, key: String, row: Value) -> Result<()> {
    if let Some(previous) = rows.get(&key) {
        if previous != &row {
            return Err(invalid());
        }
    } else {
        rows.insert(key, row);
    }
    Ok(())
}

fn station(plan: &AcquisitionPlan, f: &Value, rows: &mut Records) -> Result<()> {
    let g = geometry(f, &["Point"])?;
    let p = &f["properties"];
    let key = id(f, "id")?;
    let x = g["coordinates"][0].as_f64().ok_or_else(invalid)?;
    let y = g["coordinates"][1].as_f64().ok_or_else(invalid)?;
    let b = plan.area.bounds;
    if !station_id(&key)
        || p["id"] != key
        || p["agency_code"] != "USGS"
        || p["monitoring_location_number"] != key[5..]
        || x < b.west
        || x > b.east
        || y < b.south
        || y > b.north
    {
        return Err(invalid());
    }
    let huc = p["hydrologic_unit_code"]
        .as_str()
        .filter(|s| matches!(s.len(), 8 | 10 | 12) && s.bytes().all(|c| c.is_ascii_digit()));
    let zone = if p["time_zone_abbreviation"].is_null() {
        None
    } else {
        Some(id(p, "time_zone_abbreviation")?)
    };
    let row = json!({"type":"Feature","geometry":g,"properties":{"station_id":key,"location_name":field(p,"monitoring_location_name")?,"huc12":huc.filter(|s|s.len()==12),"hydrologic_unit_code":huc,"time_zone":zone}});
    insert(rows, key, row)
}

fn observation(
    f: &Value,
    selection: &WaterSelection,
    sites: &Records,
    rows: &mut Records,
) -> Result<()> {
    let p = &f["properties"];
    let key = id(f, "id")?;
    let location = id(p, "monitoring_location_id")?;
    let site = sites.get(&location).ok_or_else(invalid)?;
    if f["type"] != "Feature"
        || !selection.station_ids.contains(&location)
        || p["parameter_code"] != selection.parameter_code
    {
        return Err(invalid());
    }
    if !f["geometry"].is_null() {
        let point = geometry(f, &["Point"])?;
        // The monitoring table may report more precise coordinates.
        for i in 0..2 {
            let n = point["coordinates"][i].as_f64().ok_or_else(invalid)?;
            let reference = site["geometry"]["coordinates"][i]
                .as_f64()
                .ok_or_else(invalid)?;
            if (n - reference).abs() > 0.00001 {
                return Err(invalid());
            }
        }
    }
    let time = field(p, "time")?;
    let instant = selection.instant(time).ok_or_else(invalid)?;
    let zone = if time.ends_with('Z') {
        "Z"
    } else {
        time.get(time.len().saturating_sub(6)..)
            .ok_or_else(invalid)?
    };
    let units = field(p, "unit_of_measure")?;
    if !matches!(
        (selection.parameter_code.as_str(), units),
        ("00060", "ft^3/s" | "m^3/s") | ("00065", "ft" | "m")
    ) {
        return Err(invalid());
    }
    let value = match p.get("value") {
        Some(Value::Null) => None,
        Some(v) => Some(
            v.as_f64()
                .or_else(|| v.as_str()?.parse::<f64>().ok())
                .filter(|n| n.is_finite())
                .ok_or_else(invalid)?,
        ),
        None => return Err(invalid()),
    };
    let status = match p.get("approval_status") {
        None | Some(Value::Null) => "Unspecified",
        Some(Value::String(v)) if matches!(v.as_str(), "Approved" | "Provisional") => v,
        _ => return Err(invalid()),
    };
    let qualifier = match &p["qualifier"] {
        Value::Null => None,
        Value::String(_) => Some(field(p, "qualifier")?.to_owned()),
        Value::Array(values)
            if values.len() <= 16
                && values.iter().all(|v| {
                    v.as_str().is_some_and(|s| {
                        s.len() <= 32
                            && s.chars()
                                .all(|c| c.is_ascii_alphanumeric() || " .-".contains(c))
                    })
                }) =>
        {
            Some(p["qualifier"].to_string())
        }
        _ => return Err(invalid()),
    };
    // Preserve the original offset despite GDAL's automatic date parsing.
    let mut row = site.clone();
    let mut data = json!({"water_id":key,"observation_id":key,"parameter_code":selection.parameter_code,
       "time_series_id":id(p,"time_series_id")?,"observed_time":format!("ISO {time}"),"utc_offset":zone,
       "utc_day":crate::acquisition::civil_date(instant.div_euclid(86_400_000_000)),
       "instant_us":instant,"value":value,"unit_of_measure":units,"approval_status":status,"qualifier":qualifier,
       "window_start":selection.start,"window_end":selection.end});
    row["properties"]
        .as_object_mut()
        .unwrap()
        .append(data.as_object_mut().unwrap());
    insert(rows, key, row)
}

fn context(dataset: &str, f: &Value, rows: &mut Records) -> Result<()> {
    let p = &f["properties"];
    let lines = matches!(dataset, FLOWLINES | LEGACY);
    let g = geometry(
        f,
        if lines {
            &["LineString", "MultiLineString"]
        } else {
            &["Polygon", "MultiPolygon"]
        },
    )?;
    let (key, attributes) = match dataset {
        WBD => {
            let huc = id(p, "huc12")?;
            if huc.len() != 12 || !huc.bytes().all(|c| c.is_ascii_digit()) {
                return Err(invalid());
            }
            (
                huc.clone(),
                json!({"huc12":huc,"name":field(p,"name")?,"tnmid":id(p,"tnmid")?}),
            )
        }
        FLOWLINES | LEGACY => {
            let project = id(p, "workunitid")?;
            let legacy = project.eq_ignore_ascii_case("NHD");
            if legacy != (dataset == LEGACY) {
                return Err(invalid());
            }
            let key = id(p, "id3dhp")?;
            (
                key.clone(),
                json!({"id3dhp":key,"workunitid":project,"featuretypelabel":field(p,"featuretypelabel")?,"gnisidlabel":field(p,"gnisidlabel").ok(),"coverage":if legacy {"Legacy NHD"}else{"3DHP project"}}),
            )
        }
        WETLANDS => {
            let key = id(p, "GlobalID")?;
            (
                key.clone(),
                json!({"GlobalID":key,"ATTRIBUTE":field(p,"ATTRIBUTE")?,"WETLAND_TYPE":field(p,"WETLAND_TYPE")?}),
            )
        }
        IMAGERY => {
            let key = p["OBJECTID"].as_u64().ok_or_else(invalid)?;
            (
                key.to_string(),
                json!({"OBJECTID":key,"PROJECT_NAME":field(p,"PROJECT_NAME")?,"IMAGE_YR":p["IMAGE_YR"].as_i64(),"IMAGE_DATE":field(p,"IMAGE_DATE").ok(),"SOURCE_TYPE":field(p,"SOURCE_TYPE").ok()}),
            )
        }
        _ => return Err(invalid()),
    };
    insert(
        rows,
        key,
        json!({"type":"Feature","geometry":g,"properties":attributes}),
    )
}

fn cursor(first: &Url, doc: &Value) -> Result<Option<Url>> {
    let links = doc["links"].as_array().ok_or_else(invalid)?;
    let mut next = links.iter().filter(|l| l["rel"] == "next");
    let Some(link) = next.next() else {
        return Ok(None);
    };
    let target = link["href"]
        .as_str()
        .filter(|s| s.len() <= 4096)
        .ok_or_else(invalid)?;
    let url = first.join(target).map_err(|_| invalid())?;
    if next.next().is_some()
        || url.origin() != first.origin()
        || url.path() != first.path()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid());
    }
    let mut fields: BTreeMap<_, _> = first.query_pairs().collect();
    let mut seen = false;
    for (name, val) in url.query_pairs() {
        if matches!(name.as_ref(), "cursor" | "offset") {
            if seen
                || val.is_empty()
                || val.len() > 1024
                || !val
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_+=/".contains(&b))
            {
                return Err(invalid());
            }
            seen = true;
        } else if fields.remove(&name) != Some(val) {
            return Err(invalid());
        }
    }
    if !seen || !fields.is_empty() {
        return Err(invalid());
    }
    Ok(Some(url))
}

#[derive(Default)]
struct Budget {
    bytes: u64,
    rows: usize,
    assets: Vec<ResolvedAsset>,
}
impl Budget {
    fn page(&mut self, cx: &mut StageContext<'_>, client: &Client<'_>, url: &Url) -> Result<Value> {
        let cap = MAX_BYTES.min(cx.limits().max_download_bytes);
        if self.assets.len() >= MAX_PAGES || self.bytes >= cap {
            return Err(invalid());
        }
        let response = ogc_features::get(cx, client, url.as_str(), (cap-self.bytes).min(4<<20) as usize)
            .map_err(|e| match e {
                SessionError::Cancelled => e,
                _ => AcquisitionFailure::Verify {
                    reason: "The public water service could not deliver a complete page within the reviewed limits. Narrow the area or dates and retry.".into(),
                }.into(),
            })?;
        let bytes = response.bytes.len() as u64;
        self.bytes += bytes;
        cx.bytes(self.bytes, None)?;
        self.assets.push(ResolvedAsset {
            location: without_query(url.as_str()),
            sha256: Some(crate::catalog_service::sha256_hex(&response.bytes)),
            bytes: Some(bytes),
            etag: None,
            last_modified: None,
            bbox: None,
            pinned: None,
            published_checksum: None,
            item: None,
        });
        serde_json::from_slice(&response.bytes).map_err(|_| invalid())
    }
    fn features(
        &mut self,
        cx: &mut StageContext<'_>,
        client: &Client<'_>,
        first: Url,
        arcgis: bool,
        mut accept: impl FnMut(&Value, &mut Records) -> Result<()>,
    ) -> Result<Records> {
        let mut records = Records::new();
        let mut next = Some(first.clone());
        let mut seen = BTreeSet::new();
        let mut received = 0;
        let mut matched = None;
        let mut last_object = None;
        while let Some(url) = next.take() {
            if !seen.insert(url.to_string()) {
                return Err(invalid());
            }
            let doc = self.page(cx, client, &url)?;
            if doc["type"] != "FeatureCollection"
                || !doc["error"].is_null()
                || !doc["crs"].is_null()
            {
                return Err(invalid());
            }
            let items = doc["features"].as_array().ok_or_else(invalid)?;
            self.rows += items.len();
            received += items.len();
            if self.rows > MAX_ROWS
                || ((!arcgis || doc.get("numberReturned").is_some())
                    && doc["numberReturned"].as_u64() != Some(items.len() as u64))
            {
                return Err(invalid());
            }
            if !doc["numberMatched"].is_null() {
                let total = doc["numberMatched"].as_u64().ok_or_else(invalid)?;
                if matched.replace(total).is_some_and(|n| n != total) || total > MAX_ROWS as u64 {
                    return Err(invalid());
                }
            }
            if arcgis {
                let top = doc.get("exceededTransferLimit");
                let nested = doc["properties"].get("exceededTransferLimit");
                if top.is_some() && nested.is_some() && top != nested {
                    return Err(invalid());
                }
                if let Some(v) = top.or(nested)
                    && v.as_bool().ok_or_else(invalid)?
                {
                    let mut url = first.clone();
                    url.query_pairs_mut()
                        .append_pair("resultOffset", &received.to_string());
                    next = Some(url);
                }
            } else {
                next = cursor(&first, &doc)?;
            }
            if next.is_some() && items.is_empty() {
                return Err(invalid());
            }
            for item in items {
                // Ordered ArcGIS offsets must advance. A provider ignoring
                // resultOffset must never appear to return a complete layer.
                if arcgis {
                    let fields = &item["properties"];
                    let object = fields
                        .get("OBJECTID")
                        .or_else(|| fields.get("objectid"))
                        .and_then(Value::as_u64)
                        .ok_or_else(invalid)?;
                    if last_object
                        .replace(object)
                        .is_some_and(|last| last >= object)
                    {
                        return Err(invalid());
                    }
                }
                if cx.cancelled() {
                    return Err(SessionError::Cancelled);
                }
                accept(item, &mut records)?;
            }
        }
        // USGS pages can overlap. Count distinct source IDs before joining
        // gaps. Raw rows still consume the budget and advance ArcGIS offsets,
        // whose object IDs must already be strictly increasing.
        let distinct = if arcgis { received } else { records.len() };
        if let Some(total) = matched
            && total != distinct as u64
        {
            return Err(AcquisitionFailure::Verify {
                reason: format!("The water service reported {total} matches but returned {distinct} distinct records. Narrow the area or dates and retry. No layer was added."),
            }
            .into());
        }
        Ok(records)
    }
}

impl AcquisitionRunner for WaterRunner {
    fn stages(&self) -> &'static [Stage] {
        &[
            Stage::ResolveRelease,
            Stage::Download,
            Stage::Verify,
            Stage::ClipWrite,
            Stage::AddLayer,
        ]
    }
    fn run(
        &self,
        plan: &AcquisitionPlan,
        d: &DatasetDescriptor,
        cx: &mut StageContext<'_>,
    ) -> Result<Delivered> {
        cx.enter(Stage::ResolveRelease)?;
        if !product(&d.id) || cx.checkpoint.is_some_and(|c| c.borrow().resuming()) {
            return Err(invalid());
        }
        let client = Client {
            credential: &plan.credential,
        };
        let source = Url::parse(&d.source_location).map_err(|_| invalid())?;
        let b = plan.area.bounds;
        let bbox = format!("{},{},{},{}", b.west, b.south, b.east, b.north);
        let mut budget = Budget::default();
        let mut rows;
        let mut detail = Vec::new();
        cx.enter(Stage::Download)?;
        if matches!(d.id.as_str(), STATIONS | READINGS) {
            let mut stations = source
                .join("/ogcapi/v1/collections/monitoring-locations/items")
                .map_err(|_| invalid())?;
            stations
                .query_pairs_mut()
                .append_pair("f", "json")
                .append_pair("bbox", &bbox)
                .append_pair("agency_code", "USGS")
                .append_pair("limit", "500");
            rows = budget.features(cx, &client, stations, false, |f, rows| {
                station(plan, f, rows)
            })?;
            detail.push(format!("{} distinct USGS stations", rows.len()));
            if rows.len() > 2000 {
                return Err(AcquisitionFailure::Verify {
                    reason: "Over 2,000 stations. Choose a smaller area.".into(),
                }
                .into());
            }
            if d.id == READINGS {
                let sites = rows;
                let selected = plan
                    .service_options
                    .as_ref()
                    .and_then(|o| o.water.as_ref())
                    .ok_or_else(invalid)?;
                if selected.station_ids.iter().any(|s| !sites.contains_key(s)) {
                    return Err(invalid());
                }
                let mut readings = source.clone();
                readings
                    .query_pairs_mut()
                    .append_pair("f", "json")
                    .append_pair("monitoring_location_id", &selected.station_ids.join(","))
                    .append_pair("parameter_code", &selected.parameter_code)
                    .append_pair("datetime", &selected.interval())
                    .append_pair("limit", "1000");
                rows = budget.features(cx, &client, readings, false, |f, rows| {
                    observation(f, selected, &sites, rows)
                })?;
                for site in &selected.station_ids {
                    if !rows
                        .values()
                        .any(|row| row["properties"]["station_id"] == *site)
                    {
                        let mut row = sites[site].clone();
                        // Source IDs cannot contain a colon. A local gap
                        // marker must never overwrite a real observation.
                        let gap = format!("gap:{site}");
                        let mut data = json!({
                            "water_id":gap,"observation_id":null,"parameter_code":selected.parameter_code,
                            "window_start":selected.start,"window_end":selected.end,
                            "time_series_id":null,"observed_time":null,"utc_offset":null,"utc_day":null,
                            "instant_us":null,"value":null,"unit_of_measure":null,"qualifier":null,
                            "approval_status":"No observations"
                        });
                        row["properties"]
                            .as_object_mut()
                            .unwrap()
                            .append(data.as_object_mut().unwrap());
                        insert(&mut rows, gap, row)?;
                    }
                }
                let missing = rows
                    .values()
                    .filter(|f| f["properties"]["value"].is_null())
                    .count();
                let provisional = rows
                    .values()
                    .filter(|f| f["properties"]["approval_status"] == "Provisional")
                    .count();
                detail.push(format!("{} · {missing} explicit gaps · {provisional} provisional. No interpolation or unit conversion.",selected.label()));
            }
        } else {
            let mut url = source.clone();
            let (fields, filter) = match d.id.as_str() {
                WBD => ("objectid,huc12,name,tnmid", "1=1"),
                FLOWLINES => (
                    "OBJECTID,id3dhp,gnisidlabel,featuretypelabel,workunitid",
                    "workunitid <> 'NHD'",
                ),
                LEGACY => (
                    "OBJECTID,id3dhp,gnisidlabel,featuretypelabel,workunitid",
                    "workunitid = 'NHD'",
                ),
                WETLANDS => ("OBJECTID,GlobalID,ATTRIBUTE,WETLAND_TYPE", "1=1"),
                IMAGERY => (
                    "OBJECTID,PROJECT_NAME,IMAGE_YR,IMAGE_DATE,SOURCE_TYPE",
                    "1=1",
                ),
                _ => return Err(invalid()),
            };
            url.query_pairs_mut()
                .append_pair("f", "geojson")
                .append_pair("where", filter)
                .append_pair("geometry", &bbox)
                .append_pair("geometryType", "esriGeometryEnvelope")
                .append_pair("inSR", "4326")
                .append_pair("outSR", "4326")
                .append_pair("returnGeometry", "true")
                .append_pair("returnZ", "false")
                .append_pair("outFields", fields)
                .append_pair(
                    "orderByFields",
                    if d.id == WBD { "objectid" } else { "OBJECTID" },
                )
                .append_pair("resultRecordCount", "100");
            rows = budget.features(cx, &client, url, true, |f, rows| context(&d.id, f, rows))?;
            detail.push(d.summary.clone());
            if d.id == IMAGERY {
                let years: BTreeSet<_> = rows
                    .values()
                    .filter_map(|r| r["properties"]["IMAGE_YR"].as_u64())
                    .collect();
                detail.push(format!(
                    "Image years for projects in the envelope: {years:?}"
                ));
            }
            if d.id == FLOWLINES && rows.is_empty() {
                return Err(AcquisitionFailure::Verify{reason:"No current 3DHP project flowlines in this area. Coverage may have gaps. Retired NHD requires a separate selection.".into()}.into());
            }
        }
        if rows.is_empty() {
            return Err(AcquisitionFailure::NoFeatures.into());
        }
        cx.enter(Stage::Verify)?;
        let count = rows.len() as u64;
        let data = serde_json::to_vec(
            &json!({"type":"FeatureCollection","features":rows.into_values().collect::<Vec<_>>()}),
        )?;
        if data.len() as u64 > MAX_BYTES {
            return Err(invalid());
        }
        let file = cx.staging().join("water.geojson");
        if let Some(c) = cx.checkpoint {
            super::checkpoint::require_space(cx.staging(), data.len() as u64)
                .map_err(super::transfer::failure)?;
            c.borrow_mut()
                .staged(data.len() as u64)
                .map_err(super::transfer::failure)?;
        }
        std::fs::write(&file, &data).map_err(|_| invalid())?;
        let info = carto_data::vector_info(&file).map_err(|_| invalid())?;
        if info.layers.len() != 1
            || info.layers[0].crs.is_none()
            || info.layers[0].feature_count as u64 != count
        {
            return Err(invalid());
        }
        detail.push(format!("{} verified pages", budget.assets.len()));
        Ok(Delivered {
            firms: None,
            file,
            lookout: None,
            assets: budget.assets,
            delivered_detail: Some(detail.join(" · ")),
            delivered_count: Some(count),
            duplicate_ids: vec![],
            transformations: vec!["Deduplicated only identical records sharing the source feature ID. Coordinates do not define identity.".into()],
            completeness: Completeness::Complete,
        })
    }
}
