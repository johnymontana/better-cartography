//! The basemap recipe job (#361) against the #335 loopback fault server: a
//! test recipe of two fixture vector roles (`fixture.places` twice, so the
//! second chains onto the first's candidate) and a Copernicus relief role
//! (the committed 8 × 8 `dem-nodata.tif` served as the N50 E010 tile). No
//! public network; the bundled Tetons recipe is tested only through its
//! offline preview.

use std::sync::{Arc, Mutex, OnceLock};

use carto_catalog::{
    BasemapRecipe, Catalog, FIXTURE_ASSET_PATH, FixtureProvider, GeographicBounds, RecipePlan,
    RecipeRole, Stage, TETONS_RECIPE_ID, copernicus_rebased,
};
use carto_testkit::catalog::server::{FaultServer, Resource};

use super::*;
use crate::{AreaKind, Bbox, JobState};

const RECIPE: &str = "test-basemap";
const DEM_ROUTE: &str =
    "/Copernicus_DSM_COG_10_N50_00_E010_00_DEM/Copernicus_DSM_COG_10_N50_00_E010_00_DEM.tif";
/// Inside the 8 × 8 fixture tile and the fixture places.
const AREA: [f64; 4] = [10.02, 50.02, 10.06, 50.06];

fn role(role: &str, dataset_id: &str, layer_name: &str) -> RecipeRole {
    RecipeRole {
        required: true,
        alternatives: vec![],
        role: role.into(),
        title: layer_name.into(),
        dataset_id: dataset_id.into(),
        layer_name: layer_name.into(),
        clip: true,
        zoom: None,
    }
}

/// Relief at the bottom, then the two vector roles.
fn test_recipe() -> BasemapRecipe {
    BasemapRecipe {
        scale_denominator: None,
        id: RECIPE.into(),
        version: 1,
        title: "Test basemap".into(),
        summary: "Two fixture roles and fixture relief.".into(),
        group_name: "Test basemap".into(),
        coverage: GeographicBounds {
            west: 10.0,
            south: 50.0,
            east: 10.2,
            north: 50.1,
        },
        roles: vec![
            role("relief", "copernicus.glo-30", "Relief"),
            role("places", "fixture.places", "Fixture Places"),
            role("landmarks", "fixture.places", "Fixture Landmarks"),
        ],
    }
}

fn dem() -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../testdata/catalog-fixtures/raster/dem-nodata.tif");
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn serve(server: &FaultServer) {
    server.set_resource(
        FIXTURE_ASSET_PATH,
        Resource::new(
            carto_testkit::catalog::fixtures::read("vector/places-v1.geojson"),
            "\"v1\"",
            "application/geo+json",
        ),
    );
    server.set_resource(
        DEM_ROUTE,
        Resource::new(dem(), "\"glo30-fixture\"", "image/tiff"),
    );
}

/// A lon/lat map viewing [`AREA`], planning from the fixture pack and the
/// rebased Copernicus provider on `server`, with the test recipe.
fn session(server: &FaultServer) -> Session {
    serve(server);
    let mut s = Session::new("Recipe");
    s.set_crs("EPSG:4326").unwrap();
    let [w, so, e, n] = AREA;
    s.set_view_extent(Bbox::new(w, so, e, n)).unwrap();
    let base = server.base_url();
    let catalog = Catalog::from_providers(
        vec![
            Box::new(FixtureProvider::pack(&base)),
            Box::new(copernicus_rebased(&base).unwrap()),
        ],
        "2026-10-21",
    )
    .unwrap()
    .with_recipes(vec![test_recipe()]);
    s.set_acquisition_catalog(Arc::new(catalog));
    s.take_change_events();
    s
}

fn plan(s: &Session, keep_completed: bool) -> RecipePlan {
    s.catalog_recipe_plan(RecipePlanRequest {
        choices: Default::default(),
        recipe_id: RECIPE.into(),
        area: AreaKind::MapExtent,
        keep_completed,
    })
    .unwrap()
}

fn staging(dir: &std::path::Path) -> AcquisitionOptions {
    AcquisitionOptions {
        staging_dir: Some(dir.to_path_buf()),
        ..AcquisitionOptions::default()
    }
}

fn last_job(s: &Session) -> crate::JobRecord {
    s.job_list()
        .into_iter()
        .rev()
        .find(|j| j.operation_id.as_deref() == Some(RECIPE_OPERATION))
        .expect("a recipe job")
}

fn reconcile(s: &mut Session, outcome: &RecipeOutcome) -> serde_json::Value {
    let answer = s.invoke(crate::invoke::InvokeRequest::new(
        "catalog.recipe.get",
        serde_json::json!({
            "recipe_id": outcome.recipe_id, "job_id": outcome.job_id,
            "recipe_plan_id": outcome.recipe_plan_id
        }),
    ));
    let crate::invoke::Outcome::Success { result, .. } = answer else {
        panic!("{}", answer.to_json())
    };
    assert!(!result.to_string().contains("http"));
    result
}

fn top_names(s: &Session) -> Vec<String> {
    s.list_layers()
        .into_iter()
        .filter(|l| l.parent_id.is_none())
        .map(|l| l.name)
        .collect()
}

fn children(s: &Session, group: &str) -> Vec<crate::LayerSummary> {
    s.list_layers()
        .into_iter()
        .filter(|l| l.parent_id.as_deref() == Some(group))
        .collect()
}

