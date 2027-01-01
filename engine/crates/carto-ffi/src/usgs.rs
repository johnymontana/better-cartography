//! Find USGS 3DEP elevation products for an area (#354) through the FFI,
//! as JSON text like the other catalog calls: the search reads The National
//! Map off the engine lock, then stores its selection under the lock,
//! briefly. Cancel uses Connect a Service's [`ServiceDescribeControl`]: a
//! cancel that comes first stores nothing.

use std::sync::Arc;

use carto_session::{AcquisitionLimits, ElevationProductQuery, SessionError};

use crate::catalog::ServiceDescribeControl;
use crate::{Engine, EngineError};

#[uniffi::export]
impl Engine {
    /// Search The National Map: `request_json` is an
    /// `ElevationProductQuery` (`{"dataset_id": "usgs.3dep-1as", "area":
    /// {"kind": "map_extent"}, "accept": []}`); the reply is the
    /// `ElevationProductSearch` JSON, with `stored` true when its selection
    /// became the dataset's release (so `catalog_plan` plans those files).
    /// Nothing reaches the document.
    pub fn catalog_query_elevation_products(
        &self,
        request_json: String,
    ) -> Result<String, EngineError> {
        self.catalog_query_elevation_products_cancellable(
            request_json,
            ServiceDescribeControl::new(),
        )
    }

    /// [`catalog_query_elevation_products`](Self::catalog_query_elevation_products)
    /// that `control.cancel()` stops: the request in flight ends, and once
    /// cancelled nothing is stored, even when the search had finished. A
    /// cancelled search is `EngineError::Failed("cancelled")`.
    pub fn catalog_query_elevation_products_cancellable(
        &self,
        request_json: String,
        control: Arc<ServiceDescribeControl>,
    ) -> Result<String, EngineError> {
        let query: ElevationProductQuery = serde_json::from_str(&request_json)
            .map_err(|e| EngineError::Failed(format!("elevation products request: {e}")))?;
        let prepared = self.with(|s| s.prepare_elevation_query(query))?;
        let search = carto_session::query_elevation_products(
            &prepared,
            &AcquisitionLimits::default(),
            &control.cancelled,
        )
        .map_err(EngineError::from)?;
        let search = self.with(|s| {
            // Checked under the lock: a cancel that came first stores nothing.
            if control.is_cancelled() {
                return Err(SessionError::Cancelled);
            }
            s.catalog_add_elevation_products(search)
        })?;
        serde_json::to_string(&search).map_err(|e| EngineError::from(SessionError::from(e)))
    }

    /// Debug QA and tests only: search The National Map at
    /// `<url>/api/v1/products` and read every USGS file from `url`
    /// (`http://127.0.0.1:PORT`), or restore both (`None`).
    pub fn set_catalog_usgs_base_url(&self, url: Option<String>) -> Result<(), EngineError> {
        self.with(|s| s.set_catalog_usgs_base_url(url.as_deref()))
    }
}

#[cfg(test)]
mod tests {
    use carto_session::{ElevationProductSearch, GeographicBounds, tnm_products_url};
    use carto_testkit::catalog::fixtures::{read, service_document};
    use carto_testkit::catalog::server::{FaultServer, Resource};
    use serde_json::json;

    use crate::Engine;
    use crate::catalog::ServiceDescribeControl;

