//! The assistant's catalog plan proposal (#362, CAT-07):
//! `Session::catalog_propose`, the one composition behind
//! `catalog.proposal.plan`, `Engine.catalog_propose` and
//! `carto catalog propose`.
//!
//! A proposal searches the bundled descriptors with the request's content
//! words ([`carto_catalog::proposal_words`]), chooses the datasets that
//! between them cover the most words, and plans each with
//! [`Session::catalog_plan`] for one area frozen at this revision. It runs
//! under a [`NetworkDenied`](carto_data::http::NetworkDenied) scope: it
//! reads the bundled descriptors and the document only, starts no job and
//! commits nothing. Add stays `catalog.acquisition.run`, a network job the
//! user starts from the catalog.
//!
//! Each candidate keeps the exact `PlanRequest` it was planned with, so the
//! catalog (`Engine.catalog_plan`), `carto catalog plan` and
//! `catalog.acquisition.preview` planning the same dataset for the same area
//! at the same revision return the same plan, plan id included.

use std::collections::BTreeSet;

use carto_catalog::{
    AreaRule, CatalogProposal, CredentialRef, PROPOSAL_MAX_CANDIDATES, PROPOSAL_MAX_TEXT,
    ProposalCandidate, ProposalRequest, choose_candidates, proposal_id, proposal_words,
    uncovered_words, unmatched_words, unsearched_words,
};

use crate::catalog::{Frozen, invalid};
use crate::{PlanRequest, Session, SessionError};

/// Preserve an explicit provider, level or detail. Named restricted assets
/// stay visible with their reason. The ordinary commercial request lists
/// only eligible alternatives. A place name never changes the user's area.
fn boundary_choices(
    goal: &str,
    original: &str,
    infer: bool,
) -> Result<Option<Vec<String>>, SessionError> {
    use carto_catalog::boundary::{FULL, GADM, SIMPLIFIED};
    let lower = goal.replace("u.s.", "us");
    let words: Vec<_> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let has = |word: &str| words.contains(&word);
    let gadm = has("gadm");
    let us = has("us") || has("usa") || lower.contains("united states");
    let state = has("state") || has("states") || has("adm1");
    let boundaries = has("boundary") || has("boundaries") || has("borders");
    if !(gadm || has("gbopen") || has("geoboundaries") || (infer && us && state && boundaries)) {
        return Ok(None);
    }
    // The proposal echoes the original prompt, including quoted text.
    if original.contains("://")
        || original.contains(['@', '='])
        || original
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| matches!(word, "password" | "token" | "bearer" | "secret" | "apikey"))
    {
        return Err(invalid(
            "/text",
            "range",
            "Use only a source, region and use case. Remove account details, links and credentials.",
        ));
    }
    if !us && (has("adm1") || has("for") && !has("commercial") || has("in") || has("of"))
        || words.iter().any(|word| {
            word.strip_prefix("adm")
                .is_some_and(|n| n.parse::<u16>().is_ok() && n != "1")
        })
        || words
            .windows(2)
            .any(|pair| pair[0] == "adm" && pair[1] != "1")
        || has("counties")
        || has("county")
        || has("districts")
        || lower.contains("natural earth")
        || has("iso")
        || has("viewpoint") && !has("census") && !gadm
    {
        return Err(invalid(
            "/text",
            "conflict",
            "Compare United States ADM1 boundaries as published. No other level or viewpoint is available here.",
        ));
    }
    let mut choices = Vec::new();
    if gadm {
        choices.push(GADM.into());
    }
    if (!has("simplified") && !gadm) || has("full") {
        choices.push(FULL.into());
    }
    if !has("full") || has("simplified") {
        choices.push(SIMPLIFIED.into());
    }
    Ok(Some(choices))
}

/// Inspect only the identity fields, without cloning any asset lists or
/// passing layer names, signed URLs or paths to the Assistant.
fn has_retired_source(layers: &[carto_core::Layer], dataset: &str) -> bool {
    layers.iter().any(|layer| {
        matches!(&layer.source,
            Some(carto_core::LayerSource::Catalog { snapshot })
            if snapshot["provider_id"] == carto_catalog::OVERTURE_PROVIDER_ID
                && snapshot["dataset_id"] == dataset
                && snapshot["release"]["id"] == carto_catalog::RETIRED_OVERTURE_RELEASE)
            || layer
                .children()
                .is_some_and(|children| has_retired_source(children, dataset))
    })
}

/// The search index keeps only eight content words and drops all-numeric
/// tokens. Match any explicit Census constraints against the complete human
/// request before allowing either a proposed id or an automatic choice.
struct CensusIntent {
    level: &'static str,
    years: BTreeSet<u16>,
    product: Option<&'static str>,
    generalized: bool,
}

impl CensusIntent {
    fn parse(text: &str) -> Result<Option<Self>, SessionError> {
        let normalized = text.to_ascii_lowercase().replace("united states", "us");
        let terms: BTreeSet<_> = normalized
            .split(|c: char| !c.is_ascii_alphanumeric())
            .collect();
        let county = terms.contains("county") || terms.contains("counties");
        let state = terms.contains("state") || terms.contains("states");
        if !(county || state)
            || !["population", "census", "geoid", "tiger"]
                .iter()
                .any(|t| terms.contains(t))
        {
            return Ok(None);
        }
        if county && state {
            return Err(invalid(
                "/text",
                "conflict",
                "Choose county or state boundaries for a single Census proposal.",
            ));
        }
        let level = if county { "county" } else { "state" };
        let years = terms
            .iter()
            .filter(|t| t.len() == 4)
            .filter_map(|t| t.parse().ok())
            .collect();
        let generalized = ["generalized", "generalised", "cartographic"]
            .iter()
            .any(|t| terms.contains(t));
        let mut products = BTreeSet::new();
        if terms.contains("tiger") || terms.contains("detailed") {
            products.insert("tiger");
        }
        // Check scale ratios separately so 1:5000000 is never mistaken
        // for 1:500000. Support the short labels used by the inspector.
        for (left, right) in normalized
            .match_indices(':')
            .map(|(i, _)| (&normalized[..i], &normalized[i + 1..]))
        {
            if left
                .trim_end()
                .rsplit(|c: char| !c.is_ascii_alphanumeric())
                .next()
                != Some("1")
            {
                continue;
            }
            let scale = right
                .trim_start()
                .split(|c: char| !c.is_ascii_alphanumeric() && c != ',')
                .next()
                .unwrap_or_default()
                .trim_end_matches(',');
            products.insert(match scale {
                "500k" | "500000" | "500,000" => "500k",
                "5m" | "5000000" | "5,000,000" => "5m",
                "20m" | "20000000" | "20,000,000" => "20m",
                _ => return Err(invalid("/text","conflict","Choose one supported Census scale: 1:500,000, 1:5,000,000 or 1:20,000,000.")),
            });
        }
        for product in ["500k", "5m", "20m"] {
            if terms.contains(product) {
                products.insert(product);
            }
        }
        if products.len() > 1 || generalized && products.contains("tiger") {
            return Err(invalid(
                "/text",
                "conflict",
                "Choose detailed TIGER/Line or one generalized Census scale.",
            ));
        }
        Ok(Some(Self {
            level,
            years,
            product: products.first().copied(),
            generalized,
        }))
    }
}

/// Match PhaseRouter.catalogRequestText: quoted names do not select a
/// provider or require a polygon. Keep the original text in the proposal.
/// Flag other quoted text so ACS never drops an estimate qualifier.
fn unquoted_goal(text: &str) -> (String, bool) {
    let mut goal = String::with_capacity(text.len());
    let mut quoted_qualifier = false;
    let mut rest = text.chars();
    'scan: while let Some(open) = rest.next() {
        let close = match open {
            '“' => '”',
            '‘' => '’',
            '"' | '\'' | '`' => open,
            _ => {
                goal.push(open);
                continue;
            }
        };
        let mut quoted = rest.clone();
        while let Some(c) = quoted.next() {
            if c == close {
                rest = quoted;
                quoted_qualifier |= !goal
                    .split_whitespace()
                    .next_back()
                    .is_some_and(|word| word.eq_ignore_ascii_case("named"));
                goal.push(' ');
                continue 'scan;
            }
            if c == '\\' && matches!(open, '"' | '\'') {
                let _ = quoted.next();
            }
        }
        goal.push(open);
    }
    (goal.to_lowercase(), quoted_qualifier)
}

pub(crate) fn district_outlines(text: &str) -> bool {
    district_goal(&unquoted_goal(text).0)
}

fn district_goal(goal: &str) -> bool {
    let words: Vec<_> = goal
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    words.contains(&"district")
        && words
            .windows(2)
            .any(|pair| pair == ["building", "outlines"])
}

