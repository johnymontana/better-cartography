//! Verify a live ID roster before and after transfer. Split truncated
//! batches, never publish partial pages. Values remain publisher values.
use super::{AcquisitionFailure, AcquisitionRunner, Delivered, StageContext};
use crate::SessionError;
use crate::catalog_service::{arcgis::*, document_asset};
use carto_catalog::{
    AcquisitionPlan, ArcgisLayer, Completeness, DatasetDescriptor, GeographicBounds, Geometry,
    ResolvedAsset, ServiceEndpoint, Stage,
};
use carto_data::http::HttpRequest;
use serde_json::Value;
use std::collections::BTreeSet;
use std::io::Write;

pub(crate) struct ArcgisRunner;
fn io_error(_: std::io::Error) -> SessionError {
    fail("Could not write the private staging copy. Check available disk space.")
}
fn fail(reason: &str) -> SessionError {
    AcquisitionFailure::Verify {
        reason: format!("Incomplete ArcGIS snapshot. {reason} Nothing was added."),
    }
    .into()
}

struct Transfer<'a, 'b> {
    cx: &'a mut StageContext<'b>,
    size: u64,
    assets: Vec<ResolvedAsset>,
}

impl Transfer<'_, '_> {
    fn get(&mut self, url: &str) -> Result<Value, SessionError> {
        if self.assets.len() >= MAX_REQUESTS {
            return Err(fail("Request limit reached. Reduce the area."));
        }
        let remaining = self
            .cx
            .limits()
            .max_download_bytes
            .saturating_sub(self.size);
        let limit = remaining.min(PAGE_BYTES as u64) as usize;
        if limit == 0 {
            return Err(fail("Download limit reached. Reduce the area."));
        }
        let reply = self.cx.fetch_same_origin(HttpRequest {
            url,
            range: None,
            if_match: None,
            bearer: self.cx.bearer_for(url),
            limit,
            timeout: self.cx.limits().request_timeout,
        })?;
        self.size += reply.bytes.len() as u64;
        self.cx.bytes(self.size, None)?;
        if self.cx.stage != Stage::Download
            && let Some(cache) = self.cx.checkpoint
        {
            // Both roster checks and layer documents share the job's
            // metadata allowance, including errors and repeated checks.
            cache
                .borrow_mut()
                .metadata_payload(reply.bytes.len() as u64)
                .map_err(super::transfer::failure)?;
        }
        let body = response(&reply)?;
        let mut asset = document_asset(url, &reply);
        asset.etag = None;
        asset.last_modified = None;
        self.assets.push(asset);
        Ok(body)
    }
    fn metadata(&mut self, endpoint: &ServiceEndpoint) -> Result<(), SessionError> {
        self.get(&metadata(&endpoint.service_url))?;
        if self.assets.last().and_then(|a| a.sha256.as_ref())
            != endpoint.capabilities.sha256.as_ref()
        {
            return Err(fail("Layer metadata changed. Inspect the layer again."));
        }
        Ok(())
    }
    fn roster(
        &mut self,
        base: &str,
        area: &str,
        layer: &ArcgisLayer,
    ) -> Result<Vec<i64>, SessionError> {
        let n = count(&self.get(&count_url(base, area))?)?;
        if n > MAX_IDS as u64 {
            return Err(fail("Over 50,000 matches. Reduce the area."));
        }
        ids(&self.get(&ids_url(base, area))?, &layer.object_id, n)
    }
}

fn ids(body: &Value, key: &str, n: u64) -> Result<Vec<i64>, SessionError> {
    let bad = || {
        fail(
            "Expected one distinct object ID for every match. Check for changes or a transfer limit.",
        )
    };
    if n == 0
        && !exceeded(body)
        && body["objectIdFieldName"] == key
        && body.get("objectIds").is_some_and(Value::is_null)
    {
        return Ok(Vec::new());
    }
    let mut result = BTreeSet::new();
    let values = body["objectIds"].as_array().ok_or_else(bad)?;
    if exceeded(body) || body["objectIdFieldName"] != key || values.len() as u64 != n {
        return Err(bad());
    }
    for v in values {
        if !result.insert(v.as_i64().ok_or_else(bad)?) {
            return Err(bad());
        }
    }
    Ok(result.into_iter().collect())
}

