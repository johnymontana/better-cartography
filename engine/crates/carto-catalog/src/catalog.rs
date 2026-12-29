//! The catalog: every provider's descriptors, searched and planned offline.
//!
//! [`Catalog::bundled`] parses `assets/descriptors.json`, embedded in the
//! binary, once per process. The file carries the date its descriptors were
//! cached (`cached_on`); it ships with the app and is refreshed on release.
//! Search, describe and plan read only it (CAT-01): opening the catalog
//! sends no request.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::area::Area;
use crate::descriptor::{CredentialNeed, DatasetDescriptor, Geometry, LicenceStatus};
use crate::plan::{AcquisitionPlan, AreaRule, Estimate, Estimates, PlanRequest};
use crate::provider::{BundledProvider, Provider};
use crate::{BUNDLE_SCHEMA_VERSION, CatalogError};

/// The bundled descriptor file, as embedded.
pub const BUNDLED_DESCRIPTORS: &str = include_str!("../assets/descriptors.json");

/// The default and largest page of a search.
pub const DEFAULT_SEARCH_LIMIT: u32 = 20;
pub const MAX_SEARCH_LIMIT: u32 = 50;

/// `assets/descriptors.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DescriptorBundle {
    /// [`BUNDLE_SCHEMA_VERSION`]; a bundle of another version is refused.
    pub schema_version: u32,
    /// When the descriptors were cached, `YYYY-MM-DD`.
    pub cached_on: String,
    pub descriptors: Vec<DatasetDescriptor>,
}

fn default_limit() -> u32 {
    DEFAULT_SEARCH_LIMIT
}

/// A search of the catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchRequest {
    /// Words; empty lists every descriptor.
    #[serde(default)]
    pub text: String,
    /// The area estimates are for; none gives unknown estimates.
    #[serde(default)]
    pub area: Option<crate::area::AreaKind>,
    /// 1 to 50, default 20.
    #[serde(default = "default_limit")]
    #[schemars(range(min = 1, max = 50))]
    pub limit: u32,
    #[serde(default)]
    pub offset: u32,
}

/// Why a hit matched: which field held which search word.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MatchReason {
    /// `title`, `product`, `provider_name`, `keywords`, `columns` or
    /// `geometry`.
    pub field: String,
    pub term: String,
}

/// One result of a search: what a result card shows (board 04).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchHit {
    pub dataset_id: String,
    pub title: String,
    pub provider_name: String,
    pub geometry: Geometry,
    pub licence_status: LicenceStatus,
    pub licence_name: Option<String>,
    pub credential: CredentialNeed,
    pub release_id: String,
    pub estimates: Estimates,
    pub matched: Vec<MatchReason>,
    /// How many fields matched; hits are sorted by it, then by id.
    pub score: u32,
    /// Why this build cannot add the dataset (the descriptor's
    /// `unavailable`, #835); omitted when it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
}

/// One page of search results.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchPage {
    pub text: String,
    pub cached_on: String,
    /// Hits on every page.
    pub total: u32,
    pub offset: u32,
    pub hits: Vec<SearchHit>,
}

/// The providers and their descriptors.
pub struct Catalog {
    providers: Vec<Box<dyn Provider>>,
    cached_on: String,
    /// The basemap recipes (#361): the bundled ones, plus any
    /// [`with_recipes`](Self::with_recipes) added.
    recipes: Vec<crate::recipe::BasemapRecipe>,
}

impl std::fmt::Debug for Catalog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Catalog")
            .field(
                "providers",
                &self.providers.iter().map(|p| p.id()).collect::<Vec<_>>(),
            )
            .field("cached_on", &self.cached_on)
            .field(
                "recipes",
                &self
                    .recipes
                    .iter()
                    .map(|r| r.id.as_str())
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

/// The lowercase alphanumeric words of `text` (`_`, `-` and `.` split).
pub(crate) fn tokens(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_lowercase)
        .collect()
}

