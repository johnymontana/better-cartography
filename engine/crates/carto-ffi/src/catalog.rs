//! The data catalog through the FFI (#51, ADR 0014): search, describe and
//! plan over the bundled descriptors, as JSON text like
//! `describe_capability`. Swift (#52) decodes the replies with Codable types
//! mirroring `schemas/catalog.schema.json`, so no UniFFI record mirrors them.
//! All three are offline inspections: nothing is sent and nothing commits.
//! `catalog_acquisition_run` (#336) runs a reviewed plan as a cancellable
//! network job off the engine lock. `set_catalog_credential`,
//! `remove_catalog_credential` and `catalog_connections` (#338) manage the
//! process's connection profiles.

use std::sync::Arc;

use carto_session::{
    AcquisitionOptions, AcquisitionPlan, CatalogSearchRequest, ConnectionProfile, JobRequest,
    MemoryCredentialStore, PlanRequest, SessionError, Started,
};

use crate::{Engine, EngineError};

fn invalid(what: &str, e: serde_json::Error) -> EngineError {
    EngineError::Failed(format!("{what}: {e}"))
}

fn encoded(result: serde_json::Result<String>) -> Result<String, EngineError> {
    result.map_err(|e| EngineError::from(SessionError::from(e)))
}

/// Owned by a qualification run, isolated from every open map.
#[derive(uniffi::Object)]
pub struct CatalogReplayIndex(std::sync::Mutex<carto_session::CatalogReplay>);

impl CatalogReplayIndex {
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, carto_session::CatalogReplay>, EngineError> {
        self.0
            .lock()
            .map_err(|_| EngineError::Failed("The catalog replay stopped.".into()))
    }
}

#[uniffi::export]
impl CatalogReplayIndex {
    #[uniffi::constructor]
    pub fn new(rows: u32) -> Result<Arc<Self>, EngineError> {
        Ok(Arc::new(Self(std::sync::Mutex::new(
            carto_session::CatalogReplay::new(rows)?,
        ))))
    }

    pub fn questions_json(&self) -> String {
        carto_session::CatalogReplay::QUESTIONS.to_owned()
    }

    pub fn rejected_requests(&self) -> Result<u64, EngineError> {
        Ok(self.lock()?.rejected_requests())
    }

    pub fn catalog_search(&self, request_json: String) -> Result<String, EngineError> {
        let request: CatalogSearchRequest =
            serde_json::from_str(&request_json).map_err(|e| invalid("catalog replay", e))?;
        let page = self.lock()?.search(request)?;
        encoded(serde_json::to_string(&page))
    }
}

#[uniffi::export]
impl Engine {
    pub fn catalog_outdoors(&self) -> Result<String, EngineError> {
        let report = self.with(|s| Ok(s.catalog_outdoors()))?;
        encoded(serde_json::to_string(&report))
    }

    pub fn catalog_inspect_outdoor(
        &self,
        source: String,
        control: Arc<ServiceDescribeControl>,
    ) -> Result<String, EngineError> {
        let review =
            carto_session::outdoors::inspect(&source, &Default::default(), &control.cancelled)?;
        let report = self.with(|s| {
            if control.is_cancelled() {
                return Err(SessionError::Cancelled);
            }
            s.catalog_record_outdoor(review)?;
            Ok(s.catalog_outdoors())
        })?;
        encoded(serde_json::to_string(&report))
    }

    /// Explicit host inspection of a confirmed portal item and service.
    pub fn catalog_arcgis_inspect(
        &self,
        item_json: String,
        control: Arc<ServiceDescribeControl>,
    ) -> Result<String, EngineError> {
        let item = serde_json::from_str(&item_json)
            .map_err(|_| EngineError::Failed("Invalid ArcGIS item request.".into()))?;
        let reviewed =
            carto_session::inspect_arcgis(&item, &Default::default(), &control.cancelled)?;
        self.with(|s| {
            if control.is_cancelled() {
                return Err(SessionError::Cancelled);
            }
            s.catalog_add_service(reviewed.clone())
        })?;
        encoded(serde_json::to_string(&reviewed))
    }

    pub fn catalog_arcgis_access(&self, terms: String) -> Result<String, EngineError> {
        let access = self.with(|s| s.catalog_arcgis_access(&terms))?;
        encoded(serde_json::to_string(&access))
    }

    /// The host may offer these bounds for local review. No network access.
    pub fn catalog_directory_view_bounds(
        &self,
        extent_json: String,
    ) -> Result<String, EngineError> {
        let extent = serde_json::from_str(&extent_json)
            .map_err(|_| EngineError::Failed("Invalid view extent.".into()))?;
        let bounds = self.with(|s| s.catalog_directory_view_bounds(extent))?;
        encoded(serde_json::to_string(&bounds))
    }

    /// Read cached metadata without any network authority.
    pub fn catalog_directory_lookup(
        &self,
        query_json: String,
        offset: u32,
        saved: bool,
    ) -> Result<String, EngineError> {
        let query = serde_json::from_str(&query_json)
            .map_err(|_| EngineError::Failed("Invalid public catalog query.".into()))?;
        let page = carto_session::catalog_directory::lookup(&query, offset, saved)?;
        encoded(serde_json::to_string(&page))
    }

    /// Explicit user approval for this page only. Do not take the session lock.
    pub fn catalog_directory_search_online(
        &self,
        query_json: String,
        offset: u32,
        control: Arc<ServiceDescribeControl>,
    ) -> Result<String, EngineError> {
        let query = serde_json::from_str(&query_json)
            .map_err(|_| EngineError::Failed("Invalid public catalog query.".into()))?;
        #[cfg(feature = "mac-smoke")]
        let page = carto_session::catalog_directory::search_online_smoke(
            &query,
            offset,
            &control.cancelled,
        )?;
        #[cfg(not(feature = "mac-smoke"))]
        let page =
            carto_session::catalog_directory::search_online(&query, offset, &control.cancelled)?;
        encoded(serde_json::to_string(&page))
    }

    pub fn catalog_directory_save(
        &self,
        distribution_id: String,
        saved: bool,
    ) -> Result<(), EngineError> {
        Ok(carto_session::catalog_directory::save_distribution(
            &distribution_id,
            saved,
        )?)
    }

    pub fn catalog_gebco_evidence(&self, layer_id: String) -> Result<String, EngineError> {
        let evidence = self.with(|s| s.gebco_evidence(&layer_id))?;
        encoded(serde_json::to_string(&evidence))
    }

    pub fn catalog_export_gebco(&self, layer_id: String, path: String) -> Result<(), EngineError> {
        self.with(|s| s.export_gebco(&layer_id, std::path::Path::new(&path)))
    }

    pub fn catalog_firms(
        &self,
        dataset_id: String,
        layer_id: Option<String>,
    ) -> Result<String, EngineError> {
        let report = self.with(|s| s.catalog_firms(&dataset_id, layer_id.as_deref()))?;
        encoded(serde_json::to_string(&report))
    }

    pub fn catalog_registry_status(&self, dataset_id: String) -> Result<String, EngineError> {
        let report = self.with(|s| s.catalog_registry_status(&dataset_id))?;
        encoded(serde_json::to_string(&report))
    }

    pub fn catalog_registry_review(
        &self,
        dataset_id: String,
        file: Option<String>,
        approval: Option<String>,
    ) -> Result<String, EngineError> {
        let report = self.with(|s| {
            s.catalog_registry_review(
                &dataset_id,
                file.as_deref().map(std::path::Path::new),
                approval.as_deref(),
            )
        })?;
        encoded(serde_json::to_string(&report))
    }

    pub fn catalog_acs_describe(&self, request_json: String) -> Result<String, EngineError> {
        let request = serde_json::from_str(&request_json)
            .map_err(|_| EngineError::Failed("Choose ACS fields without credentials.".into()))?;
        let status = self.with(|s| s.catalog_acs_describe(request))?;
        encoded(serde_json::to_string(&status))
    }

    /// Explicit user action only. The network call runs outside the session lock.
    pub fn catalog_acs_preview(
        &self,
        request_json: String,
        layer_id: String,
        example: bool,
        authorize: bool,
        control: Arc<ServiceDescribeControl>,
    ) -> Result<String, EngineError> {
        let request = serde_json::from_str(&request_json)
            .map_err(|_| EngineError::Failed("Choose ACS fields without credentials.".into()))?;
        let source = if example {
            carto_session::acs::Source::Example
        } else {
            carto_session::acs::Source::Api
        };
        let fetch = self.with(|s| s.prepare_acs_fetch(request, &layer_id, source, authorize))?;
        let response = fetch
            .run_cancellable(&control.cancelled)
            .map_err(EngineError::from)?;
        let review = self.with(|s| {
            if control.is_cancelled() {
                return Err(SessionError::Cancelled);
            }
            s.preview_acs(response)
        })?;
        encoded(serde_json::to_string(&review))
    }

    /// The review identifier can only apply the retained in-memory preview.
    pub fn catalog_acs_apply(
        &self,
        admission: Arc<crate::NativeEditAdmission>,
        review_id: String,
    ) -> Result<String, EngineError> {
        let result = self.with_native_edit(&admission, |s| s.apply_acs(&review_id))?;
        encoded(serde_json::to_string(&result))
    }

    /// Offline product and statistics key review. Never contacts the provider.
    pub fn catalog_census_review(&self, request_json: String) -> Result<String, EngineError> {
        let request = serde_json::from_str(&request_json).map_err(|_| {
            EngineError::Failed(
                "Expected a Census boundary request and optional table metadata.".into(),
            )
        })?;
        let result = self.with(|s| s.catalog_census_review(request))?;
        encoded(serde_json::to_string(&result))
    }

    /// Only the QA loopback origin is accepted. Digest checks always run.
    pub fn set_catalog_census_base_url(&self, url: Option<String>) -> Result<(), EngineError> {
        self.with(|s| s.set_catalog_census_base_url(url.as_deref()))
    }

    pub fn catalog_osm(&self, request_json: String) -> Result<String, EngineError> {
        let request = serde_json::from_str(&request_json).map_err(|e| invalid("OSM review", e))?;
        let result = self.with(|s| s.catalog_osm(request))?;
        encoded(serde_json::to_string(&result))
    }

    /// Host-only file selection. No path enters a plan or Assistant tool.
    pub fn catalog_osm_files(
        &self,
        paths: Vec<String>,
        preset: String,
        confirm_odbl: bool,
    ) -> Result<String, EngineError> {
        let preset = serde_json::from_value(serde_json::Value::String(preset))
            .map_err(|e| invalid("OSM preset", e))?;
        let owner = self.with(|s| Ok(s.document_id()))?;
        let prepared = carto_session::Session::prepare_osm_files(
            paths.into_iter().map(Into::into).collect(),
            preset,
            confirm_odbl,
        )?;
        let result = self.with(|s| {
            if s.document_id() != owner {
                return Err(SessionError::Other(
                    "The document changed. Choose the PBF files again.".into(),
                ));
            }
            Ok(s.install_osm_files(prepared))
        })?;
        encoded(serde_json::to_string(&result))
    }

    pub fn catalog_lookout_inventory(&self) -> Result<String, EngineError> {
        let rows = self.with(|s| s.catalog_lookout_inventory(None))?;
        encoded(serde_json::to_string(&rows))
    }

    pub fn catalog_layer_lookout_inventory(&self, layer_id: String) -> Result<String, EngineError> {
        let rows = self.with(|s| s.catalog_lookout_inventory(Some(&layer_id)))?;
        encoded(serde_json::to_string(&rows))
    }

    /// A catalog search: `request_json` is a `CatalogSearchRequest`
    /// (`{"text": …, "area": {"kind": "map_extent"} | null, "limit": 20,
    /// "offset": 0}`), the reply a `SearchPage`.
    pub fn catalog_search(&self, request_json: String) -> Result<String, EngineError> {
        let request: CatalogSearchRequest = serde_json::from_str(&request_json)
            .map_err(|e| invalid("catalog search request", e))?;
        let page = self.with(|s| s.catalog_search(request))?;
        encoded(serde_json::to_string(&page))
    }

    /// One bundled `DatasetDescriptor` as JSON; fails for an unknown id.
    pub fn catalog_describe(&self, dataset_id: String) -> Result<String, EngineError> {
        let descriptor = self.with(|s| s.catalog_describe(&dataset_id))?;
        encoded(serde_json::to_string(&descriptor))
    }

    /// Inspect global terrain choices and split review bounds without downloading.
    pub fn catalog_terrain_options(&self, request_json: String) -> Result<String, EngineError> {
        let request =
            serde_json::from_str(&request_json).map_err(|e| invalid("terrain options", e))?;
        let options = self.with(|s| s.catalog_terrain_options(request))?;
        encoded(serde_json::to_string(&options))
    }

    /// Freeze a reviewed terrain transfer with an explicit body ceiling.
    pub fn catalog_terrain_plan(
        &self,
        request_json: String,
        max_download_bytes: u64,
    ) -> Result<String, EngineError> {
        let request =
            serde_json::from_str(&request_json).map_err(|e| invalid("terrain plan", e))?;
        let plan = self.with(|s| s.catalog_plan_with_limit(request, Some(max_download_bytes)))?;
        encoded(serde_json::to_string(&plan))
    }

    /// An `AcquisitionPlan` for `request_json`, a `PlanRequest`
    /// (`{"dataset_id": …, "area": {"kind": "current_view", "extent": …}}`);
    /// the area is frozen at the document's current revision.
    pub fn catalog_plan(&self, request_json: String) -> Result<String, EngineError> {
        let request: PlanRequest =
            serde_json::from_str(&request_json).map_err(|e| invalid("catalog plan request", e))?;
        let plan = self.with(|s| s.catalog_plan(request))?;
        encoded(serde_json::to_string(&plan))
    }

    /// Read-only recipe for a new, independent edition. Sends nothing.
    pub fn catalog_swiss_refresh(&self, layer_id: String) -> Result<String, EngineError> {
        let request = self.with(|s| s.swiss_refresh_request(&layer_id))?;
        encoded(serde_json::to_string(&request))
    }

    /// Host only, after the user approves sending the area for survey discovery.
    pub fn catalog_swiss_find(
        &self,
        request_json: String,
        control: Arc<ServiceDescribeControl>,
    ) -> Result<String, EngineError> {
        let request: PlanRequest = serde_json::from_str(&request_json)
            .map_err(|_| EngineError::Failed("Invalid swissALTI3D survey options.".into()))?;
        let search = self.with(|s| s.prepare_swiss_search(request))?;
        let request = search.run(&control.cancelled).map_err(EngineError::from)?;
        let plan = self.with(|s| {
            if control.is_cancelled() {
                return Err(carto_session::SessionError::Cancelled);
            }
            s.finish_swiss_search(search.area(), request)
        })?;
        encoded(serde_json::to_string(&plan))
    }

    /// Offline names use their own index. Hold no engine lock during disk I/O.
    pub fn catalog_place_query(&self, query_json: String) -> Result<String, EngineError> {
        let query = serde_json::from_str(&query_json)
            .map_err(|_| EngineError::Failed("Invalid place query.".into()))?;
        let store = self.with_infallible(|s| s.catalog_place_store());
        encoded(serde_json::to_string(&store.query(&query)?))
    }

    /// Called only after the host grants the selected extracts.
    pub fn catalog_place_prepare(
        &self,
        version: String,
        extracts_json: String,
    ) -> Result<String, EngineError> {
        let files: Vec<carto_session::PlaceExtract> = serde_json::from_str(&extracts_json)
            .map_err(|_| EngineError::Failed("Invalid extract selection.".into()))?;
        let store = self.with_infallible(|s| s.catalog_place_store());
        encoded(serde_json::to_string(&store.prepare(&version, &files)?))
    }

