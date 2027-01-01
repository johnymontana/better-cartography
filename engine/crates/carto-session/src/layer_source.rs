//! Every catalog layer shows its source (#57, CAT-06A).
//!
//! An acquisition stores its [`SourceSnapshot`] on the layer it adds
//! (`carto_core::Layer::source`, written as `provenance` in `project.json`)
//! in the same `AddLayer` as the layer, so its one Undo step adds and
//! removes both, and Save and reopen keep it. This module reads it back
//! typed: [`Session::layer_source`] for one layer (the inspector's Source
//! section, `carto catalog source`, `catalog.source.describe`),
//! [`Session::list_layer_sources`] for all of them with the project's
//! credit lines (the sidebar's Sources list, `carto catalog sources`,
//! `catalog.source.list`).
//!
//! The credit text is [`SourceSnapshot::attribution_text`], composed once in
//! `carto-catalog`; nothing here or in a caller rewrites it. No legend
//! element exists yet: [`project_credits`] is the credit line M5's legend
//! will consume.

use carto_catalog::{Catalog, Completeness, SourceSnapshot};
use carto_core::{Layer, LayerSource};
use serde::{Deserialize, Serialize};

use crate::{Session, SessionError};

/// The short form of a layer's source record, on its `LayerSummary` row:
/// enough for the layer list's badge and the Sources list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerSourceSummary {
    pub provider_id: String,
    /// The bundled descriptor's provider name; `None` when this build does
    /// not bundle the dataset (the loopback fixture).
    pub provider_name: Option<String>,
    pub dataset_id: String,
    pub release_id: String,
    /// `YYYY-MM-DD`.
    pub retrieved_on: String,
    /// A feed with a time-bounded receipt, in UTC seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feed_expires_at: Option<i64>,
    /// [`SourceSnapshot::attribution_text`].
    pub attribution: Option<String>,
    /// `complete`, `partial` or `unknown`.
    pub completeness: String,
}

/// One layer's source record, as `catalog.source.describe` returns it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerSourceReport {
    pub layer_id: String,
    pub layer_name: String,
    /// The bundled descriptor's provider name, read now; `None` when the
    /// dataset is not bundled.
    pub provider_name: Option<String>,
    /// [`SourceSnapshot::attribution_text`]: what Copy Attribution copies.
    pub attribution_text: Option<String>,
    /// Current review advice, kept outside the historical record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_review: Option<carto_catalog::OvertureReleaseReview>,
    /// What the acquisition delivered, exactly as it was recorded.
    pub snapshot: SourceSnapshot,
    pub rights: carto_catalog::EditionRights,
}

/// One layer of [`LayerSourcesReport::sources`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerSourceEntry {
    pub layer_id: String,
    pub layer_name: String,
    pub source: LayerSourceSummary,
}

/// A layer whose source record this build cannot read (a newer engine
/// wrote it): it has a source, and its credit is not in
/// [`LayerSourcesReport::credits`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnreadableLayerSource {
    pub layer_id: String,
    pub layer_name: String,
    /// Why the record does not parse.
    pub reason: String,
}

/// Every layer with a source record, and the project's credits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerSourcesReport {
    /// Depth first, in drawing order (first drawn first).
    pub sources: Vec<LayerSourceEntry>,
    /// [`project_credits`]: one line per distinct credit.
    pub credits: Vec<String>,
    /// Layers that have a source record this build cannot read, depth first
    /// in drawing order. When it is not empty, `credits` is incomplete: a
    /// credit line must say so rather than drop them silently.
    #[serde(default)]
    pub unreadable: Vec<UnreadableLayerSource>,
}

/// A layer's catalog snapshot, typed. `Ok(None)` when it has none; an error
/// when the stored record does not parse in this build (a newer engine
/// wrote it), which is reported rather than shown as no source.
fn snapshot_of(layer: &Layer) -> Result<Option<SourceSnapshot>, SessionError> {
    parse_snapshot(layer).map_err(|e| {
        SessionError::Other(format!(
            "layer {}: its source record is not readable by this build: {e}",
            layer.id
        ))
    })
}

