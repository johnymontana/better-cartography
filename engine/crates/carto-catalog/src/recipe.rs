//! Basemap recipes (#361): a named set of catalog datasets, one per map
//! role, that "Suggested for This Map" offers as one card and that
//! carto-session adds as one grouped layer in one Undo step.
//!
//! The fixed decisions, as for every plan (ADR 0014):
//!
//! - Recipes ship with the app as embedded JSON (`assets/recipes.json`), so
//!   listing and previewing one works offline and sends nothing.
//! - A recipe is only a composition of ordinary acquisition plans: each
//!   role's plan is the plan `catalog.acquisition.preview` would make for its
//!   dataset, with its own blockers (a licence to `check` blocks it; a
//!   generic acknowledgement never clears a blocker), estimates and
//!   credential reference. Every role plan carries the same frozen area
//!   (EPSG:4326 lon/lat bounds, its source CRS and extent and
//!   `frozen_at_revision`).
//! - An unknown estimate stays `{value: null, reason}`; a recipe's total is
//!   known only when every role's is.
//! - Roles are listed in drawing order, bottom first. At most one role may
//!   use an elevation dataset: terrain asset adoption is a single swap.
//! - A role that cannot be acquired for the area is listed in
//!   `missing_roles`; running the recipe then needs `keep_completed`, which
//!   is explicit on the plan and part of its id.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::CatalogError;
use crate::area::{Area, GeographicBounds};
use crate::plan::{AcquisitionPlan, Estimate};

/// The bundled recipe file, as embedded.
pub const BUNDLED_RECIPES: &str = include_str!("../assets/recipes.json");

/// The version of `assets/recipes.json`'s shape.
pub const RECIPE_BUNDLE_SCHEMA_VERSION: u32 = 1;

/// The bundled Tetons recipe.
pub const TETONS_RECIPE_ID: &str = "tetons";

/// The loopback fixture recipe ([`fixture_recipe`]); never bundled.
pub const FIXTURE_RECIPE_ID: &str = "fixture-basemap";

fn default_true() -> bool {
    true
}

/// `assets/recipes.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeBundle {
    /// [`RECIPE_BUNDLE_SCHEMA_VERSION`].
    pub schema_version: u32,
    pub recipes: Vec<BasemapRecipe>,
}

/// A basemap recipe: the datasets of each map role, for one region.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BasemapRecipe {
    /// Intended output denominator, independent of canvas zoom.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_denominator: Option<u32>,
    /// `^[a-z0-9-]+$`.
    pub id: String,
    pub version: u32,
    pub title: String,
    pub summary: String,
    /// The layer group the recipe adds.
    pub group_name: String,
    /// Where the recipe is offered: the map area must lie inside it.
    pub coverage: GeographicBounds,
    /// In drawing order, bottom first.
    pub roles: Vec<RecipeRole>,
}

/// One role of a recipe and the dataset that fills it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeRole {
    #[serde(default = "default_true")]
    pub required: bool,
    /// Explicit alternatives, never selected by a failed download.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alternatives: Vec<String>,
    /// `^[a-z_]+$`, unique in its recipe.
    pub role: String,
    pub title: String,
    pub dataset_id: String,
    /// The child layer's name.
    pub layer_name: String,
    /// Clip the working copy to the area (default `true`).
    #[serde(default = "default_true")]
    pub clip: bool,
    /// The tile zoom of a tiled dataset.
    #[serde(default)]
    pub zoom: Option<u8>,
}

/// A recipe as "Suggested for This Map" lists it, with whether the map
/// area fits its coverage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipeSummary {
    pub scale_denominator: Option<u32>,
    pub recipe_id: String,
    pub version: u32,
    pub title: String,
    pub summary: String,
    pub group_name: String,
    pub coverage: GeographicBounds,
    pub roles: Vec<RecipeRole>,
    /// The area lies inside `coverage`.
    pub fits: bool,
    /// Why it does not fit; `None` when it fits.
    pub fits_reason: Option<String>,
}

/// The user’s source override for one role. An absent choice prefers an
/// exact compatible local layer, then the preset's default edition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RecipeChoice {
    Download { dataset_id: String },
    Existing { layer_id: String },
    Omit,
}

