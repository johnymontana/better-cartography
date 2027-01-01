//! Compare up to three catalog datasets for one area (#779, CAT-01 /
//! CAT-01A): `Session::catalog_compare`, the engine read behind
//! `catalog.comparison.get`, `Engine.catalog_compare` and
//! `carto catalog compare`.
//!
//! A comparison is the descriptors bundled with the app plus
//! [`Session::catalog_plan`] for each dataset: it starts no fetch, sends
//! nothing, opens no job and commits nothing. Every entry is planned for the
//! same area, frozen at this revision. Delivered detail is the plan-time
//! statement of the runner that would run the add
//! (`acquisition::planned_delivery`), the same text the add records on its
//! source snapshot; it is never a measurement. Blockers are the plans'
//! own, verbatim: comparing clears nothing.

use std::collections::BTreeSet;

use carto_catalog::{
    COMPARE_MAX, COMPARE_MIN, CompareRequest, Comparison, CredentialRef, comparison_entry,
};

use crate::acquisition::planned_delivery;
use crate::{PlanRequest, Session, SessionError, ValidationProblem};

fn invalid(path: String, code: &str, message: String) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path,
        code: code.into(),
        message,
    }])
}

impl Session {
    /// `request.dataset_ids` side by side for `request.area`: native,
    /// requested and delivered detail, observation date, release, licence,
    /// credential, estimates and blockers of each, every one planned for
    /// the same frozen area. Refuses a count other than 2 to 3
    /// (`/dataset_ids`, `range`), a repeated id (`/dataset_ids/<i>`,
    /// `conflict`) and an unknown one (`/dataset_ids/<i>`,
    /// `missing_target`). Offline; commits nothing.
    pub fn catalog_compare(&self, request: CompareRequest) -> Result<Comparison, SessionError> {
        let n = request.dataset_ids.len();
        if !(COMPARE_MIN..=COMPARE_MAX).contains(&n) {
            return Err(invalid(
                "/dataset_ids".into(),
                "range",
                format!("compare {COMPARE_MIN} to {COMPARE_MAX} datasets, not {n}"),
            ));
        }
        let mut seen = BTreeSet::new();
        for (i, id) in request.dataset_ids.iter().enumerate() {
            if !seen.insert(id.as_str()) {
                return Err(invalid(
                    format!("/dataset_ids/{i}"),
                    "conflict",
                    format!("{id} is already in the comparison"),
                ));
            }
            if self.catalog().describe(id).is_none() {
                return Err(invalid(
                    format!("/dataset_ids/{i}"),
                    "missing_target",
                    format!("no catalog dataset {id}; catalog.dataset.query lists them"),
                ));
            }
        }
        let mut entries = Vec::with_capacity(n);
        let mut area = None;
        for id in &request.dataset_ids {
            // Intersect: the area rule changes no estimate, and a cut is
            // refused for a raster, which a comparison may hold (#778).
            let plan = self.catalog_plan(PlanRequest {
                area_rule: Default::default(),
                dataset_id: id.clone(),
                area: request.area.clone(),
                clip: true,
                layer_name: None,
                credential: CredentialRef::None,
                zoom: None,
                service_options: None,
                ogc_imagery: None,
            })?;
            let descriptor = self
                .catalog()
                .describe(id)
                .ok_or_else(|| SessionError::Other(format!("no catalog dataset {id}")))?;
            let delivery = planned_delivery(descriptor, &plan);
            debug_assert!(
                area.as_ref().is_none_or(|a| *a == plan.area),
                "every entry is planned for one area"
            );
            if area.is_none() {
                area = Some(plan.area.clone());
            }
            entries.push(comparison_entry(descriptor, &plan, delivery));
        }
        Ok(Comparison {
            area: area.expect("two or more entries"),
            cached_on: self.catalog().cached_on().to_string(),
            entries,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use carto_catalog::{
        AreaKind, Catalog, CompareRequest, copernicus_rebased, terrain_tiles_rebased,
    };
    use carto_testkit::catalog::server::FaultServer;

    use crate::{Bbox, Session, SessionError};

    /// A lon/lat map over Zermatt whose Copernicus and Terrain Tiles
    /// datasets read from `server`: any request would be logged there.
    fn session(server: &FaultServer) -> Session {
        let mut s = Session::new("Compare");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(7.52, 46.10, 7.62, 46.22))
            .unwrap();
        let catalog = Catalog::from_providers(
            vec![
                Box::new(copernicus_rebased(&server.base_url()).unwrap()),
                Box::new(terrain_tiles_rebased(&server.base_url(), None).unwrap()),
            ],
            "2026-10-21",
        )
        .unwrap();
        s.set_acquisition_catalog(Arc::new(catalog));
        s.take_change_events();
        s
    }

    fn request(ids: &[&str]) -> CompareRequest {
        CompareRequest {
            dataset_ids: ids.iter().map(|s| s.to_string()).collect(),
            area: AreaKind::MapExtent,
        }
    }

    /// #779's acceptance: GLO-30 and AWS Terrain Tiles side by side, native
    /// against requested against delivered resolution and release, with no
    /// request, no job and no commit.
    #[test]
    fn catalog_compare_glo30_and_terrain_tiles_sends_nothing() {
        let server = FaultServer::start();
        let mut s = session(&server);
        let revision = s.revision();
        let c = s
            .catalog_compare(request(&["copernicus.glo-30", "aws.terrain-tiles"]))
            .unwrap();
        assert!(server.requests().is_empty(), "comparing sends nothing");
        assert!(s.job_list().is_empty(), "comparing opens no job");
        assert_eq!(s.revision(), revision);
        assert!(s.take_change_events().is_empty());
        assert_eq!(c.area.frozen_at_revision, revision);
        assert_eq!(c.area.crs, "EPSG:4326");
        assert_eq!(c.area.axis_order, "lon_lat");
        assert_eq!(c.cached_on, "2026-10-21");
        let [glo, aws] = &c.entries[..] else {
            panic!("two entries: {c:?}")
        };
        assert_eq!(glo.dataset_id, "copernicus.glo-30");
        assert_eq!(glo.native_resolution.value.as_deref(), Some("30 m"));
        assert_eq!(glo.requested_detail.as_deref(), Some("30 m (1 arc-second)"));
        assert_eq!(aws.dataset_id, "aws.terrain-tiles");
        assert_eq!(aws.native_resolution.value, None);
        assert!(
            aws.native_resolution
                .reason
                .as_deref()
                .is_some_and(|r| r.contains("varies")),
            "{:?}",
            aws.native_resolution
        );
        assert!(
            aws.requested_detail
                .as_deref()
                .is_some_and(|d| d.starts_with("z13 ·")),
            "{:?}",
            aws.requested_detail
        );
        for e in [glo, aws] {
            let delivered = e.delivery.value.as_deref().unwrap_or_default();
            assert!(delivered.contains("not resampled"), "{delivered}");
            assert_eq!(e.observed.value, None);
            assert_eq!(
                e.observed.reason.as_deref(),
                Some("not in the bundled descriptor")
            );
        }
        assert_eq!(glo.release.id, "2021");
        assert!(glo.release.pinned);
        assert!(!aws.release.pinned);
        // The Zermatt area is south of 50°: no spacing qualifier.
        assert_eq!(glo.delivery.reason, None);
    }

    fn problem(e: SessionError) -> (String, String) {
        match e {
            SessionError::Validation(p) => (p[0].path.clone(), p[0].code.clone()),
            other => panic!("{other}"),
        }
    }

    #[test]
    fn catalog_compare_refuses_one_four_duplicate_and_unknown_ids() {
        let s = Session::new("Compare");
        let one = s.catalog_compare(request(&["copernicus.glo-30"]));
        assert_eq!(
            problem(one.unwrap_err()),
            ("/dataset_ids".into(), "range".into())
        );
        let four = s.catalog_compare(request(&[
            "copernicus.glo-30",
            "aws.terrain-tiles",
            "usgs.3dep-1as",
            "overture.places",
        ]));
        assert_eq!(
            problem(four.unwrap_err()),
            ("/dataset_ids".into(), "range".into())
        );
        let twice = s.catalog_compare(request(&[
            "copernicus.glo-30",
            "aws.terrain-tiles",
            "copernicus.glo-30",
        ]));
        assert_eq!(
            problem(twice.unwrap_err()),
            ("/dataset_ids/2".into(), "conflict".into())
        );
        let unknown = s.catalog_compare(request(&["copernicus.glo-30", "nope.none"]));
        assert_eq!(
            problem(unknown.unwrap_err()),
            ("/dataset_ids/1".into(), "missing_target".into())
        );
    }

    /// Every triple of bundled datasets over a regional map (part of one
    /// 1° cell in the Tetons, where the pinned 3DEP benchmark lies) stays
    /// under the assistant's 8 KiB result limit: entries carry a licence
    /// summary, not the full attribution or note.
    #[test]
    fn comparison_of_three_large_entries_fits_the_result_limit() {
        let mut s = Session::new("Compare");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(-110.9, 43.5, -110.6, 43.8))
            .unwrap();
        let ids: Vec<String> = s.catalog().descriptors().map(|d| d.id.clone()).collect();
        // The frozen area, cache date and JSON separators are constant for
        // every triple. Each column is planned independently, so the three
        // longest serialized entries give the exact maximum. Visit every
        // dataset once instead of replanning it for every possible triple.
        assert!(ids.len() >= 3);
        let mut largest = Vec::with_capacity(4);
        for group in ids.chunks(3) {
            let mut dataset_ids = group.to_vec();
            if group.len() == 1 {
                // The comparison API needs two distinct IDs. Ignore the pad.
                dataset_ids.push(ids[0].clone());
            }
            let comparison = s
                .catalog_compare(CompareRequest {
                    dataset_ids,
                    area: AreaKind::MapExtent,
                })
                .unwrap();
            assert!(comparison.entries.len() >= group.len());
            for (id, entry) in group.iter().zip(comparison.entries) {
                assert_eq!(&entry.dataset_id, id);
                largest.push((serde_json::to_vec(&entry).unwrap().len(), id));
                largest.sort_unstable_by(|a, b| b.cmp(a));
                largest.truncate(3);
            }
        }
        let comparison = s
            .catalog_compare(CompareRequest {
                dataset_ids: largest.iter().map(|(_, id)| (*id).clone()).collect(),
                area: AreaKind::MapExtent,
            })
            .unwrap();
        let bytes = serde_json::to_vec(&comparison).unwrap().len();
        assert!(bytes <= 8192, "{bytes} bytes for {largest:?}");
    }
}