fn stored_snapshot(layer: &Layer) -> Option<&serde_json::Value> {
    match &layer.source {
        Some(LayerSource::Catalog { snapshot }) => Some(snapshot),
        Some(LayerSource::RasterPreparationV1 {
            catalog_snapshot, ..
        }) => catalog_snapshot.as_ref(),
        None | Some(LayerSource::TerrainSurfaceV1 { .. } | LayerSource::LocalFileV1 { .. }) => None,
    }
}

/// Copy one original receipt without nesting the previous preparation.
/// Refuse unreadable evidence before creating another independently usable layer.
pub(crate) fn retained_snapshot(layer: &Layer) -> Result<Option<serde_json::Value>, SessionError> {
    snapshot_of(layer)?;
    Ok(stored_snapshot(layer).cloned())
}

/// [`snapshot_of`] with the bare parse error. The attribution block's
/// credits read it too (`art::attribution`, #884).
pub(crate) fn parse_snapshot(layer: &Layer) -> Result<Option<SourceSnapshot>, serde_json::Error> {
    let source = stored_snapshot(layer)
        .map(SourceSnapshot::from_stored)
        .transpose()?;
    if let Some(LayerSource::RasterPreparationV1 { recipe, .. }) = &layer.source {
        // A class map cannot lose its edition or borrow another edition's
        // rights, even if a legacy document has no retained receipt.
        let legend = source.as_ref().and_then(|s| s.class_legend.as_ref());
        if legend != recipe.class_legend.as_ref()
            || source
                .as_ref()
                .is_some_and(|s| legend.is_some_and(|l| l.dataset_id != s.dataset_id))
        {
            return Err(serde::de::Error::custom(
                "The prepared classes have missing or inconsistent catalog evidence.",
            ));
        }
    }
    Ok(source)
}

fn provider_name(catalog: &Catalog, snapshot: &SourceSnapshot) -> Option<String> {
    catalog
        .describe(&snapshot.dataset_id)
        .map(|d| d.provider_name.clone())
}

fn completeness_word(completeness: &Completeness) -> &'static str {
    match completeness {
        Completeness::Complete => "complete",
        Completeness::Partial { .. } => "partial",
        Completeness::Unknown { .. } => "unknown",
    }
}

/// The summary of `layer`'s source for its `LayerSummary` row; `None` when
/// it has none or the record does not parse (`Session::layer_source` then
/// reports why).
pub(crate) fn summary_of(catalog: &Catalog, layer: &Layer) -> Option<LayerSourceSummary> {
    let snapshot = snapshot_of(layer).ok()??;
    Some(LayerSourceSummary {
        provider_id: snapshot.provider_id.clone(),
        provider_name: provider_name(catalog, &snapshot),
        dataset_id: snapshot.dataset_id.clone(),
        release_id: snapshot.release.id.clone(),
        retrieved_on: snapshot.retrieved_on.clone(),
        feed_expires_at: snapshot.firms.as_ref().map(|feed| feed.expires_at),
        attribution: snapshot.attribution_text(),
        completeness: completeness_word(&snapshot.completeness).into(),
    })
}

/// Every layer in `layers` and their descendants, depth first in drawing
/// order.
fn walk<'a>(layers: &'a [Layer], out: &mut Vec<&'a Layer>) {
    for layer in layers {
        out.push(layer);
        if let Some(children) = layer.children() {
            walk(children, out);
        }
    }
}

/// Keep newer opaque records intact. This build knows the Montana release and
/// must refuse a contradictory receipt before trusting either its files or credits.
pub(crate) fn package_source(layer: &Layer) -> Result<Option<SourceSnapshot>, SessionError> {
    match &layer.source {
        Some(LayerSource::Catalog { snapshot })
            if SourceSnapshot::claims_frozen_lookout(snapshot) =>
        {
            snapshot_of(layer)
        }
        _ => Ok(parse_snapshot(layer).ok().flatten()),
    }
}