    pub fn catalog_place_label(
        &self,
        version: String,
        source_id: String,
        label: Option<String>,
    ) -> Result<String, EngineError> {
        let store = self.with_infallible(|s| s.catalog_place_store());
        Ok(store.label(&version, &source_id, label)?)
    }

    /// Offline library references. No grant, path, URL or credential.
    pub fn catalog_library_query(
        &self,
        scope: String,
        text: String,
        offset: u32,
        include_disabled: bool,
    ) -> Result<String, EngineError> {
        let page =
            self.with(|s| s.catalog_library_query(&scope, &text, offset, include_disabled))?;
        encoded(serde_json::to_string(&page))
    }

    /// The native host has reviewed the selection or reference edit.
    pub fn catalog_library_edit(
        &self,
        scope: String,
        version: String,
        edit_json: String,
    ) -> Result<bool, EngineError> {
        let edit =
            serde_json::from_str(&edit_json).map_err(|e| invalid("catalog library edit", e))?;
        self.with(|s| s.catalog_library_edit(&scope, &version, edit))
    }

    /// Host only. This token can be resolved only with a matching local grant.
    pub fn catalog_folder_bookmark(&self, id: String) -> Result<String, EngineError> {
        self.with(|s| s.catalog_folder_bookmark(&id))
    }

    /// The rectangle in the map CRS that holds `bounds` (lon/lat degrees,
    /// `west < east`): what Go to Place frames and the coverage preview
    /// outlines for a place (#56). `None` when it reaches beyond the map
    /// projection. An inspection: no network, no commit.
    pub fn map_extent_of_lonlat(
        &self,
        bounds: crate::LonLatBounds,
    ) -> Result<Option<crate::ViewExtent>, EngineError> {
        let bounds = carto_session::GeographicBounds {
            west: bounds.west,
            south: bounds.south,
            east: bounds.east,
            north: bounds.north,
        };
        Ok(self
            .with(|s| s.map_extent_of_lonlat(bounds))?
            .map(Into::into))
    }
}

#[uniffi::export]
impl Engine {
    /// Add to Map (#336): run `plan_json`, the `AcquisitionPlan` JSON
    /// `catalog_plan` returned, as one import job; the reply is its job id.
    /// A stale, blocked, inconsistent or unavailable plan fails at once
    /// (`EngineError::Failed` with the reason) and starts nothing.
    /// Otherwise the job is registered `queued` before this returns and
    /// runs on an engine-owned thread: the download and the working copy
    /// are prepared without the engine lock, which is taken only to
    /// publish (one Undo step). Progress comes through `set_job_observer`
    /// and `job_record`, Cancel through `cancel_job(job_id)`, the result
    /// (`{"layer_id", "snapshot", "duplicate_ids"}`) in
    /// `JobRecord.result_json`. A retried `idempotency_key` returns the
    /// recorded job's id and starts nothing while that job is live or after
    /// it completed; after it was cancelled or failed the same key starts a
    /// new job (`Session::acquisition_retry_request`) for ordinary plans.
    /// A paused checkpoint requires explicit Resume or Start Over instead.
    /// A replay from another session is refused without starting a job.
    /// The app can follow only jobs registered with this engine.
    pub fn catalog_acquisition_run(
        self: Arc<Self>,
        plan_json: String,
        idempotency_key: Option<String>,
    ) -> Result<String, EngineError> {
        self.catalog_acquisition_run_with_approval(plan_json, idempotency_key, None)
    }

    /// Host only. Fresh approval names the payer separately from all plan
    /// and model input. The engine checks the reviewed account and origin.
    pub fn catalog_acquisition_run_with_approval(
        self: Arc<Self>,
        plan_json: String,
        idempotency_key: Option<String>,
        aws_payer: Option<String>,
    ) -> Result<String, EngineError> {
        let plan: AcquisitionPlan = serde_json::from_str(&plan_json)
            .map_err(|_| EngineError::Failed("Invalid acquisition plan".into()))?;
        let request = JobRequest {
            idempotency_key,
            label: None,
        };
        let snapshot = match self.with(|s| {
            let request = s.acquisition_retry_request(request);
            s.begin_acquisition(
                plan,
                request,
                AcquisitionOptions {
                    aws_payer,
                    ..Default::default()
                },
            )
        })? {
            Started::New(snapshot) => snapshot,
            Started::Existing(record) => {
                // A key may replay an earlier session's journal entry.
                // job_record sees it, but it can never arrive in Activity.
                // Never retry under a new key or repeat a paid request.
                if record.kind != carto_session::JobKind::Import
                    || record.operation_id.as_deref() != Some(carto_session::ACQUISITION_OPERATION)
                {
                    return Err(EngineError::Failed(
                        "This key belongs to a different operation. Review a separate plan.".into(),
                    ));
                }
                if !self.job_registry().contains_local_job(&record.id) {
                    return Err(EngineError::Failed(
                        "This plan was submitted in another session. Check the map and any running transfers. To add a separate copy, change New layer and review again.".into(),
                    ));
                }
                return Ok(record.id.to_string());
            }
        };
        self.spawn_catalog_transfer(snapshot)
    }

    /// Redacted, offline status for exactly one plan in the active document.
    pub fn catalog_transfer_status(&self, plan_id: String) -> Result<String, EngineError> {
        let status = self.with(|s| s.catalog_transfer_status(&plan_id))?;
        encoded(serde_json::to_string(&status))
    }

    /// Host-only: the user reviewed this plan and the paused job it names.
    pub fn catalog_acquisition_resume(
        self: Arc<Self>,
        plan_json: String,
        prior_job_id: String,
    ) -> Result<String, EngineError> {
        let plan: AcquisitionPlan =
            serde_json::from_str(&plan_json).map_err(|e| invalid("acquisition plan", e))?;
        let snapshot = self.with(|s| {
            s.begin_acquisition_resume(plan, &prior_job_id, AcquisitionOptions::default())?
                .into_new()
        })?;
        self.spawn_catalog_transfer(snapshot)
    }

    /// Host-only: discard only the paused attempt the user confirmed.
    pub fn catalog_acquisition_restart(
        self: Arc<Self>,
        plan_json: String,
        prior_job_id: String,
    ) -> Result<String, EngineError> {
        let plan: AcquisitionPlan =
            serde_json::from_str(&plan_json).map_err(|e| invalid("acquisition plan", e))?;
        let snapshot = self.with(|s| {
            s.begin_acquisition_restart(plan, &prior_job_id, AcquisitionOptions::default())?
                .into_new()
        })?;
        self.spawn_catalog_transfer(snapshot)
    }

    /// Debug QA only. Change the Water Data origin to an HTTP loopback
    /// fixture without accepting any paths, queries or credentials.
    pub fn set_catalog_water_base_url(&self, url: Option<String>) -> Result<(), EngineError> {
        self.with(|s| s.set_catalog_water_base_url(url.as_deref()))
    }

    /// Explicit QA fixture, restricted to this process's loopback
    /// interface. The host supplies only the ephemeral server port.
    pub fn set_catalog_overture_fixture_port(&self, port: u16) -> Result<(), EngineError> {
        self.with(|s| {
            if port == 0 {
                return Err(SessionError::Other("Missing loopback fixture port.".into()));
            }
            s.set_catalog_overture_base_url(Some(&format!("http://127.0.0.1:{port}/district-v1")))
        })
    }

    /// Debug QA only: add the loopback fixture provider served from `url`
    /// (`http://127.0.0.1:PORT`) to this engine's catalog, or remove it
    /// (`None`). Kept when another document is opened.
    pub fn set_catalog_fixture_base_url(&self, url: Option<String>) -> Result<(), EngineError> {
        self.with(|s| s.set_catalog_fixture_base_url(url.as_deref()))
    }
}

#[cfg(feature = "mac-smoke")]
#[uniffi::export]
impl Engine {
    /// The isolated app has one loopback fixture server for every test and worker.
    pub fn install_swiss_smoke(&self, port: u16) -> Result<(), EngineError> {
        carto_session::Session::install_swiss_smoke(port).map_err(Into::into)
    }

    /// Limit WorldCover replay to one synthetic window on the smoke host.
    pub fn install_world_cover_smoke(&self, port: u16) -> Result<(), EngineError> {
        carto_session::Session::install_world_cover_smoke(port).map_err(Into::into)
    }

    /// Serve the second, independently pinned Places delivery only to this
    /// smoke engine. The first delivery and offline copy keep their v1 pin.
    pub fn install_refresh_smoke_places(&self, port: u16) -> Result<(), EngineError> {
        use carto_session::{Catalog, FIXTURE_ASSET_PATH, FixtureProvider, ResolvedAsset};

        if port == 0 {
            return Err(EngineError::Failed("Missing loopback fixture port.".into()));
        }
        let base = format!("http://127.0.0.1:{port}/refresh");
        let asset = ResolvedAsset {
            location: format!("{base}{FIXTURE_ASSET_PATH}"),
            bytes: Some(1235),
            sha256: Some("df654143314cacc3bb2bcc2e85d7cdc7e70fe9cc01bba42bbc866624e0f58588".into()),
            etag: None,
            last_modified: None,
            bbox: None,
            pinned: None,
            published_checksum: None,
            item: None,
        };
        let provider = FixtureProvider::new(&base, vec![asset], Some(8));
        let catalog =
            Catalog::from_providers(vec![Box::new(provider)], Catalog::bundled().cached_on())
                .map_err(|error| EngineError::Failed(error.to_string()))?;
        self.with(|s| {
            s.set_acquisition_catalog(Arc::new(catalog));
            Ok(())
        })
    }

    /// A private catalog for a disposable map. The only eligible download
    /// is the synthetic multipart file. GADM stays a blocked listing.
    pub fn install_boundary_smoke(&self, port: u16) -> Result<(), EngineError> {
        use carto_session::Catalog;
        if port == 0 {
            return Err(EngineError::Failed("Missing loopback fixture port.".into()));
        }
        self.with(|s| {
            let mut full = s.catalog_describe("gbopen.usa-adm1-full")?;
            let gadm = s.catalog_describe("gadm.usa-adm1")?;
            let bundled = Catalog::bundled();
            if bundled.describe(&full.id) != Some(&full)
                || bundled.describe(&gadm.id) != Some(&gadm)
                || gadm.unavailable.is_none()
                || !gadm.pinned_assets.is_empty()
            {
                return Err(SessionError::Other(
                    "Expected bundled USA ADM1 entries.".into(),
                ));
            }
            let ([pin], Some(key)) = (full.pinned_assets.as_mut_slice(), &mut full.feature_key)
            else {
                return Err(SessionError::Other(
                    "Expected one keyed gbOpen file.".into(),
                ));
            };
            full.network.destination_host = format!("127.0.0.1:{port}");
            full.network.sends =
                "Loopback HEAD and GET of one synthetic GeoJSON. Clipping is local.".into();
            full.source_location = format!("http://127.0.0.1:{port}/gbopen/multipart.geojson");
            pin.location = full.source_location.clone();
            pin.bytes = Some(418);
            pin.sha256 =
                Some("432c4928717940d15d2e705ff1b1c9dbbeadbca3957f9eb6024443a064383715".into());
            full.title = "Synthetic gbOpen · Example Islands".into();
            full.summary = "One fictional multipart unit for testing USA ADM1 clipping.".into();
            full.sample_rows.clear();
            full.feature_count = Some(1);
            full.release.id = "synthetic-usa-adm1-v1".into();
            full.release.note = Some(full.summary.clone());
            key.scope = full.release.id.clone();
            full.coverage = serde_json::from_value(serde_json::json!({
                "bounds": {"west": -100, "south": 35, "east": -97, "north": 36}
            }))?;
            let bundle = serde_json::json!({
                "schema_version": 1, "cached_on": bundled.cached_on(), "descriptors": [full, gadm]
            });
            let catalog = Catalog::from_json(&bundle.to_string())
                .map_err(|e| SessionError::Other(e.to_string()))?;
            s.set_acquisition_catalog(Arc::new(catalog));
            Ok(())
        })
    }

    /// Isolated profile for one recorded response. Never touches the process
    /// credential store, Keychain or network. The smoke runner has no live URL.
    pub fn install_firms_smoke(&self) -> Result<(), EngineError> {
        let store = Arc::new(MemoryCredentialStore::default());
        store
            .set_scoped(
                ConnectionProfile {
                    profile_id: "firms-smoke".into(),
                    provider_profile: "firms".into(),
                },
                carto_session::Secret::new("0".repeat(32)).map_err(credential_error)?,
                Some("firms.modaps.eosdis.nasa.gov".into()),
            )
            .map_err(credential_error)?;
        self.with(|s| {
            s.set_credential_store(Some(store));
            Ok(())
        })
    }

    /// Replace this smoke engine's catalog with the pinned HydroRIVERS fixture.
    /// Only the local listener port varies. Planning and Add remain separate.
    pub fn install_hydro_smoke_river(&self, port: u16) -> Result<(), EngineError> {
        if port == 0 {
            return Err(EngineError::Failed("Missing loopback fixture port.".into()));
        }
        self.with(|s| {
            // The test helper assumes an intact bundled descriptor. Check it
            // under the same lock and refuse a missing or rebound dataset.
            let id = "hydrosheds.rivers-na";
            let current = s.catalog_describe(id)?;
            if Some(&current) != carto_session::Catalog::bundled().describe(id) {
                return Err(SessionError::Other(
                    "Expected the bundled North American HydroRIVERS edition.".into(),
                ));
            }
            let _ = s.hydro_fixture_for_test("rivers-na", &format!("http://127.0.0.1:{port}"));
            Ok(())
        })
    }
}

impl Engine {
    fn spawn_catalog_transfer(
        self: Arc<Self>,
        snapshot: carto_session::AcquisitionSnapshot,
    ) -> Result<String, EngineError> {
        let id = snapshot.job_id().to_string();
        // The thread holds the engine weakly: a closed document's engine is
        // not kept alive by its download. Closing cancels the job
        // (`close_agent_document_resources`, `Session`'s drop), and a
        // prepared copy whose engine is gone is dropped, publishing nothing.
        let engine = Arc::downgrade(&self);
        let spawned = std::thread::Builder::new()
            .name("carto-acquisition".into())
            .spawn(move || {
                // Failure and cancel end the job inside prepare/commit; the
                // record carries the diagnostic.
                if let Ok(prepared) = snapshot.prepare()
                    && let Some(engine) = engine.upgrade()
                {
                    let _ = engine.with(|s| s.commit_acquisition(prepared));
                }
            });
        if let Err(e) = spawned {
            // The snapshot went with the closure, ending its job.
            return Err(EngineError::Failed(format!(
                "starting the acquisition thread: {e}"
            )));
        }
        Ok(id)
    }
}

/// The one credential store of the process (#338): every `Engine` installs
/// it in its session, so a provider connected in one window works in every
/// document. It holds secrets in memory only; the app's Keychain is the
/// store of record and fills it (`set_catalog_credential`) at launch and on
/// Connect. No secret crosses the FFI on a job thread: the acquisition
/// resolves it from here, under the engine lock, when it begins.
pub(crate) static CREDENTIALS: std::sync::LazyLock<Arc<MemoryCredentialStore>> =
    std::sync::LazyLock::new(|| Arc::new(MemoryCredentialStore::default()));

