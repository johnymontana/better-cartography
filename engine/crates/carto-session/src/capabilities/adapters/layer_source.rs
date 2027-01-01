//! The source-record rows (#57): each adapts its arguments to one `Session`
//! read of the layers' catalog source records. Neither reaches the network
//! or commits.

use super::super::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

fn gebco(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let evidence = s.selected_gebco_evidence()?;
    let summary = if evidence.matched {
        format!(
            "GEBCO_2026 source types for {} native cells. {}",
            evidence.cells, evidence.warning
        )
    } else {
        format!("{} {}", evidence.interpretation, evidence.warning)
    };
    Ok(Reply::value(result_json(&evidence)?, summary))
}

fn describe(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.layer_id("layer_id")?;
    let selected_rights = a.opt_bool("selected_rights_only")?.unwrap_or(false);
    let selected_s1m = a.opt_bool("selected_s1m_only")?.unwrap_or(false);
    if selected_s1m && selected_rights {
        return Err(SessionError::Validation(vec![crate::ValidationProblem {
            path: "/selected_s1m_only".into(),
            code: "conflict".into(),
            message: "Inspect source footprints and rights separately.".into(),
        }]));
    }
    if (selected_rights || selected_s1m)
        && (!s.stale_selection().is_empty()
            || !s.host_context().is_some_and(|context| {
                context.revision == s.revision()
                    && context.selected_layer_ids.as_slice() == std::slice::from_ref(&id)
            }))
    {
        return Err(SessionError::Validation(vec![crate::ValidationProblem {
            path: "/layer_id".into(),
            code: "stale".into(),
            message: if selected_s1m {
                "Select one Seamless 1 m layer and check its source footprints again."
            } else {
                "Select one layer and check its source rights again."
            }
            .into(),
        }]));
    }
    let source = s.layer_source(&id)?;
    if selected_s1m {
        use carto_catalog::{
            S1M_CRS, S1M_DATUM, S1M_MAX_TILES, S1M_RULE, SEAMLESS_1M, USGS_PROVIDER_ID,
            tnm_release_id,
        };
        // Read this delivery, even if the map has moved or TNM now lists
        // a different generation. Never return another product's evidence.
        let unavailable = || {
            SessionError::Validation(vec![crate::ValidationProblem {
                path: "/layer_id".into(),
                code: "unavailable".into(),
                message: "No matching saved Seamless 1 m footprints. Source quality is unknown."
                    .into(),
            }])
        };
        let snapshot = source.ok_or_else(unavailable)?.snapshot;
        let files = &snapshot.resolved_assets;
        if snapshot.provider_id != USGS_PROVIDER_ID
            || snapshot.dataset_id != SEAMLESS_1M
            || !(1..=S1M_MAX_TILES).contains(&files.len())
            || tnm_release_id(files) != snapshot.release.id
        {
            return Err(unavailable());
        }
        let mut evidence = vec![format!(
            "{S1M_RULE} {S1M_CRS} metre edges [west, south, east, north], {S1M_DATUM}."
        )];
        for file in files {
            let item = file.item.as_ref().ok_or_else(unavailable)?;
            let tile = item.seamless.as_ref().ok_or_else(unavailable)?;
            if item.survey.is_some()
                || (!tile.footprints.is_empty() && tile.footprint_sha256.is_none())
            {
                return Err(unavailable());
            }
            evidence.extend(tile.evidence_lines());
        }
        return Ok(Reply::value(
            serde_json::json!({
                "layer_id": id,
                "dataset_id": SEAMLESS_1M,
                "release_id": snapshot.release.id,
                "completeness": snapshot.completeness,
                "seamless_evidence": evidence,
            }),
            "Saved USGS Seamless 1 m source footprints. Posting interval alone cannot establish accuracy.",
        ));
    }
    match source {
        Some(report) => {
            let release = &report.snapshot.release.id;
            let summary = format!(
                "{} from {} {release}, retrieved {}",
                report.layer_name,
                report
                    .provider_name
                    .as_deref()
                    .unwrap_or(&report.snapshot.provider_id),
                report.snapshot.retrieved_on
            );
            let result = if selected_rights {
                // Large tile inventories and GNIS receipts can exceed the
                // model result limit. Keep the complete use decisions.
                serde_json::json!({
                    "layer_id": report.layer_id,
                    "dataset_id": report.snapshot.dataset_id,
                    "release_id": release,
                    "attribution_text": report.attribution_text,
                    "rights": report.rights,
                })
            } else {
                result_json(&report)?
            };
            Ok(Reply::value(result, summary))
        }
        None => {
            let name = s.layer(&id)?.name;
            Ok(Reply::value(
                serde_json::Value::Null,
                format!("{name} has no catalog source"),
            ))
        }
    }
}

