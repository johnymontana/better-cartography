//! `carto catalog recipe list|preview|add` (#361): the basemap recipes
//! bundled with the engine. `list` and `preview` are offline inspections:
//! nothing is sent, nothing is saved. `add` runs a recipe as one job
//! (`Session::run_recipe`), prints each role's stages and saves the package
//! once, only when the group was added. `--json` prints the engine's JSON
//! exactly, as `Engine.catalog_recipe_*` and the `catalog.recipe.*` rows
//! return it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use carto_session::{
    AcquisitionOptions, AreaKind, Bbox, JobEvent, JobObserver, JobRequest, RecipePlan,
    RecipePlanRequest, RecipeSummary, RoleStatus, Session,
};
use clap::{Subcommand, ValueEnum};

#[derive(Subcommand, Debug)]
pub(crate) enum RecipeAction {
    /// The bundled basemap recipes, offline: one line per recipe,
    /// `recipe <id> v<version> “<title>” fits|outside: <reason>`.
    List {
        package: PathBuf,
        #[arg(long, value_enum, default_value_t = RecipeArea::MapExtent)]
        area: RecipeArea,
        /// The current view's extent in map CRS units, for
        /// --area current-view.
        #[arg(long, value_parser = crate::parse_extent, allow_hyphen_values = true)]
        view_extent: Option<Bbox>,
        #[arg(long)]
        json: bool,
        /// Plan from the loopback fixture pack (and its recipe) served at
        /// this URL as well; for testing.
        #[arg(long, hide = true)]
        fixture_base_url: Option<String>,
    },
    /// A recipe's plan for the package's map extent, offline: one
    /// `role <role> <dataset_id> ok|blocked: <reasons>` line per role, one
    /// `missing <role>: <reason>` line per role that cannot be acquired,
    /// `download <bytes>|unknown: <reason>` and `acquirable yes|no`. Saves
    /// nothing; exits 0 either way.
    Preview {
        package: PathBuf,
        recipe_id: String,
        /// JSON keyed by role. For example '{"water":{"kind":"omit"}}'.
        /// Omitted keys prefer compatible saved layers, then default downloads.
        #[arg(long)]
        choices: Option<String>,
        /// Publish the roles that complete when another fails or is
        /// missing (into "<group> (partial)").
        #[arg(long)]
        keep_completed: bool,
        #[arg(long)]
        json: bool,
        /// Plan from the loopback fixture pack served at this URL as well;
        /// for testing.
        #[arg(long, hide = true)]
        fixture_base_url: Option<String>,
    },
    /// Add a basemap recipe to the package's map extent as one job and one
    /// Undo step, then save the package once. Prints `job <id>`, one
    /// `stage <role>/<stage>` line per stage, `added <role> <layer_id>` or
    /// `failed <role> <code>: <reason>` per role, and
    /// `group <group_id> “<name>”`. A plan that cannot run, a failed or a
    /// cancelled job exits 1 and saves nothing.
    Add {
        package: PathBuf,
        recipe_id: String,
        /// JSON keyed by role. For example '{"water":{"kind":"omit"}}'.
        /// Omitted keys prefer compatible saved layers, then default downloads.
        #[arg(long)]
        choices: Option<String>,
        #[arg(long)]
        keep_completed: bool,
        /// Reviewed recipe preview JSON file. Required to download a whole
        /// regional OSM file. Reuses its source choices and failure policy.
        #[arg(long, conflicts_with_all = ["choices", "keep_completed"])]
        plan: Option<PathBuf>,
        /// Print `{"job": <JobRecord>, "outcome": <RecipeOutcome>}` instead
        /// of the lines.
        #[arg(long)]
        json: bool,
        /// Read the loopback fixture pack from this URL; for testing.
        #[arg(long, hide = true)]
        fixture_base_url: Option<String>,
        /// Read Copernicus GLO-30's tiles from this URL; for testing.
        #[arg(long, hide = true)]
        copernicus_base_url: Option<String>,
        /// Read Natural Earth's files from this URL; for testing.
        #[arg(long, hide = true)]
        natural_earth_base_url: Option<String>,
        /// Read Overture from this URL; for testing. The last of the
        /// base-URL flags applied wins (fixture, Copernicus, Natural Earth,
        /// then Overture).
        #[arg(long, hide = true)]
        overture_base_url: Option<String>,
    },
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecipeArea {
    MapExtent,
    CurrentView,
}

/// Where the lines go as they happen.
type Sink = Arc<dyn Fn(String) + Send + Sync>;

/// Run `action`, sending each line to `sink`; packages opened by `open`.
pub(crate) fn run(
    action: RecipeAction,
    open: impl Fn(&Path) -> Result<Session>,
    events: bool,
    sink: Sink,
) -> Result<()> {
    match action {
        RecipeAction::List {
            package,
            area,
            view_extent,
            json,
            fixture_base_url,
        } => {
            let area = match (area, view_extent) {
                (RecipeArea::CurrentView, Some(extent)) => AreaKind::CurrentView { extent },
                (RecipeArea::CurrentView, None) => {
                    bail!("--area current-view needs --view-extent minx,miny,maxx,maxy")
                }
                (RecipeArea::MapExtent, Some(_)) => {
                    bail!("--view-extent is only read with --area current-view")
                }
                (RecipeArea::MapExtent, None) => AreaKind::MapExtent,
            };
            let mut session = open(&package)?;
            fixture(&mut session, fixture_base_url.as_deref())?;
            let recipes = session.catalog_recipes(area).context("listing recipes")?;
            if json {
                sink(serde_json::to_string(&recipes)?);
            } else {
                recipes.iter().map(list_line).for_each(|l| sink(l));
            }
            Ok(())
        }
        RecipeAction::Preview {
            package,
            recipe_id,
            choices,
            keep_completed,
            json,
            fixture_base_url,
        } => {
            let mut session = open(&package)?;
            fixture(&mut session, fixture_base_url.as_deref())?;
            let plan = plan(&session, recipe_id, choices, keep_completed)?;
            if json {
                sink(serde_json::to_string(&plan)?);
            } else {
                preview_lines(&plan).into_iter().for_each(|l| sink(l));
            }
            Ok(())
        }
        RecipeAction::Add {
            package,
            recipe_id,
            plan: reviewed,
            choices,
            keep_completed,
            json,
            fixture_base_url,
            copernicus_base_url,
            natural_earth_base_url,
            overture_base_url,
        } => {
            let mut session = open(&package)?;
            fixture(&mut session, fixture_base_url.as_deref())?;
            if let Some(url) = &copernicus_base_url {
                session
                    .set_catalog_copernicus_base_url(Some(url))
                    .context("rebasing Copernicus")?;
            }
            if let Some(url) = &natural_earth_base_url {
                session
                    .set_catalog_natural_earth_base_url(Some(url))
                    .context("rebasing Natural Earth")?;
            }
            if let Some(url) = &overture_base_url {
                session
                    .set_catalog_overture_base_url(Some(url))
                    .context("rebasing Overture")?;
            }
            let plan = add_plan(
                &session,
                recipe_id,
                choices,
                keep_completed,
                reviewed.as_deref(),
            )?;
            if !plan.acquirable {
                let lines = preview_lines(&plan);
                bail!(
                    "the recipe cannot be added: {}",
                    lines.last().map(String::as_str).unwrap_or("")
                );
            }
            // Bundled recipes cannot approve per-read charges. Local reuse
            // and ordinary public inputs do not need a credential store.
            let mut needs_credentials = false;
            for role in &plan.roles {
                let Some(input) = &role.plan else { continue };
                if role.missing.is_some() {
                    continue;
                }
                if input.connection_scope.as_ref().is_some_and(|scope| {
                    scope.cost == carto_catalog::ConnectionCost::AwsRequesterPays
                }) {
                    bail!(
                        "Review and approve each Requester Pays source separately before using it in a basemap."
                    );
                }
                needs_credentials |= matches!(
                    input.credential,
                    carto_session::CredentialRef::Profile { .. }
                );
            }
            if needs_credentials {
                crate::catalog::load_credentials(&mut session)?;
            }
            let stages = Arc::new(StageLines {
                sink: sink.clone(),
                last: Mutex::new(None),
                job: Mutex::new(None),
            });
            if !json {
                session.set_job_observer(Some(stages.clone()));
            }
            let result =
                session.run_recipe(plan, JobRequest::default(), AcquisitionOptions::default());
            session.set_job_observer(None);
            let outcome = result.context("adding the basemap")?.into_new()?;
            // Stream progress, but hold all role and group receipts until
            // the package containing the basemap has been saved.
            let mut receipts = Vec::new();
            if json {
                let record = session
                    .job_record(outcome.job_id.as_str())
                    .context("the job's record")?;
                receipts.push(serde_json::to_string(
                    &serde_json::json!({"job": record, "outcome": outcome}),
                )?);
            } else {
                for role in &outcome.roles {
                    receipts.push(match role.status {
                        RoleStatus::Added => {
                            let id = role.layer_id.as_deref().unwrap_or("");
                            let mut line = format!("added {} {id}", role.role);
                            if let Some(snapshot) = &role.snapshot {
                                match &snapshot.completeness {
                                    carto_session::Completeness::Complete => {}
                                    carto_session::Completeness::Partial { missing } => {
                                        line.push_str(&format!(" (partial coverage: {missing})"))
                                    }
                                    carto_session::Completeness::Unknown { reason } => {
                                        line.push_str(&format!(" (unknown coverage: {reason})"))
                                    }
                                }
                            }
                            line
                        }
                        RoleStatus::Failed => format!(
                            "failed {} {}: {}",
                            role.role,
                            role.code.as_deref().unwrap_or("error"),
                            role.reason.as_deref().unwrap_or("")
                        ),
                        RoleStatus::Missing => format!(
                            "missing {}: {}",
                            role.role,
                            role.reason.as_deref().unwrap_or("")
                        ),
                        RoleStatus::Omitted => format!("omitted {}", role.role),
                        RoleStatus::NotRun => format!("not run {}", role.role),
                    });
                }
                receipts.push(format!(
                    "group {} “{}”",
                    outcome.group_id, outcome.group_name
                ));
            }
            crate::save_cli_session(&mut session, &package, events)?;
            for line in receipts {
                sink(line);
            }
            Ok(())
        }
    }
}

/// Add the loopback fixture provider and its recipe (tests).
fn fixture(session: &mut Session, url: Option<&str>) -> Result<()> {
    if let Some(url) = url {
        session
            .set_catalog_fixture_base_url(Some(url))
            .context("adding the fixture provider")?;
    }
    Ok(())
}

fn plan(
    session: &Session,
    recipe_id: String,
    choices: Option<String>,
    keep_completed: bool,
) -> Result<RecipePlan> {
    session
        .catalog_recipe_plan(RecipePlanRequest {
            choices: choices
                .as_deref()
                .map(serde_json::from_str)
                .transpose()
                .map_err(|_| {
                    anyhow::anyhow!(
                        "--choices expects a role map of download, existing or omit choices"
                    )
                })?
                .unwrap_or_default(),
            recipe_id,
            area: AreaKind::MapExtent,
            keep_completed,
        })
        .context("planning the recipe")
}

fn add_plan(
    session: &Session,
    recipe_id: String,
    choices: Option<String>,
    keep_completed: bool,
    reviewed: Option<&Path>,
) -> Result<RecipePlan> {
    if let Some(file) = reviewed {
        let saved: RecipePlan = serde_json::from_reader(std::fs::File::open(file)?)
            .map_err(|_| anyhow::anyhow!("expected a catalog recipe preview --json file"))?;
        // The file supplies choices, never the source or cost to trust.
        let current = session.catalog_recipe_plan(RecipePlanRequest {
            recipe_id,
            area: AreaKind::MapExtent,
            keep_completed: saved.keep_completed,
            choices: saved
                .roles
                .iter()
                .filter_map(|r| Some((r.role.clone(), r.choice.clone()?)))
                .collect(),
        })?;
        if saved != current {
            bail!("The reviewed group changed. Preview the recipe again before Add.");
        }
        return Ok(current);
    }
    let current = plan(session, recipe_id, choices, keep_completed)?;
    if current
        .roles
        .iter()
        .any(|r| r.missing.is_none() && r.plan.as_ref().is_some_and(|p| p.provider_id == "osm"))
    {
        bail!(
            "Review the whole regional PBF with catalog recipe preview --json and pass the saved recipe with --plan."
        );
    }
    Ok(current)
}

fn list_line(r: &RecipeSummary) -> String {
    let fits = if r.fits {
        "fits".to_string()
    } else {
        format!(
            "outside: {}",
            r.fits_reason.as_deref().unwrap_or("not in its coverage")
        )
    };
    format!("recipe {} v{} “{}” {fits}", r.recipe_id, r.version, r.title)
}

fn preview_lines(p: &RecipePlan) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(scale) = p.scale_denominator {
        out.push(format!("scale 1:{scale}"));
    }
    for role in &p.roles {
        let state = match &role.missing {
            None if role.omitted() => "omitted".to_string(),
            None => role
                .local
                .as_ref()
                .map(|local| format!("reuse {} offline", local.layer_id))
                .unwrap_or_else(|| "ok".into()),
            Some(reason) => format!("blocked: {reason}"),
        };
        out.push(format!("role {} {} {state}", role.role, role.dataset_id));
        if p.scale_denominator.is_none() {
            continue;
        }
        let kind = if role.required {
            "required"
        } else {
            "optional"
        };
        if let Some(plan) = &role.plan {
            if plan.provider_id == "osm"
                && let Some(bytes) = plan.estimates.download_bytes.value
            {
                out.push(format!(
                    "whole regional PBF {bytes} bytes · {}",
                    plan.estimates
                        .download_bytes
                        .reason
                        .as_deref()
                        .unwrap_or("review regional coverage")
                ));
            }
            out.push(format!(
                "{kind} {} {} stages · {}",
                plan.plan_id,
                plan.stages.len(),
                plan.attribution.as_deref().unwrap_or("no credit specified")
            ));
        } else if let Some(local) = &role.local {
            out.push(format!(
                "{kind} {} · {}",
                local.plan_id,
                local.credit.as_deref().unwrap_or("no credit specified")
            ));
        }
    }
    for m in &p.missing_roles {
        out.push(format!("missing {}: {}", m.role, m.reason));
    }
    let d = &p.total_download_bytes;
    out.push(match (d.value, d.reason.as_deref()) {
        (Some(bytes), _) => format!("download {bytes}"),
        (None, reason) => format!("download unknown: {}", reason.unwrap_or("not estimated")),
    });
    if !p.fits {
        out.push("outside the recipe's coverage".into());
    }
    out.push(format!(
        "acquirable {}",
        if p.acquirable { "yes" } else { "no" }
    ));
    out
}