fn table_count(s: &Session) -> usize {
    s.database()
        .map(|d| d.list_tables().unwrap().len())
        .unwrap_or(0)
}

fn staged(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir).unwrap().count()
}

/// Begin and prepare as the FFI does, the job id published for the hook
/// before preparation starts; then commit.
fn run_split(
    s: &mut Session,
    plan: RecipePlan,
    options: AcquisitionOptions,
    job: &OnceLock<String>,
) -> Result<RecipeOutcome, SessionError> {
    let snapshot = s
        .begin_recipe(plan, JobRequest::default(), options)?
        .into_new()?;
    job.set(snapshot.job_id().to_string()).unwrap();
    let prepared = snapshot.prepare()?;
    s.commit_recipe(prepared)
}

/// The acceptance: the recipe is one job and one Undo step, "Add “Test
/// basemap”", adding one group whose children are in role order, each
/// with its own snapshot; both vector tables are in the database; Undo
/// removes the group and every child; Redo restores them; save and reopen
/// keeps the group.
#[test]
fn recipe_add_is_one_undo_step_with_group_and_children() {
    let server = FaultServer::start();
    let mut s = session(&server);
    let dir = tempfile::tempdir().unwrap();
    let before = s.project_json().unwrap();
    let revision = s.revision();
    let plan = plan(&s, false);
    assert!(plan.acquirable, "{:?}", plan.missing_roles);
    assert!(plan.fits && plan.missing_roles.is_empty());
    let outcome = s
        .run_recipe(plan.clone(), JobRequest::default(), staging(dir.path()))
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(s.revision(), revision + 1, "one commit");
    assert_eq!(s.undo_label(), Some("Add “Test basemap”"));
    assert!(!outcome.partial);
    assert_eq!(outcome.group_name, "Test basemap");
    assert_eq!(top_names(&s), ["Test basemap"]);
    let group = s.layer(&outcome.group_id).unwrap();
    assert_eq!(group.kind, "group");
    assert!(s.layer_source(&outcome.group_id).unwrap().is_none());
    let kids = children(&s, &outcome.group_id);
    let names: Vec<&str> = kids.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["Relief", "Fixture Places", "Fixture Landmarks"]);
    assert_eq!(kids[0].kind, "terrain");
    // Two tables: the second role chained onto the first's candidate.
    assert_eq!(table_count(&s), 2);
    let tables: Vec<String> = kids[1..]
        .iter()
        .map(|l| s.describe_layer(&l.id).unwrap().table)
        .collect();
    assert_ne!(tables[0], tables[1]);
    // Each child's snapshot is its own.
    for (child, role) in kids.iter().zip(&outcome.roles) {
        assert_eq!(role.status, RoleStatus::Added);
        assert_eq!(role.layer_id.as_deref(), Some(child.id.as_str()));
        let source = s.layer_source(&child.id).unwrap().unwrap();
        assert_eq!(Some(&source.snapshot), role.snapshot.as_ref());
        let planned = plan
            .roles
            .iter()
            .find(|r| r.role == role.role)
            .unwrap()
            .plan
            .as_ref()
            .unwrap();
        assert_eq!(source.snapshot.plan_id, planned.plan_id);
        assert_eq!(source.snapshot.requested_area, plan.area);
    }
    assert_eq!(
        outcome.roles[0].snapshot.as_ref().unwrap().dataset_id,
        "copernicus.glo-30"
    );
    // The job: one, completed, its result the outcome without job_id.
    let record = last_job(&s);
    assert_eq!(record.state, JobState::Completed);
    assert_eq!(record.label, "Adding Test basemap");
    assert_eq!(record.kind, crate::JobKind::Import);
    let result = record.result.unwrap();
    assert_eq!(result["group_id"], outcome.group_id);
    assert_eq!(result["partial"], false);
    assert_eq!(result["roles"].as_array().unwrap().len(), 3);
    assert!(result.get("job_id").is_none());
    assert_eq!(staged(dir.path()), 0);
    // Undo removes the group and every child; Redo restores the same ids.
    s.undo().unwrap();
    assert!(s.list_layers().is_empty());
    assert_eq!(
        crate::revision::content(&serde_json::from_str(&before).unwrap()),
        crate::revision::content(s.project())
    );
    s.redo().unwrap();
    let again: Vec<String> = children(&s, &outcome.group_id)
        .into_iter()
        .map(|l| l.id)
        .collect();
    assert_eq!(again, kids.iter().map(|l| l.id.clone()).collect::<Vec<_>>());
    // Saved and reopened with the server gone.
    let package = dir.path().join("recipe.bcarto");
    s.save_package(&package).unwrap();
    drop(server);
    let reopened = Session::open_package(&package).unwrap();
    assert_eq!(top_names(&reopened), ["Test basemap"]);
    let kids = children(&reopened, &outcome.group_id);
    assert_eq!(kids.len(), 3);
    for (child, role) in kids.iter().zip(&outcome.roles) {
        let source = reopened.layer_source(&child.id).unwrap().unwrap();
        assert_eq!(Some(&source.snapshot), role.snapshot.as_ref());
    }
    assert_eq!(table_count(&reopened), 2);
}