    /// Search off the lock, store under it; the plan then names the
    /// selection and the add runs; a cancelled search stores nothing.
    #[test]
    fn catalog_ffi_queries_elevation_products_off_lock() {
        let server = FaultServer::start();
        let base = server.base_url();
        let area = GeographicBounds {
            west: -99.998,
            south: 40.4965,
            east: -99.996,
            north: 40.4995,
        };
        let api = format!("{base}/api/v1/products");
        let one = "National Elevation Dataset (NED) 1 arc-second";
        let route = |offset| {
            tnm_products_url(&api, one, &area, offset)
                .strip_prefix(&base)
                .unwrap()
                .to_string()
        };
        let page = |n: u32| service_document(&format!("tnm/products-1as-page-{n}.json"), &base);
        let json_resource = |b: Vec<u8>| Resource::new(b, "\"p\"", "application/json");
        server.set_resource(&route(0), json_resource(page(1)));
        server.set_resource(&route(2), json_resource(page(2)));
        server.set_resource(
            "/StagedProducts/Elevation/1/TIFF/historical/n41w100/USGS_1_n41w100_20240101.tif",
            Resource::new(read("raster/dem-4269-1as.tif"), "\"dem\"", "image/tiff"),
        );
        let engine = Engine::new();
        engine
            .set_catalog_usgs_base_url(Some(base.clone()))
            .unwrap();
        let request = json!({
            "dataset_id": "usgs.3dep-1as",
            "area": {"kind": "place", "name": "Typed", "provider": "manual",
                     "bounds": {"west": -99.998, "south": 40.4965,
                                "east": -99.996, "north": 40.4995}},
        })
        .to_string();

        // Cancelled first: nothing stored.
        let control = ServiceDescribeControl::new();
        control.cancel();
        assert!(
            engine
                .catalog_query_elevation_products_cancellable(request.clone(), control)
                .is_err()
        );
        let unpinned = engine.catalog_describe("usgs.3dep-1as".into()).unwrap();
        assert!(unpinned.contains("\"id\":\"unpinned\""), "{unpinned}");

        let reply = engine
            .catalog_query_elevation_products(request.clone())
            .unwrap();
        let found: ElevationProductSearch = serde_json::from_str(&reply).unwrap();
        assert!(found.stored);
        let release = found.selection.unwrap().release.id;
        let mut plan_request: serde_json::Value = serde_json::from_str(&request).unwrap();
        plan_request.as_object_mut().unwrap().remove("accept");
        let plan = engine.catalog_plan(plan_request.to_string()).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&plan).unwrap();
        assert_eq!(parsed["release"]["id"], release);
        assert_eq!(parsed["acquirable"], true, "{plan}");
    }
    #[test]
    fn catalog_ffi_boulder_project_choice_and_refusal() {
        use carto_testkit::catalog::usgs_project as fx;
        let server = FaultServer::start();
        let [west, south, east, north] = fx::NEAR;
        let bounds = GeographicBounds {
            west,
            south,
            east,
            north,
        };
        fx::serve(
            &server,
            &tnm_products_url("/api/v1/products", fx::TNM, &bounds, 0),
            true,
            false,
        );
        let engine = Engine::new();
        engine
            .set_catalog_usgs_base_url(Some(server.base_url()))
            .unwrap();
        let request = json!({"dataset_id":fx::DATASET,
            "area":{"kind":"place","name":"Boulder","provider":"manual","bounds":bounds}});
        let mut query = request.clone();
        let mut plan = request.clone();
        plan["clip"] = true.into();
        let search = |query: &serde_json::Value| -> ElevationProductSearch {
            serde_json::from_str(
                &engine
                    .catalog_query_elevation_products(query.to_string())
                    .unwrap(),
            )
            .unwrap()
        };
        assert_eq!(search(&query).surveys.len(), 2);
        let preview = || -> serde_json::Value {
            serde_json::from_str(&engine.catalog_plan(plan.to_string()).unwrap()).unwrap()
        };
        assert_eq!(preview()["acquirable"], false);
        query["project_id"] = fx::PROJECT.into();
        query["utm_zone"] = 14.into();
        assert!(!search(&query).stored);
        query["utm_zone"] = 13.into();
        let selected = search(&query).selection.unwrap();
        let tile = selected.assets[0]
            .item
            .as_ref()
            .unwrap()
            .survey
            .as_ref()
            .unwrap();
        assert_eq!(tile.acquired_from, "2023-07-26");
        assert_eq!(tile.footprint.project_id, fx::PROJECT);
        let n = server.requests().len();
        assert_eq!(preview()["release"]["id"], selected.release.id);
        assert_eq!(preview()["transfer"]["unit"], "cog_window");
        assert_eq!(server.requests().len(), n);
    }

    #[test]
    fn catalog_ffi_s1m_plan_and_refusal() {
        use carto_testkit::catalog::usgs_seamless as fx;
        let server = FaultServer::start();
        let [west, south, east, north] = fx::AREA;
        let bounds = GeographicBounds {
            west,
            south,
            east,
            north,
        };
        fx::serve(
            &server,
            &tnm_products_url("/api/v1/products", fx::TNM, &bounds, 0),
            true,
        );
        let engine = Engine::new();
        engine
            .set_catalog_usgs_base_url(Some(server.base_url()))
            .unwrap();
        let mut request = json!({"dataset_id":fx::DATASET,
            "area":{"kind":"place","name":"Florida","provider":"manual","bounds":bounds}});
        let mut wrong = request.clone();
        wrong["project_id"] = "Wrong".into();
        assert!(
            engine
                .catalog_query_elevation_products(wrong.to_string())
                .is_err()
        );
        assert!(server.requests().is_empty());
        let search: ElevationProductSearch = serde_json::from_str(
            &engine
                .catalog_query_elevation_products(request.to_string())
                .unwrap(),
        )
        .unwrap();
        assert!(search.stored && search.surveys.is_empty());
        let selected = search.selection.unwrap();
        assert_eq!(selected.assets.len(), 2);
        for (tile, x, kind) in [
            (0, 1519999, "blend"),
            (1, 1520000, "backfill"),
            (1, 1520009, "unknown"),
        ] {
            let record = selected.assets[tile]
                .item
                .as_ref()
                .unwrap()
                .seamless
                .as_ref()
                .unwrap();
            let cell = record.cell(x, 445000).unwrap();
            assert_eq!(json!(cell.kind), kind);
            assert_eq!(record.verified_bytes - record.listed_bytes, 12);
        }
        let n = server.requests().len();
        request["clip"] = true.into();
        let plan: serde_json::Value =
            serde_json::from_str(&engine.catalog_plan(request.to_string()).unwrap()).unwrap();
        assert_eq!(plan["release"]["id"], selected.release.id);
        assert_eq!(plan["transfer"]["unit"], "cog_window");
        assert_eq!(server.requests().len(), n);
    }
}