/// Prints `job <id>` once, then one `stage <role>/<stage>` line each time
/// the recipe job enters a stage.
struct StageLines {
    sink: Sink,
    last: Mutex<Option<String>>,
    job: Mutex<Option<String>>,
}

impl JobObserver for StageLines {
    fn job_event(&self, event: &JobEvent) {
        let job = &event.job;
        if job.operation_id.as_deref() != Some(carto_session::RECIPE_OPERATION) {
            return;
        }
        {
            let mut announced = self.job.lock().unwrap();
            match announced.as_deref() {
                Some(id) if id != job.id.as_str() => return,
                Some(_) => {}
                None => {
                    *announced = Some(job.id.to_string());
                    (self.sink)(format!("job {}", job.id));
                }
            }
        }
        if let Some(p) = &job.progress {
            let mut last = self.last.lock().unwrap();
            if last.as_deref() != Some(p.stage.as_str()) {
                *last = Some(p.stage.clone());
                (self.sink)(format!("stage {}", p.stage));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;
    use crate::catalog::CatalogAction;
    use crate::{Cli, Command};

    fn action(args: &[&str]) -> RecipeAction {
        let mut command = vec!["carto", "catalog", "recipe"];
        command.extend_from_slice(args);
        match Cli::try_parse_from(command).unwrap().command {
            Command::Catalog {
                action: CatalogAction::Recipe { action },
            } => action,
            _ => panic!("expected carto catalog recipe"),
        }
    }

    fn lines(args: &[&str]) -> Result<Vec<String>> {
        let collected = Arc::new(Mutex::new(Vec::new()));
        let into = collected.clone();
        run(
            action(args),
            |p| crate::open_cli_session_in(p, None),
            false,
            Arc::new(move |line| into.lock().unwrap().push(line)),
        )?;
        Ok(std::mem::take(&mut *collected.lock().unwrap()))
    }

    #[test]
    fn catalog_cli_recipe_presets() {
        let _offline = carto_data::http::NetworkDenied::enter();
        use carto_testkit::catalog::recipe::{EXTENT, check_presets};
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("recipes.bcarto");
        let mut s = Session::new("Recipes");
        s.set_crs("EPSG:4326").unwrap();
        let [w, so, e, n] = EXTENT;
        s.set_view_extent(Bbox::new(w, so, e, n)).unwrap();
        s.save_package(&package).unwrap();
        check_presets(|request| {
            let out = lines(&[
                "preview",
                package.to_str().unwrap(),
                request["recipe_id"].as_str().unwrap(),
                "--choices",
                &request["choices"].to_string(),
                "--json",
            ])
            .unwrap();
            serde_json::from_str(&out[0]).unwrap()
        });
    }

    #[test]
    fn regional_pbf_recipe_requires_the_unchanged_offline_preview() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("regional.bcarto");
        let mut session = Session::new("Regional");
        session.set_crs("EPSG:4326").unwrap();
        session
            .set_view_extent(Bbox::new(9.50, 47.12, 9.53, 47.15))
            .unwrap();
        session.save_package(&package).unwrap();
        let p = package.to_str().unwrap();
        // Neither a paid source nor a live feed can be substituted for a
        // bundled role by an unreviewed choice.
        for id in [carto_catalog::naip::IDS[0], carto_catalog::firms::TODAY] {
            let rejected =
                serde_json::json!({"paths":{"kind":"download","dataset_id":id}}).to_string();
            let error = lines(&["add", p, "hiking", "--choices", &rejected]).unwrap_err();
            assert!(format!("{error:#}").contains("documented alternatives"));
        }
        let choices = r#"{"paths":{"kind":"download","dataset_id":"osm.liechtenstein-trails"}}"#;
        let err = lines(&["add", p, "hiking", "--choices", choices]).unwrap_err();
        assert!(err.to_string().contains("--plan"));
        let output = lines(&["preview", p, "hiking", "--choices", choices, "--json"]).unwrap();
        let file = dir.path().join("review.json");
        let raw = r#"{"recipe_id":"hiking","https://firms.modaps.eosdis.nasa.gov/api/area/csv/never-echo":true}"#;
        std::fs::write(&file, raw).unwrap();
        let error = lines(&["add", p, "hiking", "--plan", file.to_str().unwrap()]).unwrap_err();
        let diagnostic = format!("{error:#}");
        assert!(diagnostic.contains("preview --json") && !diagnostic.contains("never-echo"));
        std::fs::write(&file, &output[0]).unwrap();
        let reopened = crate::open_cli_session_in(&package, None).unwrap();
        let mut verified = add_plan(&reopened, "hiking".into(), None, false, Some(&file)).unwrap();
        assert!(verified.acquirable);
        assert!(
            preview_lines(&verified)
                .iter()
                .any(|l| l.starts_with("whole regional PBF "))
        );
        let paths = verified
            .roles
            .iter_mut()
            .find(|r| r.role == "paths")
            .unwrap();
        paths.plan.as_mut().unwrap().estimates.download_bytes.value = Some(1);
        std::fs::write(&file, serde_json::to_vec(&verified).unwrap()).unwrap();
        let err = lines(&["add", p, "hiking", "--plan", file.to_str().unwrap()]).unwrap_err();
        assert!(err.to_string().contains("reviewed group changed"));
    }

    #[test]
    fn catalog_cli_recipe_add_runs_a_fixture_and_saves_once() {
        use carto_testkit::catalog::server::{FaultServer, Resource};
        let server = FaultServer::start();
        server.set_resource(
            carto_session::FIXTURE_ASSET_PATH,
            Resource::new(
                carto_testkit::catalog::fixtures::read("vector/places-v1.geojson"),
                "\"v1\"",
                "application/geo+json",
            ),
        );
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("m.bcarto");
        let mut s = Session::new("Catalog");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(10.0, 50.0, 10.1, 50.08))
            .unwrap();
        s.save_package(&package).unwrap();
        let before = std::fs::read(package.join("project.json")).unwrap();
        let p = package.to_str().unwrap();
        let base = server.base_url();

        // list: the bundled Tetons recipe does not fit; the fixture does.
        let out = lines(&["list", p, "--fixture-base-url", &base]).unwrap();
        assert!(
            out.iter()
                .any(|l| l.starts_with("recipe tetons v1 “Tetons basemap” outside: ")),
            "{out:?}"
        );
        assert!(
            out.contains(&"recipe fixture-basemap v1 “Fixture basemap” fits".to_string()),
            "{out:?}"
        );
        // preview: role lines, the download and acquirable.
        let out = lines(&["preview", p, "fixture-basemap", "--fixture-base-url", &base]).unwrap();
        assert_eq!(
            out,
            [
                "role places fixture.places ok",
                "role landmarks fixture.places ok",
                &format!("download {}", 2 * 1230), // FIXTURE_ASSET_BYTES each
                "acquirable yes",
            ],
            "{out:?}"
        );
        // Tetons outside its coverage: offline, blocked, nothing sent.
        let out = lines(&["preview", p, "tetons"]).unwrap();
        assert_eq!(out.last().map(String::as_str), Some("acquirable no"));
        let error = lines(&["add", p, "tetons"]).unwrap_err();
        assert!(
            format!("{error:#}").starts_with("the recipe cannot be added"),
            "{error:#}"
        );
        assert!(server.requests().is_empty(), "previews send nothing");
        assert_eq!(std::fs::read(package.join("project.json")).unwrap(), before);

        // add: the job, its role stages, each role and the group; saved.
        let out = lines(&["add", p, "fixture-basemap", "--fixture-base-url", &base]).unwrap();
        assert!(out[0].starts_with("job "), "{out:?}");
        let stages: Vec<&str> = out
            .iter()
            .filter_map(|l| l.strip_prefix("stage "))
            .collect();
        assert_eq!(
            stages,
            [
                "places/resolve_release",
                "places/download",
                "places/verify",
                "places/clip_write",
                "places/add_layer",
                "landmarks/resolve_release",
                "landmarks/download",
                "landmarks/verify",
                "landmarks/clip_write",
                "landmarks/add_layer",
                "add_group",
            ],
            "{out:?}"
        );
        let added: Vec<&String> = out.iter().filter(|l| l.starts_with("added ")).collect();
        assert_eq!(added.len(), 2, "{out:?}");
        assert!(added[0].starts_with("added places "));
        let group = out.last().unwrap();
        assert!(
            group.starts_with("group ") && group.ends_with(" “Fixture basemap”"),
            "{out:?}"
        );
        let reopened = crate::open_cli_session_in(&package, None).unwrap();
        let layers = reopened.list_layers();
        assert_eq!(layers.len(), 3);
        let group_id = group.split(' ').nth(1).unwrap();
        let top: Vec<_> = layers.iter().filter(|l| l.parent_id.is_none()).collect();
        assert_eq!(top.len(), 1);
        assert_eq!(top[0].id, group_id);
        assert_eq!(top[0].name, "Fixture basemap");
        let children: Vec<&str> = layers
            .iter()
            .filter(|l| l.parent_id.as_deref() == Some(group_id))
            .map(|l| l.name.as_str())
            .collect();
        assert_eq!(children, ["Fixture Places", "Fixture Landmarks"]);

        // A failure (the file is gone) exits 1 and saves nothing.
        server.remove(carto_session::FIXTURE_ASSET_PATH);
        let saved = std::fs::read(package.join("project.json")).unwrap();
        let error = lines(&["add", p, "fixture-basemap", "--fixture-base-url", &base]).unwrap_err();
        assert!(format!("{error:#}").contains("places: "), "{error:#}");
        assert_eq!(std::fs::read(package.join("project.json")).unwrap(), saved);
    }
}