#[test]
fn recipe_receipt_survives_offline_pinning_but_rejects_changed_source_after_reopen() {
    let server = FaultServer::start();
    let dir = tempfile::tempdir().unwrap();
    let journal = dir.path().join("jobs");
    let package = dir.path().join("recipe.bcarto");
    let mut s = session(&server);
    s.set_job_journal_directory(Some(journal.clone()));
    let outcome = s
        .run_recipe(plan(&s, false), JobRequest::default(), Default::default())
        .unwrap()
        .into_new()
        .unwrap();
    let id = outcome.roles[1].layer_id.as_deref().unwrap();
    let pins = s
        .run_offline_preparation(id, JobRequest::default(), Default::default())
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(pins.pinned.len(), 1);
    s.save_package(&package).unwrap();
    drop(s);
    drop(server);
    let _offline = carto_data::http::NetworkDenied::enter();
    let mut s = Session::open_package(&package).unwrap();
    s.set_job_journal_directory(Some(journal));
    let checked = reconcile(&mut s, &outcome);
    assert_eq!(checked["complete"], true);
    assert_eq!(checked["offline_ready"], true);

    let layer = s.existing_layer(id).unwrap();
    let original = s.project.layer(layer).unwrap().source.clone();
    for (field, replacement) in [
        (
            "/resolved_assets/0/location",
            serde_json::json!("https://changed.example.invalid/places"),
        ),
        (
            "/completeness",
            serde_json::json!({"kind":"partial","missing":"cells"}),
        ),
    ] {
        let mut source = original.clone();
        let Some(carto_core::LayerSource::Catalog { snapshot }) = &mut source else {
            panic!("missing source")
        };
        *snapshot.pointer_mut(field).unwrap() = replacement;
        s.project.layer_mut(layer).unwrap().source = source;
        let checked = reconcile(&mut s, &outcome);
        assert_eq!(checked["roles"][1]["verified"], false, "{field}");
        assert_eq!(checked["complete"], false);
        assert_eq!(checked["offline_ready"], false);
    }
}

#[test]
fn recipe_incomplete_terrain_requires_review_and_never_claims_full_coverage() {
    use carto_catalog::{CopernicusTileIndex, TileCell, copernicus_rebased_with_index};
    let server = FaultServer::start();
    let mut s = session(&server);
    let mut recipe = test_recipe();
    recipe.coverage.south = 49.9;
    recipe.roles.truncate(1);
    // The release has our fixture tile but no adjacent tile to the south.
    let index = CopernicusTileIndex::from_cells([TileCell { lat: 50, lon: 10 }]);
    let provider = copernicus_rebased_with_index(&server.base_url(), index).unwrap();
    s.set_acquisition_catalog(Arc::new(
        Catalog::from_providers(vec![Box::new(provider)], "2026-10-21")
            .unwrap()
            .with_recipes(vec![recipe]),
    ));
    s.set_view_extent(Bbox::new(10.02, 49.99, 10.06, 50.06))
        .unwrap();
    let strict = plan(&s, false);
    assert!(strict.acquirable);
    assert!(
        s.run_recipe(strict, JobRequest::default(), Default::default())
            .is_err()
    );
    assert!(s.list_layers().is_empty());
    let kept = s
        .run_recipe(plan(&s, true), JobRequest::default(), Default::default())
        .unwrap()
        .into_new()
        .unwrap();
    assert!(kept.partial);
    assert_eq!(kept.group_name, "Test basemap (partial)");
    assert_eq!(kept.roles[0].status, RoleStatus::Added);
    assert!(matches!(
        kept.roles[0].snapshot.as_ref().unwrap().completeness,
        carto_catalog::Completeness::Partial { .. }
    ));
    let checked = reconcile(&mut s, &kept);
    assert_eq!(checked["roles"][0]["verified"], true);
    assert_eq!(checked["roles"][0]["complete"], false);
    assert_eq!(checked["complete"], false);
    assert_eq!(checked["offline_ready"], false);
}

/// A failure in a later role (its tile is gone) publishes nothing by
/// default: no layer, no table, no Undo step; the job fails and lists the
/// failed role.
#[test]
fn recipe_failure_in_a_later_role_publishes_nothing_by_default() {
    let server = FaultServer::start();
    let mut s = session(&server);
    let dir = tempfile::tempdir().unwrap();
    // Vector roles first, relief last, so the failing role comes later.
    let mut recipe = test_recipe();
    recipe.roles.rotate_left(1);
    s.set_acquisition_catalog(Arc::new(
        Catalog::from_providers(
            vec![
                Box::new(FixtureProvider::pack(&server.base_url())),
                Box::new(copernicus_rebased(&server.base_url()).unwrap()),
            ],
            "2026-10-21",
        )
        .unwrap()
        .with_recipes(vec![recipe]),
    ));
    server.remove(DEM_ROUTE);
    let before = s.project_json().unwrap();
    let revision = s.revision();
    let error = s
        .run_recipe(plan(&s, false), JobRequest::default(), staging(dir.path()))
        .err()
        .unwrap();
    assert!(error.to_string().starts_with("relief: "), "{error}");
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.revision(), revision);
    assert!(s.database().is_none());
    assert_ne!(s.undo_label().map(|l| l.starts_with("Add “")), Some(true));
    let record = last_job(&s);
    assert_eq!(record.state, JobState::Failed);
    let result = record.result.unwrap();
    let check = s.invoke(crate::invoke::InvokeRequest::new(
        "catalog.recipe.get",
        serde_json::json!({
            "recipe_id":RECIPE,"job_id":record.id,"recipe_plan_id":result["recipe_plan_id"]
        }),
    ));
    let crate::invoke::Outcome::Success {
        result: checked, ..
    } = check
    else {
        panic!("{}", check.to_json())
    };
    assert_eq!(checked["complete"], false);
    assert_eq!(checked["offline_ready"], false);
    assert_eq!(result["roles"][0]["role"], "relief");
    assert_eq!(result["roles"][0]["status"], "failed");
    assert_eq!(staged(dir.path()), 0);
}