pub(crate) fn validate_frozen_sources(layers: &[Layer]) -> Result<(), SessionError> {
    let mut all = Vec::new();
    walk(layers, &mut all);
    for layer in all {
        if let Some(LayerSource::Catalog { snapshot }) = &layer.source
            && (SourceSnapshot::claims_frozen_lookout(snapshot)
                || snapshot["provider_id"] == "firms"
                || !snapshot["firms"].is_null()
                || snapshot["dataset_id"]
                    .as_str()
                    .is_some_and(|id| id.starts_with("firms.")))
        {
            snapshot_of(layer)?;
        }
    }
    Ok(())
}

/// The project's credit lines: the distinct [`SourceSnapshot::attribution_text`]s
/// of the layers in `layers` (groups' children included), depth first in
/// drawing order, an exact repeat listed once. Two sources with different
/// credits keep both. What a legend or export credit line shows. A record
/// this build cannot read has no credit text to show: callers that show
/// credits use [`Session::list_layer_sources`], whose `unreadable` names
/// those layers so the credit line can say it is incomplete.
pub fn project_credits(layers: &[Layer]) -> Vec<String> {
    let mut all = Vec::new();
    walk(layers, &mut all);
    let mut credits: Vec<String> = Vec::new();
    for layer in all {
        let Ok(Some(snapshot)) = snapshot_of(layer) else {
            continue;
        };
        if let Some(text) = snapshot.attribution_text()
            && !credits.contains(&text)
        {
            credits.push(text);
        }
    }
    credits
}

impl Session {
    /// The source record of layer `layer_id`: what the acquisition that
    /// added it delivered. `Ok(None)` for a layer without one (a local
    /// file, a group); [`SessionError::LayerNotFound`] for an unknown id;
    /// an error when the stored record is not readable by this build.
    pub fn layer_source(&self, layer_id: &str) -> Result<Option<LayerSourceReport>, SessionError> {
        let id = self.existing_layer(layer_id)?;
        let layer = self
            .project
            .layer(id)
            .ok_or_else(|| SessionError::LayerNotFound(layer_id.to_string()))?;
        let Some(snapshot) = snapshot_of(layer)? else {
            return Ok(None);
        };
        Ok(Some(LayerSourceReport {
            layer_id: layer.id.to_string(),
            layer_name: layer.name.clone(),
            provider_name: provider_name(self.catalog(), &snapshot),
            attribution_text: snapshot.attribution_text(),
            rights: snapshot.edition_rights(self.catalog()),
            release_review: self
                .catalog()
                .describe(&snapshot.dataset_id)
                .filter(|d| d.provider_id == snapshot.provider_id)
                .and_then(|d| {
                    carto_catalog::OvertureReleaseReview::for_release(d, &snapshot.release.id)
                }),
            snapshot,
        }))
    }

    /// Every layer with a source record, depth first in drawing order, and
    /// the project's credits ([`project_credits`]). A record this build
    /// cannot read is listed in `unreadable`, never dropped.
    pub fn list_layer_sources(&self) -> LayerSourcesReport {
        let mut all = Vec::new();
        walk(&self.project.layers, &mut all);
        let mut sources = Vec::new();
        let mut unreadable = Vec::new();
        for layer in all {
            match parse_snapshot(layer) {
                Ok(None) => {}
                Ok(Some(_)) => {
                    if let Some(source) = summary_of(self.catalog(), layer) {
                        sources.push(LayerSourceEntry {
                            layer_id: layer.id.to_string(),
                            layer_name: layer.name.clone(),
                            source,
                        });
                    }
                }
                Err(e) => unreadable.push(UnreadableLayerSource {
                    layer_id: layer.id.to_string(),
                    layer_name: layer.name.clone(),
                    reason: format!("its source record is not readable by this build: {e}"),
                }),
            }
        }
        LayerSourcesReport {
            sources,
            credits: project_credits(&self.project.layers),
            unreadable,
        }
    }
}

#[cfg(test)]
mod tests {
    use carto_catalog::{CredentialRef, FIXTURE_ASSET_PATH};
    use carto_testkit::catalog::fixtures;
    use carto_testkit::catalog::server::{FaultServer, Resource};

    use super::*;
    use crate::{
        AcquisitionFailure, AcquisitionOptions, AcquisitionPlan, AreaKind, Bbox, Blocker,
        JobRequest, PlanRequest,
    };

