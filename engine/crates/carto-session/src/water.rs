//! Explicit USGS observation selection, based on the station layer already
//! added to this project. The picker never probes a provider or guesses an ID.
use crate::{Session, SessionError};
use carto_catalog::{AcquisitionPlan, Blocker, water};
use carto_core::LayerSource;

impl Session {
    pub(crate) fn review_water(&self, plan: &mut AcquisitionPlan) -> Result<(), SessionError> {
        if !water::product(&plan.dataset_id) {
            return Ok(());
        }
        let today = crate::acquisition::utc_today();
        let (previous_month_start, previous_month_end) = water::last_month(&today)
            .ok_or_else(|| SessionError::Other("Cannot resolve calendar month".into()))?;
        let mut review = water::WaterReview {
            collections: water::collections(),
            station_ids: Vec::new(),
            previous_month_start,
            previous_month_end,
            previous_readings: None,
        };
        let bounds = serde_json::to_value(plan.area.bounds)?;
        let footprint = serde_json::to_value(&plan.area.footprint)?;
        for row in self.list_layers() {
            let Some(LayerSource::Catalog { snapshot }) = self
                .project
                .layer(Self::parse_id(&row.id)?)
                .and_then(|l| l.source.as_ref())
            else {
                continue;
            };
            if snapshot["provider_id"] != "usgs-water"
                || snapshot["requested_area"]["bounds"] != bounds
                || snapshot["requested_area"]["footprint"] != footprint
            {
                continue;
            }
            if snapshot["dataset_id"] == water::STATIONS && review.station_ids.is_empty() {
                let Some(db) = &self.db else {
                    continue;
                };
                let Ok((table, _, _)) = self.layer_table(&row.id) else {
                    continue;
                };
                let sql = format!(
                    "SELECT left(station_id,21) AS station_id FROM {} ORDER BY station_id LIMIT 2001",
                    carto_data::quote_ident(table)
                );
                let Ok(rows) = db.query_json(&sql) else {
                    continue;
                };
                if rows.len() > 2000 {
                    continue;
                }
                let ids: Option<Vec<_>> = rows
                    .iter()
                    .map(|s| {
                        let row: serde_json::Value = serde_json::from_str(s).ok()?;
                        let id = row["station_id"].as_str()?;
                        water::station_id(id).then(|| id.to_owned())
                    })
                    .collect();
                if let Some(ids) = ids
                    && !ids.windows(2).any(|p| p[0] == p[1])
                {
                    review.station_ids = ids;
                }
            } else if snapshot["dataset_id"] == water::READINGS
                && review.previous_readings.is_none()
            {
                // Receipts are read as data only. Recompute a bounded count
                // from the matching layer rather than narrating saved text.
                let Some(db) = &self.db else {
                    continue;
                };
                let Ok((table, _, _)) = self.layer_table(&row.id) else {
                    continue;
                };
                // A partial history or a gage-height layer does not answer
                // "last month". A station with no readings has no observed
                // timestamp, but its requested window is still explicit.
                let sql = format!(
                    "SELECT count(*) AS readings,
                      count(*) FILTER (WHERE value IS NULL) AS gaps,
                      count(*) FILTER (WHERE approval_status='Provisional') AS provisional
                     FROM {}
                     WHERE parameter_code='00060'
                       AND window_start='{}' AND window_end='{}'",
                    carto_data::quote_ident(table),
                    review.previous_month_start,
                    review.previous_month_end
                );
                if let Ok(rows) = db.query_json(&sql)
                    && let Some(first) = rows.first()
                    && let Ok(counts) = serde_json::from_str::<serde_json::Value>(first)
                    && counts["readings"].as_u64().is_some_and(|n| n > 0)
                {
                    review.previous_readings = Some(format!(
                        "Saved discharge layer: {} rows including {} explicit gaps and {} provisional values. Sampling may have other gaps.",
                        counts["readings"], counts["gaps"], counts["provisional"]
                    ));
                }
            }
        }
        if let Some(s) = plan.service_options.as_ref().and_then(|o| o.water.as_ref()) {
            if s.end > today
                || s.station_ids
                    .iter()
                    .any(|id| !review.station_ids.contains(id))
            {
                plan.blockers.push(Blocker::ProviderUnavailable {
                    owner: "Confirm each station in a matching monitoring layer for this exact study area and select dates through today. Narrow the area if it has over 2,000 stations.".into(),
                });
                plan.acquirable = false;
            }
        }
        plan.water = Some(review);
        Ok(())
    }

    /// QA-only rebasing changes the origin, never the dataset paths.
    pub fn set_catalog_water_base_url(&mut self, base: Option<&str>) -> Result<(), SessionError> {
        let Some(base) = base else {
            self.acquisition_catalog = None;
            return Ok(());
        };
        let invalid =
            || SessionError::Other("Water fixture must use an HTTP loopback origin.".into());
        let origin = url::Url::parse(base).map_err(|_| invalid())?;
        if origin.scheme() != "http"
            || origin.host_str() != Some("127.0.0.1")
            || !origin.username().is_empty()
            || origin.password().is_some()
            || origin.query().is_some()
            || origin.fragment().is_some()
            || origin.path() != "/"
        {
            return Err(invalid());
        }
        let mut bundle: carto_catalog::DescriptorBundle =
            serde_json::from_str(carto_catalog::BUNDLED_DESCRIPTORS)?;
        for d in &mut bundle.descriptors {
            if water::product(&d.id) {
                let old = url::Url::parse(&d.source_location).map_err(|_| invalid())?;
                d.source_location = origin.join(old.path()).map_err(|_| invalid())?.into();
                d.network.destination_host =
                    origin[url::Position::BeforeHost..url::Position::AfterPort].to_owned();
            }
        }
        self.set_acquisition_catalog(std::sync::Arc::new(
            carto_catalog::Catalog::from_bundle(bundle)
                .map_err(|e| SessionError::Other(e.to_string()))?,
        ));
        Ok(())
    }
}