/// With keep_completed the roles that completed are published as one
/// step into "<group> (partial)"; the failed role is listed with its code.
#[test]
fn recipe_keep_completed_publishes_completed_roles_as_one_step() {
    let server = FaultServer::start();
    let mut s = session(&server);
    let dir = tempfile::tempdir().unwrap();
    server.remove(DEM_ROUTE);
    let revision = s.revision();
    let plan = plan(&s, true);
    assert!(plan.keep_completed && plan.acquirable);
    let outcome = s
        .run_recipe(plan, JobRequest::default(), staging(dir.path()))
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(s.revision(), revision + 1, "one commit");
    assert!(outcome.partial);
    assert_eq!(outcome.group_name, "Test basemap (partial)");
    assert_eq!(s.undo_label(), Some("Add “Test basemap (partial)”"));
    assert_eq!(top_names(&s), ["Test basemap (partial)"]);
    let names: Vec<String> = children(&s, &outcome.group_id)
        .into_iter()
        .map(|l| l.name)
        .collect();
    assert_eq!(names, ["Fixture Places", "Fixture Landmarks"]);
    let relief = &outcome.roles[0];
    assert_eq!(relief.role, "relief");
    assert_eq!(relief.status, RoleStatus::Failed);
    assert!(relief.code.is_some() && relief.reason.is_some());
    assert!(relief.layer_id.is_none() && relief.snapshot.is_none());
    assert_eq!(outcome.roles[1].status, RoleStatus::Added);
    let result = last_job(&s).result.unwrap();
    assert_eq!(result["partial"], true);
    assert_eq!(result["roles"][0]["status"], "failed");
    let checked = reconcile(&mut s, &outcome);
    assert_eq!(checked["complete"], false);
    assert_eq!(checked["offline_ready"], false);
    s.undo().unwrap();
    assert!(s.list_layers().is_empty());
}

/// Cancel on entering each stage of each role, and at add_group, publishes
/// nothing, with or without keep_completed; nothing stays staged.
#[test]
fn recipe_cancel_at_each_role_stage_publishes_nothing() {
    let server = FaultServer::start();
    let mut s = session(&server);
    let dir = tempfile::tempdir().unwrap();
    let stages = plan(&s, false).stages;
    let mut points: Vec<(usize, Stage)> = Vec::new();
    for stage in &stages {
        let Some((role, name)) = stage.split_once('/') else {
            continue;
        };
        let index = test_recipe()
            .roles
            .iter()
            .position(|r| r.role == role)
            .unwrap();
        let stage = Stage::ALL
            .iter()
            .find(|s| s.as_str() == name)
            .copied()
            .unwrap();
        points.push((index, stage));
    }
    for keep_completed in [false, true] {
        for &(role_index, stage) in &points {
            let before = s.project_json().unwrap();
            let revision = s.revision();
            let job: Arc<OnceLock<String>> = Arc::new(OnceLock::new());
            let registry = s.jobs();
            let hook_job = job.clone();
            // Count entries of `stage` to reach role `role_index`'s.
            let seen = Arc::new(Mutex::new(Vec::<Stage>::new()));
            let marks = seen.clone();
            let roles: Vec<Vec<Stage>> = plan(&s, keep_completed)
                .roles
                .iter()
                .map(|r| r.plan.as_ref().unwrap().stages.clone())
                .collect();
            let options = AcquisitionOptions {
                stage_hook: Some(Arc::new(move |entered| {
                    let mut seen = marks.lock().unwrap();
                    seen.push(entered);
                    // Which role is running: the stages seen so far.
                    let mut n = seen.len();
                    let mut current = 0;
                    for (i, list) in roles.iter().enumerate() {
                        if n <= list.len() {
                            current = i;
                            break;
                        }
                        n -= list.len();
                    }
                    if current == role_index
                        && entered == stage
                        && let Some(id) = hook_job.get()
                    {
                        let _ = registry.cancel(id);
                    }
                })),
                ..staging(dir.path())
            };
            let planned = plan(&s, keep_completed);
            let error = run_split(&mut s, planned, options, &job).err().unwrap();
            assert!(
                matches!(error, SessionError::Cancelled),
                "{role_index} {stage:?} keep {keep_completed}: {error}"
            );
            assert_eq!(s.project_json().unwrap(), before);
            assert_eq!(s.revision(), revision);
            assert_eq!(last_job(&s).state, JobState::Cancelled);
            assert_eq!(staged(dir.path()), 0);
        }
    }
    assert!(s.list_layers().is_empty());
    assert_ne!(s.undo_label().map(|l| l.starts_with("Add “")), Some(true));
}