/// The process store, as a session's [`carto_session::CredentialStore`].
pub(crate) fn credential_store() -> Arc<dyn carto_session::CredentialStore> {
    CREDENTIALS.clone()
}

fn credential_error(error: carto_session::CredentialError) -> EngineError {
    EngineError::Failed(error.to_string())
}

#[uniffi::export]
impl Engine {
    /// Connect `provider_profile` (#338): keep `secret` in this process's
    /// memory as profile `profile_id` (`^[a-z0-9][a-z0-9_-]{0,63}$`), for
    /// every document. The app saves it in the Keychain first and calls this
    /// at launch for each stored profile. Later plans for a dataset needing
    /// `provider_profile` name the profile (never the secret). An empty
    /// secret, one with a line break or control character, or one over
    /// 4096 bytes is refused; the error never contains it.
    pub fn set_catalog_credential(
        &self,
        profile_id: String,
        provider_profile: String,
        secret: String,
    ) -> Result<(), EngineError> {
        self.set_scoped_catalog_credential(profile_id, provider_profile, secret, None)
    }

    /// Host only. The destination is Keychain metadata, never an endpoint
    /// supplied by a model, document or provider response.
    pub fn set_scoped_catalog_credential(
        &self,
        profile_id: String,
        provider_profile: String,
        secret: String,
        destination_host: Option<String>,
    ) -> Result<(), EngineError> {
        if provider_profile == carto_session::opentopography::PROVIDER {
            return Err(EngineError::Failed(
                "OpenTopography integration is disabled. A key cannot authorize commercial access."
                    .into(),
            ));
        }
        let secret = carto_session::Secret::new(secret).map_err(credential_error)?;
        CREDENTIALS
            .set_scoped(
                ConnectionProfile {
                    profile_id,
                    provider_profile,
                },
                secret,
                destination_host,
            )
            .map_err(credential_error)
    }

    /// Single user-requested connection test. No provider response body
    /// crosses this boundary, including an authentication refusal.
    pub fn test_catalog_connection(
        &self,
        profile_id: String,
        destination_host: String,
    ) -> Result<bool, EngineError> {
        let check = self.with(|s| s.prepare_connection_check(&profile_id, &destination_host))?;
        Ok(check.run()?)
    }

    /// Disconnect: forget `profile_id`'s secret (the app also deletes its
    /// Keychain item). Whether it was connected.
    pub fn remove_catalog_credential(&self, profile_id: String) -> Result<bool, EngineError> {
        Ok(CREDENTIALS.remove(&profile_id))
    }

    /// The connected profiles, names only: `CatalogConnections` JSON,
    /// `{"profiles":[{"profile_id","provider_profile"}]}`, exactly what
    /// `catalog.connection.list` returns.
    pub fn catalog_connections(&self) -> Result<String, EngineError> {
        let listed = self.with(|s| Ok(s.catalog_connections()))?;
        encoded(serde_json::to_string(&listed))
    }
}

/// Immutable inspection scoped to this document and the exact address the
/// user approved. Swift can read a report but cannot author descriptors.
#[derive(uniffi::Object)]
pub struct CatalogInspection {
    owner: String,
    url: String,
    report: carto_session::ServiceInspection,
}

#[uniffi::export]
impl CatalogInspection {
    pub fn report_json(&self) -> Result<String, EngineError> {
        encoded(serde_json::to_string(&self.report))
    }
}

#[uniffi::export]
impl Engine {
    /// No session lock during network I/O. A new address needs a fresh
    /// review, even when it differs from the previous one only by port.
    pub fn catalog_inspect_service(
        &self,
        url: String,
        collection: Option<String>,
        previous: Option<Arc<CatalogInspection>>,
        control: Arc<ServiceDescribeControl>,
    ) -> Result<Arc<CatalogInspection>, EngineError> {
        let owner = self.document_id();
        let stale =
            || EngineError::Failed("Reopen Add Source and inspect this address again.".into());
        if owner.is_empty() {
            return Err(stale());
        }
        if let Some(prior) = &previous {
            if prior.owner != owner
                || prior.url != url
                || !prior
                    .report
                    .uninspected
                    .iter()
                    .any(|item| Some(&item.name) == collection.as_ref())
                || prior.report.description.datasets.len() >= 64
            {
                return Err(stale());
            }
        } else if collection.is_some() {
            return Err(stale());
        }
        let mut report = carto_session::inspect_service(
            &url,
            collection.as_deref(),
            &carto_session::AcquisitionLimits::default(),
            &control.cancelled,
        )?;
        if control.is_cancelled() || self.document_id() != owner {
            return Err(EngineError::from(SessionError::Cancelled));
        }
        if let (Some(prior), Some(name)) = (previous, collection) {
            let old = &prior.report.description;
            let fresh = &report.description;
            if fresh.service_url != old.service_url
                || fresh.kind != old.kind
                || fresh.version != old.version
                || fresh.retrieved_on != old.retrieved_on
                || fresh.licence_text != old.licence_text
                || fresh.datasets.len() + fresh.unsupported.len() != 1
                || fresh.datasets.iter().any(|d| {
                    d.service.as_ref().is_none_or(|s| s.collection != name)
                        || old.datasets.iter().any(|prior| prior.id == d.id)
                })
                || fresh.unsupported.iter().any(|item| item.name != name)
            {
                return Err(stale());
            }
            let mut combined = prior.report.clone();
            combined.uninspected.retain(|item| item.name != name);
            combined
                .description
                .datasets
                .extend(report.description.datasets);
            combined
                .description
                .unsupported
                .extend(report.description.unsupported);
            for reason in report.incomplete {
                if !combined.incomplete.contains(&reason) {
                    combined.incomplete.push(reason);
                }
            }
            report = combined;
        }
        Ok(Arc::new(CatalogInspection { owner, url, report }))
    }

    pub fn catalog_inspection_duplicates(
        &self,
        inspection: Arc<CatalogInspection>,
    ) -> Result<Vec<String>, EngineError> {
        self.with(|s| {
            if s.document_id().to_string() != inspection.owner {
                return Err(SessionError::Other(
                    "The document changed. Inspect again.".into(),
                ));
            }
            s.catalog_inspection_duplicates(&inspection.report)
        })
    }

    /// No network. Browse registers checked descriptors in the window.
    /// A library save additionally verifies a reviewed scope and version.
    pub fn catalog_accept_inspection(
        &self,
        inspection: Arc<CatalogInspection>,
        dataset_ids: Vec<String>,
        scope: Option<String>,
        version: Option<String>,
    ) -> Result<bool, EngineError> {
        if scope.is_some() != version.is_some() {
            return Err(EngineError::Failed(
                "Review the library before saving.".into(),
            ));
        }
        self.with(|s| {
            if s.document_id().to_string() != inspection.owner {
                return Err(SessionError::Other(
                    "The document changed. Inspect again.".into(),
                ));
            }
            s.catalog_register_selection(
                &inspection.report.description,
                &dataset_ids,
                scope.as_deref().zip(version.as_deref()),
            )
        })
    }
}

/// A native-only, single-use vector import against the reviewed document.
#[derive(uniffi::Object)]
pub struct CatalogRegionImport {
    prepared: std::sync::Mutex<Option<carto_session::PreparedRegion>>,
    control: Arc<ServiceDescribeControl>,
}

/// A staged, immutable raster chip. Only its originating document can accept it.
#[derive(uniffi::Object)]
pub struct CatalogCoverChip {
    document: String,
    prepared: std::sync::Mutex<Option<carto_session::LocalCover>>,
    control: Arc<ServiceDescribeControl>,
}

/// Cancels one Connect a Service describe (#349) without the engine lock:
/// the sheet's Cancel. A cancelled describe stops its request and adds
/// nothing to the catalog.
#[derive(uniffi::Object, Default)]
pub struct ServiceDescribeControl {
    /// Also polled by the elevation products search (#354, `usgs.rs`).
    pub(crate) cancelled: Arc<std::sync::atomic::AtomicBool>,
}

#[uniffi::export]
impl ServiceDescribeControl {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn cancel(&self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(std::sync::atomic::Ordering::Acquire)
    }
}

#[uniffi::export]
impl Engine {
    /// Connect a Service (#349): describe the WFS 2.0.0 or OGC API Features
    /// service at `url` off the engine lock (it reads the network), then add
    /// its descriptors to this engine's catalog under the lock, briefly. The
    /// reply is the `ServiceDescription` JSON; each dataset is then found by
    /// `catalog_search` and planned like any other, blocked by licence
    /// `check` until `catalog_set_service_licence`. Refusals (a URL with a
    /// query or user information, plain http, WFS 1.x, a service exception,
    /// sign-in) are `EngineError::Failed` with the reason. Nothing reaches
    /// the document; the descriptors last as long as this engine.
    pub fn catalog_describe_service(&self, url: String) -> Result<String, EngineError> {
        self.catalog_describe_service_cancellable(url, ServiceDescribeControl::new())
    }

    /// [`catalog_describe_service`](Self::catalog_describe_service) that
    /// `control.cancel()` stops: the request in flight ends, and once
    /// cancelled nothing is added to the catalog, even when the describe
    /// itself had finished (the sheet was dismissed: a cancel never commits
    /// late). A cancelled describe is `EngineError::Failed("cancelled")`.
    pub fn catalog_describe_service_cancellable(
        &self,
        url: String,
        control: Arc<ServiceDescribeControl>,
    ) -> Result<String, EngineError> {
        let description = carto_session::describe_service(
            &url,
            &carto_session::AcquisitionLimits::default(),
            &control.cancelled,
        )
        .map_err(EngineError::from)?;
        let description = self.with(|s| {
            // Checked under the lock: a cancel that came first adds nothing.
            if control.is_cancelled() {
                return Err(carto_session::SessionError::Cancelled);
            }
            s.catalog_add_service(description.clone())?;
            Ok(description)
        })?;
        encoded(serde_json::to_string(&description))
    }

    /// Search a STAC imagery dataset's scenes (#347): `request_json` is a
    /// `SceneSearchRequest` (`{"dataset_id", "area", "datetime"?,
    /// "max_cloud"?, "limit"?}`); the reply is the `SceneSearch` JSON. The
    /// area is frozen and checked under the engine lock, the search runs
    /// off it, and the result is kept in this engine (a plan naming its
    /// scenes pins their identity). Nothing reaches the document.
    pub fn catalog_stac_search(&self, request_json: String) -> Result<String, EngineError> {
        self.catalog_stac_search_cancellable(request_json, ServiceDescribeControl::new())
    }

    pub fn catalog_naip(
        &self,
        dataset_id: String,
        rendered: bool,
        nir: bool,
    ) -> Result<String, EngineError> {
        let review = self.with_infallible(|s| s.catalog_naip(&dataset_id, rendered, nir))?;
        encoded(serde_json::to_string(&review))
    }

    /// The selected file is verified and copied off the document lock.
    pub fn prepare_cover_chip(
        &self,
        dataset_id: String,
        path: String,
        control: Arc<ServiceDescribeControl>,
    ) -> Result<Arc<CatalogCoverChip>, EngineError> {
        let document = self.document_id();
        let revision = self.with_infallible(|s| s.revision());
        let chip = carto_session::LocalCover::prepare(
            std::path::Path::new(&path),
            &dataset_id,
            revision,
            control.cancelled.clone(),
        )?;
        Ok(Arc::new(CatalogCoverChip {
            document,
            prepared: std::sync::Mutex::new(Some(chip)),
            control,
        }))
    }
    pub fn commit_cover_chip_native(
        &self,
        admission: Arc<crate::NativeEditAdmission>,
        chip: Arc<CatalogCoverChip>,
        confirm_print_terms: bool,
    ) -> Result<String, EngineError> {
        if chip.document != self.document_id() {
            return Err(EngineError::Failed(
                "The document changed. Review the chip again.".into(),
            ));
        }
        let staged = chip
            .prepared
            .lock()
            .map_err(|_| EngineError::Failed("Cannot open the prepared chip.".into()))?
            .take()
            .ok_or_else(|| EngineError::Failed("Choose the chip again.".into()))?;
        self.with_native_edit(&admission, |s| {
            if chip.control.is_cancelled() {
                return Err(SessionError::Cancelled);
            }
            let staged = if confirm_print_terms {
                staged.confirm_print_terms()?
            } else {
                staged
            };
            s.add_local_cover(staged).map(|layer| layer.id)
        })
    }

    pub fn prepare_region(
        &self,
        dataset_id: String,
        path: Option<String>,
        control: Arc<ServiceDescribeControl>,
    ) -> Result<Arc<CatalogRegionImport>, EngineError> {
        if control.is_cancelled() {
            return Err(SessionError::Cancelled.into());
        }
        let file = carto_session::RegionalVector::stage(
            &dataset_id,
            path.as_deref().map(std::path::Path::new),
        )?;
        let staged = self.with(|s| s.review_region(file))?;
        if control.is_cancelled() {
            return Err(SessionError::Cancelled.into());
        }
        let prepared = staged.prepare()?;
        if control.is_cancelled() {
            return Err(SessionError::Cancelled.into());
        }
        Ok(Arc::new(CatalogRegionImport {
            prepared: std::sync::Mutex::new(Some(prepared)),
            control,
        }))
    }
    pub fn commit_region_native(
        &self,
        admission: Arc<crate::NativeEditAdmission>,
        review: Arc<CatalogRegionImport>,
    ) -> Result<String, EngineError> {
        let prepared = review
            .prepared
            .lock()
            .map_err(|_| EngineError::Failed("Review the file again.".into()))?
            .take()
            .ok_or_else(|| EngineError::Failed("This review has already been used.".into()))?;
        self.with_native_edit(&admission, |s| {
            if review.control.is_cancelled() {
                return Err(SessionError::Cancelled);
            }
            s.add_region(prepared).map(|layer| layer.id)
        })
    }

    /// Same bounded offline record as catalog region.
    pub fn catalog_region(&self, terms: String) -> Result<String, EngineError> {
        let row = self.with(|s| s.catalog_region(&terms))?;
        encoded(serde_json::to_string(row))
    }

    /// Offline class definitions and comparability for one edition.
    pub fn catalog_land_cover(
        &self,
        dataset_id: String,
        compare_with: Option<String>,
    ) -> Result<String, EngineError> {
        let result =
            self.with_infallible(|s| s.catalog_land_cover(&dataset_id, compare_with.as_deref()))?;
        encoded(serde_json::to_string(&result))
    }

    pub fn catalog_scene_evidence(&self, offset: u32) -> Result<String, EngineError> {
        let page = self.with_infallible(|s| s.catalog_scene_evidence(offset));
        encoded(serde_json::to_string(&page))
    }

    /// Offline only. No account identifiers, credentials, pixels or payment.
    pub fn catalog_landsat_evidence(&self, offset: u32) -> Result<String, EngineError> {
        let page = self.with_infallible(|s| s.catalog_scene_evidence_for(offset, true));
        encoded(serde_json::to_string(&page))
    }

    /// One host-approved in-memory pixel read, never an acquisition.
    pub fn catalog_scene_read(
        &self,
        request_json: String,
        control: Arc<ServiceDescribeControl>,
    ) -> Result<String, EngineError> {
        let request: carto_session::SceneReadRequest = serde_json::from_str(&request_json)
            .map_err(|_| EngineError::Failed("Choose a scene from the current search.".into()))?;
        let prepared = self.with(|s| s.prepare_scene_read(request))?;
        let verified = prepared.run(control.cancelled.clone())?;
        let result = self.with(|s| {
            if control.is_cancelled() {
                return Err(SessionError::Cancelled);
            }
            s.finish_scene_read(verified)
        })?;
        encoded(serde_json::to_string(&result))
    }