fn valid_geometry(g: &Value, expected: &Geometry) -> bool {
    fn valid_coords(v: &Value, depth: usize, ring: bool) -> bool {
        let Some(a) = v.as_array() else { return false };
        if depth == 0 {
            return a.len() == 2
                && a[0].as_f64().is_some_and(|v| (-180.0..=180.0).contains(&v))
                && a[1].as_f64().is_some_and(|v| (-90.0..=90.0).contains(&v));
        }
        !a.is_empty()
            && (depth != 1 || (a.len() >= 2 && (!ring || (a.len() >= 4 && a.first() == a.last()))))
            && a.iter().all(|p| valid_coords(p, depth - 1, ring))
    }
    let depth = match (expected, g["type"].as_str()) {
        (Geometry::Points, Some("Point")) => 0,
        (Geometry::Lines, Some("LineString")) => 1,
        (Geometry::Lines, Some("MultiLineString")) | (Geometry::Polygons, Some("Polygon")) => 2,
        (Geometry::Polygons, Some("MultiPolygon")) => 3,
        _ => return false,
    };
    valid_coords(
        &g["coordinates"],
        depth,
        matches!(expected, Geometry::Polygons),
    )
}

fn bbox(b: GeographicBounds) -> String {
    format!(
        "&geometry={},{},{},{}&geometryType=esriGeometryEnvelope&inSR=4326&spatialRel=esriSpatialRelIntersects",
        b.west, b.south, b.east, b.north
    )
}

#[derive(Default)]
struct Rows {
    count: usize,
    nulls: usize,
    global: BTreeSet<String>,
}
impl Rows {
    fn batch(
        &mut self,
        writer: &mut impl Write,
        page: &Value,
        requested: &[i64],
        d: &DatasetDescriptor,
        layer: &ArcgisLayer,
    ) -> Result<(), SessionError> {
        let bad = || {
            fail(
                "Unexpected, repeated or missing ID or field. The layer may have changed between batches.",
            )
        };
        let features = page["features"].as_array().ok_or_else(bad)?;
        if !geographic_collection(page) || features.len() != requested.len() {
            return Err(bad());
        }
        let mut expected: BTreeSet<_> = requested.iter().copied().collect();
        for feature in features {
            if feature["type"] != "Feature" {
                return Err(bad());
            }
            let p = feature["properties"].as_object().ok_or_else(bad)?;
            let id = p
                .get(&layer.object_id)
                .and_then(Value::as_i64)
                .ok_or_else(bad)?;
            if !expected.remove(&id)
                || p.len() != d.columns.len()
                || feature
                    .get("id")
                    .is_some_and(|v| v.as_i64() != Some(id) && v.as_str() != Some(&id.to_string()))
            {
                return Err(bad());
            }
            for col in &d.columns {
                let value = p.get(&col.name).ok_or_else(bad)?;
                if !value.is_null()
                    && !match col.data_type.as_str() {
                        "esriFieldTypeString" | "esriFieldTypeGlobalID" | "esriFieldTypeGUID" => {
                            value.is_string()
                        }
                        "esriFieldTypeDouble" | "esriFieldTypeSingle" => value.is_number(),
                        _ => value.as_i64().is_some(),
                    }
                {
                    return Err(bad());
                }
            }
            if let Some(key) = &layer.global_id {
                let global = p[key].as_str().ok_or_else(bad)?;
                let gid = uuid::Uuid::parse_str(global).map_err(|_| bad())?;
                if gid.is_nil() || !self.global.insert(gid.to_string()) {
                    return Err(bad());
                }
            }
            let geometry = feature.get("geometry").ok_or_else(bad)?;
            if geometry.is_null() {
                self.nulls += 1;
            } else if !valid_geometry(geometry, &d.geometry) {
                return Err(fail("Unsupported, invalid or non-2D geometry."));
            }
            if self.count > 0 {
                writer.write_all(b",").map_err(io_error)?;
            }
            // Drop foreign members, including any links or server-side FID.
            serde_json::to_writer(
                &mut *writer,
                &serde_json::json!({"type":"Feature","geometry":geometry,"properties":p}),
            )?;
            self.count += 1;
        }
        Ok(())
    }
}