/// A plan made before an edit is refused at start, before any request; an
/// edit between prepare and commit is refused at publish.
#[test]
fn recipe_stale_plan_is_refused_at_start_and_at_publish() {
    let server = FaultServer::start();
    let mut s = session(&server);
    let dir = tempfile::tempdir().unwrap();
    let stale = plan(&s, false);
    let [w, so, e, n] = AREA;
    s.set_view_extent(Bbox::new(w + 0.001, so, e, n)).unwrap();
    let error = s
        .begin_recipe(stale, JobRequest::default(), staging(dir.path()))
        .err()
        .unwrap();
    assert_eq!(
        match &error {
            SessionError::Acquisition(f) => f.code(),
            _ => "other",
        },
        "stale_plan",
        "{error}"
    );
    assert!(server.requests().is_empty());
    assert!(
        !s.job_list()
            .iter()
            .any(|j| j.operation_id.as_deref() == Some(RECIPE_OPERATION))
    );
    // A hand-edited plan: its id no longer matches.
    let mut edited = plan(&s, false);
    edited.keep_completed = true;
    let error = s
        .begin_recipe(edited, JobRequest::default(), staging(dir.path()))
        .err()
        .unwrap();
    let SessionError::Validation(problems) = &error else {
        panic!("{error}")
    };
    assert_eq!(
        (problems[0].path.as_str(), problems[0].code.as_str()),
        ("/recipe_plan_id", "mismatch")
    );
    // An edit between prepare and commit.
    let fresh = plan(&s, false);
    let prepared = s
        .begin_recipe(fresh, JobRequest::default(), staging(dir.path()))
        .unwrap()
        .into_new()
        .unwrap()
        .prepare()
        .unwrap();
    s.set_view_extent(Bbox::new(w, so, e, n)).unwrap();
    let before = s.project_json().unwrap();
    let error = s.commit_recipe(prepared).err().unwrap();
    assert!(error.to_string().starts_with("stale plan"), "{error}");
    assert_eq!(s.project_json().unwrap(), before);
    assert!(s.list_layers().is_empty());
    assert_eq!(last_job(&s).state, JobState::Failed);
    assert_eq!(staged(dir.path()), 0);
}

/// A role whose dataset is blocked (a licence to check) is missing: the
/// run is refused as not acquirable unless keep_completed is set, and
/// then the other roles are added into "<group> (partial)".
#[test]
fn recipe_missing_role_requires_keep_completed() {
    let server = FaultServer::start();
    let mut s = session(&server);
    let dir = tempfile::tempdir().unwrap();
    let mut recipe = test_recipe();
    let mut optional = role("land", "overture.land_cover", "Land Cover");
    optional.required = false;
    recipe.roles.push(optional);
    let mut providers: Vec<Box<dyn carto_catalog::Provider>> =
        Catalog::from_json(carto_catalog::BUNDLED_DESCRIPTORS)
            .unwrap()
            .into_providers()
            .into_iter()
            .filter(|p| p.id() != "copernicus")
            .collect();
    providers.push(Box::new(FixtureProvider::pack(&server.base_url())));
    providers.push(Box::new(copernicus_rebased(&server.base_url()).unwrap()));
    s.set_acquisition_catalog(Arc::new(
        Catalog::from_providers(providers, "2026-10-21")
            .unwrap()
            .with_recipes(vec![recipe]),
    ));
    let strict = plan(&s, false);
    assert!(!strict.acquirable);
    assert_eq!(strict.missing_roles.len(), 1);
    assert_eq!(strict.missing_roles[0].role, "land");
    assert!(
        strict.missing_roles[0]
            .reason
            .starts_with("licence to check"),
        "{:?}",
        strict.missing_roles
    );
    assert!(!strict.stages.iter().any(|s| s.starts_with("land/")));
    let error = s
        .begin_recipe(strict, JobRequest::default(), staging(dir.path()))
        .err()
        .unwrap();
    assert!(
        matches!(
            error,
            SessionError::Acquisition(AcquisitionFailure::NotAcquirable { .. })
        ),
        "{error}"
    );
    assert!(server.requests().is_empty());
    let kept = plan(&s, true);
    assert!(kept.acquirable);
    let outcome = s
        .run_recipe(kept, JobRequest::default(), staging(dir.path()))
        .unwrap()
        .into_new()
        .unwrap();
    assert!(outcome.partial);
    assert_eq!(outcome.group_name, "Test basemap (partial)");
    let land = outcome.roles.last().unwrap();
    assert_eq!(land.status, RoleStatus::Missing);
    assert!(
        land.reason
            .as_deref()
            .unwrap()
            .starts_with("licence to check")
    );
    assert_eq!(children(&s, &outcome.group_id).len(), 3);
}

/// The job reports `<role>/<stage>` for each role in plan order, then
/// `add_group`; the plan's stages are exactly that list.
#[test]
fn recipe_progress_reports_role_prefixed_stages() {
    struct Recorder(Mutex<Vec<String>>);
    impl crate::JobObserver for Recorder {
        fn job_event(&self, event: &crate::JobEvent) {
            if event.job.operation_id.as_deref() != Some(RECIPE_OPERATION) {
                return;
            }
            if let Some(p) = &event.job.progress {
                let mut seen = self.0.lock().unwrap();
                if seen.last() != Some(&p.stage) {
                    seen.push(p.stage.clone());
                }
            }
        }
    }
    let server = FaultServer::start();
    let mut s = session(&server);
    let dir = tempfile::tempdir().unwrap();
    let recorder = Arc::new(Recorder(Mutex::new(Vec::new())));
    s.set_job_observer(Some(recorder.clone()));
    let plan = plan(&s, false);
    assert_eq!(
        plan.stages.first().map(String::as_str),
        Some("relief/resolve_release")
    );
    assert_eq!(
        plan.stages.last().map(String::as_str),
        Some(RECIPE_ADD_GROUP_STAGE)
    );
    assert!(plan.stages.contains(&"landmarks/add_layer".to_string()));
    s.run_recipe(plan.clone(), JobRequest::default(), staging(dir.path()))
        .unwrap()
        .into_new()
        .unwrap();
    s.set_job_observer(None);
    assert_eq!(*recorder.0.lock().unwrap(), plan.stages);
}