impl Session {
    /// A catalog plan proposal for `request`: the content words of
    /// `request.text`, the bundled datasets that match them (or
    /// `request.dataset_ids`, in that order) and the plan of each for
    /// `request.area`, frozen once at this revision. Refuses an empty or
    /// overlong text (`/text`, `range`), more than three dataset ids
    /// (`/dataset_ids`, `range`), a repeated id (`/dataset_ids/<i>`,
    /// `conflict`) and an unknown one (`/dataset_ids/<i>`,
    /// `missing_target`); an area is refused as `catalog_plan` refuses it.
    /// Licence, credential and area problems stay blockers on each
    /// candidate. Offline; commits nothing.
    pub fn catalog_propose(
        &self,
        mut request: ProposalRequest,
    ) -> Result<CatalogProposal, SessionError> {
        let _offline = carto_data::http::NetworkDenied::enter();
        let length = request.text.chars().count();
        if request.text.trim().is_empty() || length > PROPOSAL_MAX_TEXT {
            return Err(invalid(
                "/text",
                "range",
                format!("the request is 1 to {PROPOSAL_MAX_TEXT} characters, not {length}"),
            ));
        }
        if crate::catalog_service::contains_firms_key(&request.text)
            || request
                .dataset_ids
                .iter()
                .any(|id| crate::catalog_service::contains_firms_key(id))
        {
            return Err(invalid(
                "/text",
                "format",
                "Use the public FIRMS product name. Enter the MAP_KEY only in Catalog Connections.",
            ));
        }
        if request.dataset_ids.len() > PROPOSAL_MAX_CANDIDATES {
            return Err(invalid(
                "/dataset_ids",
                "range",
                format!(
                    "a proposal plans at most {PROPOSAL_MAX_CANDIDATES} datasets, not {}",
                    request.dataset_ids.len()
                ),
            ));
        }
        let (goal, quoted_qualifier) = unquoted_goal(&request.text);
        // Keep quoted product qualifiers for matching and validation. A
        // quoted area name on its own does not request a second dataset.
        let original = request.text.to_lowercase();
        let search_text = if quoted_qualifier { &original } else { &goal };
        // Handle the named distributor before generic search ranking. A
        // distributor change or a split request is never an alternative plan.
        let ot = carto_catalog::opentopography::DATASET;
        let words: Vec<_> = search_text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        if words.contains(&"opentopography")
            || words.windows(2).any(|pair| pair == ["open", "topography"])
            || request.dataset_ids.iter().any(|id| id == ot)
            || request.filters.provider.as_deref() == Some(carto_catalog::opentopography::PROVIDER)
            || request.filters.dataset_ids == [ot]
        {
            let text = original.trim_start();
            let text = text.strip_prefix("add data:").unwrap_or(text);
            let mut terms = text
                .split(|c: char| !c.is_alphanumeric())
                .filter(|t| !t.is_empty());
            // The proposal echoes its text. Do not reflect pasted URLs,
            // secrets, unknown products or unsupported resolutions.
            const REVIEW: &str = "get download fetch find add show check review data for the a an via through from with on of map this my current view extent here area open topography opentopography elevation terrain dem usgs 3dep 1 1m usgs1m m meter meters metre metres eligibility quota limits access please";
            if text.contains(['=', '/', ':', '@'])
                || terms.any(|t| !REVIEW.split_whitespace().any(|w| w == t))
            {
                return Err(invalid(
                    "/text",
                    "conflict",
                    "Only offline OpenTopography USGS 1 m eligibility is supported. Omit credentials and URLs.",
                ));
            }
            if !request.dataset_ids.is_empty()
                && (request.dataset_ids.len() != 1 || request.dataset_ids[0] != ot)
            {
                return Err(invalid(
                    "/dataset_ids",
                    "conflict",
                    "Review OpenTopography USGS 1 m separately. Switching to USGS direct requires a separate request.",
                ));
            }
            request.dataset_ids = vec![ot.into()];
        }
        // A provider or dataset filter must not turn an unsupported
        // posting into the default half-metre recipe.
        if request.dataset_ids.is_empty()
            && (request.filters.provider.as_deref() == Some("swisstopo")
                || request.filters.dataset_ids == [carto_catalog::swiss::ID])
        {
            request.dataset_ids.push(carto_catalog::swiss::ID.into());
        }
        let survey = crate::acquisition::swiss::proposal_choice(search_text, &request.dataset_ids)?;
        if survey.is_some() {
            request.dataset_ids = vec![carto_catalog::swiss::ID.to_string()];
        }
        let district_outlines = district_goal(&goal);
        if district_outlines {
            if !matches!(
                &request.area,
                carto_catalog::AreaKind::SelectedPolygon { .. }
            ) {
                return Err(invalid(
                    "/area",
                    "required",
                    "Select one district polygon before planning building outlines. The map extent may be much larger.",
                ));
            }
            // Route the implicit district target through the same filter and
            // descriptor validation as a user-specified dataset.
            if request.dataset_ids.is_empty() {
                request.dataset_ids.push("overture.buildings".into());
            } else if request.dataset_ids != ["overture.buildings"] {
                return Err(invalid(
                    "/dataset_ids",
                    "conflict",
                    "Choose Overture Buildings for district outlines.",
                ));
            }
        }
        // Constrain regional suggestions to an explicitly named distributor,
        // even when its name falls past the eight searchable terms.
        let names_osm = goal
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| matches!(w, "osm" | "pbf" | "geofabrik" | "openstreetmap"));
        if names_osm {
            if request
                .filters
                .provider
                .as_deref()
                .is_some_and(|p| p != "osm")
                || request
                    .dataset_ids
                    .iter()
                    .chain(&request.filters.dataset_ids)
                    .any(|id| !id.starts_with("osm."))
            {
                return Err(invalid(
                    "/dataset_ids",
                    "conflict",
                    "Review OpenStreetMap separately from other sources.",
                ));
            }
            request.filters.provider = Some("osm".into());
        }
        let osm = request.filters.provider.as_deref() == Some("osm");
        // Keep named providers on a world map. Explicit Natural Earth
        // requests still require scale and viewpoint checks.
        let (content, edition) = carto_catalog::OvertureReleaseReview::query_parts(search_text);
        let requested_retired = edition == Some(carto_catalog::RETIRED_OVERTURE_RELEASE);
        let names_other_provider = edition.is_some()
            || osm
            || goal.split(|c: char| !c.is_alphanumeric()).any(|word| {
                matches!(
                    word,
                    carto_catalog::OVERTURE_PROVIDER_ID
                        | carto_catalog::hydrosheds::PROVIDER
                        | "hydrolakes"
                        | "hydrorivers"
                        | "hydrobasins"
                )
            });
        let names_natural_earth = goal.contains("natural earth");
        if osm && names_natural_earth {
            return Err(invalid(
                "/text",
                "conflict",
                "Review OpenStreetMap separately from Natural Earth.",
            ));
        }
        // A population map needs a boundary and an independently reviewed
        // statistics table. The search tokenizer drops numeric years, so
        // choose the named vintage explicitly before ranking generic hits.
        let census = CensusIntent::parse(&goal)?;
        if census.is_some() && (names_other_provider || names_natural_earth) {
            return Err(invalid(
                "/text",
                "conflict",
                "Review Census boundaries separately from other providers.",
            ));
        }
        let terms: BTreeSet<_> = goal
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|t| !t.is_empty())
            .collect();
        let has = |choices: &[&str]| choices.iter().any(|t| terms.contains(t));
        // The day count is part of a FIRMS product ID. Ranking alone drops
        // the numeral, and caller-supplied IDs must not change the window.
        let fires = has(&["firms"])
            || (!has(&["lookout", "lookouts"])
                && has(&["fires", "fire", "wildfire", "wildfires"])
                && has(&["recent", "active", "thermal", "hotspots"]));
        if fires {
            use carto_catalog::firms::{THREE_DAYS, TODAY, WARNING};
            if has(&["safe", "safely", "safety", "evacuate", "evacuation"]) {
                return Err(invalid("/text", "unsupported", WARNING));
            }
            let explicit = words
                .windows(2)
                .filter(|pair| matches!(pair[1], "day" | "days"))
                .map(|pair| pair[0]);
            let compact = words
                .iter()
                .filter_map(|word| word.strip_suffix('d'))
                .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            let mut window = None;
            for count in explicit.chain(compact) {
                let id = match count {
                    "one" | "1" => TODAY,
                    "three" | "3" => THREE_DAYS,
                    _ => {
                        return Err(invalid(
                            "/text",
                            "range",
                            "Choose one or three UTC days of FIRMS detections.",
                        ));
                    }
                };
                if window.replace(id).is_some_and(|old| old != id) {
                    return Err(invalid(
                        "/text",
                        "conflict",
                        "Review one FIRMS window at a time.",
                    ));
                }
            }
            if has(&[
                "week",
                "weeks",
                "month",
                "months",
                "yesterday",
                "tomorrow",
                "hours",
            ]) {
                return Err(invalid(
                    "/text",
                    "range",
                    "Choose today or today and the previous two dates in UTC.",
                ));
            }
            let id = window.unwrap_or(TODAY);
            if names_other_provider
                || names_natural_earth
                || census.is_some()
                || (!request.dataset_ids.is_empty() && request.dataset_ids != [id])
            {
                return Err(invalid(
                    "/dataset_ids",
                    "conflict",
                    "Keep the requested FIRMS window and review other sources separately.",
                ));
            }
            request.dataset_ids = vec![id.into()];
        }
        // Search terms omit years. Pin the reviewed survey before ranking
        // so a wider footprint cannot replace a requested year or product.
        let aerial = has(&["naip"])
            || has(&["aerial"])
                && has(&[
                    "imagery",
                    "image",
                    "images",
                    "photography",
                    "photo",
                    "photos",
                ]);
        if aerial {
            use carto_catalog::naip::IDS;
            if has(&["saved", "paused", "library"]) || has(&["my"]) && has(&["sources"]) {
                return Err(invalid(
                    "/text",
                    "conflict",
                    "Check My Sources for saved imagery or Activity for a paused download before planning a new survey.",
                ));
            }
            if has(&["editable"]) {
                return Err(invalid(
                    "/text",
                    "conflict",
                    "NAIP photographs are raster imagery. Request editable vector data separately.",
                ));
            }
            let years: Vec<_> = terms
                .iter()
                .copied()
                .filter(|t| {
                    t.len() == 4
                        && (t.starts_with("19") || t.starts_with("20"))
                        && t.bytes().all(|c| c.is_ascii_digit())
                })
                .collect();
            if goal.contains("naip+")
                || has(&["partner", "partners"])
                || words.windows(2).any(|pair| pair == ["naip", "plus"])
                || years.iter().any(|year| !matches!(*year, "2021" | "2023"))
            {
                return Err(invalid(
                    "/text",
                    "conflict",
                    "Only the reviewed USDA NAIP surveys from 2021 and 2023 are available. No NAIP Plus, partner image or alternate year will be substituted.",
                ));
            }
            // Earth Search lists these NAIP surveys in STAC. A satellite
            // product or another publisher needs a separate review.
            if has(&[
                "landsat",
                "satellite",
                "satellites",
                "sentinel",
                "nasa",
                "feed",
            ]) {
                return Err(invalid(
                    "/text",
                    "conflict",
                    "Review USDA NAIP separately from satellite imagery and other sources.",
                ));
            }
            // A connected service may share the survey title. Narrow the
            // provider before ranking so a bundled tile cannot displace it.
            let mut services = ["wms", "wmts", "wfs", "arcgis"]
                .into_iter()
                .filter(|p| terms.contains(p));
            if let Some(provider) = services.next() {
                if !years.is_empty() {
                    return Err(invalid(
                        "/text",
                        "conflict",
                        "A service title cannot verify a NAIP survey year. Inspect the service or request a reviewed USDA survey separately.",
                    ));
                }
                if services.next().is_some()
                    || request
                        .filters
                        .provider
                        .as_deref()
                        .is_some_and(|p| p != provider)
                {
                    return Err(invalid(
                        "/filters",
                        "conflict",
                        "Review one imagery service at a time.",
                    ));
                }
                request.filters.provider = Some(provider.into());
            } else {
                let choices: Vec<String> = IDS
                    .into_iter()
                    .filter(|id| years.is_empty() || years.iter().any(|year| id.contains(*year)))
                    .map(String::from)
                    .collect();
                if names_other_provider
                    || names_natural_earth
                    || census.is_some()
                    || request.dataset_ids.iter().any(|id| !choices.contains(id))
                    || (years.len() == 2 && request.dataset_ids.len() == 1)
                {
                    return Err(invalid(
                        "/dataset_ids",
                        "conflict",
                        "Keep the requested NAIP survey years. Review other providers separately.",
                    ));
                }
                if request.dataset_ids.is_empty() {
                    request.dataset_ids =
                        if years.is_empty() && !request.filters.dataset_ids.is_empty() {
                            request
                                .filters
                                .dataset_ids
                                .iter()
                                .filter(|id| choices.contains(id))
                                .cloned()
                                .collect()
                        } else {
                            choices
                        };
                    if request.dataset_ids.is_empty() {
                        return Err(invalid(
                            "/filters",
                            "conflict",
                            "The filters exclude the reviewed NAIP surveys.",
                        ));
                    }
                }
            }
        }
        // A generic US boundary request must not override a Census
        // geography, an explicit distributor or the user's dataset filter.
        let census_goal = census.is_some() || has(&["acs", "tiger", "geoid", "population"]);
        let infer_boundary = !census_goal
            && !names_other_provider
            && !names_natural_earth
            && request.filters.provider.as_deref() != Some("census")
            && !request
                .dataset_ids
                .iter()
                .chain(&request.filters.dataset_ids)
                .any(|id| id.starts_with("census."));
        let boundaries = boundary_choices(search_text, &original, infer_boundary)?;
        if let Some(choices) = &boundaries {
            if names_other_provider || census_goal {
                return Err(invalid(
                    "/text",
                    "conflict",
                    "Review administrative editions separately from other sources.",
                ));
            }
            if request.dataset_ids.is_empty() {
                // Use normal validation for every requested edition. A
                // missing GADM listing may not silently become gbOpen.
                request.dataset_ids = choices.clone();
            } else if request.dataset_ids.iter().any(|id| !choices.contains(id))
                || (choices[0] == carto_catalog::boundary::GADM
                    && !request.dataset_ids.contains(&choices[0]))
            {
                return Err(invalid(
                    "/dataset_ids",
                    "conflict",
                    "Keep the requested administrative level, provider and geometry in the comparison.",
                ));
            }
        }
        // Use the complete unquoted goal. A place name must not select a
        // product, and last month's discharge cannot replace another source.
        let streamflow = terms.contains("streamflow")
            && goal
                .split(|c: char| !c.is_ascii_alphanumeric())
                .filter(|w| !w.is_empty())
                .collect::<Vec<_>>()
                .windows(2)
                .any(|pair| pair == ["last", "month"]);
        if streamflow {
            if names_other_provider
                || names_natural_earth
                || census.is_some()
                || has(&[
                    "census",
                    "acs",
                    "gebco",
                    "landsat",
                    "sentinel",
                    "worldcover",
                ])
                || (!request.dataset_ids.is_empty()
                    && request.dataset_ids != [carto_catalog::water::READINGS])
            {
                return Err(invalid(
                    "/dataset_ids",
                    "conflict",
                    "Last month's streamflow requires USGS continuous discharge observations.",
                ));
            }
            request.dataset_ids = vec![carto_catalog::water::READINGS.into()];
        }
        let uncertainty = terms.contains("population")
            && (has(&["acs", "uncertainty", "moe"])
                || (terms.contains("margin") && terms.contains("error")));
        let mut statistics = None;
        if uncertainty {
            let Some(intent) = &census else {
                return Err(invalid(
                    "/text",
                    "conflict",
                    "Choose exactly one ACS geography, county or state.",
                ));
            };
            let level = intent.level;
            let scale = intent.product;
            if request.dataset_ids.len() > 1
                || !(intent.years.is_empty()
                    || intent.years == BTreeSet::from([2024])
                    || intent.years == BTreeSet::from([2020, 2024]))
                || scale == Some("tiger")
            {
                return Err(invalid(
                    "/text",
                    "conflict",
                    "Use the 2020–2024 ACS period and one matching 2024 cartographic boundary. Other vintages require a reviewed crosswalk.",
                ));
            }
            // The local metadata cache covers just three estimates and two
            // derived shares. Unknown subgroups must never become totals.
            let male = has(&["male", "men", "males"]);
            let female = has(&["female", "women", "females"]);
            let share =
                has(&["share", "percent", "percentage", "proportion"]) || goal.contains('%');
            const SUPPORTED: &str = "a an the this these my map maps draw show create please make with for and of by to in on get find fetch display at using use from per all each area named current extent view population census acs american community survey 5 year five county counties state states united us u s estimate estimates uncertainty margin margins error moe 90 confidence intervals interval 2020 2024 generalized generalised cartographic boundary boundaries scale 1 500k 5m 20m 20 500 000 500000 5000000 20000000 female women females male men males share percent percentage proportion count counts total";
            if quoted_qualifier
                || male && female
                || share && !(male || female)
                || terms
                    .iter()
                    .any(|t| !SUPPORTED.split_whitespace().any(|x| x == *t))
            {
                return Err(invalid(
                    "/text",
                    "conflict",
                    "Choose one ACS total, female or male population estimate, or one female or male share of the total.",
                ));
            }
            let estimate = if male {
                "B01001_002E"
            } else if female {
                "B01001_026E"
            } else {
                carto_catalog::acs::TOTAL
            };
            if request.dataset_ids.is_empty() {
                request
                    .dataset_ids
                    .push(format!("census.{level}-2024-{}", scale.unwrap_or("20m")));
            }
            let boundary_id = request.dataset_ids[0].clone();
            if carto_catalog::census::archive(&boundary_id)
                .is_none_or(|a| a.level != level || scale.is_some_and(|s| a.product != s))
            {
                return Err(invalid(
                    "/dataset_ids",
                    "conflict",
                    "The selected ACS geography or scale does not match the request.",
                ));
            }
            let status = self.catalog_acs_describe(crate::acs::AcsRequest {
                boundary_id,
                estimate: estimate.into(),
                denominator: share.then(|| carto_catalog::acs::DENOMINATOR.into()),
                comparison_end_year: None,
            })?;
            let counts = status.join.map(|c| {
                format!(
                    "{} matched, {} duplicate map keys, {} duplicate table keys, {} unmatched map keys and {} unmatched table keys.",
                    c.matched, c.duplicate_boundaries, c.duplicate_estimates,
                    c.unmatched_boundaries, c.unmatched_estimates
                )
            }).unwrap_or_else(|| "Join counts unavailable until preview.".into());
            let key = if status.connected {
                ""
            } else {
                " A connected Census API key is required."
            };
            let fields = std::iter::once(&status.plan.variable)
                .chain(&status.plan.denominator)
                .map(|v| {
                    format!(
                        "{}: estimate {}, 90% margin {}, annotations {} and {}.",
                        v.label, v.estimate, v.margin, v.estimate_annotation, v.margin_annotation
                    )
                })
                .collect::<Vec<_>>()
                .join(" Denominator ");
            statistics = Some(format!(
                "{} · {}. {fields} {} {} {}{} {}",
                status.plan.credit,
                status.plan.key,
                status.plan.uncertainty,
                counts,
                status.next,
                key,
                status.plan.notice
            ));
        } else if let Some(intent) = &census {
            if intent.years.len() > 1 {
                return Err(invalid(
                    "/text",
                    "conflict",
                    "Choose one Census boundary year. Matching GEOID across vintages requires a reviewed crosswalk.",
                ));
            }
            let supplied = request
                .dataset_ids
                .first()
                .and_then(|id| carto_catalog::census::archive(id));
            if !request.dataset_ids.is_empty()
                && (request.dataset_ids.len() != 1
                    || supplied.is_none_or(|a| {
                        a.level != intent.level
                            || !intent.years.is_empty() && !intent.years.contains(&a.vintage)
                            || intent.product.is_some_and(|p| p != a.product)
                            || intent.generalized && a.product == "tiger"
                    }))
            {
                return Err(invalid(
                    "/dataset_ids",
                    "conflict",
                    "Choose one boundary matching the requested Census level, vintage and scale.",
                ));
            }
            let product = intent
                .product
                .or_else(|| supplied.map(|a| a.product.as_str()))
                .unwrap_or("500k");
            let current = carto_catalog::census::index()
                .iter()
                .filter(|a| a.level == intent.level && a.product == product)
                .map(|a| a.vintage)
                .max();
            let vintage = intent
                .years
                .first()
                .copied()
                .or_else(|| supplied.map(|a| a.vintage))
                .or(current)
                .ok_or_else(|| {
                    invalid(
                        "/text",
                        "missing_target",
                        "No indexed Census boundary edition.",
                    )
                })?;
            let product = if !intent.generalized
                && intent.product.is_none()
                && current.is_some_and(|latest| vintage > latest)
            {
                "tiger"
            } else {
                product
            };
            let review = self.catalog_census_review(carto_catalog::census::CensusRequest {
                level: intent.level.into(),
                vintage,
                product: product.into(),
                table: None,
            })?;
            request.dataset_ids = vec![review.selected_id];
        }
        // A Census boundary ratio belongs to the requested vintage, even
        // when the same words could describe Natural Earth print scales.
        let natural_earth = if fires
            || boundaries.is_some()
            || streamflow
            || census.is_some()
            || (names_other_provider && !names_natural_earth)
        {
            None
        } else {
            self.natural_earth_intent(&goal)?
        };
        if let Some(comparison) = &natural_earth {
            let choice = comparison.selected();
            if let Some(reason) = choice.unavailable.as_ref() {
                return Err(invalid("/text", "conflict", reason.clone()));
            }
            let id = choice.dataset_id.clone().ok_or_else(|| {
                invalid(
                    "/text",
                    "missing_target",
                    "Choose an available Natural Earth edition.",
                )
            })?;
            if !request.dataset_ids.is_empty()
                && request.dataset_ids.as_slice() != std::slice::from_ref(&id)
            {
                return Err(invalid(
                    "/dataset_ids",
                    "conflict",
                    "The named layer does not match the requested Natural Earth theme, scale and viewpoint.",
                ));
            }
            request.dataset_ids = vec![id];
        }
        // Trail names describe the target area for a clear-scene request.
        // Keep the proposal on the same collection as catalog.scene.get.
        let landsat = has(&["landsat"]);
        let sentinel = has(&["sentinel"]);
        let quality = has(&["image", "images", "imagery", "scene", "scenes"])
            && has(&["clearest", "clear", "cloud", "clouds", "cloudless", "mask"]);
        if (landsat || sentinel || quality)
            && !has(&[
                "saved", "library", "paused", "editable", "wms", "wmts", "wfs", "arcgis", "feed",
                "aerial", "naip",
            ])
        {
            // A mission name must not select another spacecraft's cache.
            // Split the mission hyphen, preserving numeric date separators.
            let normalized = goal
                .replace("sentinel-", "sentinel ")
                .replace("landsat-", "landsat ");
            let tokens: Vec<_> = normalized
                .split(|c: char| !c.is_alphanumeric() && !matches!(c, '-' | '/'))
                .filter(|t| !t.is_empty())
                .collect();
            if tokens.windows(2).any(|pair| {
                matches!(
                    pair,
                    [
                        "sentinel",
                        "1" | "1a"
                            | "1b"
                            | "1c"
                            | "1d"
                            | "3"
                            | "3a"
                            | "3b"
                            | "4"
                            | "5"
                            | "5p"
                            | "6"
                            | "6a"
                            | "6b"
                    ] | ["landsat", "1" | "2" | "3" | "4" | "5" | "6" | "7"]
                )
            }) {
                return Err(invalid(
                    "/text",
                    "unsupported",
                    "This scene review covers Sentinel-2 and Landsat 8 or 9. Review another mission separately.",
                ));
            }
            // Keep a specifically selected legacy Sentinel-2 recipe when
            // the goal requires neither Collection 1 nor local masks.
            const LEGACY: &str = "stac.sentinel-2-l2a-01fccd95";
            let optical = if sentinel
                && !quality
                && !has(&["c1", "collection"])
                && request
                    .dataset_ids
                    .iter()
                    .chain(&request.filters.dataset_ids)
                    .any(|d| d == LEGACY)
            {
                LEGACY
            } else {
                carto_catalog::SENTINEL_C1_DATASET
            };
            let wanted = match (landsat, sentinel) {
                (true, true) => vec![carto_catalog::LANDSAT_DATASET, optical],
                (true, false) => vec![carto_catalog::LANDSAT_DATASET],
                (false, _) => vec![optical],
            };
            if request.dataset_ids.is_empty() {
                request.dataset_ids = wanted.into_iter().map(String::from).collect();
            } else if request
                .dataset_ids
                .iter()
                .any(|id| !wanted.contains(&id.as_str()))
            {
                return Err(invalid(
                    "/dataset_ids",
                    "conflict",
                    "Use the requested scene collection. Compare Landsat and Sentinel explicitly to review both.",
                ));
            }
        }
        let mut seen = BTreeSet::new();
        for (i, id) in request.dataset_ids.iter().enumerate() {
            if !seen.insert(id.as_str()) {
                return Err(invalid(
                    &format!("/dataset_ids/{i}"),
                    "conflict",
                    format!("{id} is already in the proposal"),
                ));
            }
            if self.catalog().describe(id).is_none() {
                return Err(invalid(
                    &format!("/dataset_ids/{i}"),
                    "missing_target",
                    format!("no catalog dataset {id}; catalog.dataset.query lists them"),
                ));
            }
        }
        // The area once, before any plan: a view snapshot that is not one
        // lon/lat rectangle is refused here as catalog_plan refuses it.
        let (frozen, has_footprint) = match self.freeze_area(request.area.clone())? {
            Frozen::Area(area) => (area, true),
            // An unsupported map extent has a placeholder envelope for
            // blocked plans. It cannot provide footprint evidence.
            Frozen::Unsupported { .. } if request.filters.intersects_area => {
                return Err(invalid(
                    "/filters",
                    "range",
                    "choose one supported area to filter by footprint",
                ));
            }
            Frozen::Unsupported { envelope, .. } => (envelope, false),
        };
        let words = proposal_words(&content);
        let editable = carto_catalog::wants_editable_features(&goal);
        request
            .filters
            .validate(Some(&frozen))
            .map_err(|reason| invalid("/filters", "range", reason))?;
        for (i, id) in request.dataset_ids.iter().enumerate() {
            if let Some(d) = self.catalog().describe(id)
                && editable
                && matches!(d.geometry, carto_catalog::Geometry::Raster { .. })
            {
                return Err(invalid(
                    &format!("/dataset_ids/{i}"),
                    "conflict",
                    "an image cannot provide editable features",
                ));
            }
            if let Some(d) = self.catalog().describe(id)
                && !request
                    .filters
                    .matches_for_request(d, Some(&frozen), requested_retired)
            {
                return Err(invalid(
                    &format!("/dataset_ids/{i}"),
                    "conflict",
                    "dataset excluded by filters",
                ));
            }
        }
        // A regional suggestion narrows the offline search only. It must
        // never replace a named source or bypass the user's search filters.
        let hydro = if edition.is_none()
            && has_footprint
            && request.dataset_ids.is_empty()
            && request.filters.dataset_ids.is_empty()
            && request
                .filters
                .provider
                .as_deref()
                .is_none_or(|p| p == carto_catalog::hydrosheds::PROVIDER)
            && matches!(
                request.filters.role,
                None | Some(carto_catalog::SearchRole::Vector | carto_catalog::SearchRole::Bundled)
            )
            && self
                .catalog()
                .provider(carto_catalog::hydrosheds::PROVIDER)
                .is_some()
            && let Some(ids) =
                carto_catalog::hydrosheds::watershed_products(&proposal_words(&goal), frozen.bounds)
                    .map_err(|reason| invalid("/area", "conflict", reason))?
        {
            Some(
                ids.into_iter()
                    .filter(|id| {
                        self.catalog()
                            .describe(id)
                            .is_some_and(|d| request.filters.matches(d, Some(&frozen)))
                    })
                    .collect::<Vec<_>>(),
            )
        } else {
            None
        };
        let ids = hydro.as_deref().unwrap_or(&request.dataset_ids);
        let hits = self.catalog().proposal_hits_for_edition(
            &words,
            &request.filters,
            &frozen,
            ids,
            requested_retired,
            editable,
        );
        let chosen: Vec<(String, Vec<carto_catalog::MatchReason>)> =
            if hydro.is_none() && ids.is_empty() {
                choose_candidates(&hits, PROPOSAL_MAX_CANDIDATES)
                    .into_iter()
                    .map(|h| (h.dataset_id.clone(), h.matched.clone()))
                    .collect()
            } else {
                ids.iter()
                    .map(|id| {
                        let matched = hits
                            .iter()
                            .find(|h| &h.dataset_id == id)
                            .map(|h| h.matched.clone())
                            .unwrap_or_default();
                        (id.clone(), matched)
                    })
                    .collect()
            };
        let mut candidates = Vec::with_capacity(chosen.len());
        for (dataset_id, matched) in chosen {
            // What the catalog sends for a selected dataset: the area, clip
            // with intersecting features kept whole, the dataset's own name
            // and defaults, no credential (a connected profile is filled in
            // by catalog_plan, as for every plan).
            let mut plan_request = PlanRequest {
                dataset_id: dataset_id.clone(),
                area: request.area.clone(),
                clip: true,
                area_rule: AreaRule::Intersect,
                layer_name: None,
                credential: CredentialRef::None,
                zoom: None,
                service_options: district_outlines.then(|| carto_catalog::ServiceOptions {
                    water: None,
                    survey: None,
                    overture: Some(carto_catalog::OvertureOptions {
                        fields: vec!["id".into(), "geometry".into()],
                        split: true,
                    }),
                    imagery: None,
                }),
                ogc_imagery: None,
            };
            if let Some(choice) = survey {
                plan_request = Self::swiss_recipe(request.area.clone(), choice);
            }
            let mut plan = self.catalog_plan(plan_request.clone())?;
            let mut water_note = None;
            if streamflow {
                use carto_catalog::water::{MAX_STATIONS, WaterSelection};
                let review = plan.water.as_ref().ok_or_else(|| {
                    invalid(
                        "/dataset_ids",
                        "missing_target",
                        "USGS Water Data unavailable.",
                    )
                })?;
                let dates = format!(
                    "{} through {} UTC",
                    review.previous_month_start, review.previous_month_end
                );
                let summary = review.previous_readings.as_deref().unwrap_or("No saved readings confirmed. Gaps and provisional counts are unknown until Add.");
                let mut note = format!(
                    "Discharge 00060 · {dates} · keep ft³/s and m³/s separate. {summary} Missing readings do not mean zero flow."
                );
                match review.station_ids.len() {
                    0 => note.push_str(" Add monitoring locations in this exact area first."),
                    1..=MAX_STATIONS => {
                        note.push_str(&format!(
                            " Confirmed IDs: {}.",
                            review.station_ids.join(", ")
                        ));
                        plan_request.service_options = Some(carto_catalog::ServiceOptions {
                            water: Some(WaterSelection {
                                station_ids: review.station_ids.clone(),
                                parameter_code: "00060".into(),
                                start: review.previous_month_start.clone(),
                                end: review.previous_month_end.clone(),
                            }),
                            ..Default::default()
                        });
                        plan = self.catalog_plan(plan_request.clone())?;
                    }
                    _ => note.push_str(" Select up to eight confirmed stations in Catalog."),
                }
                water_note = Some(note);
            }
            debug_assert_eq!(plan.area, frozen, "every candidate is planned for one area");
            let descriptor = self
                .catalog()
                .describe(&dataset_id)
                .ok_or_else(|| SessionError::Other(format!("no catalog dataset {dataset_id}")))?;
            let mut candidate = ProposalCandidate::new(descriptor, matched, plan_request, &plan);
            if let Some(note) = water_note {
                candidate.service_use = Some(note);
            }
            if descriptor.id == carto_catalog::swiss::ID {
                candidate.detail = plan.requested_detail;
                candidate.plan_request.service_options = plan.service_options;
            } else if carto_catalog::naip::IDS.contains(&descriptor.id.as_str()) {
                candidate.detail = plan.requested_detail;
            }
            if editable && candidate.service_use.is_none() {
                candidate.service_use =
                    Some("Editable features · completeness unknown until Add".into());
            }
            if district_outlines {
                candidate.summary = format!(
                    "Outlines for the selected polygon. Keep id and geometry. Split local batches. Up to {} MiB including metadata. The total is unknown until Add checks the footers. Ask before changing any limit.",
                    carto_catalog::DEFAULT_TRANSFER_CAP / (1024 * 1024)
                );
            } else if let Some(review) = &plan.opentopography {
                candidate.summary = review.summary();
            } else if let Some(note) = &statistics {
                candidate.summary.push(' ');
                candidate.summary.push_str(note);
            }
            let retired = carto_catalog::RETIRED_OVERTURE_RELEASE;
            if descriptor.provider_id == carto_catalog::OVERTURE_PROVIDER_ID
                && (requested_retired || has_retired_source(&self.project.layers, &dataset_id))
            {
                candidate.release_review =
                    carto_catalog::OvertureReleaseReview::for_release(descriptor, retired);
            }
            candidates.push(candidate);
        }
        let plan_ids: Vec<&str> = candidates.iter().map(|c| c.plan_id.as_str()).collect();
        let reasons: Vec<carto_catalog::MatchReason> = candidates
            .iter()
            .flat_map(|c| c.matched.iter().cloned())
            .collect();
        Ok(CatalogProposal {
            natural_earth,
            proposal_id: proposal_id(&request.text, &words, &frozen, &plan_ids),
            unmatched: unmatched_words(&words, &hits),
            uncovered: uncovered_words(&words, &hits, &reasons),
            not_searched: unsearched_words(&content),
            text: request.text,
            words,
            filters: request.filters,
            area_request: request.area,
            area: frozen,
            cached_on: self.catalog().cached_on().to_string(),
            candidates,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use carto_catalog::{
        AreaKind, Blocker, Catalog, ProposalRequest, natural_earth_rebased, overture_rebased,
    };
    use carto_testkit::catalog::server::FaultServer;

    use crate::{Bbox, PlanRequest, Session, SessionError};

    /// A lon/lat map over a Teton valley whose Overture and Natural Earth
    /// datasets read from `server`: any request would be logged there.
    fn session(server: &FaultServer) -> Session {
        let mut s = Session::new("Propose");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(-110.85, 43.65, -110.70, 43.80))
            .unwrap();
        let catalog = Catalog::from_providers(
            vec![
                Box::new(overture_rebased(&server.base_url()).unwrap()),
                Box::new(natural_earth_rebased(&server.base_url()).unwrap()),
            ],
            "2026-10-21",
        )
        .unwrap();
        s.set_acquisition_catalog(Arc::new(catalog));
        s.take_change_events();
        s
    }

    #[test]
    fn acs_county_population_proposes_matching_year_and_stops_for_key() {
        let mut s = Session::new("ACS");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(-86.7, 32.47, -86.65, 32.51))
            .unwrap();
        let text = "Map county population with uncertainty";
        let proposal = s.catalog_propose(request(text)).unwrap();
        let c = &proposal.candidates[0];
        assert_eq!(c.dataset_id, "census.county-2024-20m");
        for field in [
            "B01003_001E",
            "B01003_001M",
            "B01003_001EA",
            "B01003_001MA",
            "GEOID",
            "API key",
            "Join counts unavailable",
        ] {
            assert!(c.summary.contains(field));
        }
        let named = s
            .catalog_propose(request(
                "Map county population with uncertainty in this area named “Natural Earth 2025”",
            ))
            .unwrap();
        assert_eq!(named.candidates[0].dataset_id, c.dataset_id);
        assert_eq!(named.candidates[0].summary, c.summary);
        assert!(named.natural_earth.is_none());
        for (text, field, denominator) in [
            (
                "Map female county population with uncertainty",
                "B01001_026E",
                false,
            ),
            (
                "Map male share of county population with uncertainty",
                "B01001_002E",
                true,
            ),
        ] {
            let proposal = s
                .catalog_propose(request(&format!("{text} at 1:5,000,000")))
                .unwrap();
            let candidate = &proposal.candidates[0];
            assert_eq!(candidate.dataset_id, "census.county-2024-5m");
            assert!(candidate.summary.contains(field));
            assert_eq!(candidate.summary.contains("B01001_001E"), denominator);
            assert!(!candidate.summary.contains("B01003_001E"));
        }
        for text in [
            "Map county population of children with uncertainty",
            "Map county population of “children” with uncertainty",
            "Map “female” county population with uncertainty",
            "Map county population with uncertainty for “2025”",
            "Map county population with uncertainty and HydroRIVERS",
            "Map county population with uncertainty and Overture places",
            "Map county and state population with uncertainty",
            "Map Natural Earth county population with uncertainty at 1:5,000,000",
            "Map female and male county population with uncertainty",
            "Map county population share with uncertainty",
            "Map county population with uncertainty at 1:100,000",
        ] {
            assert!(s.catalog_propose(request(text)).is_err(), "{text}");
        }
        let mut lookup = request("Find county population with uncertainty");
        lookup.filters.role = Some(carto_catalog::SearchRole::Acs);
        let candidate = s.catalog_propose(lookup).unwrap();
        assert_eq!(candidate.candidates[0].dataset_id, "census.county-2024-20m");
        let mut limited = request(text);
        limited.filters.role = Some(carto_catalog::SearchRole::NaturalEarth);
        assert!(s.catalog_propose(limited).is_err());
        let mut filtered = request(text);
        filtered.filters.dataset_ids = vec!["census.state-2024-20m".into()];
        assert!(s.catalog_propose(filtered).is_err());
        let mut incompatible = request(text);
        incompatible.dataset_ids = vec!["census.state-2024-20m".into()];
        assert!(s.catalog_propose(incompatible).is_err());
        assert!(
            s.catalog_propose(request("Map 2025 county population with uncertainty"))
                .is_err()
        );
        assert!(s.job_list().is_empty() && s.list_layers().is_empty());
    }

    #[test]
    fn census_county_population_proposes_only_geography_for_one_year() {
        let mut session = Session::new("County statistics");
        session.set_crs("EPSG:4326").unwrap();
        session
            .set_view_extent(Bbox::new(-86.7, 32.47, -86.65, 32.51))
            .unwrap();
        for (text, edition) in [
            ("county population map", "2025-500k"),
            ("2024 county population map", "2024-500k"),
            ("2026 county population map", "2026-tiger"),
            ("2024 county population map at 1:20,000,000", "2024-20m"),
            ("2024 county population map at 1:5000000", "2024-5m"),
            (
                "Get 2024 Census county boundaries at 1:20,000,000 for “Natural Earth 2025”",
                "2024-20m",
            ),
            (
                "Draw a county population map for this area where the user specifically requested 2024 at 1 : 500,000",
                "2024-500k",
            ),
        ] {
            let proposal = session.catalog_propose(request(text)).unwrap();
            assert_eq!(proposal.candidates.len(), 1);
            assert!(proposal.natural_earth.is_none());
            let candidate = &proposal.candidates[0];
            assert_eq!(candidate.dataset_id, format!("census.county-{edition}"));
            assert!(
                candidate.summary.contains("separate")
                    && candidate.summary.contains("5-digit GEOID text")
            );
        }
        for text in [
            "county population map 2024 and 2025",
            "county population map 2010",
            "detailed generalized county population map",
            "county population map 5m 20m",
            "county population map 1:100,000",
            "generalized county population map 2026",
            "Get Census county boundaries and Natural Earth roads",
            "Get Census county boundaries and Overture places",
            "Get Census county boundaries and HydroRIVERS",
        ] {
            assert!(session.catalog_propose(request(text)).is_err());
        }
        for id in [
            "census.state-2025-tiger",
            "census.state-2024-20m",
            "census.county-2025-20m",
            "census.county-2024-5m",
        ] {
            let mut wrong = request("2024 county population map at 1:20,000,000");
            wrong.dataset_ids = vec![id.into()];
            assert!(session.catalog_propose(wrong).is_err(), "{id}");
        }
        let mut excluded = request("county population map");
        excluded.filters.role = Some(carto_catalog::SearchRole::NaturalEarth);
        assert!(session.catalog_propose(excluded).is_err());
        let mut filtered = request("2024 county population map at 1:20,000,000");
        filtered.filters.dataset_ids = vec!["census.state-2024-20m".into()];
        assert!(session.catalog_propose(filtered).is_err());
        let mut matching = request("2024 county population map at 1:20,000,000");
        matching.dataset_ids = vec!["census.county-2024-20m".into()];
        assert_eq!(
            session.catalog_propose(matching).unwrap().candidates[0].dataset_id,
            "census.county-2024-20m"
        );
        assert!(session.job_list().is_empty() && session.list_layers().is_empty());
    }

    #[test]
    fn swiss_proposal_uses_exact_survey_and_refuses_accuracy_promises() {
        use carto_catalog::swiss::{ALPS, ID};
        let mut s = Session::new("Matterhorn");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(ALPS.to_bbox()).unwrap();
        let plan = s
            .catalog_propose(request("half-metre Alpine terrain"))
            .unwrap();
        assert_eq!(plan.candidates.len(), 1);
        let c = &plan.candidates[0];
        assert_eq!(c.dataset_id, ID);
        let detail = c.detail.as_deref().unwrap();
        assert_eq!(c.review_text(), Some(detail));
        let mut bad = c.clone();
        for text in ["\x1b[0m".into(), "x".repeat(2049)] {
            bad.detail = Some(text);
            assert_eq!(bad.review_text(), None);
        }
        bad.detail = Some(detail.to_owned());
        bad.dataset_id.push_str(".untrusted");
        assert_eq!(bad.review_text(), None);
        for word in [
            "LV95",
            "LN02",
            "0.5 m",
            "oversampled",
            "2024-01-01",
            "0 gaps",
        ] {
            assert!(detail.contains(word), "{detail}");
        }
        assert_eq!(
            c.plan_id,
            s.catalog_plan(c.plan_request.clone()).unwrap().plan_id
        );
        let coarse = s
            .catalog_propose(request("Get 2 m Alpine terrain"))
            .unwrap();
        let coarse = &coarse.candidates[0];
        assert!(coarse.review_text().unwrap().starts_with("2 m posting"));
        assert_ne!(coarse.plan_id, c.plan_id);
        let mut excluded = request("half-metre Alpine terrain");
        excluded.filters.role = Some(carto_catalog::SearchRole::Vector);
        assert!(s.catalog_propose(excluded).is_err());
        let mut unsupported = request("Get 1 m terrain");
        unsupported.filters.dataset_ids = vec![ID.into()];
        assert!(s.catalog_propose(unsupported).is_err());
        let mut substituted = request("half-metre Alpine terrain");
        substituted.dataset_ids = vec!["copernicus.glo-30".into()];
        assert!(s.catalog_propose(substituted).is_err());
        for t in [
            "1 m Alpine terrain",
            "Get half-metre Alpine terrain via Copernicus",
            "Get swissALTI3D and GEBCO",
            "1m Alpine terrain",
            "5m Alpine terrain",
            "25 cm Alpine terrain",
            "SwissALTI3D 0.5 m accuracy",
            "2018 SwissALTI3D",
            "2 m or 0.5 m SwissALTI3D",
            "SwissALTI3D ?key=private",
        ] {
            let err = s.catalog_propose(request(t)).unwrap_err().to_string();
            assert!(!err.contains("private"));
        }
        assert!(s.job_list().is_empty());
    }

    fn request(text: &str) -> ProposalRequest {
        ProposalRequest {
            filters: Default::default(),
            text: text.into(),
            area: AreaKind::MapExtent,
            dataset_ids: vec![],
        }
    }

    #[test]
    fn firms_proposal_preserves_the_window_and_refuses_safety_inferences() {
        use carto_catalog::firms::{THREE_DAYS, TODAY};
        let _offline = carto_data::http::NetworkDenied::enter();
        let s = Session::new("FIRMS");
        for (text, id) in [
            ("Show recent fires here", TODAY),
            ("Show recent fires here over three days", THREE_DAYS),
            ("Get FIRMS for 3 days", THREE_DAYS),
            ("Get firms.viirs-noaa20-3d", THREE_DAYS),
        ] {
            let p = s.catalog_propose(request(text)).unwrap();
            assert_eq!(p.candidates.len(), 1);
            assert_eq!(p.candidates[0].dataset_id, id);
            let mut wrong = request(text);
            wrong.dataset_ids.push("overture.transportation".into());
            assert!(s.catalog_propose(wrong).is_err());
        }
        for text in ["Show FIRMS over 2 days", "Use FIRMS to find a safe route"] {
            assert!(s.catalog_propose(request(text)).is_err());
        }
        assert!(s.job_list().is_empty());
    }

    #[test]
    fn naip_proposal_preserves_survey_year_and_coverage_without_substitution() {
        use carto_catalog::naip::IDS;
        let _offline = carto_data::http::NetworkDenied::enter();
        let mut s = Session::new("Boulder");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(-105.29, 39.9965, -105.2895, 40.0035))
            .unwrap();
        let goal = "Get the sharpest aerial imagery from 2023";
        let p = s.catalog_propose(request(goal)).unwrap();
        assert_eq!(p.candidates.len(), 1);
        let survey = &p.candidates[0];
        assert_eq!(survey.dataset_id, IDS[0]);
        let review = survey.review_text().unwrap();
        for term in [
            "30 cm native RGB + NIR",
            "2023-09-25",
            "overlapping cells",
            "Requester Pays",
        ] {
            assert!(review.contains(term), "{review}");
        }
        let other = s
            .catalog_propose(request("Find NAIP from 2021 for a map named “2023”"))
            .unwrap();
        assert_eq!(other.candidates.len(), 1);
        assert_eq!(other.candidates[0].dataset_id, IDS[1]);
        let both = s
            .catalog_propose(request("Compare NAIP 2021 and 2023"))
            .unwrap();
        assert_eq!(both.candidates.len(), 2);
        for text in [
            "Get NAIP Plus",
            "Get NAIP+",
            "Get partner aerial imagery",
            "Find NAIP 2022",
        ] {
            assert!(s.catalog_propose(request(text)).is_err(), "{text}");
        }
        let mut mismatch = request(goal);
        mismatch.dataset_ids.push(IDS[1].into());
        assert!(s.catalog_propose(mismatch).is_err());
        let mut filtered = request(goal);
        filtered.filters.dataset_ids.push(IDS[1].into());
        assert!(s.catalog_propose(filtered).is_err());
        assert!(s.job_list().is_empty());
    }

    #[test]
    fn naip_stac_preserves_year_without_replacing_saved_or_service_sources() {
        use carto_catalog::naip::IDS;
        let _offline = carto_data::http::NetworkDenied::enter();
        let mut s = Session::new("Boulder");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(-105.29, 39.9965, -105.2895, 40.0035))
            .unwrap();
        for (text, id) in [
            ("Find NAIP STAC imagery from 2023", IDS[0]),
            ("Find 2021 aerial imagery via STAC", IDS[1]),
        ] {
            let p = s.catalog_propose(request(text)).unwrap();
            assert_eq!(p.candidates.len(), 1);
            assert_eq!(p.candidates[0].dataset_id, id);
        }
        for text in [
            "Get 2023 NAIP from a saved source",
            "Find my paused 2023 NAIP download",
            "Get NASA NAIP 2023",
            "Find NAIP satellite imagery from 2023",
            "Compare Landsat and NAIP 2023",
            "Find NAIP 2022 via STAC",
            "Find 2023 NAIP imagery from ArcGIS",
            "Get NAIP imagery from 2023 via WMS",
            "Get WMTS aerial imagery from 2021",
            "Find NAIP Plus via WMS",
            "Get editable NAIP 2023",
            "Get editable 2023 NAIP roads",
        ] {
            assert!(s.catalog_propose(request(text)).is_err(), "{text}");
        }
        let mut wrong = request("Find NAIP STAC imagery from 2023");
        wrong.dataset_ids.push(IDS[1].into());
        assert!(s.catalog_propose(wrong).is_err());
        for (text, provider) in [
            ("Get WMTS NAIP imagery", "wmts"),
            ("Get a WMS aerial image", "wms"),
            ("Find NAIP imagery from ArcGIS", "arcgis"),
        ] {
            let p = s.catalog_propose(request(text)).unwrap();
            assert_eq!(p.filters.provider.as_deref(), Some(provider));
            assert!(
                p.candidates
                    .iter()
                    .all(|c| !IDS.contains(&c.dataset_id.as_str()))
            );
        }
        let mut wrong = request("Get WMTS NAIP imagery");
        wrong.dataset_ids.push(IDS[0].into());
        assert!(s.catalog_propose(wrong).is_err());
        let p = s
            .catalog_propose(request("Find satellite imagery from 2023"))
            .unwrap();
        assert!(
            p.candidates
                .iter()
                .any(|c| c.dataset_id.starts_with("stac."))
        );
        assert!(s.job_list().is_empty());
    }

    #[test]
    fn proposal_separates_literal_editions_from_the_subject() {
        let s = Session::new("Edition lookup");
        let missing = s
            .catalog_propose(request(&format!(
                "Show penguins from {}.",
                carto_catalog::OVERTURE_RELEASE
            )))
            .unwrap();
        assert!(missing.candidates.is_empty());
        assert_eq!(missing.unmatched, ["penguins"]);
        let mut req = request(&format!(
            "buildings_{}",
            carto_catalog::RETIRED_OVERTURE_RELEASE
        ));
        req.filters.availability = Some(carto_catalog::ListingStatus::Review);
        let found = s.catalog_propose(req).unwrap();
        assert_eq!(found.words, ["buildings"]);
        assert_eq!(found.candidates[0].dataset_id, "overture.buildings");
        assert!(found.candidates[0].release_review.is_some());
        assert!(s.job_list().is_empty());
    }

    #[test]
    fn retired_release_filters_agree_for_named_and_ranked_candidates() {
        let s = Session::new("Release review");
        let mut req = request(&format!(
            "Get buildings from {}.",
            carto_catalog::RETIRED_OVERTURE_RELEASE
        ));
        for named in [false, true] {
            if named {
                req.dataset_ids = vec!["overture.buildings".into()];
            }
            req.filters.availability = Some(carto_catalog::ListingStatus::Review);
            let proposal = s.catalog_propose(req.clone()).unwrap();
            assert_eq!(proposal.candidates.len(), 1);
            assert!(proposal.candidates[0].release_review.is_some());
            req.filters.availability = Some(carto_catalog::ListingStatus::Supported);
            let result = s.catalog_propose(req.clone());
            if named {
                assert!(result.is_err());
            } else {
                assert!(result.unwrap().candidates.is_empty());
            }
        }
        assert!(s.job_list().is_empty());
    }

    #[test]
    fn administrative_requests_keep_named_providers_separate_from_place_names() {
        use carto_catalog::boundary::{FULL, GADM, SIMPLIFIED};

        let s = Session::new("Administrative boundaries");
        let eligible = s
            .catalog_propose(request(
                "U.S. state boundaries for a commercial map named “GADM”",
            ))
            .unwrap();
        let ids = |p: &carto_catalog::CatalogProposal| {
            p.candidates
                .iter()
                .map(|c| c.dataset_id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(&eligible), [FULL, SIMPLIFIED]);
        let restricted = s
            .catalog_propose(request("GADM US state boundaries for a commercial map"))
            .unwrap();
        assert_eq!(ids(&restricted), [GADM, SIMPLIFIED]);
        assert!(!restricted.candidates[0].acquirable);

        for (text, id) in [
            (
                "Get 2024 US Census state boundaries at 1:20,000,000",
                "census.state-2024-20m",
            ),
            (
                "Get 2024 US TIGER state boundaries",
                "census.state-2024-tiger",
            ),
            (
                "Map US state boundaries with population and uncertainty",
                "census.state-2024-20m",
            ),
        ] {
            assert_eq!(
                ids(&s.catalog_propose(request(text)).unwrap()),
                [id],
                "{text}"
            );
        }
        for text in [
            "Compare GADM US state boundaries with TIGER",
            "Get Overture and gbOpen USA ADM1",
            "Get gbOpen USA ADM 3",
            "Get GADM using “token=PRIVATE”",
        ] {
            assert!(s.catalog_propose(request(text)).is_err(), "{text}");
        }
        assert!(s.job_list().is_empty());
    }

    #[test]
    fn retired_editions_cannot_be_replaced_by_world_or_watershed_defaults() {
        let mut s = Session::new("Release review");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(-111., 43.5, -110.6, 43.9))
            .unwrap();
        let old = carto_catalog::RETIRED_OVERTURE_RELEASE;
        let places = s
            .catalog_propose(request(&format!("Get global places from {old}")))
            .unwrap();
        assert!(places.natural_earth.is_none());
        assert_eq!(places.candidates.len(), 1);
        assert_eq!(places.candidates[0].dataset_id, "overture.places");
        assert!(places.candidates[0].release_review.is_some());

        let streams = s
            .catalog_propose(request(&format!(
                "Get editable streams in this watershed from {old}"
            )))
            .unwrap();
        assert!(streams.candidates.is_empty());

        let title = s
            .catalog_propose(request(&format!(
                "Get rivers for a world map named “{old}”"
            )))
            .unwrap();
        assert!(title.natural_earth.is_some());
        assert!(s.job_list().is_empty());
    }

    #[test]
    fn scene_proposals_preserve_the_reviewed_collection() {
        use carto_catalog::{LANDSAT_DATASET as LANDSAT, SENTINEL_C1_DATASET as C1};
        let _offline = carto_data::http::NetworkDenied::enter();
        let s = Session::new("Scene review");
        for (goal, wanted, other) in [
            ("Get the clearest image over my trail in July", C1, LANDSAT),
            ("Find Sentinel-2 scenes in July", C1, LANDSAT),
            ("Show Landsat here last summer", LANDSAT, C1),
        ] {
            let mut r = request(goal);
            let p = s.catalog_propose(r.clone()).unwrap();
            assert_eq!(p.candidates.len(), 1);
            assert_eq!(p.candidates[0].dataset_id, wanted);
            r.dataset_ids = vec![wanted.into()];
            assert!(s.catalog_propose(r.clone()).is_ok());
            r.dataset_ids = vec![other.into()];
            assert!(s.catalog_propose(r).is_err());
            let mut filtered = request(goal);
            filtered.filters.dataset_ids = vec![other.into()];
            assert!(s.catalog_propose(filtered).is_err());
        }
        for text in [
            "Get Sentinel-1 radar imagery",
            "Find Sentinel 5P scenes",
            "Show Landsat 5 imagery",
            "Compare Landsat-7 and Sentinel-2",
        ] {
            assert!(s.catalog_propose(request(text)).is_err(), "{text}");
        }
        for text in [
            "Get Sentinel-2 Collection 1",
            "Show Landsat 8 and 9",
            "Find Sentinel scenes 2026-07-01",
            "Show Landsat 5/1/2026",
            "Get Sentinel 1-7-2026",
            "Get Sentinel-2 over a park named “Landsat 5”",
        ] {
            assert!(s.catalog_propose(request(text)).is_ok(), "{text}");
        }
        let mut legacy = request("Get Sentinel-2 L2A");
        legacy.dataset_ids = vec!["stac.sentinel-2-l2a-01fccd95".into()];
        assert!(s.catalog_propose(legacy.clone()).is_ok());
        legacy.text = "Get Sentinel-2 Collection 1".into();
        assert!(s.catalog_propose(legacy).is_err());
        let mut both = request("Compare Landsat and Sentinel scenes");
        let p = s.catalog_propose(both.clone()).unwrap();
        assert_eq!(p.candidates.len(), 2);
        assert_eq!(p.candidates[0].dataset_id, LANDSAT);
        assert_eq!(p.candidates[1].dataset_id, C1);
        both.dataset_ids = vec![C1.into(), LANDSAT.into()];
        assert_eq!(s.catalog_propose(both.clone()).unwrap().candidates.len(), 2);
        both.dataset_ids = vec!["overture.transportation".into()];
        assert!(s.catalog_propose(both).is_err());
        assert!(s.job_list().is_empty());
    }

    #[test]
    fn quoted_names_do_not_select_a_district_or_provider() {
        let s = Session::new("Names");
        let text = r#"Get trails for the valley named "building outlines district""#;
        let p = s.catalog_propose(request(text)).unwrap();
        assert_eq!(p.text, text);
        assert!(!super::district_outlines(text));
        assert!(super::district_outlines(
            "Get building outlines for this district named ‘West’"
        ));
        for goal in [
            "Get a 1 m DEM for the area named “OpenTopography”",
            "Get a 1 m DEM for the area named “swissALTI3D”",
            "Get a 1 m DEM for MyOpenTopography",
            "Get a 1 m DEM for Open Topographyville",
        ] {
            let p = s.catalog_propose(request(goal)).unwrap();
            assert_eq!(p.text, goal);
            assert_eq!(p.candidates[0].dataset_id, "usgs.3dep-1m");
            assert!(
                p.candidates
                    .iter()
                    .all(|c| c.dataset_id != carto_catalog::opentopography::DATASET)
            );
        }
        let goal = r#"Get places for a world map named "An \"Overture\"""#;
        let p = s.catalog_propose(request(goal)).unwrap();
        assert_eq!(
            p.candidates[0].dataset_id,
            "natural-earth.ne_110m_populated_places"
        );
        let p = s
            .catalog_propose(request("Get rivers for a world map named “editable”"))
            .unwrap();
        assert_eq!(
            p.candidates[0].dataset_id,
            "natural-earth.ne_110m_rivers_lake_centerlines"
        );
        assert!(p.candidates[0].service_use.is_none());
        for name in ["`global roads`", "“Natural Earth roads”", "'world roads'"] {
            let goal = format!("Get trails for the valley named {name}");
            let p = s.catalog_propose(request(&goal)).unwrap();
            assert!(p.natural_earth.is_none());
        }
    }

    #[test]
    fn streamflow_requires_one_compatible_source_and_ignores_quoted_names() {
        let s = Session::new("Water");
        let named = s
            .catalog_propose(request(
                "Get rivers for a world map named “Streamflow last month”",
            ))
            .unwrap();
        assert!(named.natural_earth.is_some());
        for source in ["OSM", "HydroSHEDS", "Natural Earth", "Overture"] {
            let text = format!("Show {source} streamflow last month");
            assert!(s.catalog_propose(request(&text)).is_err(), "{text}");
        }
        let mut filtered = request("Get streamflow last month");
        filtered.filters.provider = Some("overture".into());
        assert!(s.catalog_propose(filtered).is_err());
        assert!(s.job_list().is_empty());
    }

    #[test]
    fn named_osm_keeps_its_region_and_does_not_substitute_another_source() {
        let mut s = Session::new("Regional PBF");
        s.set_crs("EPSG:4326").unwrap();
        s.set_view_extent(Bbox::new(-111., 43.5, -110.6, 43.9))
            .unwrap();
        for (goal, id) in [
            (
                "Get global OpenStreetMap roads",
                "osm.liechtenstein-streets",
            ),
            ("Get editable OSM streams", "osm.liechtenstein-water"),
            ("Get Geofabrik PBF trails", "osm.liechtenstein-trails"),
        ] {
            let p = s.catalog_propose(request(goal)).unwrap();
            assert!(p.natural_earth.is_none());
            assert_eq!(p.candidates.len(), 1, "{goal}");
            assert_eq!(p.candidates[0].dataset_id, id, "{goal}");
            assert!(!p.candidates[0].acquirable, "outside the PBF extent");
        }
        let mut conflict = request("Get editable OSM trails");
        conflict.dataset_ids.push("overture.transportation".into());
        assert!(s.catalog_propose(conflict).is_err());
        let p = s
            .catalog_propose(request("Get rivers for a world map named “OSM”"))
            .unwrap();
        assert!(p.natural_earth.is_some());
        assert!(s.job_list().is_empty());
    }

    #[test]
    fn global_overture_goals_keep_the_named_provider() {
        let s = Session::new("Global");
        for (goal, id) in [
            ("Get global Overture places", "overture.places"),
            ("Get global Overture roads", "overture.transportation"),
        ] {
            let mut query = request(goal);
            let found = s.catalog_propose(query.clone()).unwrap();
            assert!(found.natural_earth.is_none());
            assert_eq!(found.candidates[0].dataset_id, id);
            query.dataset_ids.push(id.into());
            let named = s.catalog_propose(query).unwrap();
            assert_eq!(named.candidates[0].dataset_id, id);
        }
        let mut conflict = request("Get Natural Earth places for a world map");
        conflict.dataset_ids.push("overture.places".into());
        assert!(s.catalog_propose(conflict).is_err());
        assert!(s.job_list().is_empty());
    }

    /// #362's acceptance in the engine: "Get trails and huts for this
    /// valley" searches, describes and plans Overture Places (huts) and
    /// Transportation (trails) for the map extent frozen at this revision,
    /// reports "valley" as unmatched, and sends nothing, opens no job and
    /// commits nothing.
    #[test]
    fn trails_and_huts_proposal_plans_places_and_transportation_and_sends_nothing() {
        let server = FaultServer::start();
        let mut s = session(&server);
        let revision = s.revision();
        let p = s
            .catalog_propose(request("Get trails and huts for this valley"))
            .unwrap();
        assert!(server.requests().is_empty(), "proposing sends nothing");
        assert!(s.job_list().is_empty(), "proposing opens no job");
        assert_eq!(s.revision(), revision);
        assert!(s.take_change_events().is_empty());
        assert_eq!(p.words, ["trails", "huts", "valley"]);
        assert_eq!(p.unmatched, ["valley"]);
        assert!(p.uncovered.is_empty() && p.not_searched.is_empty());
        assert_eq!(p.area_request, AreaKind::MapExtent);
        assert_eq!(p.area.frozen_at_revision, revision);
        assert_eq!(
            (p.area.crs.as_str(), p.area.axis_order.as_str()),
            ("EPSG:4326", "lon_lat")
        );
        assert_eq!(p.cached_on, "2026-10-21");
        let ids: Vec<&str> = p.candidates.iter().map(|c| c.dataset_id.as_str()).collect();
        assert_eq!(ids, ["overture.places", "overture.transportation"]);
        let [places, roads] = &p.candidates[..] else {
            panic!("{p:?}")
        };
        assert!(places.matched.iter().any(|m| m.term == "huts"));
        assert!(roads.matched.iter().any(|m| m.term == "trails"));
        for c in &p.candidates {
            assert!(c.acquirable, "{}: {:?}", c.dataset_id, c.blockers);
            assert_eq!(c.licence_status, carto_catalog::LicenceStatus::Known);
            assert!(c.attribution.is_some());
            assert!(c.destination.can_reveal_area);
            // An unknown estimate keeps its reason.
            assert!(c.estimates.features.is_explained());
            assert_eq!(c.plan_request.area, AreaKind::MapExtent);
        }
        // Equal inputs, equal proposal.
        assert_eq!(
            s.catalog_propose(request("Get trails and huts for this valley"))
                .unwrap(),
            p
        );
        assert!(server.requests().is_empty());
    }

    /// CAT-07: each candidate's plan request, planned again (as the catalog
    /// and `carto catalog plan` do), gives the same plan id; a later
    /// revision gives another.
    #[test]
    fn each_candidate_replans_to_its_plan_id() {
        let server = FaultServer::start();
        let mut s = session(&server);
        let p = s
            .catalog_propose(request("Get trails and huts for this valley"))
            .unwrap();
        for c in &p.candidates {
            let plan = s.catalog_plan(c.plan_request.clone()).unwrap();
            assert_eq!(plan.plan_id, c.plan_id, "{}", c.dataset_id);
            assert_eq!(plan.area, p.area);
            assert_eq!(plan.estimates, c.estimates);
            assert_eq!(plan.blockers, c.blockers);
        }
        // The catalog's own request for a selected dataset is the same.
        let app = PlanRequest {
            dataset_id: "overture.places".into(),
            area: AreaKind::MapExtent,
            clip: true,
            area_rule: Default::default(),
            layer_name: None,
            credential: Default::default(),
            zoom: None,
            service_options: None,
            ogc_imagery: None,
        };
        assert_eq!(app, p.candidates[0].plan_request);
        s.set_view_extent(Bbox::new(-110.9, 43.6, -110.6, 43.9))
            .unwrap();
        let later = s
            .catalog_propose(request("Get trails and huts for this valley"))
            .unwrap();
        assert_ne!(later.proposal_id, p.proposal_id);
        assert_ne!(later.candidates[0].plan_id, p.candidates[0].plan_id);
        assert!(server.requests().is_empty());
    }

    /// A request naming more data than three datasets hold: the words the
    /// chosen candidates leave out are `uncovered`, the words past the
    /// eight-word cap `not_searched`, so no requested word disappears.
    #[test]
    fn words_past_the_caps_are_reported_not_dropped() {
        let server = FaultServer::start();
        let s = session(&server);
        let p = s
            .catalog_propose(request(
                "Get roads, buildings, rivers and huts for this valley",
            ))
            .unwrap();
        assert_eq!(p.words, ["roads", "buildings", "rivers", "huts", "valley"]);
        assert_eq!(p.candidates.len(), 3, "{:?}", p.candidates);
        let covered = |w: &String| {
            p.candidates
                .iter()
                .any(|c| c.matched.iter().any(|m| &m.term == w))
        };
        for w in &p.words {
            let places = [covered(w), p.uncovered.contains(w), p.unmatched.contains(w)];
            assert_eq!(
                places.iter().filter(|x| **x).count(),
                1,
                "{w}: {places:?} in {p:?}"
            );
        }
        assert!(
            !p.uncovered.is_empty(),
            "four matched words, three datasets: {p:?}"
        );
        assert_eq!(p.unmatched, ["valley"]);
        let long = s
            .catalog_propose(request(
                "Get huts trails rivers lakes buildings countries ports airports railways glaciers",
            ))
            .unwrap();
        assert_eq!(long.words.len(), carto_catalog::PROPOSAL_MAX_WORDS);
        assert_eq!(long.not_searched, ["railways", "glaciers"]);
        assert!(server.requests().is_empty());
    }

    fn problem(e: SessionError) -> (String, String) {
        match e {
            SessionError::Validation(p) => (p[0].path.clone(), p[0].code.clone()),
            other => panic!("{other}"),
        }
    }

    #[test]
    fn proposal_refuses_bad_text_ids_and_areas_and_keeps_blockers() {
        let s = Session::new("Propose");
        for text in ["", "   ", &"x".repeat(501)] {
            let e = s.catalog_propose(request(text)).unwrap_err();
            assert_eq!(problem(e), ("/text".into(), "range".into()));
        }
        let ids = |ids: &[&str]| ProposalRequest {
            dataset_ids: ids.iter().map(|s| s.to_string()).collect(),
            ..request("huts")
        };
        let e = s
            .catalog_propose(ids(&[
                "overture.places",
                "overture.buildings",
                "overture.transportation",
                "overture.land_cover",
            ]))
            .unwrap_err();
        assert_eq!(problem(e), ("/dataset_ids".into(), "range".into()));
        let e = s
            .catalog_propose(ids(&["overture.places", "overture.places"]))
            .unwrap_err();
        assert_eq!(problem(e), ("/dataset_ids/1".into(), "conflict".into()));
        let e = s.catalog_propose(ids(&["nope.none"])).unwrap_err();
        assert_eq!(
            problem(e),
            ("/dataset_ids/0".into(), "missing_target".into())
        );
        // Named datasets are planned in the order given; a licence to check
        // stays a blocker.
        let p = s
            .catalog_propose(ids(&["overture.land_cover", "overture.places"]))
            .unwrap();
        let named: Vec<&str> = p.candidates.iter().map(|c| c.dataset_id.as_str()).collect();
        assert_eq!(named, ["overture.land_cover", "overture.places"]);
        assert!(
            p.candidates[0].matched.is_empty(),
            "no word matched land cover"
        );
        assert!(!p.candidates[0].acquirable);
        assert!(matches!(
            p.candidates[0].blockers[0],
            Blocker::LicenceToCheck { .. }
        ));
        // No content word: no search and no candidate, the area still frozen.
        let p = s
            .catalog_propose(request("get the data for this map"))
            .unwrap();
        assert!(p.words.is_empty() && p.candidates.is_empty() && p.unmatched.is_empty());
        assert!(p.uncovered.is_empty() && p.not_searched.is_empty());
        // A view snapshot reaching beyond the map projection's world (a
        // corner past it, not all of it) is refused as a plan's is.
        let mut s = Session::new("Propose");
        s.set_crs("EPSG:4326").unwrap();
        let e = s
            .catalog_propose(ProposalRequest {
                area: AreaKind::CurrentView {
                    extent: Bbox::new(170.0, 80.0, 200.0, 100.0),
                },
                ..request("huts")
            })
            .unwrap_err();
        assert_eq!(problem(e).0, "/view_extent");
    }
}