    /// [`catalog_stac_search`](Self::catalog_stac_search) that
    /// `control.cancel()` stops: the request in flight ends, and once
    /// cancelled nothing is kept (the picker was dismissed). A cancelled
    /// search is `EngineError::Failed("cancelled")`.
    pub fn catalog_stac_search_cancellable(
        &self,
        request_json: String,
        control: Arc<ServiceDescribeControl>,
    ) -> Result<String, EngineError> {
        let request: carto_session::SceneSearchRequest =
            serde_json::from_str(&request_json).map_err(|e| invalid("scene search request", e))?;
        let prepared = self.with(|s| s.prepare_scene_search(request))?;
        let search = prepared
            .run(
                &carto_session::AcquisitionLimits::default(),
                &control.cancelled,
            )
            .map_err(EngineError::from)?;
        let search = self.with(|s| {
            if control.is_cancelled() {
                return Err(carto_session::SessionError::Cancelled);
            }
            s.catalog_add_scene_search(search.clone());
            Ok(search)
        })?;
        encoded(serde_json::to_string(&search))
    }

    /// Record the licence the user entered for a service dataset:
    /// `request_json` is `{"dataset_id", "name", "attribution", "url"?,
    /// "note"?}`; the reply is the updated `DatasetDescriptor` JSON. Host
    /// only: the app calls it from the user's own entry, never the
    /// assistant.
    pub fn catalog_set_service_licence(&self, request_json: String) -> Result<String, EngineError> {
        let mut request: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&request_json)
                .map_err(|e| invalid("service licence request", e))?;
        let dataset_id = match request.remove("dataset_id") {
            Some(serde_json::Value::String(id)) => id,
            _ => {
                return Err(EngineError::Failed(
                    "service licence request: dataset_id is required".into(),
                ));
            }
        };
        let licence: carto_session::ServiceLicence =
            serde_json::from_value(serde_json::Value::Object(request))
                .map_err(|e| invalid("service licence request", e))?;
        let descriptor = self.with(|s| s.set_service_licence(&dataset_id, licence))?;
        encoded(serde_json::to_string(&descriptor))
    }
}

#[cfg(test)]
mod tests {
    use super::ServiceDescribeControl;
    use carto_session::{AcquisitionPlan, CatalogSearchPage, DatasetDescriptor};
    use serde_json::json;

    use super::CatalogReplayIndex;
    use crate::Engine;

    include!("../../../../testdata/catalog-directory/check_feed.rs");

    #[test]
    fn catalog_ffi_directory_feeds_same_records_and_refusal() {
        check_feed(
            "catalog_ffi_directory_feeds_same_records_and_refusal",
            |text| {
                Engine::new()
                    .catalog_directory_lookup(text.into(), 0, false)
                    .map_err(|e| e.to_string())
            },
        );
    }

    #[test]
    fn outdoor_ffi_and_refusal() {
        let engine = Engine::new();
        let expected = carto_session::Session::new("FFI").catalog_outdoors();
        assert_eq!(
            engine.catalog_outdoors().unwrap(),
            serde_json::to_string(&expected).unwrap()
        );
        let bad = engine.catalog_inspect_outdoor(
            "https://secret.invalid".into(),
            ServiceDescribeControl::new(),
        );
        assert!(!bad.unwrap_err().to_string().contains("secret"));
    }

    #[test]
    fn arcgis_ffi_review_and_refusal() {
        let server = carto_testkit::catalog::server::FaultServer::start();
        let url = carto_testkit::catalog::fixtures::arcgis(&server, "MapServer");
        let direct = carto_session::Session::new("FFI")
            .catalog_describe_service(&url)
            .unwrap();
        let engine = Engine::new();
        let v: serde_json::Value =
            serde_json::from_str(&engine.catalog_describe_service(url.clone()).unwrap()).unwrap();
        assert_eq!(v, serde_json::to_value(direct).unwrap());
        let a: serde_json::Value =
            serde_json::from_str(&engine.catalog_arcgis_access("USFS trails".into()).unwrap())
                .unwrap();
        assert_eq!(a["layer"]["layer_id"], 0);
        let n = server.requests().len();
        assert!(
            !engine
                .catalog_describe_service(format!("{url}?token=secret"))
                .unwrap_err()
                .to_string()
                .contains("secret")
        );
        assert_eq!(server.requests().len(), n);
    }

    #[test]
    fn catalog_ffi_regional_review() {
        let engine = Engine::new();
        let s = carto_session::Session::new("Pilot");
        for name in [
            "hydrographie",
            "Höhenmodell",
            "awa",
            "LINZ layer 50327 version 448226",
            "shorelines",
            "maji",
            "cobertura",
        ] {
            assert_eq!(
                engine.catalog_region(name.into()).unwrap(),
                serde_json::to_string(s.catalog_region(name).unwrap()).unwrap()
            );
        }
        assert!(engine.catalog_region("LINZ layer 448226".into()).is_err());
        assert!(
            engine
                .catalog_region("https://untrusted.invalid/?sig=hidden".into())
                .is_err()
        );
    }