fn list(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let report = s.list_layer_sources();
    let summary = format!(
        "{} catalog layer(s), {} credit(s)",
        report.sources.len(),
        report.credits.len()
    );
    Ok(Reply::value(result_json(&report)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("catalog.gebco.describe", gebco),
    ("catalog.source.describe", describe),
    ("catalog.source.list", list),
];

#[cfg(test)]
mod tests {
    use carto_catalog::{CredentialRef, FIXTURE_ASSET_PATH};
    use carto_testkit::catalog::server::{FaultServer, Resource};
    use serde_json::{Value, json};

    use crate::capabilities::conformance::{assert_inspect_matches, assert_reads_every_argument};
    use crate::capabilities::registry::result_json;
    use crate::capabilities::{Prerequisite, find};
    use crate::invoke::{InvokeRequest, Outcome};
    use crate::policy::{Rule, rule_for};
    use crate::{AcquisitionOptions, AreaKind, Bbox, JobRequest, PlanRequest, Session};

    const IDS: [&str; 2] = ["catalog.source.describe", "catalog.source.list"];

    /// A lon/lat document with a local layer and a fixture layer added from
    /// the catalog served on `server`; the two layer ids.
    fn session(server: &FaultServer) -> (Session, tempfile::TempDir, String, String) {
        server.set_resource(
            FIXTURE_ASSET_PATH,
            Resource::new(
                carto_testkit::catalog::fixtures::read("vector/places-v1.geojson"),
                "\"v1\"",
                "application/geo+json",
            ),
        );
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("square.geojson");
        std::fs::write(
            &local,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{},
            "geometry":{"type":"Polygon","coordinates":[[[9,49],[11,49],[11,51],[9,51],[9,49]]]}}]}"#,
        )
        .unwrap();
        let mut s = Session::new("Sources");
        s.set_crs("EPSG:4326").unwrap();
        let local = s.import_vector(&local, None).unwrap().id;
        s.set_catalog_fixture_base_url(Some(&server.base_url()))
            .unwrap();
        let plan = s
            .catalog_plan(PlanRequest {
                area_rule: Default::default(),
                dataset_id: "fixture.places".into(),
                area: AreaKind::CurrentView {
                    extent: Bbox::new(10.0, 50.0, 10.1, 50.08),
                },
                clip: true,
                layer_name: None,
                credential: CredentialRef::None,
                zoom: None,
                service_options: None,
                ogc_imagery: None,
            })
            .unwrap();
        let added = s
            .run_acquisition(
                plan,
                JobRequest::default(),
                AcquisitionOptions {
                    staging_dir: Some(dir.path().to_path_buf()),
                    ..AcquisitionOptions::default()
                },
            )
            .unwrap()
            .into_new()
            .unwrap()
            .layer
            .id;
        s.take_change_events();
        (s, dir, local, added)
    }

    #[test]
    fn catalog_gebco_inspection_uses_selection_and_export_is_host_only() {
        let mut s = Session::new("Solent");
        let id = "catalog.gebco.describe";
        assert_eq!(rule_for(find(id).unwrap()), Rule::Allow);
        assert_inspect_matches(
            &mut s,
            id,
            json!({}),
            result_json(&carto_catalog::gebco::GebcoEvidence::unknown()).unwrap(),
        );
        let plan=s.catalog_plan(serde_json::from_value(json!({"dataset_id":"gebco.2026-surface-tid","clip":true,"area":{"kind":"typed_bounds","bounds":carto_catalog::gebco::SOLENT.bounds()}})).unwrap()).unwrap();
        let layer = s
            .run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
            .unwrap()
            .into_new()
            .unwrap()
            .layer
            .id;
        // Adding the fixture is the only mutation. Consume its events
        // before checking that the direct read and adapter emit none.
        assert!(!s.take_change_events().is_empty());
        s.set_host_context(crate::HostContext {
            document_id: s.document_id().to_string(),
            revision: s.revision(),
            selected_layer_ids: vec![layer.clone()],
            selected_feature_ids: vec![],
            selected_label_ids: vec![],
            selected_art_ids: vec![],
            active_page_id: None,
            selected_text_range: None,
            view_extent: Bbox::new(0., 0., 1., 1.),
            canvas_size: (800, 600),
        })
        .unwrap();
        let evidence = s.gebco_evidence(&layer).unwrap();
        assert!(evidence.matched);
        assert_inspect_matches(&mut s, id, json!({}), result_json(&evidence).unwrap());
        assert_reads_every_argument(&mut s, id, json!({}));
        let control = s.begin_agent_run(&s.document_id().to_string()).unwrap();
        let refused = s.invoke_agent_controlled(
            &control,
            InvokeRequest::new(
                "catalog.gebco.export",
                json!({"layer_id":layer,"path":"test.tif"}),
            ),
        );
        assert!(!matches!(refused, Outcome::Success { .. }));
    }

    #[test]
    fn catalog_source_describe_matches_session() {
        let server = FaultServer::start();
        let (mut s, _dir, local, added) = session(&server);
        let direct = s.layer_source(&added).unwrap().unwrap();
        assert_inspect_matches(
            &mut s,
            "catalog.source.describe",
            json!({"layer_id": added}),
            result_json(&direct).unwrap(),
        );
        assert_reads_every_argument(
            &mut s,
            "catalog.source.describe",
            json!({"layer_id": added, "selected_rights_only": false, "selected_s1m_only": false}),
        );
        let outcome = s.invoke(InvokeRequest::new(
            "catalog.source.describe",
            json!({"layer_id": added}),
        ));
        let Outcome::Success {
            result, summary, ..
        } = outcome
        else {
            panic!("{}", outcome.to_json())
        };
        assert_eq!(
            result["attribution_text"],
            "Catalog fixture pack (synthetic)"
        );
        assert_eq!(result["snapshot"]["dataset_id"], "fixture.places");
        assert_eq!(result["rights"]["printing"], "allowed");
        assert!(
            summary.starts_with("Fixture Places from Catalog fixture pack v1, retrieved "),
            "{summary}"
        );
        // A layer without a source: success, null, and why.
        assert_inspect_matches(
            &mut s,
            "catalog.source.describe",
            json!({"layer_id": local}),
            Value::Null,
        );
        let Outcome::Success { summary, .. } = s.invoke(InvokeRequest::new(
            "catalog.source.describe",
            json!({"layer_id": local}),
        )) else {
            panic!("a local layer")
        };
        assert_eq!(summary, "square has no catalog source");
        // An unknown layer is a missing target at /layer_id.
        let outcome = s.invoke(InvokeRequest::new(
            "catalog.source.describe",
            json!({"layer_id": "00000000-0000-0000-0000-000000000000"}),
        ));
        let Outcome::ValidationError { errors } = &outcome else {
            panic!("{}", outcome.to_json())
        };
        assert_eq!(
            (errors[0].path.as_str(), errors[0].code.as_str()),
            ("/layer_id", "missing_target")
        );
    }

    #[test]
    fn selected_rights_are_bound_to_one_current_layer() {
        use super::super::host::tests::context;
        let server = FaultServer::start();
        let (mut s, _dir, local, added) = session(&server);
        let _offline = carto_data::http::NetworkDenied::enter();
        let args = json!({"layer_id": added, "selected_rights_only": true});
        for ids in [
            vec![],
            vec![local.as_str()],
            vec![added.as_str(), local.as_str()],
        ] {
            s.set_host_context(context(&s, &ids, &[], &[])).unwrap();
            assert!(matches!(
                s.invoke(InvokeRequest::new("catalog.source.describe", args.clone())),
                Outcome::ValidationError { .. }
            ));
        }
        s.set_host_context(context(&s, &[&added], &[], &[]))
            .unwrap();
        let source = s.layer_source(&added).unwrap().unwrap();
        assert_inspect_matches(
            &mut s,
            "catalog.source.describe",
            args,
            json!({
                "layer_id": added,
                "dataset_id": "fixture.places",
                "release_id": "v1",
                "attribution_text": source.attribution_text,
                "rights": source.rights,
            }),
        );
    }

    #[test]
    fn selected_s1m_refuses_unrelated_and_ambiguous_sources() {
        use super::super::host::tests::context;
        let server = FaultServer::start();
        let (mut s, _dir, local, added) = session(&server);
        let _offline = carto_data::http::NetworkDenied::enter();
        for ids in [
            vec![],
            vec![local.as_str()],
            vec![added.as_str()],
            vec![added.as_str(), local.as_str()],
        ] {
            s.set_host_context(context(&s, &ids, &[], &[])).unwrap();
            for layer in [&added, &local] {
                let args = json!({"layer_id": layer, "selected_s1m_only": true});
                assert!(matches!(
                    s.invoke(InvokeRequest::new("catalog.source.describe", args)),
                    Outcome::ValidationError { .. }
                ));
            }
        }
    }

    #[test]
    fn catalog_source_list_matches_session() {
        let server = FaultServer::start();
        let (mut s, _dir, _, added) = session(&server);
        let direct = s.list_layer_sources();
        assert_eq!(direct.sources.len(), 1);
        assert_eq!(direct.sources[0].layer_id, added);
        assert_eq!(direct.credits, ["Catalog fixture pack (synthetic)"]);
        assert_inspect_matches(
            &mut s,
            "catalog.source.list",
            json!({}),
            result_json(&direct).unwrap(),
        );
        assert_reads_every_argument(&mut s, "catalog.source.list", json!({}));
    }

    #[test]
    fn catalog_source_rows_are_inspections_the_policy_allows_without_network() {
        let server = FaultServer::start();
        let (mut s, _dir, _, added) = session(&server);
        let requests = server.requests().len();
        let before = s.revision();
        for id in IDS {
            let row = find(id).unwrap();
            assert_eq!(rule_for(row), Rule::Allow, "{id}");
            assert!(!row.prerequisites.contains(&Prerequisite::Network), "{id}");
            assert!(!row.undoable && !row.cancellable, "{id}");
        }
        for (id, args) in [
            ("catalog.source.describe", json!({"layer_id": added})),
            ("catalog.source.list", json!({})),
        ] {
            let outcome = s.invoke(InvokeRequest::new(id, args));
            let Outcome::Success { revision, .. } = outcome else {
                panic!("{id}: {}", outcome.to_json());
            };
            assert_eq!(revision, before, "{id}");
        }
        assert_eq!(s.revision(), before);
        assert!(s.take_change_events().is_empty());
        assert_eq!(server.requests().len(), requests, "nothing was sent");
    }
}