/// A layer that can be moved into the group without acquiring another copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReusableLayer {
    pub layer_id: String,
    pub plan_id: String,
    pub credit: Option<String>,
    pub licence: Option<String>,
    pub offline: bool,
}

/// One role of a recipe plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipePlanRole {
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub choice: Option<RecipeChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<ReusableLayer>,
    pub role: String,
    pub title: String,
    pub dataset_id: String,
    /// Absent for local reuse, missing datasets and omitted roles.
    pub plan: Option<AcquisitionPlan>,
    /// Why the role cannot be acquired; `Some` puts it in `missing_roles`.
    pub missing: Option<String>,
}

impl RecipePlanRole {
    pub fn omitted(&self) -> bool {
        !self.required && self.choice == Some(RecipeChoice::Omit)
    }
    /// Old recipes with no override keep their stable plan ids.
    fn identity(&self, area: &Area) -> (String, Option<String>) {
        let id = self.plan.as_ref().map(|p| p.plan_id.clone());
        if self.choice.is_none() && self.local.is_none() {
            return (self.role.clone(), id);
        }
        let evidence =
            serde_json::to_vec(&(&self.choice, &self.local, &self.dataset_id, &id, area))
                .expect("role identity");
        (
            self.role.clone(),
            Some(format!("{:x}", Sha256::digest(evidence))),
        )
    }
}

/// A role the recipe cannot acquire for this area, and why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MissingRole {
    pub role: String,
    pub reason: String,
}

/// The plan of a recipe: one acquisition plan per role over one frozen
/// area. Making it is an inspection: nothing is sent or committed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecipePlan {
    pub scale_denominator: Option<u32>,
    /// [`recipe_plan_id`] of the recipe, `keep_completed` and the roles'
    /// plan ids; the recipe job binds to it.
    pub recipe_plan_id: String,
    pub recipe_id: String,
    pub recipe_version: u32,
    pub title: String,
    pub group_name: String,
    /// The frozen area every role plan carries.
    pub area: Area,
    /// The area lies inside the recipe's coverage.
    pub fits: bool,
    /// Publish the roles that completed when another fails or is missing
    /// (default `false`: all or nothing).
    pub keep_completed: bool,
    /// In drawing order, bottom first.
    pub roles: Vec<RecipePlanRole>,
    pub missing_roles: Vec<MissingRole>,
    /// The job's `JobProgress.stage` strings in order: each runnable role's
    /// stages as `<role>/<stage>`, then `add_group`.
    pub stages: Vec<String>,
    /// Known only when every runnable role's download estimate is.
    pub total_download_bytes: Estimate<u64>,
    /// Fits with no required gap, at least one included layer, and
    /// no missing optional source unless keeping completed layers.
    pub acquirable: bool,
    /// The bundle date of the descriptors the role plans were made from.
    pub cached_on: String,
}