    #[test]
    fn regional_native_import_is_reviewed_cancellable_and_single_use() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let engine = Engine::new();
        let lifecycle = engine.document_lifecycle_control();
        let before = engine.revision();
        let control = ServiceDescribeControl::new();
        assert!(
            engine
                .prepare_region(
                    "qc.bassins".into(),
                    Some("metadata.html".into()),
                    control.clone()
                )
                .is_err()
        );
        let review = engine
            .prepare_region("qc.bassins".into(), None, control.clone())
            .unwrap();
        control.cancel();
        let edit = lifecycle.begin_native_edit().unwrap();
        assert!(engine.commit_region_native(edit.clone(), review).is_err());
        edit.finish();
        assert!(engine.list_layers().is_empty());
        assert_eq!(engine.revision(), before);
        for source in ["qc.bassins", "dea.shorelines"] {
            let review = engine
                .prepare_region(source.into(), None, ServiceDescribeControl::new())
                .unwrap();
            let edit = lifecycle.begin_native_edit().unwrap();
            let id = engine
                .commit_region_native(edit.clone(), review.clone())
                .unwrap();
            edit.finish();
            let report: serde_json::Value =
                serde_json::from_str(&engine.layer_source(id).unwrap().unwrap()).unwrap();
            assert_eq!(report["snapshot"]["dataset_id"], source);
            let retry = lifecycle.begin_native_edit().unwrap();
            assert!(engine.commit_region_native(retry.clone(), review).is_err());
            retry.finish();
        }
        assert_eq!(engine.list_layers().len(), 2);
    }

    #[test]
    fn catalog_ffi_directory_offline_and_refusal() {
        let query = json!({"terms":"trails","portals":["arcgis"]});
        let invalid = json!({"terms":"https://secret.invalid/","portals":["arcgis"]});
        let expected = carto_session::catalog_directory::lookup(
            &serde_json::from_value(query.clone()).unwrap(),
            0,
            false,
        )
        .unwrap();
        let engine = Engine::new();
        let bounds = engine
            .catalog_directory_view_bounds(
                json!({"min_x":-1., "max_x":1., "min_y":-1., "max_y":1.}).to_string(),
            )
            .unwrap();
        let b: serde_json::Value = serde_json::from_str(&bounds).unwrap();
        assert!(b["west"].as_f64().unwrap() < b["east"].as_f64().unwrap());
        let invoke =
            |v: serde_json::Value| engine.catalog_directory_lookup(v.to_string(), 0, false);
        let text = invoke(query).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).unwrap(),
            serde_json::to_value(expected).unwrap()
        );
        assert!(!invoke(invalid).unwrap_err().to_string().contains("secret"));
    }

    #[test]
    fn catalog_gebco_ffi_and_export() {
        let engine = Engine::new();
        let plan=engine.catalog_plan(json!({"dataset_id":"gebco.2026-surface-tid","clip":true,"area":{"kind":"typed_bounds","bounds":carto_catalog::gebco::SOLENT.bounds()}}).to_string()).unwrap();
        let plan: AcquisitionPlan = serde_json::from_str(&plan).unwrap();
        assert_eq!(plan.estimates.requests.value, Some(0));
        let layer = engine
            .with(|s| {
                Ok(
                    s.run_acquisition(plan, Default::default(), Default::default())?
                        .into_new()
                        .unwrap()
                        .layer
                        .id,
                )
            })
            .unwrap();
        let expected = engine.with(|s| s.gebco_evidence(&layer)).unwrap();
        assert!(expected.matched);
        assert_eq!(
            serde_json::from_str::<carto_catalog::gebco::GebcoEvidence>(
                &engine.catalog_gebco_evidence(layer.clone()).unwrap()
            )
            .unwrap(),
            expected
        );
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("numeric.tif").to_str().unwrap().to_owned();
        engine
            .catalog_export_gebco(layer.clone(), out.clone())
            .unwrap();
        assert!(engine.catalog_export_gebco(layer, out).is_err());
    }

    #[test]
    fn catalog_terrain_ffi_matches_session() {
        let engine = Engine::new();
        let area = json!({"kind":"typed_bounds","bounds":{"west":7.52,"south":46.10,"east":7.62,"north":46.22}});
        for bare in [true, false] {
            let req = json!({"area":area,"max_download_bytes":33554432,"zoom":11,"bare_earth":bare,"require_known_datum":true});
            let direct = engine
                .with(|s| s.catalog_terrain_options(serde_json::from_value(req.clone()).unwrap()))
                .unwrap();
            assert_eq!(
                engine.catalog_terrain_options(req.to_string()).unwrap(),
                serde_json::to_string(&direct).unwrap()
            );
            assert_eq!(direct.recommended_dataset_id.is_none(), bare);
        }
        let req = json!({"area":area,"dataset_id":"copernicus.glo-90"});
        let capped = engine
            .catalog_terrain_plan(req.to_string(), 33554432)
            .unwrap();
        let plan: carto_session::AcquisitionPlan = serde_json::from_str(&capped).unwrap();
        assert_eq!(plan.transfer.unwrap().max_download_bytes, Some(33554432));
        assert!(engine.catalog_terrain_plan(req.to_string(), 0).is_err());
    }

    #[test]
    fn opentopography_ffi_rejects_add_without_resolving_a_profile() {
        let engine = Engine::new();
        let denied = engine
            .set_catalog_credential(
                "private".into(),
                "opentopography".into(),
                "test-secret".into(),
            )
            .unwrap_err()
            .to_string();
        assert!(denied.contains("disabled") && !denied.contains("test-secret"));
        for (east, north, within) in [(-105.26, 40.01, true), (-105., 40.3, false)] {
            let request = json!({"dataset_id":"opentopography.usgs-1m","area":{"kind":"typed_bounds",
                "bounds":{"west":-105.27,"south":40.,"east":east,"north":north}}});
            let json = engine.catalog_plan(request.to_string()).unwrap();
            let plan: AcquisitionPlan = serde_json::from_str(&json).unwrap();
            assert!(!plan.acquirable && plan.transfer.is_none());
            let review = plan.opentopography.unwrap();
            assert_eq!(review.limit_km2, 250);
            assert_eq!(review.within_limit, Some(within));
            assert_eq!(review.direct_dataset_id, "usgs.3dep-1m");
            assert!(engine.clone().catalog_acquisition_run(json, None).is_err());
        }
        engine
            .with(|s| {
                assert!(s.job_list().is_empty() && s.list_layers().is_empty());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn catalog_transfer_ffi_checks_identity_before_any_request() {
        let engine = Engine::new();
        let plan_id = "a".repeat(64);
        let status: serde_json::Value =
            serde_json::from_str(&engine.catalog_transfer_status(plan_id.clone()).unwrap())
                .unwrap();
        assert_eq!(status["plan_id"], plan_id);
        assert_eq!(status["can_resume"], false);
        assert!(status["delivery"].is_null());
        assert!(engine.catalog_transfer_status("../jobs".into()).is_err());
        assert!(
            engine
                .clone()
                .catalog_acquisition_resume("{}".into(), "other".into())
                .is_err()
        );
        assert!(
            engine
                .catalog_acquisition_restart("{}".into(), "other".into())
                .is_err()
        );
    }

    #[test]
    fn catalog_ffi_acs_refuses_mismatch_and_applies_the_same_offline_preview() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let engine = Engine::new();
        let input =
            json!({"boundary_id":"census.county-2024-20m","estimate":"B01003_001E"}).to_string();
        let status: serde_json::Value =
            serde_json::from_str(&engine.catalog_acs_describe(input.clone()).unwrap()).unwrap();
        assert_eq!(status["plan"]["variable"]["margin"], "B01003_001M");
        assert!(
            engine
                .catalog_acs_describe(input.replace("2024", "2025"))
                .is_err()
        );
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/downloads/census/cb_2024_us_county_20m.zip");
        if !path.exists() {
            eprintln!("run testdata/fetch.sh --census for ACS integration");
            return;
        }
        let server = FaultServer::start();
        server.set_resource(
            "/cb_2024_us_county_20m.zip",
            Resource::new(std::fs::read(path).unwrap(), r#""2024""#, "application/zip"),
        );

        engine
            .set_catalog_census_base_url(Some(server.base_url()))
            .unwrap();
        let plan=engine.catalog_plan(json!({"dataset_id":"census.county-2024-20m","area":{"kind":"typed_bounds","bounds":{"west":-88.6,"south":30.0,"east":-84.7,"north":35.2}}}).to_string()).unwrap();
        let job = engine.clone().catalog_acquisition_run(plan, None).unwrap();
        let done = wait_for(&engine, &job);
        assert_eq!(done.state, crate::jobs::JobState::Completed, "{done:?}");
        drop(server);
        let id = engine.with(|s| Ok(s.list_layers()[0].id.clone())).unwrap();
        assert!(
            engine
                .catalog_acs_preview(
                    input.clone(),
                    id.clone(),
                    false,
                    false,
                    super::ServiceDescribeControl::new()
                )
                .is_err()
        );
        let cancelled = super::ServiceDescribeControl::new();
        cancelled.cancel();
        assert!(
            engine
                .catalog_acs_preview(input.clone(), id.clone(), true, false, cancelled)
                .is_err()
        );
        let reply = engine
            .catalog_acs_preview(input, id, true, false, super::ServiceDescribeControl::new())
            .unwrap();
        let admission = engine
            .document_lifecycle_control()
            .begin_native_edit()
            .unwrap();
        let preview: serde_json::Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(preview["counts"]["matched"], 9);
        assert_eq!(preview["counts"]["suppressed"], 1);
        assert_eq!(
            engine
                .catalog_acs_apply(admission.clone(), preview["id"].as_str().unwrap().into())
                .unwrap(),
            reply
        );
        admission.finish();
    }

    #[test]
    fn catalog_ffi_census_matches_review_refusal_and_visible_delivery() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let engine = Engine::new();
        let mut input = json!({"level":"county","vintage":2025,"product":"20m"});
        let reply = engine.catalog_census_review(input.to_string()).unwrap();
        let expected =
            carto_catalog::census::review(&serde_json::from_value(input.clone()).unwrap()).unwrap();
        assert_eq!(reply, serde_json::to_string(&expected).unwrap());
        input["table"] =
            json!({"level":"county","vintage":2024,"geoid_text_width":5,"has_measure":true});
        assert!(
            engine
                .catalog_census_review(input.to_string())
                .unwrap_err()
                .to_string()
                .contains("GEOID")
        );
        assert!(
            engine
                .set_catalog_census_base_url(Some("https://invalid.example/?token=secret".into()))
                .is_err()
        );
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/downloads/census/cb_2025_us_county_20m.zip");
        if !path.exists() {
            eprintln!("run testdata/fetch.sh --census for the Add check");
            return;
        }
        let server = FaultServer::start();
        server.set_resource(
            "/cb_2025_us_county_20m.zip",
            Resource::new(std::fs::read(path).unwrap(), r#""2025""#, "application/zip"),
        );
        engine
            .set_catalog_census_base_url(Some(server.base_url()))
            .unwrap();
        let plan=engine.catalog_plan(json!({"dataset_id":expected.selected_id,"area":{"kind":"typed_bounds","bounds":{"west":-86.70,"south":32.47,"east":-86.65,"north":32.51}}}).to_string()).unwrap();
        assert!(server.requests().is_empty());
        let id = engine.clone().catalog_acquisition_run(plan, None).unwrap();
        let done = wait_for(&engine, &id);
        assert_eq!(done.state, crate::jobs::JobState::Completed, "{done:?}");
        let result: serde_json::Value =
            serde_json::from_str(done.result_json.as_deref().unwrap()).unwrap();
        assert_eq!(result["snapshot"]["dataset_id"], expected.selected_id);
        assert_eq!(result["snapshot"]["delivered_count"], 1);
        assert_eq!(result["snapshot"]["feature_key"]["column"], "GEOID");
    }

    #[cfg(feature = "mac-smoke")]
    #[test]
    fn firms_smoke_add_accepts_only_the_recorded_request_and_reopens_disconnected() {
        use crate::jobs::JobState;
        use carto_catalog::firms;
        let engine = Engine::new();
        engine.set_crs("EPSG:4326".into()).unwrap();
        let plan = |e: &Engine, dataset: &str, west: f64| {
            let request = json!({"dataset_id": dataset, "clip": true, "area": {
                "kind": "typed_bounds", "bounds": {"west": west, "south": -28.6, "east": 22.6, "north": -28.5}
            }});
            e.catalog_plan(request.to_string()).unwrap()
        };
        let disconnected = |e: &Engine| {
            let text = plan(e, firms::THREE_DAYS, 22.5);
            assert!(
                !serde_json::from_str::<AcquisitionPlan>(&text)
                    .unwrap()
                    .acquirable
            );
        };
        disconnected(&engine);
        engine.install_firms_smoke().unwrap();
        let run = |dataset, west| {
            let text = plan(&engine, dataset, west);
            let id = engine.clone().catalog_acquisition_run(text, None).unwrap();
            wait_for(&engine, &id)
        };
        for (dataset, west) in [(firms::TODAY, 22.5), (firms::THREE_DAYS, 22.4)] {
            let refused = run(dataset, west);
            assert_eq!(refused.state, JobState::Failed);
            assert!(
                refused
                    .diagnostic
                    .unwrap()
                    .contains("No matching FIRMS recording")
            );
            assert!(engine.list_layers().is_empty());
        }
        let done = run(firms::THREE_DAYS, 22.5);
        assert_eq!(done.state, JobState::Completed, "{done:?}");
        let result: serde_json::Value =
            serde_json::from_str(done.result_json.as_deref().unwrap()).unwrap();
        let expected: serde_json::Value =
            serde_json::from_str(include_str!("../../../../testdata/firms/delivery.json")).unwrap();
        assert_eq!(result["snapshot"]["firms"], expected);
        assert!(!done.result_json.unwrap().contains(&"0".repeat(32)));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("FIRMS.bcarto").to_str().unwrap().to_owned();
        engine.save_package(path.clone()).unwrap();
        let cold = Engine::new();
        cold.open_package(path).unwrap();
        disconnected(&cold);
        let id = cold.list_layers()[0].id.clone();
        let text = cold
            .catalog_firms(firms::THREE_DAYS.into(), Some(id))
            .unwrap();
        let report: firms::FirmsReport = serde_json::from_str(&text).unwrap();
        assert_eq!(report.count, Some(15));
        assert_eq!(Some(report.checked_at), report.expires_at);
        assert_eq!(report.freshness, firms::Freshness::Expired);
    }

    #[test]
    fn catalog_ffi_osm_requires_odbl_and_does_not_return_paths() {
        let engine = Engine::new();
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../testdata/osm/border-v1.osm.pbf")
            .to_string_lossy()
            .into_owned();
        assert!(
            engine
                .catalog_osm_files(vec![path.clone()], "trails".into(), false)
                .is_err()
        );
        let descriptor = engine
            .catalog_osm_files(vec![path], "trails".into(), true)
            .unwrap();
        assert!(descriptor.contains("osm-local.trails") && !descriptor.contains("border-v1"));
        let req = r#"{"region":"liechtenstein","budget_bytes":10}"#;
        let report: carto_catalog::osm::OsmReview =
            serde_json::from_str(&engine.catalog_osm(req.into()).unwrap()).unwrap();
        assert_eq!(report.whole_file_bytes, Some(carto_catalog::osm::BYTES));
        assert!(report.blocker.is_some());
    }

    #[test]
    fn firms_ffi_inspection_is_bounded_and_offline() {
        let engine = Engine::new();
        let id = carto_catalog::firms::TODAY;
        let report: carto_catalog::firms::FirmsReport =
            serde_json::from_str(&engine.catalog_firms(id.into(), None).unwrap()).unwrap();
        assert_eq!(
            report,
            carto_catalog::firms::report(id, None, report.checked_at).unwrap()
        );
        assert!(engine.catalog_firms("world".into(), None).is_err());
        assert!(engine.job_list().is_empty());
    }

    #[test]
    fn catalog_lookout_receipt_uses_the_same_typed_engine_inspection() {
        let engine = Engine::new();
        let report: serde_json::Value =
            serde_json::from_str(&engine.catalog_lookout_inventory().unwrap()).unwrap();
        assert_eq!(report["accepted_rows"], 82);
        assert_eq!(report["rejected_rows"], 0);
        assert_eq!(report["diagnostics"][0]["code"], "duplicate_name");
        assert!(
            engine
                .catalog_layer_lookout_inventory("missing".into())
                .is_err()
        );
    }

    #[test]
    fn catalog_replay_ffi_matches_session_and_denies_unbounded_queries() {
        let _denied = carto_data::http::NetworkDenied::enter();
        let mut session = carto_session::CatalogReplay::new(1000).unwrap();
        let replay = CatalogReplayIndex::new(1000).unwrap();
        let questions = carto_catalog::replay::questions().unwrap();
        assert_eq!(replay.questions_json(), carto_catalog::replay::QUESTIONS);
        for q in questions {
            let input = serde_json::json!({"text":q.text});
            let expected = session
                .search(serde_json::from_value(input.clone()).unwrap())
                .unwrap();
            let actual = replay.catalog_search(input.to_string()).unwrap();
            assert_eq!(actual, serde_json::to_string(&expected).unwrap());
        }
        assert!(CatalogReplayIndex::new(1001).is_err());
        assert!(replay.catalog_search(r#"{"limit":51}"#.into()).is_err());
        assert!(
            replay
                .catalog_search(r#"{"endpoint":"https://invalid.test/"}"#.into())
                .is_err()
        );
        assert_eq!(replay.rejected_requests().unwrap(), 0);
    }

    #[test]
    fn catalog_ffi_registry_is_offline_and_refuses_unknown_products() {
        let engine = Engine::new();
        let id = "overture.buildings".to_string();
        let cached = engine.catalog_registry_status(id.clone()).unwrap();
        assert_eq!(
            cached,
            engine.catalog_registry_review(id, None, None).unwrap()
        );
        assert!(
            engine
                .catalog_registry_status("unknown.product".into())
                .is_err()
        );
    }

    #[test]
    fn overture_district_ffi_matches_the_projected_plan_and_refuses_unknown_columns() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../../../testdata/overture-district.json"))
                .unwrap();
        let e = Engine::new();
        let mut request = fixture["request"].clone();
        let plan = e.catalog_plan(request.to_string()).unwrap();
        let direct = e
            .with(|s| s.catalog_plan(serde_json::from_value(request.clone()).unwrap()))
            .unwrap();
        assert_eq!(serde_json::to_string(&direct).unwrap(), plan);
        assert_eq!(
            direct.overture_options().unwrap().fields,
            ["id", "height", "geometry"]
        );
        request["service_options"]["overture"]["fields"] = json!([fixture["invalid_field"]]);
        let err = e.catalog_plan(request.to_string()).unwrap_err().to_string();
        assert!(!err.contains("not-a-field"));
        assert!(e.set_catalog_overture_fixture_port(0).is_err());
    }

    #[test]
    fn catalog_ffi_search_filters_and_cursor_refusals() {
        let engine = Engine::new();
        let revision = engine.revision();
        let mut request = json!({"text":"1 m DEM","limit":1,"filters":{"role":"elevation"}});
        let page: CatalogSearchPage =
            serde_json::from_str(&engine.catalog_search(request.to_string()).unwrap()).unwrap();
        assert_eq!(page.hits[0].dataset_id, "usgs.3dep-1m");
        request["cursor"] = json!(page.next_cursor.unwrap());
        let reply = engine.catalog_search(request.to_string()).unwrap();
        let direct = engine
            .with(|s| s.catalog_search(serde_json::from_value(request.clone()).unwrap()))
            .unwrap();
        assert_eq!(direct.offset, 1);
        assert_eq!(reply, serde_json::to_string(&direct).unwrap());
        request["filters"] = json!({"role":"services"});
        assert!(engine.catalog_search(request.to_string()).is_err());
        assert_eq!(engine.revision(), revision);
        assert!(engine.job_list().is_empty());
    }

    #[test]
    fn catalog_ffi_places_match_local_index() {
        use carto_testkit::catalog::gazetteer;
        let dir = tempfile::tempdir().unwrap();
        gazetteer::isolated(dir.path(), || {
            let _offline = carto_data::http::NetworkDenied::enter();
            let e = Engine::new();
            let files = serde_json::to_string(&gazetteer::extracts()).unwrap();
            let query = |text: &str| {
                serde_json::from_str::<carto_catalog::places::PlacePage>(
                    &e.catalog_place_query(json!({"text":text}).to_string())
                        .unwrap(),
                )
                .unwrap()
            };
            let version = query("").version;
            e.catalog_place_prepare(version.clone(), files.clone())
                .unwrap();
            assert_eq!(query("Springfield").total, 2);
            let page = query("Munchen");
            assert_eq!(page.hits[0].title, "München");
            assert_eq!(
                query("慕尼黑").hits[0].matched.language.as_deref(),
                Some("zh")
            );
            assert_eq!(query("Monachium").hits[0].matched.status, "historical");
            assert!(
                e.catalog_place_label(version, "gnis:1001".into(), None)
                    .is_err()
            );
            let latest = e
                .catalog_place_label(page.version, "geonames:1001".into(), Some("Home".into()))
                .unwrap();
            assert_eq!(
                query("Munchen").hits[0].manual_label.as_deref(),
                Some("Home")
            );
            let refused = files.replace("gnis.txt", "refused.txt");
            assert!(e.catalog_place_prepare(latest, refused).is_err());
            assert_eq!(query("Springfield").total, 2);
        });
    }

    #[test]
    fn catalog_ffi_swiss_review_and_preflight_are_offline() {
        use carto_session::{
            AreaKind, Session,
            swiss::{ALPS, Choice},
        };
        let e = Engine::new();
        let mut req = Session::swiss_recipe(
            AreaKind::Place {
                name: "Matterhorn".into(),
                provider: "manual".into(),
                bounds: ALPS,
            },
            Choice::default(),
        );
        let plan = e.with(|s| s.catalog_plan(req.clone())).unwrap();
        assert!(plan.acquirable);
        assert_eq!(
            e.catalog_plan(serde_json::to_string(&req).unwrap())
                .unwrap(),
            serde_json::to_string(&plan).unwrap()
        );
        req.service_options
            .as_mut()
            .unwrap()
            .survey
            .as_mut()
            .unwrap()
            .choice
            .year = 2018;
        assert!(
            e.catalog_swiss_find(
                serde_json::to_string(&req).unwrap(),
                ServiceDescribeControl::new()
            )
            .is_err()
        );
        assert!(e.job_list().is_empty());
    }

    #[test]
    fn catalog_ffi_library_matches_saved_references() {
        let e = Engine::new();
        let query = || {
            let text = e
                .catalog_library_query("project".into(), "".into(), 0, false)
                .unwrap();
            serde_json::from_str::<carto_catalog::library::LibraryPage>(&text).unwrap()
        };
        let before = query();
        let save = json!({"operation":"save","dataset_ids":["overture.places"]}).to_string();
        assert!(
            e.catalog_library_edit("project".into(), before.version.clone(), save.clone())
                .unwrap()
        );
        assert!(
            e.catalog_library_edit("project".into(), before.version, save)
                .is_err()
        );
        let after = query();
        assert_eq!(
            after.items[0].dataset_id.as_deref(),
            Some("overture.places")
        );
        assert!(
            e.catalog_folder_bookmark(after.items[0].id.to_string())
                .is_err()
        );
        assert_eq!(
            after,
            e.with(|s| s.catalog_library_query("project", "", 0, false))
                .unwrap()
        );
    }

    #[test]
    fn catalog_ffi_round_trips_engine_json() {
        let engine = Engine::new();
        let page: CatalogSearchPage = serde_json::from_str(
            &engine
                .catalog_search(json!({"text":"buildings"}).to_string())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(page.hits[0].dataset_id, "overture.buildings");
        let descriptor: DatasetDescriptor =
            serde_json::from_str(&engine.catalog_describe("overture.places".into()).unwrap())
                .unwrap();
        assert_eq!(descriptor.id, "overture.places");
        assert!(engine.catalog_describe("nope.none".into()).is_err());
        let reply = engine
            .catalog_plan(
                json!({"dataset_id":"overture.land_cover","area":{"kind":"map_extent"}})
                    .to_string(),
            )
            .unwrap();
        let plan: AcquisitionPlan = serde_json::from_str(&reply).unwrap();
        assert!(!plan.acquirable);
        assert_eq!(plan.area.crs, "EPSG:4326");
        // The reply is the engine's JSON exactly: what the CLI's --json and
        // the assistant's catalog.acquisition.preview print (CAT-07).
        let direct = engine
            .with(|s| {
                s.catalog_plan(carto_session::PlanRequest {
                    area_rule: Default::default(),
                    dataset_id: "overture.land_cover".into(),
                    area: carto_session::AreaKind::MapExtent,
                    clip: true,
                    layer_name: None,
                    credential: Default::default(),
                    zoom: None,
                    service_options: None,
                    ogc_imagery: None,
                })
            })
            .unwrap();
        assert_eq!(reply, serde_json::to_string(&direct).unwrap());
        assert!(engine.catalog_plan("{".into()).is_err());
        // A place (#56): its bounds are frozen exactly, its name kept, and
        // it is framed in the map CRS without committing anything.
        engine.set_crs("EPSG:3857".into()).unwrap();
        let revision = engine.with(|s| Ok(s.revision())).unwrap();
        let bounds = json!({"west":-110.80,"south":43.45,"east":-110.72,"north":43.51});
        let plan: AcquisitionPlan = serde_json::from_str(
            &engine
                .catalog_plan(
                    json!({"dataset_id":"overture.places","area":{"kind":"place",
                        "name":"Jackson, WY","provider":"apple_maps","bounds":bounds}})
                    .to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(serde_json::to_value(plan.area.bounds).unwrap(), bounds);
        assert_eq!(plan.area.source_crs, "EPSG:3857");
        let json = serde_json::to_value(&plan.area.kind).unwrap();
        assert_eq!(json["name"], "Jackson, WY");
        let framed = engine
            .map_extent_of_lonlat(crate::LonLatBounds {
                west: -110.80,
                south: 43.45,
                east: -110.72,
                north: 43.51,
            })
            .unwrap()
            .expect("Jackson is on a Mercator map");
        assert_eq!(crate::ViewExtent::from(plan.area.source_extent), framed);
        let polar = crate::LonLatBounds {
            west: -10.0,
            south: 80.0,
            east: 10.0,
            north: 90.0,
        };
        assert_eq!(engine.map_extent_of_lonlat(polar).unwrap(), None);
        assert!(
            engine
                .catalog_plan(
                    json!({"dataset_id":"overture.places","area":{"kind":"place",
                        "name":"Jackson","provider":"nominatim","bounds":bounds}})
                    .to_string()
                )
                .is_err()
        );
        assert_eq!(engine.with(|s| Ok(s.revision())).unwrap(), revision);
        assert!(
            engine
                .catalog_search(json!({"secret":"k"}).to_string())
                .is_err()
        );
    }

    /// A lon/lat document with a layer and the fixture pack served on a
    /// fault server; returns the plan JSON for the fixture's places.
    fn fixture(
        server: &carto_testkit::catalog::server::FaultServer,
        dir: &std::path::Path,
    ) -> (std::sync::Arc<Engine>, String) {
        let engine = Engine::new();
        engine.set_crs("EPSG:4326".into()).unwrap();
        let local = dir.join("square.geojson");
        std::fs::write(
            &local,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
            "geometry":{"type":"Polygon","coordinates":[[[9,49],[11,49],[11,51],[9,51],[9,49]]]}}]}"#,
        )
        .unwrap();
        engine
            .import_vector(local.to_string_lossy().into_owned(), None)
            .unwrap();
        engine
            .set_catalog_fixture_base_url(Some(server.base_url()))
            .unwrap();
        let plan = engine
            .catalog_plan(
                json!({"dataset_id":"fixture.places","area":{"kind":"current_view",
                       "extent":{"min_x":10.0,"min_y":50.0,"max_x":10.1,"max_y":50.08}}})
                .to_string(),
            )
            .unwrap();
        (engine, plan)
    }

    #[test]
    fn water_ffi_uses_the_reviewed_station_and_date_selection() {
        let server = carto_testkit::catalog::server::FaultServer::start();
        carto_testkit::catalog::fixtures::serve_water(&server);
        let engine = Engine::new();
        engine.set_crs("EPSG:4326".into()).unwrap();
        assert!(
            engine
                .set_catalog_water_base_url(Some("https://example.invalid".into()))
                .is_err()
        );
        engine
            .set_catalog_water_base_url(Some(server.base_url()))
            .unwrap();
        let area = json!({"kind":"typed_bounds","bounds":{"west":-105.18,"south":40.05,"east":-105.17,"north":40.06}});
        let observations = || {
            engine.catalog_plan(json!({"dataset_id":"usgs-water.continuous","area":area,"service_options":{"water":{
            "station_ids":["USGS-00000001","USGS-00000002"],"parameter_code":"00060","start":"2024-05-01","end":"2024-05-03"
        }}}).to_string()).unwrap()
        };
        let blocked: AcquisitionPlan = serde_json::from_str(&observations()).unwrap();
        assert!(!blocked.acquirable);
        assert!(
            engine
                .clone()
                .catalog_acquisition_run(observations(), None)
                .is_err()
        );
        let sites = engine
            .catalog_plan(
                json!({"dataset_id":"usgs-water.monitoring-locations","area":area}).to_string(),
            )
            .unwrap();
        assert!(server.requests().is_empty());
        let run = |plan| {
            let job = engine.clone().catalog_acquisition_run(plan, None).unwrap();
            let record = wait_for(&engine, &job);
            assert_eq!(record.state, crate::jobs::JobState::Completed, "{record:?}");
        };
        run(sites);
        let plan: AcquisitionPlan = serde_json::from_str(&observations()).unwrap();
        assert!(plan.acquirable);
        let review = plan.water.unwrap();
        assert_eq!(review.collections[20], "coordinate-accuracy-codes");
        assert_eq!(review.station_ids.len(), 2);
        run(observations());
        assert_eq!(engine.list_layers().len(), 2);
        assert!(engine.list_layers().iter().any(|l| {
            let source = engine.layer_source(l.id.clone()).unwrap().unwrap();
            let data: serde_json::Value = serde_json::from_str(&source).unwrap();
            data["snapshot"]["delivered_count"] == 3
        }));
    }

    /// #349 through the FFI: describe an OGC API Features fixture service,
    /// find its collection by search, plan it (blocked by licence check),
    /// record the licence and add it off the lock as one layer.
    #[test]
    fn catalog_ffi_describes_a_service_off_lock() {
        use carto_testkit::catalog::fixtures::{page_with_next, service_document};
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        let base = server.url("/ogc");
        let json = |bytes: Vec<u8>| Resource::new(bytes, "\"f\"", "application/json");
        server.set_resource("/ogc", json(service_document("ogc/landing.json", &base)));
        server.set_resource(
            "/ogc/conformance",
            json(service_document("ogc/conformance.json", &base)),
        );
        server.set_resource(
            "/ogc/collections",
            json(service_document("ogc/collections.json", &base)),
        );
        server.set_resource(
            "/ogc/collections/places",
            json(service_document("ogc/collections.json", &base)),
        );
        server.set_resource(
            "/ogc/collections/places/queryables",
            json(service_document("ogc/queryables.json", &base)),
        );
        server.set_resource(
            "/ogc/collections/places/items?limit=1",
            json(page_with_next(1, None)),
        );
        server.set_resource(
            "/ogc/collections/places/items?bbox=10,50,10.1,50.08&limit=1000",
            json(page_with_next(1, Some(&server.url("/ogc/n/2")))),
        );
        server.set_resource(
            "/ogc/n/2",
            json(page_with_next(2, Some(&server.url("/ogc/n/3")))),
        );
        server.set_resource("/ogc/n/3", json(page_with_next(3, None)));
        let dir = tempfile::tempdir().unwrap();
        let (engine, _) = fixture(&server, dir.path());
        let listing = engine
            .catalog_inspect_service(base.clone(), None, None, ServiceDescribeControl::new())
            .unwrap();
        let report: carto_session::ServiceInspection =
            serde_json::from_str(&listing.report_json().unwrap()).unwrap();
        assert_eq!(report.uninspected[0].name, "places");
        assert!(report.description.datasets.is_empty());
        let before = server.requests().len();
        let cancel = ServiceDescribeControl::new();
        cancel.cancel();
        assert!(
            engine
                .catalog_inspect_service(base.clone(), None, None, cancel)
                .is_err()
        );
        assert!(
            engine
                .catalog_inspect_service(
                    server.url("/foreign"),
                    Some("places".into()),
                    Some(listing.clone()),
                    ServiceDescribeControl::new()
                )
                .is_err()
        );
        assert_eq!(before, server.requests().len());
        let detail = engine
            .catalog_inspect_service(
                base.clone(),
                Some("places".into()),
                Some(listing),
                ServiceDescribeControl::new(),
            )
            .unwrap();
        let reviewed = &detail.report.description.datasets[0];
        let ids = vec![reviewed.id.clone()];
        assert!(engine.catalog_describe(ids[0].clone()).is_err());
        assert!(
            Engine::new()
                .catalog_accept_inspection(detail.clone(), ids.clone(), None, None)
                .is_err()
        );
        assert!(
            engine
                .catalog_accept_inspection(
                    detail.clone(),
                    vec!["overture.places".into()],
                    None,
                    None
                )
                .is_err()
        );
        let rev = engine.revision();
        assert!(
            !engine
                .catalog_accept_inspection(detail.clone(), ids.clone(), None, None)
                .unwrap()
        );
        assert_eq!(engine.revision(), rev);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(
                &engine.catalog_describe(ids[0].clone()).unwrap()
            )
            .unwrap(),
            serde_json::to_value(reviewed).unwrap()
        );
        let reply: serde_json::Value =
            serde_json::from_str(&engine.catalog_describe_service(base.clone()).unwrap()).unwrap();
        assert_eq!(reply["kind"], "ogc_features");
        let id = reply["datasets"][0]["id"].as_str().unwrap().to_string();
        assert!(id.starts_with("ogc-features.places-"), "{id}");
        let page: CatalogSearchPage = serde_json::from_str(
            &engine
                .catalog_search(json!({"text":"fixture service"}).to_string())
                .unwrap(),
        )
        .unwrap();
        assert!(page.hits.iter().any(|h| h.dataset_id == id));
        let request = json!({"dataset_id": id, "area": {"kind": "current_view",
            "extent": {"min_x": 10.0, "min_y": 50.0, "max_x": 10.1, "max_y": 50.08}}})
        .to_string();
        let blocked: AcquisitionPlan =
            serde_json::from_str(&engine.catalog_plan(request.clone()).unwrap()).unwrap();
        assert!(!blocked.acquirable);
        assert!(
            engine
                .catalog_set_service_licence(
                    json!({"dataset_id": id, "name": "", "attribution": "x"}).to_string()
                )
                .is_err()
        );
        let updated: DatasetDescriptor = serde_json::from_str(
            &engine
                .catalog_set_service_licence(
                    json!({"dataset_id": id, "name": "CC0-1.0", "attribution": "Fixture"})
                        .to_string(),
                )
                .unwrap(),
        )
        .unwrap();
        assert_eq!(updated.licence.status, carto_session::LicenceStatus::Known);
        let plan = engine.catalog_plan(request).unwrap();
        let job = engine.clone().catalog_acquisition_run(plan, None).unwrap();
        let record = wait_for(&engine, &job);
        assert_eq!(record.state, crate::jobs::JobState::Completed, "{record:?}");
        assert!(
            engine
                .list_layers()
                .iter()
                .any(|l| l.name == "Fixture service places")
        );
        assert_eq!(
            engine.undo().unwrap().as_deref(),
            Some("Add “Fixture service places”")
        );
        assert!(
            !engine
                .list_layers()
                .iter()
                .any(|l| l.name == "Fixture service places")
        );
        // Review of #820: a describe cancelled (the sheet dismissed) adds
        // nothing, even when its requests had all been answered.
        let control = super::ServiceDescribeControl::new();
        control.cancel();
        let before = engine
            .catalog_search(json!({"text":"fixture service"}).to_string())
            .unwrap();
        assert!(
            engine
                .catalog_describe_service_cancellable(base.clone(), control)
                .is_err()
        );
        assert_eq!(
            engine
                .catalog_search(json!({"text":"fixture service"}).to_string())
                .unwrap(),
            before
        );
        // A URL with a key in its query is refused before any request.
        let requests = server.requests().len();
        assert!(
            engine
                .catalog_describe_service(format!("{base}?apikey=secret"))
                .is_err()
        );
        assert_eq!(server.requests().len(), requests);
    }

    #[test]
    fn catalog_ffi_cover_chip_requires_explicit_eligible_print_confirmation() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cover.tif");
        for (edition, code, confirm, expected) in [
            ("annual-nlcd.conus-2023", 41, false, "unknown"),
            ("annual-nlcd.conus-2023", 41, true, "conditional"),
            ("worldcover.map-2021-v200", 10, false, "unknown"),
            ("worldcover.map-2021-v200", 10, true, "conditional"),
            ("worldcover.map-2020-v100", 30, true, "conditional"),
        ] {
            carto_data::raster_crop::write_worldcover(&path, [-105., 40.], [2, 2], vec![code; 4])
                .unwrap();
            let engine = Engine::new();
            let chip = engine
                .prepare_cover_chip(
                    edition.into(),
                    path.to_str().unwrap().into(),
                    ServiceDescribeControl::new(),
                )
                .unwrap();
            let before = engine.revision();
            let admission = engine
                .document_lifecycle_control()
                .begin_native_edit()
                .unwrap();
            let id = engine
                .commit_cover_chip_native(admission, chip, confirm)
                .unwrap();
            assert!(engine.revision() > before);
            let report = engine.layer_source(id).unwrap().unwrap();
            let source: serde_json::Value = serde_json::from_str(&report).unwrap();
            assert_eq!(source["rights"]["printing"], expected);
            assert_eq!(source["rights"]["embedding"], "unknown");
            assert_eq!(source["rights"]["redistribution"], "unknown");
        }
    }

    #[test]
    fn catalog_ffi_worldcover_legend_matches_and_rejects_unknown_editions() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let e = Engine::new();
        let id = "worldcover.map-2021-v200";
        let other = "worldcover.map-2020-v100";
        let got: serde_json::Value =
            serde_json::from_str(&e.catalog_land_cover(id.into(), Some(other.into())).unwrap())
                .unwrap();
        let expected = carto_session::Session::new("Forest")
            .catalog_land_cover(id, Some(other))
            .unwrap();
        assert_eq!(got, serde_json::to_value(expected).unwrap());
        assert!(e.catalog_land_cover("missing".into(), None).is_err());
    }

    /// #347 through the FFI: describe a STAC fixture API, search its scenes
    /// off the lock (kept in the engine, a plan pins them), record the
    /// licence and add one composite off the lock as one undoable layer.
    #[test]
    fn catalog_ffi_sentinel_c1_review_is_offline_and_requires_a_returned_id() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let engine = Engine::new();
        let expected = carto_session::Session::new("July").catalog_scene_evidence(0);
        let value: serde_json::Value =
            serde_json::from_str(&engine.catalog_scene_evidence(0).unwrap()).unwrap();
        assert_eq!(value, serde_json::to_value(expected).unwrap());
        let error = engine
            .catalog_scene_read(
                r#"{"url":"https://secret.invalid/"}"#.into(),
                super::ServiceDescribeControl::new(),
            )
            .unwrap_err();
        assert!(!error.to_string().contains("secret"));
    }

    #[test]
    fn naip_ffi_analytic_and_preview_refusal_are_offline() {
        let _denied = carto_data::http::NetworkDenied::enter();
        let engine = Engine::new();
        let id = "naip.co-2023-30cm";
        let result: serde_json::Value =
            serde_json::from_str(&engine.catalog_naip(id.into(), false, true).unwrap()).unwrap();
        assert_eq!(
            result,
            serde_json::to_value(
                carto_session::Session::new("Survey")
                    .catalog_naip(id, false, true)
                    .unwrap()
            )
            .unwrap()
        );
        assert!(engine.catalog_naip(id.into(), true, true).is_err());
    }

    #[test]
    fn catalog_ffi_landsat_plan_and_refusal_are_offline() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let engine = Engine::new();
        engine.set_crs("EPSG:4326".into()).unwrap();
        engine
            .set_view_extent(crate::ViewExtent {
                min_x: -105.3,
                min_y: 40.,
                max_x: -105.28,
                max_y: 40.02,
            })
            .unwrap();
        let expected = carto_session::Session::new("Landsat").catalog_scene_evidence_for(0, true);
        let report: serde_json::Value =
            serde_json::from_str(&engine.catalog_landsat_evidence(0).unwrap()).unwrap();
        assert_eq!(report, serde_json::to_value(expected).unwrap());
        let request = json!({"dataset_id":carto_session::LANDSAT_DATASET,
            "area":{"kind":"map_extent"},"credential":{"kind":"profile","profile_id":"survey"},
            "service_options":{"imagery":{"scenes":["LC09_L2SP_033032_20261227_02_T1"]}}});
        let wire = engine.catalog_plan(request.to_string()).unwrap();
        let plan: AcquisitionPlan = serde_json::from_str(&wire).unwrap();
        assert!(plan.acquirable);
        assert_eq!(
            plan.destination.destination_host,
            carto_session::LANDSAT_HOST
        );
        assert_eq!(plan.connection_scope.unwrap().profile_id, "survey");
        assert!(
            engine
                .clone()
                .catalog_acquisition_run(wire.clone(), None)
                .is_err()
        );
        assert!(
            engine
                .catalog_acquisition_run_with_approval(wire, None, Some("another".into()))
                .is_err()
        );
    }

    #[test]
    fn catalog_ffi_stac_search_off_lock() {
        use carto_testkit::catalog::fixtures::{read, service_document};
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        let root = server.base_url();
        let doc = |name: &str| service_document(name, &root);
        let json = |bytes: Vec<u8>| Resource::new(bytes, "\"s\"", "application/json");
        server.set_resource("/stac/api", json(doc("stac/api/landing.json")));
        let collection = doc("stac/api/collection-s2.json");
        server.set_resource("/stac/api/collections/s2-fixture", json(collection));
        let page1 = doc("stac/api/search-page-1.json");
        server.set_resource(
            "/stac/api/collections/s2-fixture/items?limit=1",
            json(page1.clone()),
        );
        server.set_resource(
            "/stac/api/search?collections=s2-fixture&bbox=10,50,10.1,50.08&limit=100",
            json(page1),
        );
        server.set_resource(
            "/stac/api/search?page=2",
            json(doc("stac/api/search-page-2.json")),
        );
        server.set_resource(
            "/stac/api/collections/s2-fixture/items/s2-32632",
            json(doc("stac/items/s2-32632.json")),
        );
        for b in ["B04", "B03", "B02"] {
            let name = format!("stac/bands/s2-32632/{b}.tif");
            server.set_resource(
                &format!("/{name}"),
                Resource::new(read(&name), &format!("\"{b}\""), "image/tiff"),
            );
        }
        let engine = Engine::new();
        engine.set_crs("EPSG:4326".into()).unwrap();
        let base = server.url("/stac/api");
        let reply: serde_json::Value = serde_json::from_str(
            &engine
                .catalog_describe_service(format!("{base}/collections/s2-fixture"))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(reply["kind"], "stac");
        let id = reply["datasets"][0]["id"].as_str().unwrap().to_string();
        let area = json!({"kind": "current_view",
            "extent": {"min_x": 10.0, "min_y": 50.0, "max_x": 10.1, "max_y": 50.08}});
        let search: carto_session::SceneSearch = serde_json::from_str(
            &engine
                .catalog_stac_search(json!({"dataset_id": id, "area": area}).to_string())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(search.dataset_id, id);
        assert_eq!(search.candidates.len(), 4);
        assert!(
            search
                .candidates
                .iter()
                .all(|c| c.assets.iter().all(|a| !a.href.contains('?')))
        );
        // A cancelled search keeps nothing.
        let control = super::ServiceDescribeControl::new();
        control.cancel();
        assert!(
            engine
                .catalog_stac_search_cancellable(
                    json!({"dataset_id": id, "area": area}).to_string(),
                    control
                )
                .is_err()
        );
        engine
            .catalog_set_service_licence(
                json!({"dataset_id": id, "name": "CC0-1.0", "attribution": "Fixture"}).to_string(),
            )
            .unwrap();
        let plan = engine
            .catalog_plan(
                json!({"dataset_id": id, "area": area, "layer_name": "Imagery",
                    "service_options": {"imagery": {"scenes": ["s2-32632"]}}})
                .to_string(),
            )
            .unwrap();
        let parsed: AcquisitionPlan = serde_json::from_str(&plan).unwrap();
        let imagery = parsed.service_options.unwrap().imagery.unwrap();
        assert!(imagery.selection.is_some(), "pinned from the kept search");
        let job = engine.clone().catalog_acquisition_run(plan, None).unwrap();
        let record = wait_for(&engine, &job);
        assert_eq!(record.state, crate::jobs::JobState::Completed, "{record:?}");
        let layers = engine.list_layers();
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].kind, "raster");
        assert_eq!(engine.undo().unwrap().as_deref(), Some("Add “Imagery”"));
        assert!(engine.list_layers().is_empty());
    }

    fn wait_for(engine: &Engine, id: &str) -> crate::jobs::JobRecord {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let record = engine.job_record(id.into()).unwrap();
            if matches!(
                record.state,
                crate::jobs::JobState::Completed
                    | crate::jobs::JobState::Failed
                    | crate::jobs::JobState::Cancelled
            ) {
                return record;
            }
            assert!(std::time::Instant::now() < deadline, "{record:?}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[cfg(feature = "mac-smoke")]
    #[test]
    fn refresh_smoke_keeps_the_first_places_delivery_independently_pinned() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let e = Engine::new();
        let base = "http://127.0.0.1:49321";
        let places = || -> DatasetDescriptor {
            serde_json::from_str(&e.catalog_describe("fixture.places".into()).unwrap()).unwrap()
        };
        e.set_catalog_fixture_base_url(Some(base.into())).unwrap();
        let first = places();
        assert!(e.install_refresh_smoke_places(0).is_err());
        assert_eq!(first, places());
        e.install_refresh_smoke_places(49321).unwrap();
        let next = places();
        assert_eq!(next.feature_key, first.feature_key);
        assert_eq!(next.network, first.network);
        assert_eq!(next.pinned_assets.len(), 1);
        let pin = &next.pinned_assets[0];
        assert_eq!(
            pin.location,
            format!("{base}/refresh/vector/places-v1.geojson")
        );
        assert_eq!(pin.bytes, Some(1235));
        assert_ne!(pin.sha256, first.pinned_assets[0].sha256);
        assert!(pin.sha256.is_some());
        e.set_catalog_fixture_base_url(Some(base.into())).unwrap();
        assert_eq!(first, places());
        assert!(e.job_list().is_empty());
    }

    #[cfg(feature = "mac-smoke")]
    #[test]
    fn boundary_smoke_plans_offline_and_only_adds_the_pinned_loopback_multipart() {
        use crate::jobs::JobState;
        use carto_catalog::boundary::{FULL, GADM, SIMPLIFIED};
        use carto_testkit::catalog::server::{FaultServer, Resource};

        let server = FaultServer::start();
        let route = "/gbopen/multipart.geojson";
        let port: u16 = server
            .base_url()
            .rsplit(':')
            .next()
            .unwrap()
            .parse()
            .unwrap();
        let file = include_bytes!("../../../../testdata/boundary-examples/multipart.geojson");
        for damaged in [false, true] {
            let mut bytes = file.to_vec();
            if damaged {
                // Valid JSON of the same size with a different unit ID.
                let index = bytes.iter().position(|&b| b == b'1').unwrap();
                bytes[index] = b'2';
            }
            server.set_resource(
                route,
                Resource::new(bytes, "\"v1\"", "application/geo+json"),
            );
            let engine = Engine::new();
            engine.set_crs("EPSG:4326".into()).unwrap();
            let revision = engine.revision();
            let requests = server.requests().len();
            let plan = {
                let _offline = carto_data::http::NetworkDenied::enter();
                assert!(engine.install_boundary_smoke(0).is_err());
                engine.install_boundary_smoke(port).unwrap();
                assert!(engine.install_boundary_smoke(port).is_err());
                assert!(engine.catalog_describe(SIMPLIFIED.into()).is_err());
                let review = |id| {
                    engine
                        .catalog_plan(
                            json!({
                                "dataset_id":id, "area_rule":"clip", "clip":true,
                                "credential":{"kind":"profile","profile_id":"smoke"},
                                "area":{"kind":"typed_bounds","bounds":{
                                    "west":-99.5,"south":34.5,"east":-97.5,"north":35.5
                                }}
                            })
                            .to_string(),
                        )
                        .unwrap()
                };
                let blocked: AcquisitionPlan = serde_json::from_str(&review(GADM)).unwrap();
                assert!(!blocked.acquirable);
                review(FULL)
            };
            let reviewed: AcquisitionPlan = serde_json::from_str(&plan).unwrap();
            assert!(reviewed.acquirable && reviewed.connection_scope.is_none());
            assert_eq!(reviewed.credential, carto_session::CredentialRef::None);
            assert_eq!(
                reviewed.destination.destination_host,
                format!("127.0.0.1:{port}")
            );
            assert_eq!(server.requests().len(), requests);
            assert!(engine.job_list().is_empty());
            let job = engine.clone().catalog_acquisition_run(plan, None).unwrap();
            let record = wait_for(&engine, &job);
            let sent = server.requests();
            assert!(sent.len() > requests);
            assert!(
                sent[requests..]
                    .iter()
                    .all(|r| r.route == route && !r.headers.contains_key("authorization"))
            );
            if damaged {
                assert_eq!(record.state, JobState::Failed, "{record:?}");
                assert!(engine.list_layers().is_empty());
                assert_eq!(engine.revision(), revision);
                continue;
            }
            assert_eq!(record.state, JobState::Completed, "{record:?}");
            let layers = engine.list_layers();
            assert_eq!(layers.len(), 1);
            let source = engine.layer_source(layers[0].id.clone()).unwrap().unwrap();
            let report: carto_session::LayerSourceReport = serde_json::from_str(&source).unwrap();
            assert_eq!(report.snapshot.plan_id, reviewed.plan_id);
            assert_eq!(report.snapshot.attribution, reviewed.attribution);
            assert_eq!(report.snapshot.delivered_count, Some(1));
            assert_eq!(
                report.snapshot.resolved_assets[0].location,
                server.url(route)
            );
            assert!(
                report
                    .snapshot
                    .transformations
                    .iter()
                    .any(|t| t == carto_session::CUT_TO_AREA)
            );
        }
    }

    #[cfg(feature = "mac-smoke")]
    #[test]
    fn hydro_smoke_installs_only_the_pinned_river_without_network_or_credentials() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let e = Engine::new();
        let id = "hydrosheds.rivers-na";
        let revision = e.revision();
        let mut expected: DatasetDescriptor =
            serde_json::from_str(&e.catalog_describe(id.into()).unwrap()).unwrap();
        assert!(e.install_hydro_smoke_river(0).is_err());
        e.install_hydro_smoke_river(49321).unwrap();
        assert!(e.install_hydro_smoke_river(49322).is_err());
        assert!(e.catalog_describe("hydrosheds.lakes".into()).is_err());
        expected.network.destination_host = "127.0.0.1:49321".into();
        let actual: DatasetDescriptor =
            serde_json::from_str(&e.catalog_describe(id.into()).unwrap()).unwrap();
        assert_eq!(actual, expected);
        let request = json!({
            "dataset_id": id, "credential": {"kind":"profile", "profile_id":"smoke"},
            "area": {"kind":"typed_bounds","bounds":{
                "west":-110.9,"south":43.6,"east":-110.7,"north":43.8
            }}
        });
        let plan: AcquisitionPlan =
            serde_json::from_str(&e.catalog_plan(request.to_string()).unwrap()).unwrap();
        assert!(plan.acquirable && plan.connection_scope.is_none());
        assert_eq!(plan.credential, carto_session::CredentialRef::None);
        assert_eq!(plan.destination.destination_host, "127.0.0.1:49321");
        assert_eq!(e.revision(), revision);
        assert!(e.job_list().is_empty());
    }

    #[test]
    fn ffi_hydrosheds_clips_pinned_products_and_refuses_a_changed_zip() {
        use crate::jobs::JobState;
        use carto_testkit::catalog::server::{FaultServer, Resource};

        for (product, damaged) in [("rivers-na", false), ("lakes", false), ("rivers-na", true)] {
            let server = FaultServer::start();
            let engine = Engine::new();
            let mut bytes = engine
                .with(|s| Ok(s.hydro_fixture_for_test(product, &server.base_url())))
                .unwrap();
            if damaged {
                bytes[80] ^= 1;
            }
            server.set_resource(
                &format!("/{product}.zip"),
                Resource::new(bytes, "\"v1\"", "application/zip"),
            );
            let id = format!("hydrosheds.{product}");
            let request = json!({
                "dataset_id":id, "area_rule":"clip", "clip":true,
                "area":{"kind":"typed_bounds","bounds":{
                    "west":-110.9,"south":43.6,"east":-110.7,"north":43.8
                }}
            });
            let plan = engine.catalog_plan(request.to_string()).unwrap();
            let reviewed: AcquisitionPlan = serde_json::from_str(&plan).unwrap();
            assert!(reviewed.acquirable && server.requests().is_empty());
            let before = engine.project_json().unwrap();
            let revision = engine.revision();
            let job = engine.clone().catalog_acquisition_run(plan, None).unwrap();
            let record = wait_for(&engine, &job);
            assert!(!server.requests().is_empty());
            if damaged {
                assert_eq!(record.state, JobState::Failed, "{record:?}");
                assert!(
                    record
                        .diagnostic
                        .as_deref()
                        .is_some_and(|s| s.contains("checksum")),
                    "{record:?}"
                );
                assert!(engine.list_layers().is_empty());
                assert_eq!(engine.revision(), revision);
                assert_eq!(engine.project_json().unwrap(), before);
                continue;
            }
            assert_eq!(record.state, JobState::Completed, "{record:?}");
            let layers = engine.list_layers();
            assert_eq!(layers.len(), 1);
            let layer = &layers[0].id;
            let source = engine.layer_source(layer.clone()).unwrap().unwrap();
            let report: carto_session::LayerSourceReport = serde_json::from_str(&source).unwrap();
            assert_eq!(report.snapshot.dataset_id, id);
            assert_eq!(report.snapshot.plan_id, reviewed.plan_id);
            assert_eq!(report.snapshot.release, reviewed.release);
            assert_eq!(report.snapshot.licence, reviewed.licence);
            assert_eq!(report.snapshot.delivered_count, Some(1));
            let filter = match product {
                "rivers-na" => "HYRIV_ID = 70000001 AND downstream_link = 'external'",
                "lakes" => "Hylak_id = 1188 AND depth_basis = 'modelled volume'",
                _ => unreachable!(),
            };
            let query = crate::table::TableQuery {
                offset: 0,
                limit: 1,
                sort: None,
                filter: Some(filter.into()),
            };
            assert_eq!(engine.query_table(layer.clone(), query).unwrap().total, 1);
        }
    }

    #[test]
    fn ffi_transfer_rejects_a_journal_only_replay_after_reopen() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        server.set_resource(
            carto_catalog::FIXTURE_ASSET_PATH,
            Resource::new(
                carto_testkit::catalog::fixtures::read("vector/places-v1.geojson"),
                "\"v1\"",
                "application/geo+json",
            ),
        );
        let dir = tempfile::tempdir().unwrap();
        let (engine, plan) = fixture(&server, dir.path());
        let key = serde_json::from_str::<AcquisitionPlan>(&plan)
            .unwrap()
            .plan_id;
        let package = dir
            .path()
            .join("prior.bcarto")
            .to_string_lossy()
            .into_owned();
        let journal = dir.path().join("jobs").to_string_lossy().into_owned();
        engine.set_job_journal_directory(Some(journal.clone()));
        engine.save_package(package.clone()).unwrap();
        let before = engine.list_layers().len();
        let run = |e: &std::sync::Arc<Engine>| {
            e.clone()
                .catalog_acquisition_run(plan.clone(), Some(key.clone()))
        };
        let id = run(&engine).unwrap();
        assert_eq!(
            wait_for(&engine, &id).state,
            crate::jobs::JobState::Completed
        );
        let count = server.requests().len();
        assert_eq!(run(&engine).unwrap(), id, "same-registry replay");
        drop(engine);

        // The original package is still at the planned revision. The
        // completed Add reached the journal but was never saved to it.
        let reopened = Engine::new();
        reopened.set_job_journal_directory(Some(journal));
        reopened.open_package(package).unwrap();
        reopened
            .set_catalog_fixture_base_url(Some(server.base_url()))
            .unwrap();
        assert_eq!(
            wait_for(&reopened, &id).state,
            crate::jobs::JobState::Completed
        );
        let error = run(&reopened).unwrap_err().to_string();
        assert!(error.contains("another session"), "{error}");
        assert!(reopened.job_admission_snapshot().jobs.is_empty());
        assert_eq!(reopened.list_layers().len(), before);
        assert_eq!(server.requests().len(), count);
    }

    #[test]
    fn ffi_transfer_never_associates_a_different_operation_with_the_plan() {
        let server = carto_testkit::catalog::server::FaultServer::start();
        let dir = tempfile::tempdir().unwrap();
        let (engine, plan) = fixture(&server, dir.path());
        let key = serde_json::from_str::<AcquisitionPlan>(&plan)
            .unwrap()
            .plan_id;
        let other = carto_session::JobSpec::import(
            "catalog.recipe.run",
            carto_session::JobRequest {
                idempotency_key: Some(key.clone()),
                label: None,
            },
        );
        let _ticket = engine.job_registry().register(other).unwrap();
        let error = engine
            .clone()
            .catalog_acquisition_run(plan, Some(key))
            .unwrap_err()
            .to_string();
        assert!(error.contains("different operation"), "{error}");
        assert!(server.requests().is_empty());
    }

    #[test]
    fn ffi_transfer_rechecks_the_reviewed_job_before_reuse() {
        use carto_testkit::catalog::server::{Fault, FaultServer, Resource};
        let server = FaultServer::start();
        let resource = Resource::new(
            carto_testkit::catalog::fixtures::read("vector/places-v1.geojson"),
            "\"v1\"",
            "application/geo+json",
        );
        let route = carto_catalog::FIXTURE_ASSET_PATH;
        server.script(route, vec![Fault::Ok(resource.clone()), Fault::Reset]);
        let dir = tempfile::tempdir().unwrap();
        let (engine, plan) = fixture(&server, dir.path());
        let reviewed: AcquisitionPlan = serde_json::from_str(&plan).unwrap();
        engine.set_job_journal_directory(Some(
            dir.path().join("jobs").to_string_lossy().into_owned(),
        ));
        let prior = engine
            .clone()
            .catalog_acquisition_run(plan.clone(), None)
            .unwrap();
        assert_eq!(
            wait_for(&engine, &prior).state,
            crate::jobs::JobState::Failed
        );
        let inspect = || {
            let reply = engine
                .catalog_transfer_status(reviewed.plan_id.clone())
                .unwrap();
            serde_json::from_str::<carto_catalog::TransferStatus>(&reply).unwrap()
        };
        let paused = inspect();
        assert!(paused.can_resume && paused.delivery.is_none());
        assert_eq!(paused.attempt.unwrap().usage.checkpoint_bytes, 512);
        let count = server.requests().len();
        assert!(
            engine
                .clone()
                .catalog_acquisition_run(plan.clone(), None)
                .is_err()
        );
        assert!(
            engine
                .clone()
                .catalog_acquisition_restart(plan.clone(), "other".into())
                .is_err()
        );
        assert_eq!(inspect().attempt.unwrap().job_id, prior);
        assert!(
            engine
                .clone()
                .catalog_acquisition_resume(plan.clone(), "other".into())
                .is_err()
        );
        assert_eq!(server.requests().len(), count);
        server.set_resource(route, resource);
        let next = engine
            .clone()
            .catalog_acquisition_resume(plan, prior)
            .unwrap();
        assert_eq!(
            wait_for(&engine, &next).state,
            crate::jobs::JobState::Completed
        );
        let done = inspect();
        let usage = done.attempt.unwrap().usage;
        assert_eq!(usage.reused_bytes, 512);
        assert_eq!(usage.observed_body_bytes, 1230);
        assert_eq!(done.delivery.unwrap().job_id, next);
    }

    #[test]
    fn catalog_ffi_runs_a_fixture_acquisition_off_lock() {
        use carto_testkit::catalog::server::{Fault, FaultServer, Gate, Resource};
        let server = FaultServer::start();
        let bytes = carto_testkit::catalog::fixtures::read("vector/places-v1.geojson");
        let resource = Resource::new(bytes, "\"v1\"", "application/geo+json");
        let gate = Gate::new();
        let route = carto_catalog::FIXTURE_ASSET_PATH;
        server.script(
            route,
            vec![
                Fault::PauseBody {
                    resource: resource.clone(),
                    after_bytes: 600,
                    gate: gate.clone(),
                },
                Fault::Ok(resource),
            ],
        );
        let dir = tempfile::tempdir().unwrap();
        let (engine, plan) = fixture(&server, dir.path());
        let layers = engine.list_layers().len();
        let id = engine
            .clone()
            .catalog_acquisition_run(plan.clone(), Some("k1".into()))
            .unwrap();
        // While the body is held, other engine calls run: the download does
        // not hold the engine lock.
        assert!(server.wait_for_sent(route, 600, std::time::Duration::from_secs(20)));
        let (tx, rx) = std::sync::mpsc::channel();
        let probe = engine.clone();
        std::thread::spawn(move || tx.send(probe.list_layers().len()).unwrap());
        assert_eq!(
            rx.recv_timeout(std::time::Duration::from_secs(20)),
            Ok(layers),
            "the engine lock was held during the download"
        );
        let running = engine.job_record(id.clone()).unwrap();
        assert_eq!(
            running.operation_id.as_deref(),
            Some("catalog.acquisition.run")
        );
        assert_eq!(running.label, "Adding Fixture Places");
        assert_eq!(running.progress.unwrap().stage, "download");
        gate.release();
        let done = wait_for(&engine, &id);
        assert_eq!(done.state, crate::jobs::JobState::Completed, "{done:?}");
        let result: serde_json::Value =
            serde_json::from_str(done.result_json.as_deref().unwrap()).unwrap();
        assert_eq!(result["snapshot"]["dataset_id"], "fixture.places");
        assert_eq!(engine.list_layers().len(), layers + 1);
        assert_eq!(
            engine
                .with(|s| Ok(s.undo_label().map(str::to_owned)))
                .unwrap()
                .as_deref(),
            Some("Add “Fixture Places”")
        );
        // The key replays the job; a stale plan fails at once.
        assert_eq!(
            engine
                .clone()
                .catalog_acquisition_run(plan.clone(), Some("k1".into()))
                .unwrap(),
            id
        );
        let error = engine
            .clone()
            .catalog_acquisition_run(plan, None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("stale plan: document changed"), "{error}");
        assert!(
            engine
                .clone()
                .catalog_acquisition_run("{".into(), None)
                .is_err()
        );
    }

    /// The plan's id as the key (#52's Add button): Add after Cancel starts
    /// a new job; a second click while it runs replays it.
    #[test]
    fn catalog_ffi_plan_id_key_retries_after_cancel() {
        use carto_testkit::catalog::server::{Fault, FaultServer, Gate, Resource};
        let server = FaultServer::start();
        let bytes = carto_testkit::catalog::fixtures::read("vector/places-v1.geojson");
        let resource = Resource::new(bytes, "\"v1\"", "application/geo+json");
        let gate = Gate::new();
        let route = carto_catalog::FIXTURE_ASSET_PATH;
        server.script(
            route,
            vec![
                Fault::PauseBody {
                    resource: resource.clone(),
                    after_bytes: 600,
                    gate: gate.clone(),
                },
                Fault::Ok(resource),
            ],
        );
        let dir = tempfile::tempdir().unwrap();
        let (engine, plan) = fixture(&server, dir.path());
        let key: serde_json::Value = serde_json::from_str(&plan).unwrap();
        let key = key["plan_id"].as_str().unwrap().to_string();
        let first = engine
            .clone()
            .catalog_acquisition_run(plan.clone(), Some(key.clone()))
            .unwrap();
        assert!(server.wait_for_sent(route, 600, std::time::Duration::from_secs(20)));
        // A double click while it runs: the same job.
        assert_eq!(
            engine
                .clone()
                .catalog_acquisition_run(plan.clone(), Some(key.clone()))
                .unwrap(),
            first
        );
        assert!(engine.cancel_job(first.clone()).unwrap());
        assert_eq!(
            wait_for(&engine, &first).state,
            crate::jobs::JobState::Cancelled
        );
        gate.release();
        // Add again with the same plan: a new job, which adds the layer.
        let second = engine
            .clone()
            .catalog_acquisition_run(plan.clone(), Some(key.clone()))
            .unwrap();
        assert_ne!(second, first);
        let done = wait_for(&engine, &second);
        assert_eq!(done.state, crate::jobs::JobState::Completed, "{done:?}");
        // After completion the key replays the completed job.
        assert_eq!(
            engine
                .clone()
                .catalog_acquisition_run(plan, Some(key))
                .unwrap(),
            second
        );
    }

    /// Closing the window (`close_agent_document_resources`, as
    /// `MapDocument.close` calls it) cancels a running download; the
    /// thread does not keep the engine alive.
    #[test]
    fn closing_the_document_cancels_its_acquisition() {
        use carto_testkit::catalog::server::{Fault, FaultServer, Gate, Resource};
        let server = FaultServer::start();
        let bytes = carto_testkit::catalog::fixtures::read("vector/places-v1.geojson");
        let gate = Gate::new();
        let route = carto_catalog::FIXTURE_ASSET_PATH;
        server.script(
            route,
            vec![Fault::PauseBody {
                resource: Resource::new(bytes, "\"v1\"", "application/geo+json"),
                after_bytes: 600,
                gate: gate.clone(),
            }],
        );
        let dir = tempfile::tempdir().unwrap();
        let (engine, plan) = fixture(&server, dir.path());
        let before = engine.project_json().unwrap();
        let id = engine.clone().catalog_acquisition_run(plan, None).unwrap();
        assert!(server.wait_for_sent(route, 600, std::time::Duration::from_secs(20)));
        let control = engine.document_lifecycle_control();
        control.invalidate();
        assert!(engine.close_agent_document_resources(control));
        let done = wait_for(&engine, &id);
        gate.release();
        assert_eq!(done.state, crate::jobs::JobState::Cancelled, "{done:?}");
        assert_eq!(engine.project_json().unwrap(), before);
        // Only the test holds the engine: the thread's reference is weak.
        let weak = std::sync::Arc::downgrade(&engine);
        drop(engine);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while weak.upgrade().is_some() {
            assert!(
                std::time::Instant::now() < deadline,
                "the engine outlived its owner"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn catalog_ffi_cancel_adds_nothing() {
        use carto_testkit::catalog::server::{Fault, FaultServer, Gate, Resource};
        let server = FaultServer::start();
        let bytes = carto_testkit::catalog::fixtures::read("vector/places-v1.geojson");
        let gate = Gate::new();
        let route = carto_catalog::FIXTURE_ASSET_PATH;
        server.script(
            route,
            vec![Fault::PauseBody {
                resource: Resource::new(bytes, "\"v1\"", "application/geo+json"),
                after_bytes: 600,
                gate: gate.clone(),
            }],
        );
        let dir = tempfile::tempdir().unwrap();
        let (engine, plan) = fixture(&server, dir.path());
        let before = engine.project_json().unwrap();
        let id = engine.clone().catalog_acquisition_run(plan, None).unwrap();
        assert!(server.wait_for_sent(route, 600, std::time::Duration::from_secs(20)));
        assert!(engine.cancel_job(id.clone()).unwrap());
        let done = wait_for(&engine, &id);
        gate.release();
        assert_eq!(done.state, crate::jobs::JobState::Cancelled, "{done:?}");
        assert_eq!(engine.project_json().unwrap(), before);
    }

    #[test]
    fn ffi_connection_check_refuses_unreviewed_destinations_without_disclosing_input() {
        let engine = Engine::new();
        let canary = "ffi-1144-private";
        let error = engine
            .test_catalog_connection("missing".into(), format!("public.example/key/{canary}"))
            .unwrap_err();
        assert!(!error.to_string().contains(canary));
        let invalid = engine
            .set_scoped_catalog_credential(
                "test-1144".into(),
                "fixture".into(),
                canary.into(),
                Some("public.example".into()),
            )
            .unwrap_err();
        assert!(!invalid.to_string().contains(canary));
    }

    /// #338: a profile set through one engine is listed (names only) and
    /// planned by another; the secret never comes back out; a refused
    /// secret's error does not echo it; removing it blocks the plan again.
    #[test]
    fn catalog_ffi_connections_round_trip_without_secret() {
        let secret = "ffi-secret-338-5e1a9c";
        let profile = "ffi-test-338";
        let first = Engine::new();
        let second = Engine::new();
        second.new_project("Other".into()).unwrap();
        let error = first
            .set_catalog_credential(profile.into(), profile.into(), format!("{secret}\r\nX: 1"))
            .unwrap_err();
        assert!(!error.to_string().contains(secret), "{error}");
        assert!(
            first
                .set_catalog_credential("Bad Id".into(), profile.into(), secret.into())
                .is_err()
        );
        first
            .set_catalog_credential(profile.into(), profile.into(), secret.into())
            .unwrap();
        let listed = second.catalog_connections().unwrap();
        let v: serde_json::Value = serde_json::from_str(&listed).unwrap();
        assert!(
            v["profiles"]
                .as_array()
                .unwrap()
                .contains(&json!({"profile_id": profile, "provider_profile": profile})),
            "{listed}"
        );
        assert!(!listed.contains(secret));
        // The other engine's session resolves it (a keyed dataset's plan
        // would name it), and the agent's row lists the same names.
        let resolved = second
            .with(|s| {
                Ok(s.catalog_connections()
                    .profiles
                    .iter()
                    .any(|p| p.profile_id == profile))
            })
            .unwrap();
        assert!(resolved);
        assert!(first.remove_catalog_credential(profile.into()).unwrap());
        assert!(!first.remove_catalog_credential(profile.into()).unwrap());
        assert!(!second.catalog_connections().unwrap().contains(profile));
    }
    #[test]
    fn map_service_ffi_lists_named_layers_before_inspecting_one() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        let path = "/routes?SERVICE=WMS&REQUEST=GetCapabilities&VERSION=1.3.0";
        let address = server.url(path);
        server.set_resource(
            path,
            Resource::new(
                include_bytes!("../../../../testdata/map-service-layers.xml").to_vec(),
                "\"v1\"",
                "application/xml",
            ),
        );

        let engine = Engine::new();
        let inspect = |name: Option<&str>, previous| {
            engine.catalog_inspect_service(
                address.clone(),
                name.map(str::to_owned),
                previous,
                ServiceDescribeControl::new(),
            )
        };
        let listing = inspect(None, None).unwrap();
        assert_eq!(listing.report.uninspected.len(), 205);
        assert!(inspect(Some("route-999"), Some(listing.clone())).is_err());
        assert_eq!(server.requests().len(), 1);
        let detail = inspect(Some("route-200"), Some(listing)).unwrap();
        assert_eq!(detail.report.description.datasets[0].title, "Trails 200");
        assert_eq!(detail.report.uninspected.len(), 204);
        assert_eq!(server.requests().len(), 2);
    }
}
