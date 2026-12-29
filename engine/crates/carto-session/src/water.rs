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
        let mut reading_tables = Vec::new();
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
                && let Ok((table, _, _)) = self.layer_table(&row.id)
            {
                reading_tables.push(table);
            }
        }
        // A proposal covers all confirmed stations. In the picker a smaller
        // selection can be active. Never use a different set of stations to
        // report missing or provisional readings for either one.
        let selected = plan.service_options.as_ref().and_then(|o| o.water.as_ref());
        let ids = selected.map_or(&review.station_ids, |s| &s.station_ids);
        if plan.dataset_id == water::READINGS
            && (1..=water::MAX_STATIONS).contains(&ids.len())
            && ids.iter().all(|id| review.station_ids.contains(id))
            && selected.is_none_or(|s| s.parameter_code == "00060")
        {
            let month = water::WaterSelection {
                station_ids: ids.clone(),
                parameter_code: "00060".into(),
                start: review.previous_month_start.clone(),
                end: review.previous_month_end.clone(),
            };
            review.previous_readings = reading_tables
                .into_iter()
                .find_map(|table| self.discharge_summary(table, &month));
        }
        if let Some(s) = selected {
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

    /// Count the local data, never narrate saved receipt text. A bounded
    /// number of station groups proves both inclusion and completeness.
    pub(crate) fn discharge_summary(
        &self,
        table: &str,
        month: &water::WaterSelection,
    ) -> Option<String> {
        month.validate().ok()?;
        let sql = format!(
            "SELECT left(station_id,21) AS site, count(*) AS readings,
                 count(*) FILTER (WHERE value IS NULL) AS gaps,
                 count(*) FILTER (WHERE approval_status='Provisional') AS provisional
             FROM {}
             WHERE parameter_code='00060' AND window_start='{}' AND window_end='{}'
             GROUP BY 1 LIMIT {}",
            carto_data::quote_ident(table),
            month.start,
            month.end,
            month.station_ids.len() + 1
        );
        let rows = self.db.as_ref()?.query_json(&sql).ok()?;
        if rows.len() != month.station_ids.len() {
            return None;
        }
        let (mut readings, mut gaps, mut provisional) = (0_u64, 0_u64, 0_u64);
        for row in rows {
            let counts: serde_json::Value = serde_json::from_str(&row).ok()?;
            let site = counts["site"].as_str()?;
            if !month.station_ids.iter().any(|s| s == site) {
                return None;
            }
            readings += counts["readings"].as_u64()?;
            gaps += counts["gaps"].as_u64()?;
            provisional += counts["provisional"].as_u64()?;
        }
        Some(format!(
            "Saved discharge layer: {readings} rows including {gaps} explicit gaps and {provisional} provisional values. Sampling may have other gaps."
        ))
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
