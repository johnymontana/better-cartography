use super::*;
use crate::observer_cohorts::ScenarioRequest;
use carto_catalog::lookout_seasons::SeasonLinkDraft;
use carto_core::lookout_evidence::LookoutRecord;
use carto_core::visibility::cohorts::*;
use carto_data::derived_result::geographic::{
    GeographicPage, GeographicQuery, GeographicVersion, LookoutUpdate,
};
use serde_json::json;

#[test]
fn audited_season_reopens_with_citations_and_explicit_inventory_gaps() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("GNIS candidates.geojson");
    let inventory = carto_catalog::lookout::bundled_extract()
        .verified_inventory()
        .unwrap();
    let features: Vec<_> = inventory
        .records
        .iter()
        .map(|r| {
            json!({"type":"Feature","properties":{"site_id":r.site_id,"name":r.name},
        "geometry":{"type":"Point","coordinates":[r.longitude,r.latitude]}})
        })
        .collect();
    std::fs::write(&src,serde_json::to_vec(&json!({"type":"FeatureCollection","crs":{"type":"name","properties":{"name":"urn:ogc:def:crs:EPSG::4269"}},"features":features})).unwrap()).unwrap();
    let mut s = Session::new("Reference source audit control");
    let input = s.import_vector(&src, None).unwrap().id.parse().unwrap();
    let fork = apply(
        &mut s,
        GeographicAction::Fork {
            source: input,
            source_key: "site_id".into(),
            name: "Season identity controls".into(),
        },
    )
    .fork
    .layer_id;
    let ctl = || TerrainReadControl::new(128 << 20).unwrap();
    // A controlled, explicitly chosen crosswalk for one physically identified site.
    // It does not approve statewide historical membership.
    let site = "gnis:779337";
    let (_, page) = s
        .snapshot_geographic_inspection(fork)
        .unwrap()
        .read(
            GeographicQuery::Features {
                version: GeographicVersion::Local,
                after: None,
                source_key: Some(site.into()),
            },
            &ctl(),
        )
        .unwrap();
    let GeographicPage::Ids { ids, .. } = page else {
        panic!()
    };
    assert_eq!(ids.len(), 1);
    let mut record:LookoutRecord=serde_json::from_value(json!({"site_id":site,
        "citations":{},"structures":{},"episodes":{},"heights":{},"reviewer_note":"Identity control"})).unwrap();
    let identity = "Baptiste source identity control, GNIS 779337 and NGS TM0926; no height or measured shift is assumed.";
    for observation in ["flathead-1966-baptiste", "flathead-2024-779337"] {
        record = s
            .preview_lookout_season_link(SeasonLinkDraft {
                observation_id: observation.into(),
                identity_reason: identity.into(),
                record,
            })
            .unwrap();
    }
    assert_eq!(record.reviewer_note.as_deref(), Some("Identity control"));
    assert!(
        s.preview_lookout_season_link(SeasonLinkDraft {
            observation_id: "flathead-1966-baptiste".into(),
            identity_reason: identity.into(),
            record: record.clone()
        })
        .is_err()
    );
    apply(
        &mut s,
        GeographicAction::CurateLookout {
            layer: fork,
            update: Box::new(LookoutUpdate {
                feature_id: ids[0].clone(),
                record,
                correction: None,
                reconcile_source: None,
            }),
        },
    );
    let defaults = s.visibility_settings().settings;
    s.set_visibility_settings(
        crate::VisibilityAssumptions {
            observer_height_m: None,
            target_height_m: defaults.target_height_m,
            max_distance_m: defaults.max_distance_m,
            curvature_coefficient: defaults.curvature_coefficient,
        },
        s.revision(),
    )
    .unwrap();
    for (label, year) in [("historical", 1966), ("current", 2024)] {
        let work=s.begin_observer_scenario(ScenarioRequest{operation_id:Uuid::new_v4(),expected_revision:s.revision(),
            scenario_id:label.into(),definition:CohortDefinition{source_fork:fork,purpose:format!("One-site identity control for {year}. All other candidate records lack evidence in this control."),
            question:CohortQuestion::OperatingDuring{start:CalendarDay{year,month:1,day:1},end:CalendarDay{year,month:12,day:31}},
            unknown:UnknownMembership::KeepUncertain,selected_features:None}},ctl()).unwrap().prepare().unwrap();
        let digest = work.review.digest.clone();
        s.commit_observer_scenario(work, &digest).unwrap();
    }
    let path = dir.path().join("Audited seasons.bcarto");
    s.save_package(&path).unwrap();
    let reopened = Session::open_package(&path).unwrap();
    for (id, source) in [
        ("historical", "reference.flathead-1966-baptiste"),
        ("current", "reference.flathead-2024-779337"),
    ] {
        let audit = reopened
            .capture_observer_scenario(id.into())
            .unwrap()
            .audit(None, Some(Membership::Included), &ctl())
            .unwrap();
        let c = &audit.page.counts;
        assert!(audit.current);
        assert_eq!((c.included, c.uncertain, c.excluded), (1, 81, 0));
        assert_eq!(
            (
                c.no_cited_source,
                c.no_documented_dated_status,
                c.included_without_selected_height
            ),
            (81, 81, 1)
        );
        assert_eq!(audit.declared_fallback_m, None);
        assert_eq!(audit.page.rows.len(), 1);
        let row = &audit.page.rows[0];
        assert_eq!(row.site_id, site);
        assert!(row.decision.citation_ids.contains(source));
        assert!(
            row.evidence.as_ref().unwrap().record.citations[source]
                .citation
                .contains("SHA-256")
        );
    }
    let cancelled = ctl();
    cancelled.cancel();
    assert!(
        reopened
            .capture_observer_scenario("current".into())
            .unwrap()
            .audit(None, None, &cancelled)
            .is_err()
    );
}