    /// A lon/lat map with one local layer, planning from the fixture pack
    /// served on `server` (as `acquisition/tests.rs` sets it up).
    fn session(server: &FaultServer) -> (Session, tempfile::TempDir, String) {
        server.set_resource(
            FIXTURE_ASSET_PATH,
            Resource::new(
                fixtures::read("vector/places-v1.geojson"),
                "\"v1\"",
                "application/geo+json",
            ),
        );
        let dir = tempfile::tempdir().unwrap();
        let local = dir.path().join("square.geojson");
        std::fs::write(
            &local,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"n":1},
            "geometry":{"type":"Polygon","coordinates":[[[9,49],[11,49],[11,51],[9,51],[9,49]]]}}]}"#,
        )
        .unwrap();
        let mut s = Session::new("Sources");
        s.set_crs("EPSG:4326").unwrap();
        let local = s.import_vector(&local, None).unwrap().id;
        s.set_catalog_fixture_base_url(Some(&server.base_url()))
            .unwrap();
        s.take_change_events();
        (s, dir, local)
    }

    fn plan(s: &Session, dataset_id: &str, layer_name: Option<&str>) -> AcquisitionPlan {
        s.catalog_plan(PlanRequest {
            area_rule: Default::default(),
            dataset_id: dataset_id.into(),
            area: AreaKind::CurrentView {
                extent: Bbox::new(10.0, 50.0, 10.1, 50.08),
            },
            clip: true,
            layer_name: layer_name.map(str::to_owned),
            credential: CredentialRef::None,
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        })
        .unwrap()
    }

    fn add(s: &mut Session, layer_name: Option<&str>) -> crate::AcquisitionOutcome {
        let plan = plan(s, "fixture.places", layer_name);
        let staging = tempfile::tempdir().unwrap();
        s.run_acquisition(
            plan,
            JobRequest::default(),
            AcquisitionOptions {
                staging_dir: Some(staging.path().to_path_buf()),
                ..AcquisitionOptions::default()
            },
        )
        .unwrap()
        .into_new()
        .unwrap()
    }

    #[test]
    fn an_added_catalog_layer_carries_its_source_through_undo_save_and_reopen() {
        let server = FaultServer::start();
        let (mut s, dir, _) = session(&server);
        let outcome = add(&mut s, None);
        let id = outcome.layer.id.clone();
        assert_eq!(s.undo_label(), Some("Add “Fixture Places”"));
        let report = s.layer_source(&id).unwrap().expect("a source record");
        assert_eq!(report.snapshot, outcome.snapshot);
        assert_eq!(report.layer_name, "Fixture Places");
        // Read from the catalog in use, which holds the fixture provider.
        assert_eq!(
            report.provider_name.as_deref(),
            Some("Catalog fixture pack")
        );
        assert_eq!(
            report.attribution_text.as_deref(),
            Some("Catalog fixture pack (synthetic)")
        );
        assert_eq!(report.attribution_text, outcome.snapshot.attribution_text());
        // The job's result and the stored record are the same JSON.
        let job = s.job_record(outcome.job_id.as_str()).unwrap();
        assert_eq!(
            job.result.unwrap()["snapshot"],
            serde_json::to_value(&report.snapshot).unwrap()
        );
        // The layer row carries the summary and the credit.
        let row = s.layer(&id).unwrap();
        let summary = row.source.clone().expect("a source summary");
        assert_eq!(summary.dataset_id, "fixture.places");
        assert_eq!(summary.release_id, outcome.snapshot.release.id);
        assert_eq!(summary.completeness, "complete");
        assert_eq!(row.attribution, report.attribution_text);
        let listed = s.list_layer_sources();
        assert_eq!(listed.sources.len(), 1);
        assert_eq!(listed.sources[0].layer_id, id);
        assert_eq!(listed.sources[0].source, summary);
        assert_eq!(listed.credits, ["Catalog fixture pack (synthetic)"]);
        // One Undo removes layer and record; Redo restores both.
        s.undo().unwrap();
        assert!(matches!(
            s.layer_source(&id),
            Err(SessionError::LayerNotFound(_))
        ));
        assert!(s.list_layer_sources().sources.is_empty());
        assert!(s.list_layer_sources().credits.is_empty());
        s.redo().unwrap();
        assert_eq!(s.layer_source(&id).unwrap(), Some(report.clone()));
        assert_eq!(s.undo_label(), Some("Add “Fixture Places”"));
        // Save and reopen keep it.
        let package = dir.path().join("sources.bcarto");
        s.save_package(&package).unwrap();
        let json = std::fs::read_to_string(package.join("project.json")).unwrap();
        assert!(json.contains("\"provenance\""), "{json}");
        let mut reopened = Session::open_package(&package).unwrap();
        // Without the fixture provider the dataset is not described: the
        // record is unchanged, only the provider's name is unknown.
        let bare = reopened.layer_source(&id).unwrap().unwrap();
        assert_eq!(bare.snapshot, report.snapshot);
        assert_eq!(bare.provider_name, None);
        reopened
            .set_catalog_fixture_base_url(Some(&server.base_url()))
            .unwrap();
        assert_eq!(reopened.layer_source(&id).unwrap(), Some(report));
        assert_eq!(reopened.list_layer_sources(), s.list_layer_sources());
    }

    #[test]
    fn overture_retired_source_reopens_and_draws_offline_without_replacement() {
        let server = FaultServer::start();
        let (mut s, dir, _) = session(&server);
        let added = add(&mut s, None);
        let package = dir.path().join("retired.bcarto");
        s.save_package(&package).unwrap();
        // Replay an older package using the fixture's existing working copy.
        // Never change the credits or use the network on read.
        let file = package.join("project.json");
        let mut project: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        let layer = project["layers"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|l| l["id"] == added.layer.id.as_str())
            .unwrap();
        let stored = &mut layer["provenance"]["snapshot"];
        assert_eq!(stored["dataset_id"], "fixture.places");
        stored["dataset_id"] = serde_json::json!("overture.places");
        stored["provider_id"] = serde_json::json!("overture");
        stored["release"]["id"] = serde_json::json!(carto_catalog::RETIRED_OVERTURE_RELEASE);
        stored["release"]["date"] = serde_json::json!("2026-09-23");
        std::fs::write(&file, serde_json::to_vec(&project).unwrap()).unwrap();
        carto_testkit::unstamp_fixture(&package);

        let _offline = carto_data::http::NetworkDenied::enter();
        let reopened = Session::open_package(&package).unwrap();
        let before = reopened.project_json().unwrap();
        let source = reopened.layer_source(&added.layer.id).unwrap().unwrap();
        let review = source.release_review.unwrap();
        assert_eq!(source.snapshot.release.id, review.retired);
        assert_eq!(review.replacement, carto_catalog::OVERTURE_RELEASE);
        assert_eq!(source.attribution_text, added.snapshot.attribution_text());
        let p = reopened
            .catalog_propose(crate::ProposalRequest {
                filters: Default::default(),
                text: "Find places here".into(),
                area: AreaKind::MapExtent,
                dataset_ids: vec!["overture.places".into(), "overture.buildings".into()],
            })
            .unwrap();
        assert_eq!(p.candidates[0].release_review.as_ref(), Some(&review));
        assert!(p.candidates[1].release_review.is_none());
        assert!(!reopened.render_png(128, 64).unwrap().is_empty());
        assert_eq!(reopened.project_json().unwrap(), before);
    }

    #[test]
    fn project_credits_are_distinct_in_layer_order() {
        let server = FaultServer::start();
        let (mut s, _dir, _) = session(&server);
        let first = add(&mut s, Some("North"));
        let second = add(&mut s, Some("South"));
        let listed = s.list_layer_sources();
        let ids: Vec<&str> = listed.sources.iter().map(|e| e.layer_id.as_str()).collect();
        assert_eq!(ids, [first.layer.id.as_str(), second.layer.id.as_str()]);
        assert_eq!(listed.credits, ["Catalog fixture pack (synthetic)"]);
        // A distinct credit is kept, after the first, in layer order; an
        // exact repeat is not.
        let mut layers = s.project().layers.clone();
        let mut other = layers.last().unwrap().clone();
        let Some(LayerSource::Catalog { snapshot }) = &mut other.source else {
            panic!("a catalog layer")
        };
        snapshot["attribution"] = serde_json::json!("© Other");
        layers.push(other);
        layers.push(layers[1].clone());
        assert_eq!(
            project_credits(&layers),
            ["Catalog fixture pack (synthetic)", "© Other"]
        );
        // Inside a group too.
        let group = Layer::group("Group", layers.split_off(1));
        assert_eq!(
            project_credits(&[layers.remove(0), group]),
            ["Catalog fixture pack (synthetic)", "© Other"]
        );
    }

    #[test]
    fn a_layer_without_a_source_reports_none() {
        let server = FaultServer::start();
        let (mut s, _dir, local) = session(&server);
        assert_eq!(s.layer_source(&local).unwrap(), None);
        assert_eq!(s.layer(&local).unwrap().source, None);
        let listed = s.list_layer_sources();
        assert!(listed.sources.is_empty() && listed.credits.is_empty());
        assert!(listed.unreadable.is_empty());
        assert!(matches!(
            s.layer_source("00000000-0000-0000-0000-000000000000"),
            Err(SessionError::LayerNotFound(_))
        ));
        assert!(matches!(
            s.layer_source("nope"),
            Err(SessionError::LayerNotFound(_))
        ));
        // A record this build cannot read is an error, not "no source".
        let outcome = add(&mut s, None);
        let package = _dir.path().join("future.bcarto");
        s.save_package(&package).unwrap();
        let path = package.join("project.json");
        let mut json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let layer = json["layers"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|l| l["id"] == outcome.layer.id.as_str())
            .unwrap();
        layer["provenance"]["snapshot"] =
            serde_json::json!({"dataset_id": "x", "from_the_future": true});
        std::fs::write(&path, serde_json::to_string(&json).unwrap()).unwrap();
        carto_testkit::unstamp_fixture(&package);
        let s = Session::open_package(&package).unwrap();
        let error = s.layer_source(&outcome.layer.id).unwrap_err().to_string();
        assert!(
            error.contains("its source record is not readable by this build"),
            "{error}"
        );
        // The list does not drop it: it says a source exists and could not
        // be read, so the credits are known to be incomplete.
        let listed = s.list_layer_sources();
        assert!(listed.sources.is_empty() && listed.credits.is_empty());
        assert_eq!(listed.unreadable.len(), 1, "{listed:?}");
        assert_eq!(listed.unreadable[0].layer_id, outcome.layer.id);
        assert_eq!(listed.unreadable[0].layer_name, "Fixture Places");
        assert!(
            listed.unreadable[0]
                .reason
                .starts_with("its source record is not readable by this build: "),
            "{}",
            listed.unreadable[0].reason
        );
    }

    #[test]
    fn check_licence_is_refused_by_plan_and_by_run() {
        let server = FaultServer::start();
        let (mut s, _dir, _) = session(&server);
        let plan = s
            .catalog_plan(PlanRequest {
                area_rule: Default::default(),
                dataset_id: "overture.land_cover".into(),
                area: AreaKind::MapExtent,
                clip: true,
                layer_name: None,
                credential: CredentialRef::None,
                zoom: None,
                service_options: None,
                ogc_imagery: None,
            })
            .unwrap();
        assert!(!plan.acquirable);
        assert!(
            matches!(plan.blockers[0], Blocker::LicenceToCheck { .. }),
            "{:?}",
            plan.blockers
        );
        let layers = s.list_layers().len();
        let error = s
            .run_acquisition(plan, JobRequest::default(), AcquisitionOptions::default())
            .err()
            .expect("refused");
        assert!(
            matches!(
                &error,
                SessionError::Acquisition(AcquisitionFailure::NotAcquirable { .. })
            ),
            "{error:?}"
        );
        assert!(
            error
                .to_string()
                .starts_with("the plan cannot be acquired: licence to check"),
            "{error}"
        );
        assert!(server.requests().is_empty(), "no request was sent");
        assert_eq!(s.list_layers().len(), layers);
    }
}