impl Catalog {
    /// The catalog of the bundled descriptor file, parsed once per process.
    /// The file is part of the build, so a malformed one is a build defect
    /// that its tests catch; it panics rather than ship an empty catalog.
    pub fn bundled() -> &'static Catalog {
        static BUNDLED: OnceLock<Catalog> = OnceLock::new();
        BUNDLED.get_or_init(|| {
            Catalog::from_json(BUNDLED_DESCRIPTORS)
                .unwrap_or_else(|e| panic!("assets/descriptors.json: {e}"))
        })
    }

    /// A catalog of a descriptor bundle: unknown versions, duplicate or
    /// malformed ids and unknown providers are refused.
    pub fn from_json(text: &str) -> Result<Catalog, CatalogError> {
        let bundle: DescriptorBundle = serde_json::from_str(text)
            .map_err(|e| CatalogError::InvalidRequest(format!("descriptor bundle: {e}")))?;
        Catalog::from_bundle(bundle)
    }

    pub fn from_bundle(bundle: DescriptorBundle) -> Result<Catalog, CatalogError> {
        if bundle.schema_version != BUNDLE_SCHEMA_VERSION {
            return Err(CatalogError::InvalidRequest(format!(
                "descriptor bundle version {} is not {BUNDLE_SCHEMA_VERSION}",
                bundle.schema_version
            )));
        }
        let mut by_provider: BTreeMap<String, Vec<DatasetDescriptor>> = BTreeMap::new();
        let mut seen = std::collections::BTreeSet::new();
        for d in bundle.descriptors {
            if !crate::is_dataset_id(&d.id) || d.id != format!("{}.{}", d.provider_id, d.product) {
                return Err(CatalogError::InvalidRequest(format!(
                    "descriptor id {:?} is not <provider_id>.<product>",
                    d.id
                )));
            }
            if !seen.insert(d.id.clone()) {
                return Err(CatalogError::InvalidRequest(format!(
                    "descriptor id {:?} repeated",
                    d.id
                )));
            }
            // The summary is derived, whatever the file says.
            let mut d = d;
            crate::overture::attach_bundled_parts(&mut d);
            d.parts = crate::descriptor::PartIndexSummary::of(&d.part_index);
            by_provider
                .entry(d.provider_id.clone())
                .or_default()
                .push(d);
        }
        let mut providers: Vec<Box<dyn Provider>> = Vec::new();
        for (id, descriptors) in by_provider {
            if id == crate::usgs::USGS_PROVIDER_ID {
                // USGS 3DEP (#354): plans from a search's selection.
                providers.push(Box::new(crate::usgs::UsgsProvider::new(descriptors)));
                continue;
            }
            if id == crate::stac::STAC_PROVIDER_ID {
                // The bundled Earth Search collections (#835), each made
                // from its imagery recipe (`stac::check_bundled_stac`).
                // Describing a STAC service later replaces this provider
                // in the session's catalog (`with_service_providers`)
                // with these descriptors kept.
                for d in &descriptors {
                    crate::stac::check_bundled_stac(d).map_err(|e| {
                        CatalogError::InvalidRequest(format!("descriptor {}: {e}", d.id))
                    })?;
                }
                providers.push(Box::new(crate::service::ServiceProvider::new(
                    crate::service::ServiceKind::Stac,
                    descriptors,
                )));
                continue;
            }
            let provider = BundledProvider::new(id.clone(), descriptors).ok_or_else(|| {
                CatalogError::InvalidRequest(format!("no provider {id:?} in this build"))
            })?;
            providers.push(Box::new(provider));
        }
        Catalog::from_providers(providers, bundle.cached_on)
    }

    /// A catalog of providers implemented elsewhere: how a provider issue
    /// (#339, #340, #352, #353) plugs its own [`Provider`] in without
    /// editing [`BundledProvider`]. Each provider's descriptors must carry
    /// its id as `provider_id` and ids of the form `<provider_id>.<product>`;
    /// provider and descriptor ids must be unique. Providers are kept in id
    /// order.
    pub fn from_providers(
        mut providers: Vec<Box<dyn Provider>>,
        cached_on: impl Into<String>,
    ) -> Result<Catalog, CatalogError> {
        providers.sort_by(|a, b| a.id().cmp(b.id()));
        let mut seen = std::collections::BTreeSet::new();
        for (i, p) in providers.iter().enumerate() {
            if i > 0 && providers[i - 1].id() == p.id() {
                return Err(CatalogError::InvalidRequest(format!(
                    "provider {:?} repeated",
                    p.id()
                )));
            }
            for d in p.descriptors() {
                if d.provider_id != p.id()
                    || !crate::is_dataset_id(&d.id)
                    || d.id != format!("{}.{}", d.provider_id, d.product)
                {
                    return Err(CatalogError::InvalidRequest(format!(
                        "descriptor id {:?} is not <{}>.<product>",
                        d.id,
                        p.id()
                    )));
                }
                if !seen.insert(d.id.clone()) {
                    return Err(CatalogError::InvalidRequest(format!(
                        "descriptor id {:?} repeated",
                        d.id
                    )));
                }
            }
        }
        let catalog = Catalog {
            providers,
            cached_on: cached_on.into(),
            recipes: crate::recipe::bundled_recipes(),
        };
        catalog.validate_recipes()?;
        Ok(catalog)
    }

    /// Every recipe valid, ids unique, at most one elevation role each.
    fn validate_recipes(&self) -> Result<(), CatalogError> {
        let mut seen = std::collections::BTreeSet::new();
        for recipe in &self.recipes {
            if !seen.insert(recipe.id.as_str()) {
                return Err(CatalogError::InvalidRequest(format!(
                    "recipe id {:?} repeated",
                    recipe.id
                )));
            }
            recipe.validate(|id| self.describe(id).is_some_and(|d| d.elevation.is_some()))?;
        }
        Ok(())
    }

    /// The basemap recipes (#361), bundled first.
    pub fn recipes(&self) -> &[crate::recipe::BasemapRecipe] {
        &self.recipes
    }

    /// The recipe `id`.
    pub fn recipe(&self, id: &str) -> Option<&crate::recipe::BasemapRecipe> {
        self.recipes.iter().find(|r| r.id == id)
    }

    /// The catalog with `extra` recipes added (one of the same id replaces
    /// the earlier): tests and the loopback fixture recipe only.
    ///
    /// # Panics
    ///
    /// When a recipe is invalid (a malformed id or role, a repeated role,
    /// more than one elevation role): its callers build it in code.
    pub fn with_recipes(mut self, extra: Vec<crate::recipe::BasemapRecipe>) -> Catalog {
        for recipe in extra {
            self.recipes.retain(|r| r.id != recipe.id);
            self.recipes.push(recipe);
        }
        if let Err(e) = self.validate_recipes() {
            panic!("with_recipes: {e}");
        }
        self
    }

    /// The providers, to build another catalog from them with
    /// [`from_providers`](Self::from_providers) (the bundled ones plus a
    /// test provider, say).
    pub fn into_providers(self) -> Vec<Box<dyn Provider>> {
        self.providers
    }

    /// The providers, in id order (#349 builds a catalog that forwards
    /// to them).
    pub fn providers(&self) -> impl Iterator<Item = &dyn Provider> {
        self.providers.iter().map(|p| p.as_ref())
    }

    /// When the bundled descriptors were cached.
    pub fn cached_on(&self) -> &str {
        &self.cached_on
    }

    /// Every descriptor, sorted by provider id, then id.
    pub fn descriptors(&self) -> impl Iterator<Item = &DatasetDescriptor> {
        self.providers.iter().flat_map(|p| p.descriptors().iter())
    }

    fn find(&self, id: &str) -> Option<(&dyn Provider, &DatasetDescriptor)> {
        self.providers.iter().find_map(|p| {
            p.descriptors()
                .iter()
                .find(|d| d.id == id)
                .map(|d| (p.as_ref(), d))
        })
    }

    /// The provider of `id`.
    pub fn provider(&self, id: &str) -> Option<&dyn Provider> {
        self.providers
            .iter()
            .find(|p| p.id() == id)
            .map(|p| p.as_ref())
    }

    pub fn describe(&self, id: &str) -> Option<&DatasetDescriptor> {
        self.find(id).map(|(_, d)| d)
    }

    /// The fields search reads, with their words.
    fn fields(d: &DatasetDescriptor) -> [(&'static str, Vec<String>); 6] {
        [
            ("title", tokens(&d.title)),
            ("product", tokens(&d.product)),
            ("provider_name", tokens(&d.provider_name)),
            (
                "keywords",
                d.keywords.iter().flat_map(|k| tokens(k)).collect(),
            ),
            (
                "columns",
                d.columns.iter().flat_map(|c| tokens(&c.name)).collect(),
            ),
            ("geometry", tokens(d.geometry.word())),
        ]
    }

    /// Case-insensitive search over title, product, provider name, keywords,
    /// column names and the geometry word. A hit is a descriptor in which
    /// some field holds some search word, or a singular/plural of it
    /// (`building` finds `buildings`); its score is the number of fields
    /// that matched; ties prefer a title named in full and then sort by id. Empty text lists everything with score
    /// 0. Estimates are for `area` when given (the caller froze it from
    /// `request.area`), else unknown with reason "no area".
    pub fn search(&self, request: &SearchRequest, area: Option<&Area>) -> SearchPage {
        // Each word once, in the order given, so a repeated word is one reason.
        let mut words = tokens(&request.text);
        let mut seen = std::collections::BTreeSet::new();
        words.retain(|w| seen.insert(w.clone()));
        let mut hits: Vec<SearchHit> = Vec::new();
        for provider in &self.providers {
            for d in provider.descriptors() {
                let mut matched = Vec::new();
                for (field, field_words) in Self::fields(d) {
                    let terms = words
                        .iter()
                        .filter(|w| field_words.iter().any(|f| word_matches(w, f)));
                    matched.extend(terms.map(|term| MatchReason {
                        field: field.into(),
                        term: term.clone(),
                    }));
                }
                if !words.is_empty() && matched.is_empty() {
                    continue;
                }
                let mut fields: Vec<&str> = matched.iter().map(|m| m.field.as_str()).collect();
                fields.dedup();
                hits.push(SearchHit {
                    dataset_id: d.id.clone(),
                    title: d.title.clone(),
                    provider_name: d.provider_name.clone(),
                    geometry: d.geometry,
                    licence_status: d.licence.status,
                    licence_name: d.licence.name.clone(),
                    credential: d.credential.clone(),
                    release_id: d.release.id.clone(),
                    estimates: {
                        let mut estimates = provider.estimate(d, area);
                        if let Some(area) = area {
                            qualify_for_shape(&mut estimates, area);
                        }
                        estimates
                    },
                    score: fields.len() as u32,
                    matched,
                    unavailable: d.unavailable.clone(),
                });
            }
        }
        // A generic "buildings" match can tie the more specialized
        // "Building parts" on product, title and a foreign-key column.
        let named = |hit: &SearchHit| words.iter().any(|w| hit.title.eq_ignore_ascii_case(w));
        hits.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| named(b).cmp(&named(a)))
                .then_with(|| a.dataset_id.cmp(&b.dataset_id))
        });
        let total = hits.len() as u32;
        let limit = request.limit.clamp(1, MAX_SEARCH_LIMIT) as usize;
        let hits = hits
            .into_iter()
            .skip(request.offset as usize)
            .take(limit)
            .collect();
        SearchPage {
            text: request.text.clone(),
            cached_on: self.cached_on.clone(),
            total,
            offset: request.offset,
            hits,
        }
    }

    /// The plan for `request` with `area` frozen by the caller. An unknown
    /// dataset or a non-canonical area is refused; licence, credential and
    /// coverage problems are blockers on the plan, not errors.
    pub fn plan(&self, request: &PlanRequest, area: Area) -> Result<AcquisitionPlan, CatalogError> {
        let (provider, descriptor) = self
            .find(&request.dataset_id)
            .ok_or_else(|| CatalogError::UnknownDataset(request.dataset_id.clone()))?;
        if !area.is_canonical() {
            return Err(CatalogError::InvalidRequest(
                "the area is not a valid EPSG:4326 lon_lat rectangle".into(),
            ));
        }
        if let Some(name) = &request.layer_name
            && name.trim().is_empty()
        {
            return Err(CatalogError::InvalidRequest(
                "the layer name is empty".into(),
            ));
        }
        if request.clip
            && request.area_rule == AreaRule::Clip
            && matches!(descriptor.geometry, Geometry::Raster { .. })
        {
            return Err(CatalogError::InvalidRequest(
                "cutting to the area applies to vector datasets; a raster is cropped to the \
                 area's envelope"
                    .into(),
            ));
        }
        if let Some(zoom) = request.zoom {
            let Some(xyz) = &descriptor.xyz else {
                return Err(CatalogError::InvalidRequest(
                    "zoom applies only to tiled datasets".into(),
                ));
            };
            if !(xyz.min_zoom..=xyz.max_zoom).contains(&zoom) {
                return Err(CatalogError::InvalidRequest(format!(
                    "zoom {zoom} is outside {}–{} for {}",
                    xyz.min_zoom, xyz.max_zoom, descriptor.id
                )));
            }
        }
        let stac = descriptor
            .service
            .as_ref()
            .is_some_and(|e| e.stac.is_some());
        let options = match &request.service_options {
            Some(options) if options.imagery.is_some() && !stac => {
                return Err(CatalogError::InvalidRequest(format!(
                    "service_options.imagery applies only to STAC imagery datasets, not {}",
                    descriptor.id
                )));
            }
            Some(options) => {
                let imagery = options
                    .imagery
                    .as_ref()
                    .map(crate::stac::normalize_imagery)
                    .transpose()
                    .map_err(|e| {
                        CatalogError::InvalidRequest(format!("service_options.imagery.{e}"))
                    })?;
                let overture = options
                    .overture
                    .as_ref()
                    .map(|o| o.normalized(descriptor))
                    .transpose()?;
                Some(crate::stac::ServiceOptions { imagery, overture }).filter(|o| !o.is_empty())
            }
            // A STAC plan always records its (default) imagery request.
            None if stac => Some(crate::stac::ServiceOptions {
                overture: None,
                imagery: Some(
                    crate::stac::normalize_imagery(&crate::stac::ImageryRequest::default())
                        .map_err(CatalogError::InvalidRequest)?,
                ),
            }),
            None => None,
        };
        let plan = if options != request.service_options {
            let mut normalized = request.clone();
            normalized.service_options = options;
            provider.plan(descriptor, area, &normalized, &self.cached_on)
        } else {
            provider.plan(descriptor, area, request, &self.cached_on)
        };
        let mut plan = with_area_estimate(plan);
        if descriptor.id == "overture.buildings" {
            crate::overture::guide_plan(descriptor, &mut plan);
        }
        Ok(plan)
    }
}