/// The id of a recipe plan: the lowercase hex SHA-256 of the compact JSON
/// `{"keep_completed":…,"recipe_id":…,"roles":[[role,plan_id|null]…],
/// "version":…}`, keys in that (sorted) order.
pub fn recipe_plan_id(
    recipe_id: &str,
    version: u32,
    keep_completed: bool,
    role_plan_ids: &[(String, Option<String>)],
) -> String {
    let roles: Vec<serde_json::Value> = role_plan_ids
        .iter()
        .map(|(role, id)| serde_json::json!([role, id]))
        .collect();
    let mut canonical = serde_json::Map::new();
    canonical.insert("keep_completed".into(), keep_completed.into());
    canonical.insert("recipe_id".into(), recipe_id.into());
    canonical.insert("roles".into(), roles.into());
    canonical.insert("version".into(), version.into());
    let text = serde_json::to_string(&serde_json::Value::Object(canonical))
        .expect("canonical JSON serializes");
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl RecipePlan {
    /// The id the plan's contents give ([`recipe_plan_id`]).
    pub fn expected_id(&self) -> String {
        let roles: Vec<(String, Option<String>)> =
            self.roles.iter().map(|r| r.identity(&self.area)).collect();
        recipe_plan_id(
            &self.recipe_id,
            self.recipe_version,
            self.keep_completed,
            &roles,
        )
    }
}

impl BasemapRecipe {
    /// The summary of the recipe for an area: `fits` when `bounds` lies
    /// inside its coverage; `unsupported` is why the area could not be
    /// frozen as one lon/lat rectangle.
    pub fn summary(&self, bounds: &GeographicBounds, unsupported: Option<&str>) -> RecipeSummary {
        let fits_reason = self.fits_reason(bounds, unsupported);
        RecipeSummary {
            scale_denominator: self.scale_denominator,
            recipe_id: self.id.clone(),
            version: self.version,
            title: self.title.clone(),
            summary: self.summary.clone(),
            group_name: self.group_name.clone(),
            coverage: self.coverage,
            roles: self.roles.clone(),
            fits: fits_reason.is_none(),
            fits_reason,
        }
    }

    /// Why an area does not fit the recipe; `None` when it does.
    pub fn fits_reason(
        &self,
        bounds: &GeographicBounds,
        unsupported: Option<&str>,
    ) -> Option<String> {
        if let Some(reason) = unsupported {
            return Some(format!("area unsupported: {reason}"));
        }
        if self.coverage.contains(bounds) {
            return None;
        }
        Some(format!(
            "the area ({}) is outside the recipe's coverage ({})",
            bounds_text(bounds),
            bounds_text(&self.coverage)
        ))
    }

    /// The recipe's own checks, and at most one role (`is_elevation`)
    /// using an elevation dataset. A dataset the catalog does not know is
    /// allowed: that role is missing in a plan.
    pub(crate) fn validate(&self, is_elevation: impl Fn(&str) -> bool) -> Result<(), CatalogError> {
        let invalid = |m: String| Err(CatalogError::InvalidRequest(m));
        let id_ok = !self.id.is_empty()
            && self
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !id_ok {
            return invalid(format!("recipe id {:?} is not [a-z0-9-]+", self.id));
        }
        if self.group_name.trim().is_empty() || self.title.trim().is_empty() {
            return invalid(format!("recipe {} needs a title and a group name", self.id));
        }
        if !self.coverage.is_valid() {
            return invalid(format!("recipe {} has an invalid coverage", self.id));
        }
        if self.roles.is_empty() {
            return invalid(format!("recipe {} has no role", self.id));
        }
        let mut seen = std::collections::BTreeSet::new();
        let mut elevation = 0;
        for role in &self.roles {
            let role_ok = !role.role.is_empty()
                && role
                    .role
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c == '_');
            if !role_ok {
                return invalid(format!(
                    "recipe {}: role {:?} is not [a-z_]+",
                    self.id, role.role
                ));
            }
            if !seen.insert(role.role.as_str()) {
                return invalid(format!("recipe {}: role {} repeated", self.id, role.role));
            }
            if !crate::is_dataset_id(&role.dataset_id) {
                return invalid(format!(
                    "recipe {}: {:?} is not a dataset id",
                    self.id, role.dataset_id
                ));
            }
            let mut options = std::collections::BTreeSet::from([&role.dataset_id]);
            if role
                .alternatives
                .iter()
                .any(|id| !crate::is_dataset_id(id) || !options.insert(id))
            {
                return invalid(format!(
                    "recipe {}: invalid or repeated alternative",
                    self.id
                ));
            }
            if role.layer_name.trim().is_empty() {
                return invalid(format!(
                    "recipe {}: role {} has no layer name",
                    self.id, role.role
                ));
            }
            if options.iter().any(|id| is_elevation(id)) {
                elevation += 1;
            }
        }
        if elevation > 1 {
            return invalid(format!(
                "recipe {}: at most one role may use an elevation dataset",
                self.id
            ));
        }
        Ok(())
    }
}

fn bounds_text(b: &GeographicBounds) -> String {
    format!("{}, {}, {}, {}", b.west, b.south, b.east, b.north)
}