#[test]
fn recipe_close_at_publication_leaves_layers_and_data_unchanged() {
    let server = FaultServer::start();
    let mut s = session(&server);
    let dir = tempfile::tempdir().unwrap();
    let reviewed = plan(&s, true);
    let before = s.project_json().unwrap();
    let revision = s.revision();
    let undo = s.undo_label().map(str::to_owned);
    let prepared = s
        .begin_recipe(reviewed, JobRequest::default(), staging(dir.path()))
        .unwrap()
        .into_new()
        .unwrap()
        .prepare()
        .unwrap();

    // Simulate Close entering before the job cancellation callback.
    s.agent_document_control().invalidate();
    assert!(s.commit_recipe(prepared).is_err());
    assert_eq!(s.project_json().unwrap(), before);
    assert_eq!(s.revision(), revision);
    assert_eq!(s.undo_label(), undo.as_deref());
    assert!(s.list_layers().is_empty());
    assert_eq!(table_count(&s), 0);
    assert_ne!(last_job(&s).state, JobState::Completed);
    assert_eq!(staged(dir.path()), 0);
}

/// Closing the document (`cancel_acquisitions`, which the window's close
/// and the session's drop call) cancels a recipe registered for preparing
/// off the lock: nothing is sent or published, even with keep_completed.
#[test]
fn closing_the_document_cancels_a_recipe() {
    let server = FaultServer::start();
    let s = session(&server);
    let dir = tempfile::tempdir().unwrap();
    let planned = plan(&s, true);
    let snapshot = s
        .begin_recipe(planned, JobRequest::default(), staging(dir.path()))
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(
        s.cancel_acquisitions(),
        1,
        "the recipe job is a catalog job"
    );
    let error = snapshot.prepare().err().unwrap();
    assert!(matches!(error, SessionError::Cancelled), "{error}");
    assert!(s.list_layers().is_empty());
    assert_eq!(last_job(&s).state, JobState::Cancelled);
    assert!(server.requests().is_empty(), "cancelled before any request");
    assert_eq!(staged(dir.path()), 0);
}

/// The bundled Tetons recipe previews offline (no server, nothing sent):
/// five role plans over one frozen area, the relief listing its tiles,
/// blockers per role, and the total download known only if every role's is.
#[test]
fn tetons_recipe_preview_is_offline_with_plans_and_blockers() {
    let mut s = Session::new("Tetons");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(Bbox::new(-110.85, 43.65, -110.65, 43.85))
        .unwrap();
    let listed = s.catalog_recipes(AreaKind::MapExtent).unwrap();
    let tetons = listed
        .iter()
        .find(|r| r.recipe_id == TETONS_RECIPE_ID)
        .unwrap();
    assert!(tetons.fits && tetons.fits_reason.is_none());
    assert_eq!(tetons.roles.len(), 5);
    let plan = s
        .catalog_recipe_plan(RecipePlanRequest {
            choices: Default::default(),
            recipe_id: TETONS_RECIPE_ID.into(),
            area: AreaKind::MapExtent,
            keep_completed: false,
        })
        .unwrap();
    assert_eq!(plan.group_name, "Tetons basemap");
    assert_eq!(plan.recipe_version, 1);
    assert_eq!(plan.roles.len(), 5);
    let roles: Vec<&str> = plan.roles.iter().map(|r| r.role.as_str()).collect();
    assert_eq!(
        roles,
        [
            "relief",
            "countries",
            "transportation",
            "buildings",
            "places"
        ]
    );
    for role in &plan.roles {
        let p = role.plan.as_ref().unwrap();
        assert_eq!(p.area, plan.area, "{}", role.role);
        assert_eq!(p.dataset_id, role.dataset_id);
        assert!(p.estimates.all_explained(), "{}", role.role);
        // Blockers per role, mirrored by `missing`.
        assert_eq!(
            p.blockers.is_empty(),
            role.missing.is_none(),
            "{}",
            role.role
        );
    }
    let relief = plan.roles[0].plan.as_ref().unwrap();
    assert_eq!(relief.estimates.tiles.as_ref().unwrap().value, Some(1));
    assert_eq!(
        plan.roles[2].plan.as_ref().unwrap().layer_name,
        "Roads and Paths"
    );
    assert_eq!(plan.area.crs, "EPSG:4326");
    assert_eq!(plan.area.axis_order, "lon_lat");
    assert_eq!(plan.area.frozen_at_revision, s.revision());
    assert!(plan.fits && plan.missing_roles.is_empty() && plan.acquirable);
    assert_eq!(plan.stages.last().map(String::as_str), Some("add_group"));
    assert!(plan.stages.contains(&"relief/list_tiles".to_string()));
    assert!(plan.stages.contains(&"places/read_footers".to_string()));
    // GLO-30's download is measured only by the job: the total stays unknown.
    assert_eq!(plan.total_download_bytes.value, None);
    assert!(
        plan.total_download_bytes
            .reason
            .as_deref()
            .unwrap()
            .starts_with("relief: "),
        "{:?}",
        plan.total_download_bytes
    );
    assert_eq!(plan.recipe_plan_id, plan.expected_id());
    let kept = s
        .catalog_recipe_plan(RecipePlanRequest {
            choices: Default::default(),
            recipe_id: TETONS_RECIPE_ID.into(),
            area: AreaKind::MapExtent,
            keep_completed: true,
        })
        .unwrap();
    assert_ne!(kept.recipe_plan_id, plan.recipe_plan_id);
    // Nothing committed, no job.
    assert!(s.job_list().is_empty());
    assert!(s.list_layers().is_empty());
}