/// `plan` with the requested area's size (#778). For a corridor or polygon,
/// whose bounds are only its envelope, a known feature count becomes an
/// upper bound and a tile count says it covers the envelope: neither is
/// computed from the shape.
fn with_area_estimate(mut plan: AcquisitionPlan) -> AcquisitionPlan {
    plan.estimates.area_km2 = Some(Estimate::known(plan.area.size_km2()));
    qualify_for_shape(&mut plan.estimates, &plan.area);
    plan
}

/// For a corridor or polygon `area` (one with a footprint) a provider's
/// estimates were made over its envelope: a known feature count becomes an
/// upper bound and a tile count says it covers the envelope. The plan and
/// search hits both apply it, so neither claims an exact count for a shape.
fn qualify_for_shape(e: &mut Estimates, area: &Area) {
    if area.footprint.is_none() {
        return;
    }
    let envelope = "counted over the area's envelope, not its shape";
    if let Some(n) = e.features.value {
        e.features = Estimate::known_with(
            n,
            format!("at most: {envelope}; the job counts the features in the shape"),
        );
    }
    if let Some(tiles) = e.tiles.as_mut()
        && tiles.value.is_some()
    {
        tiles.reason = Some(match tiles.reason.take() {
            Some(reason) => format!("{reason}; {envelope}"),
            None => envelope.to_string(),
        });
    }
}

/// `word` equals `field`, or one is the other plus a plural `s`/`es`.
fn word_matches(word: &str, field: &str) -> bool {
    if word == field {
        return true;
    }
    let plural = |singular: &str, plural: &str| {
        plural
            .strip_prefix(singular)
            .is_some_and(|rest| rest == "s" || rest == "es")
    };
    word.len() > 2 && (plural(word, field) || plural(field, word))
}