impl AcquisitionRunner for ArcgisRunner {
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
    ) -> Result<Delivered, SessionError> {
        if cx.checkpoint.is_some_and(|c| c.borrow().resuming()) {
            return Err(fail(
                "Live IDs cannot be resumed. Review the plan and choose Start Over.",
            ));
        }
        let ep = d
            .service
            .as_ref()
            .ok_or_else(|| fail("Inspect the layer again."))?;
        let layer = ep
            .arcgis
            .as_ref()
            .ok_or_else(|| fail("Missing layer details."))?;
        let base = &ep.service_url;
        let area = bbox(plan.area.bounds);
        let fields = d
            .columns
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>()
            .join(",");
        let batch = ep.page_size.clamp(1, MAX_BATCH) as usize;
        let mut t = Transfer {
            cx,
            size: 0,
            assets: vec![],
        };
        t.cx.enter(Stage::ResolveRelease)?;
        t.metadata(ep)?;
        let start = t.roster(base, &area, layer)?;
        if start.is_empty() {
            return Err(AcquisitionFailure::NoFeatures.into());
        }
        if start.len().div_ceil(batch) + 6 > MAX_REQUESTS {
            return Err(fail("Too many pages. Reduce the area."));
        }
        let file = t.cx.staging().join("arcgis.geojson");
        let mut writer = super::ogc_features::MergedOutput::buffered(
            std::fs::File::create(&file).map_err(io_error)?,
            t.cx,
            0,
        );
        writer
            .write_all(br#"{"type":"FeatureCollection","features":["#)
            .map_err(io_error)?;
        let mut rows = Rows::default();
        t.cx.enter(Stage::Download)?;
        let mut batches = start.chunks(batch).rev().collect::<Vec<_>>();
        while let Some(ids) = batches.pop() {
            let names = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
            let page = t.get(&feature_url(base, &fields, &names))?;
            if exceeded(&page) {
                if ids.len() == 1 {
                    return Err(fail(
                        "Transfer limit on a single feature. Select fewer fields.",
                    ));
                }
                let (left, right) = ids.split_at(ids.len() / 2);
                batches.extend([right, left]);
                continue;
            }
            rows.batch(&mut writer, &page, ids, d, layer)?;
        }
        writer.write_all(b"]}").map_err(io_error)?;
        writer.flush().map_err(io_error)?;
        drop(writer);
        t.cx.enter(Stage::Verify)?;
        if t.roster(base, &area, layer)? != start || rows.count != start.len() {
            return Err(fail(
                "The IDs changed between pages. Inspect the layer again.",
            ));
        }
        t.metadata(ep)?;
        if rows.nulls == rows.count {
            return Err(fail("Every matching row has null geometry."));
        }
        let transformations = vec![
            format!(
                "{} layer {}. Item {} by {}. Native WKID {}. GET envelope intersects, EPSG:4326, GeoJSON with fields {fields}.",
                layer.server,
                layer.layer_id,
                layer.item_id.as_deref().unwrap_or("direct URL"),
                layer.owner.as_deref().unwrap_or("not supplied"),
                layer.wkid
            ),
            format!(
                "{} distinct object IDs, {} null geometries before clipping. {} requests, batches up to {batch}. Codes and epoch milliseconds retained. ID roster and metadata checked twice. A live read may miss concurrent value edits.",
                rows.count,
                rows.nulls,
                t.assets.len()
            ),
        ];
        Ok(Delivered {
            lookout: None,
            file,
            assets: t.assets,
            delivered_detail: None,
            delivered_count: Some(rows.count as u64),
            duplicate_ids: vec![],
            transformations,
            completeness: Completeness::Complete,
        })
    }
}