/// Outside its coverage the Tetons recipe does not fit: listed with the
/// reason, planned unacquirable, refused before any job.
#[test]
fn tetons_recipe_does_not_fit_outside_its_coverage() {
    let mut s = Session::new("Alps");
    s.set_crs("EPSG:4326").unwrap();
    s.set_view_extent(Bbox::new(7.52, 46.10, 7.62, 46.22))
        .unwrap();
    let listed = s.catalog_recipes(AreaKind::MapExtent).unwrap();
    let tetons = listed
        .iter()
        .find(|r| r.recipe_id == TETONS_RECIPE_ID)
        .unwrap();
    assert!(!tetons.fits);
    assert!(
        tetons
            .fits_reason
            .as_deref()
            .unwrap()
            .contains("outside the recipe's coverage")
    );
    let plan = s
        .catalog_recipe_plan(RecipePlanRequest {
            choices: Default::default(),
            recipe_id: TETONS_RECIPE_ID.into(),
            area: AreaKind::MapExtent,
            keep_completed: true,
        })
        .unwrap();
    assert!(!plan.fits && !plan.acquirable);
    let error = s
        .begin_recipe(plan, JobRequest::default(), AcquisitionOptions::default())
        .err()
        .unwrap();
    assert!(
        matches!(
            error,
            SessionError::Acquisition(AcquisitionFailure::NotAcquirable { .. })
        ),
        "{error}"
    );
    assert!(s.job_list().is_empty());
    // An unknown recipe is a missing target.
    let error = s
        .catalog_recipe_plan(RecipePlanRequest {
            choices: Default::default(),
            recipe_id: "nowhere".into(),
            area: AreaKind::MapExtent,
            keep_completed: false,
        })
        .err()
        .unwrap();
    let SessionError::Validation(problems) = &error else {
        panic!("{error}")
    };
    assert_eq!(
        (problems[0].path.as_str(), problems[0].code.as_str()),
        ("/recipe_id", "missing_target")
    );
}

#[test]
fn recipe_presets_plan_offline_and_required_gaps_block_even_partial_add() {
    use carto_testkit::catalog::recipe::{EXTENT, check_presets};
    let mut s = Session::new("Recipes");
    s.set_crs("EPSG:4326").unwrap();
    let [w, so, e, n] = EXTENT;
    s.set_view_extent(Bbox::new(w, so, e, n)).unwrap();
    check_presets(|request| {
        let request: RecipePlanRequest = serde_json::from_value(request).unwrap();
        let p = s.catalog_recipe_plan(request.clone()).unwrap();
        assert_eq!(p.recipe_plan_id, p.expected_id());
        if !p.acquirable {
            let partial = s
                .catalog_recipe_plan(RecipePlanRequest {
                    keep_completed: true,
                    ..request
                })
                .unwrap();
            assert!(!partial.acquirable);
            assert!(
                s.begin_recipe(
                    partial,
                    JobRequest::default(),
                    AcquisitionOptions::default()
                )
                .is_err()
            );
        }
        serde_json::to_value(p).unwrap()
    });
    let mut request: RecipePlanRequest = serde_json::from_value(serde_json::json!({
        "recipe_id":"hiking","area":{"kind":"map_extent"},
        "choices":{"paths":{"kind":"download","dataset_id":"overture.transportation"}}
    }))
    .unwrap();
    let before = s.catalog_recipe_plan(request.clone()).unwrap();
    request
        .choices
        .insert("water".into(), carto_catalog::RecipeChoice::Omit);
    let after = s.catalog_recipe_plan(request).unwrap();
    assert!(after.acquirable && after.roles[1].omitted());
    assert_eq!(before.roles[2], after.roles[2]);
    assert_ne!(before.recipe_plan_id, after.recipe_plan_id);
    assert!(s.job_list().is_empty());
}

#[test]
fn recipe_never_adopts_an_account_or_requester_pays_approval() {
    let _offline = carto_data::http::NetworkDenied::enter();
    let server = FaultServer::start();
    let mut s = session(&server);
    let options = AcquisitionOptions {
        aws_payer: Some("imagery".into()),
        ..Default::default()
    };
    let error = s
        .begin_recipe(plan(&s, false), JobRequest::default(), options)
        .err()
        .unwrap();
    assert!(error.to_string().contains("Requester Pays"));

    // Even a new bundled recipe listing these as reviewed alternatives
    // cannot borrow the user's account via the regular catalog planner.
    let mut recipe = test_recipe();
    let ids = [
        carto_catalog::LANDSAT_DATASET,
        carto_catalog::naip::IDS[0],
        carto_catalog::firms::TODAY,
    ];
    recipe.roles = vec![role("context", "overture.places", "Context")];
    recipe.roles[0].alternatives = ids.map(String::from).to_vec();
    s.set_acquisition_catalog(Arc::new(
        Catalog::from_json(carto_catalog::BUNDLED_DESCRIPTORS)
            .unwrap()
            .with_recipes(vec![recipe]),
    ));
    for id in ids {
        let error = s
            .catalog_recipe_plan(RecipePlanRequest {
                recipe_id: RECIPE.into(),
                area: AreaKind::MapExtent,
                choices: [(
                    "context".into(),
                    carto_catalog::RecipeChoice::Download {
                        dataset_id: id.into(),
                    },
                )]
                .into(),
                keep_completed: true,
            })
            .unwrap_err();
        let SessionError::Validation(problems) = error else {
            panic!("expected a recipe refusal for {id}");
        };
        assert_eq!(problems[0].path, "/choices");
        assert_eq!(problems[0].code, "conflict");
    }
    assert!(s.job_list().is_empty());
    assert!(server.requests().is_empty());
}