/// The bundled recipes, parsed (a malformed file is a build defect its
/// tests catch).
pub(crate) fn bundled_recipes() -> Vec<BasemapRecipe> {
    static BUNDLED: std::sync::OnceLock<Vec<BasemapRecipe>> = std::sync::OnceLock::new();
    BUNDLED
        .get_or_init(|| {
            let bundle: RecipeBundle = serde_json::from_str(BUNDLED_RECIPES)
                .unwrap_or_else(|e| panic!("assets/recipes.json: {e}"));
            assert_eq!(
                bundle.schema_version, RECIPE_BUNDLE_SCHEMA_VERSION,
                "assets/recipes.json version"
            );
            bundle.recipes
        })
        .clone()
}

/// A recipe over the loopback fixture pack (`fixture.places` twice: the
/// second role chains onto the first's working copy): how the CLI, the
/// FFI's tests and the app's debug QA root run a grouped add without a
/// real provider. Its coverage is the fixture's.
pub fn fixture_recipe() -> BasemapRecipe {
    let role = |role: &str, title: &str, layer_name: &str| RecipeRole {
        required: true,
        alternatives: vec![],
        role: role.into(),
        title: title.into(),
        dataset_id: crate::FIXTURE_DATASET_ID.into(),
        layer_name: layer_name.into(),
        clip: true,
        zoom: None,
    };
    BasemapRecipe {
        scale_denominator: None,
        id: FIXTURE_RECIPE_ID.into(),
        version: 1,
        title: "Fixture basemap".into(),
        summary: "Two layers of the catalog fixture pack (#335), served from a local test \
                  server; for testing grouped adds only."
            .into(),
        group_name: "Fixture basemap".into(),
        coverage: GeographicBounds {
            west: 10.0,
            south: 50.0,
            east: 10.2,
            north: 50.1,
        },
        roles: vec![
            role("places", "Places", "Fixture Places"),
            role("landmarks", "Landmarks", "Fixture Landmarks"),
        ],
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::{Catalog, FIXTURE_DATASET_ID, FixtureProvider};

    /// The bundled recipes parse, name bundled datasets in drawing order
    /// with unique roles, and are present in every catalog, whatever its
    /// constructor; the Tetons recipe is the issue's.
    #[test]
    fn bundled_recipes_name_bundled_datasets() {
        let bundle: RecipeBundle = serde_json::from_str(BUNDLED_RECIPES).unwrap();
        assert_eq!(bundle.schema_version, RECIPE_BUNDLE_SCHEMA_VERSION);
        let catalog = Catalog::bundled();
        assert_eq!(catalog.recipes(), bundle.recipes.as_slice());
        for recipe in catalog.recipes() {
            let mut roles = BTreeSet::new();
            let mut elevation = 0;
            for role in &recipe.roles {
                assert!(roles.insert(role.role.clone()), "{}", role.role);
                let d = catalog
                    .describe(&role.dataset_id)
                    .unwrap_or_else(|| panic!("{} names {}", recipe.id, role.dataset_id));
                for id in &role.alternatives {
                    let alt = catalog
                        .describe(id)
                        .unwrap_or_else(|| panic!("{} names {}", recipe.id, id));
                    assert_eq!(alt.elevation.is_some(), d.elevation.is_some());
                }
                elevation += usize::from(d.elevation.is_some());
            }
            assert!(elevation <= 1, "{}", recipe.id);
        }
        let tetons = catalog.recipe(TETONS_RECIPE_ID).unwrap();
        assert_eq!(tetons.version, 1);
        assert_eq!(tetons.group_name, "Tetons basemap");
        assert_eq!(
            tetons.coverage,
            GeographicBounds {
                west: -111.2,
                south: 43.4,
                east: -110.2,
                north: 44.2
            }
        );
        let roles: Vec<(&str, &str, &str)> = tetons
            .roles
            .iter()
            .map(|r| {
                (
                    r.role.as_str(),
                    r.dataset_id.as_str(),
                    r.layer_name.as_str(),
                )
            })
            .collect();
        assert_eq!(
            roles,
            [
                ("relief", "copernicus.glo-30", "Relief"),
                (
                    "countries",
                    "natural-earth.ne_10m_admin_0_countries",
                    "Countries"
                ),
                (
                    "transportation",
                    "overture.transportation",
                    "Roads and Paths"
                ),
                ("buildings", "overture.buildings", "Buildings"),
                ("places", "overture.places", "Places"),
            ]
        );
        assert!(tetons.roles.iter().all(|r| r.clip && r.zoom.is_none()));
        // The fixture recipe is not bundled; every constructor keeps the
        // bundled recipes and with_recipes adds (or replaces) one.
        assert!(catalog.recipe(FIXTURE_RECIPE_ID).is_none());
        let fixture = Catalog::from_providers(
            vec![Box::new(FixtureProvider::pack("http://127.0.0.1:9"))],
            "2026-10-21",
        )
        .unwrap()
        .with_recipes(vec![fixture_recipe()]);
        assert!(fixture.recipe(TETONS_RECIPE_ID).is_some());
        let added = fixture.recipe(FIXTURE_RECIPE_ID).unwrap();
        assert_eq!(added.roles.len(), 2);
        assert!(
            added
                .roles
                .iter()
                .all(|r| r.dataset_id == FIXTURE_DATASET_ID)
        );
        let fixture = fixture.with_recipes(vec![fixture_recipe()]);
        assert_eq!(fixture.recipes().len(), catalog.recipes().len() + 1);
        // Two elevation roles are refused: terrain adoption is one swap.
        let mut two = tetons.clone();
        two.id = "two-dems".into();
        two.roles.push(RecipeRole {
            required: true,
            alternatives: vec![],
            role: "relief_again".into(),
            ..tetons.roles[0].clone()
        });
        assert!(
            two.validate(|id| catalog.describe(id).is_some_and(|d| d.elevation.is_some()))
                .is_err()
        );
        let mut repeated = tetons.clone();
        repeated.roles[1].role = "relief".into();
        assert!(
            repeated
                .validate(|id| catalog.describe(id).is_some_and(|d| d.elevation.is_some()))
                .is_err()
        );
        let mut bad_role = tetons.clone();
        bad_role.roles[0].role = "Relief".into();
        assert!(
            bad_role
                .validate(|id| catalog.describe(id).is_some_and(|d| d.elevation.is_some()))
                .is_err()
        );
        // Coverage: inside fits; outside says why.
        let inside = GeographicBounds {
            west: -110.9,
            south: 43.6,
            east: -110.6,
            north: 43.9,
        };
        assert!(tetons.summary(&inside, None).fits);
        let alps = GeographicBounds {
            west: 7.5,
            south: 46.1,
            east: 7.6,
            north: 46.2,
        };
        let outside = tetons.summary(&alps, None);
        assert!(!outside.fits);
        assert!(
            outside
                .fits_reason
                .as_deref()
                .unwrap()
                .contains("outside the recipe's coverage"),
            "{outside:?}"
        );
        let unsupported = tetons.summary(&inside, Some("crosses the antimeridian"));
        assert!(!unsupported.fits);
    }

    /// A recipe plan's id covers the recipe, its version, keep_completed
    /// and every role's plan id (or none), in order, and is stable.
    #[test]
    fn recipe_plan_id_is_stable_and_covers_keep_completed() {
        let roles = vec![
            ("relief".to_string(), Some("a".to_string())),
            ("places".to_string(), None),
        ];
        let id = recipe_plan_id("tetons", 1, false, &roles);
        assert_eq!(id.len(), 64);
        assert!(
            id.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        assert_eq!(id, recipe_plan_id("tetons", 1, false, &roles));
        // The canonical JSON, keys sorted.
        let text = r#"{"keep_completed":false,"recipe_id":"tetons","roles":[["relief","a"],["places",null]],"version":1}"#;
        let digest: String = Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(id, digest);
        assert_ne!(id, recipe_plan_id("tetons", 1, true, &roles));
        assert_ne!(id, recipe_plan_id("tetons", 2, false, &roles));
        assert_ne!(id, recipe_plan_id("other", 1, false, &roles));
        let mut swapped = roles.clone();
        swapped.reverse();
        assert_ne!(id, recipe_plan_id("tetons", 1, false, &swapped));
        let mut planned = roles.clone();
        planned[1].1 = Some("b".into());
        assert_ne!(id, recipe_plan_id("tetons", 1, false, &planned));
    }
}