#[test]
fn recipe_reuses_local_layer_and_restores_it_on_undo() {
    let server = FaultServer::start();
    let mut s = session(&server);
    let dir = tempfile::tempdir().unwrap();
    let first = plan(&s, false).roles[1].plan.clone().unwrap();
    let saved = s
        .run_acquisition(first, JobRequest::default(), staging(dir.path()))
        .unwrap()
        .into_new()
        .unwrap();
    // The first import fits the view to the returned features. A different
    // request area must not silently inherit this copy.
    let changed = plan(&s, false);
    assert_ne!(changed.area.bounds, saved.snapshot.requested_area.bounds);
    assert!(changed.roles[1].local.is_none());
    let [w, so, e, n] = AREA;
    s.set_view_extent(Bbox::new(w, so, e, n)).unwrap();
    let reviewed = plan(&s, false);
    let local = reviewed.roles[1].local.as_ref().unwrap();
    assert_eq!(local.layer_id, saved.layer.id);
    assert_eq!(local.plan_id, saved.snapshot.plan_id);
    assert!(reviewed.roles[1].plan.is_none());
    assert!(!reviewed.stages.iter().any(|s| s.starts_with("places/")));
    assert!(
        reviewed.roles[2].plan.is_some(),
        "only move the saved layer once"
    );
    let before = s.project_json().unwrap();
    let outcome = s
        .run_recipe(reviewed, JobRequest::default(), staging(dir.path()))
        .unwrap()
        .into_new()
        .unwrap();
    assert!(!outcome.partial);
    assert_eq!(children(&s, &outcome.group_id)[1].id, saved.layer.id);
    assert_eq!(table_count(&s), 2);
    s.undo().unwrap();
    assert_eq!(
        crate::revision::content(&serde_json::from_str(&before).unwrap()),
        crate::revision::content(s.project())
    );
    s.redo().unwrap();
    let package = dir.path().join("saved.bcarto");
    s.save_package(&package).unwrap();
    drop(server);
    let reopened = Session::open_package(&package).unwrap();
    let kids = children(&reopened, &outcome.group_id);
    assert_eq!(kids[1].id, saved.layer.id);
    for (child, role) in kids.iter().zip(&outcome.roles) {
        let source = reopened.layer_source(&child.id).unwrap().unwrap();
        assert_eq!(Some(&source.snapshot), role.snapshot.as_ref());
        assert!(!child.locked);
        assert!(reopened.offline_readiness(Some(&child.id)).unwrap().ready);
    }
}

#[test]
fn recipe_all_local_moves_once_without_another_request() {
    let server = FaultServer::start();
    let mut s = session(&server);
    let dir = tempfile::tempdir().unwrap();
    let mut recipe = test_recipe();
    recipe.roles = vec![role("places", "fixture.places", "Fixture Places")];
    s.set_acquisition_catalog(Arc::new(
        Catalog::from_providers(
            vec![Box::new(FixtureProvider::pack(&server.base_url()))],
            "2026-10-21",
        )
        .unwrap()
        .with_recipes(vec![recipe]),
    ));
    let acquisition = plan(&s, false).roles[0].plan.clone().unwrap();
    let saved = s
        .run_acquisition(acquisition, JobRequest::default(), staging(dir.path()))
        .unwrap()
        .into_new()
        .unwrap();
    let before = server.requests().len();
    // Review the original area after the first import fitted the view.
    let [w, so, e, n] = AREA;
    s.set_view_extent(Bbox::new(w, so, e, n)).unwrap();
    let reviewed = plan(&s, false);
    assert_eq!(reviewed.total_download_bytes.value, Some(0));
    assert_eq!(reviewed.stages, ["add_group"]);
    assert_eq!(
        reviewed.roles[0].local.as_ref().unwrap().layer_id,
        saved.layer.id
    );
    let mut forged = reviewed.clone();
    forged.roles[0].local.as_mut().unwrap().layer_id =
        "00000000-0000-0000-0000-000000000000".into();
    forged.recipe_plan_id = forged.expected_id();
    assert!(
        s.begin_recipe(forged, JobRequest::default(), staging(dir.path()))
            .is_err()
    );
    let group = s
        .run_recipe(reviewed, JobRequest::default(), staging(dir.path()))
        .unwrap()
        .into_new()
        .unwrap();
    assert_eq!(children(&s, &group.group_id)[0].id, saved.layer.id);
    assert_eq!(table_count(&s), 1);
    assert_eq!(server.requests().len(), before);
    s.undo().unwrap();
    assert_eq!(s.list_layers()[0].id, saved.layer.id);
    assert!(s.list_layers()[0].parent_id.is_none());
}
