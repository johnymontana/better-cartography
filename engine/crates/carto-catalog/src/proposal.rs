//! A catalog plan proposal (#362, CAT-07): what the assistant offers for a
//! request such as "Get trails and huts for this valley", and what
//! `carto catalog propose` prints for the same request.
//!
//! A proposal is an inspection. It searches the bundled descriptors with the
//! request's content words, chooses up to [`PROPOSAL_MAX_CANDIDATES`]
//! datasets that between them cover the most words, and plans each for one
//! area frozen at the document's revision. It sends nothing, starts no job
//! and commits nothing: Add stays a separate network job the user starts in
//! the catalog. Each candidate carries the `PlanRequest` it was planned with
//! and the plan's id, so the catalog (or `carto catalog plan`) planning the
//! same dataset for the same area at the same revision gives the same id.
//!
//! The word filter here is the engine's; the app's keyword interpreter
//! (#777) turns typed sentences into chips and is not consulted. No word is
//! dropped silently or replaced by a guess: a word no bundled descriptor
//! matches is reported as `unmatched`, a word some dataset matches but no
//! proposed candidate covers (the three-dataset cap) as `uncovered`, and a
//! content word past the eight-word cap as `not_searched`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::area::{Area, AreaKind};
use crate::catalog::{MatchReason, SearchHit};
use crate::descriptor::{DatasetDescriptor, Geometry, LicenceStatus, NetworkDisclosure};
use crate::plan::{AcquisitionPlan, Blocker, CredentialRef, Estimates, PlanRequest};
use crate::search::search_words;

/// The most datasets one proposal plans (as a comparison holds at most
/// three, CAT-01).
pub const PROPOSAL_MAX_CANDIDATES: usize = 3;
/// The longest request text, in characters.
pub const PROPOSAL_MAX_TEXT: usize = 500;
/// The most content words searched: as many as the catalog's Category chip
/// holds (`CatalogQueryInterpretation.maxCategories`).
pub const PROPOSAL_MAX_WORDS: usize = 8;

/// Words that say nothing about which data: articles, prepositions, area
/// phrases ("this", "current", "view", "map", "along", "route", "selected")
/// and request verbs ("get", "find", "fetch", "add"). A word left after
/// them that no descriptor matches ("valley") is `unmatched`.
pub const PROPOSAL_STOP_WORDS: &[&str] = &[
    "a",
    "about",
    "across",
    "add",
    "all",
    "along",
    "also",
    "an",
    "and",
    "any",
    "area",
    "around",
    "as",
    "at",
    "be",
    "bring",
    "by",
    "can",
    "corridor",
    "could",
    "current",
    "data",
    "dataset",
    "datasets",
    "download",
    "editable",
    "every",
    "extent",
    "fetch",
    "find",
    "for",
    "from",
    "get",
    "give",
    "here",
    "i",
    "import",
    "in",
    "inside",
    "into",
    "is",
    "it",
    "layer",
    "layers",
    "let",
    "list",
    "load",
    "map",
    "maps",
    "me",
    "my",
    "near",
    "need",
    "of",
    "on",
    "only",
    "or",
    "our",
    "over",
    "please",
    "plus",
    "polygon",
    "region",
    "route",
    "selected",
    "selection",
    "shape",
    "show",
    "some",
    "source",
    "sources",
    "that",
    "the",
    "their",
    "there",
    "these",
    "this",
    "those",
    "to",
    "us",
    "view",
    "visible",
    "want",
    "we",
    "where",
    "which",
    "whole",
    "with",
    "within",
    "would",
    "you",
    "your",
];

/// What a proposal is asked for: the request in words, the area every
/// candidate is planned for, and optionally the datasets to plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProposalRequest {
    /// The request as the user wrote it (1 to 500 characters).
    pub text: String,
    pub area: AreaKind,
    /// Up to three `<provider>.<product>` ids to plan, in this order;
    /// empty chooses them from the search.
    #[serde(default)]
    pub dataset_ids: Vec<String>,
    #[serde(default)]
    pub filters: crate::SearchFilters,
}

/// A proposed set of acquisition plans, none of them run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CatalogProposal {
    /// Intended print scale, independent layer edition and alternatives.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub natural_earth: Option<crate::natural_earth::NaturalEarthComparison>,
    /// Lowercase hex SHA-256 of `{area, candidates (their plan ids), text,
    /// words}` ([`proposal_id`]).
    pub proposal_id: String,
    /// The request text, verbatim.
    pub text: String,
    /// The content words searched, in the request's order.
    pub words: Vec<String>,
    /// The words no bundled descriptor matched.
    pub unmatched: Vec<String>,
    /// The words a bundled dataset matched that no candidate covers: its
    /// dataset was left out by the three-dataset cap (or by the named
    /// `dataset_ids`). The catalog search still lists it.
    pub uncovered: Vec<String>,
    /// The content words past the eight-word cap, in order: never
    /// searched.
    pub not_searched: Vec<String>,
    /// The area as requested: what the catalog's Area chip is set to.
    pub area_request: AreaKind,
    /// The area frozen once, at this revision; every candidate's plan has
    /// it.
    pub area: Area,
    /// The bundle date of the descriptors searched.
    pub cached_on: String,
    /// The datasets planned, best first; empty when no word matched.
    pub candidates: Vec<ProposalCandidate>,
    #[serde(default)]
    pub filters: crate::SearchFilters,
}

/// One dataset of a proposal: what it is, why it matched, and its plan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProposalCandidate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary: Option<crate::boundary::BoundaryEdition>,
    pub dataset_id: String,
    pub title: String,
    pub provider_name: String,
    pub geometry: Geometry,
    /// Trusted interpretation from the descriptor kind, never provider text.
    /// A plan alone cannot establish snapshot completeness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_use: Option<String>,
    /// A source description, the requested subset and limits, or offline eligibility and join advice.
    pub summary: String,
    /// Native resolution or source scale, as the descriptor states it.
    pub detail: Option<String>,
    /// Which fields matched which words; empty for a dataset named by id
    /// that no word matched.
    pub matched: Vec<MatchReason>,
    /// Exactly what `catalog.acquisition.preview`, `Engine.catalog_plan`
    /// and `carto catalog plan` take to make this plan.
    pub plan_request: PlanRequest,
    /// The plan's id: equal to the id of the same request planned at the
    /// same revision.
    pub plan_id: String,
    pub release_id: String,
    pub release_pinned: bool,
    pub licence_status: LicenceStatus,
    pub licence_name: Option<String>,
    /// The credit a map using the data must show.
    pub attribution: Option<String>,
    pub credential: CredentialRef,
    /// Where acquiring would connect and what it would send.
    pub destination: NetworkDisclosure,
    pub estimates: Estimates,
    pub acquirable: bool,
    /// The plan's blockers, verbatim: proposing clears none.
    pub blockers: Vec<Blocker>,
    /// An older edition requested here or saved in this map is no longer published.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_review: Option<crate::OvertureReleaseReview>,
}

impl ProposalCandidate {
    /// Limit the separate review line to local, engine-authored guidance.
    /// A connected service's abstract may contain arbitrary provider text.
    pub fn review_text(&self) -> Option<&str> {
        let text = match self.dataset_id.as_str() {
            crate::swiss::ID => self.detail.as_deref()?,
            id if crate::naip::IDS.contains(&id) => self.detail.as_deref()?,
            crate::opentopography::DATASET => &self.summary,
            id if id.starts_with("census.") => &self.summary,
            _ => return None,
        };
        (!text.is_empty() && text.len() <= 2048 && !text.chars().any(char::is_control))
            .then_some(text)
    }

    /// `d` with its plan, made from `request`.
    pub fn new(
        d: &DatasetDescriptor,
        matched: Vec<MatchReason>,
        request: PlanRequest,
        plan: &AcquisitionPlan,
    ) -> ProposalCandidate {
        ProposalCandidate {
            boundary: d.boundary.clone(),
            dataset_id: d.id.clone(),
            title: d.title.clone(),
            provider_name: d.provider_name.clone(),
            geometry: d.geometry,
            service_use: match d.service.as_ref().map(|e| e.kind) {
                Some(crate::ServiceKind::Wfs | crate::ServiceKind::OgcFeatures) => Some(
                    "Editable features · completeness unknown until Add checks every page".into(),
                ),
                Some(crate::ServiceKind::Wms | crate::ServiceKind::Wmts) => {
                    Some("Display reference only · no editable features".into())
                }
                _ => None,
            },
            summary: d.summary.clone(),
            detail: d.detail.clone(),
            matched,
            plan_request: request,
            plan_id: plan.plan_id.clone(),
            release_id: plan.release.id.clone(),
            release_pinned: plan.release.pinned,
            licence_status: plan.licence.status,
            licence_name: plan.licence.name.clone(),
            attribution: plan.attribution.clone(),
            credential: plan.credential.clone(),
            destination: plan.destination.clone(),
            estimates: plan.estimates.clone(),
            acquirable: plan.acquirable,
            blockers: plan.blockers.clone(),
            release_review: None,
        }
    }
}

/// “Editable” is a delivery constraint, even after the content word cap.
pub fn wants_editable_features(text: &str) -> bool {
    search_words(text).iter().any(|word| word == "editable")
}

/// Every content word of `text`: lowercase, split as the catalog search
/// splits them, without [`PROPOSAL_STOP_WORDS`] and words without a letter,
/// each once, in order.
fn content_words(text: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for word in search_words(text) {
        if PROPOSAL_STOP_WORDS.contains(&word.as_str())
            || !word.chars().any(char::is_alphabetic)
            || words.contains(&word)
        {
            continue;
        }
        words.push(word);
    }
    words
}

/// The content words of `text` that are searched: the first
/// [`PROPOSAL_MAX_WORDS`] of them.
pub fn proposal_words(text: &str) -> Vec<String> {
    let mut words = content_words(text);
    words.truncate(PROPOSAL_MAX_WORDS);
    words
}

/// The content words of `text` past [`PROPOSAL_MAX_WORDS`], in order: a
/// proposal reports them as `not_searched` rather than drop them.
pub fn unsearched_words(text: &str) -> Vec<String> {
    content_words(text)
        .into_iter()
        .skip(PROPOSAL_MAX_WORDS)
        .collect()
}

/// The hits a proposal plans, from `hits` in search order: each one taken
/// matches a word no earlier one did, until every matched word is covered
/// or `max` are taken. A request for "trails and huts" takes Overture
/// Places (huts) and Transportation (trails), not two datasets of huts.
pub fn choose_candidates(hits: &[SearchHit], max: usize) -> Vec<&SearchHit> {
    let mut covered: Vec<&str> = Vec::new();
    let mut chosen = Vec::new();
    for hit in hits {
        if chosen.len() == max {
            break;
        }
        let new: Vec<&str> = hit
            .matched
            .iter()
            .map(|m| m.term.as_str())
            .filter(|t| !covered.contains(t))
            .collect();
        if new.is_empty() {
            continue;
        }
        covered.extend(new);
        chosen.push(hit);
    }
    chosen
}

/// The words of `words` that no hit of `hits` matched, in order.
pub fn unmatched_words(words: &[String], hits: &[SearchHit]) -> Vec<String> {
    words
        .iter()
        .filter(|w| !hits.iter().any(|h| h.matched.iter().any(|m| &m.term == *w)))
        .cloned()
        .collect()
}

/// The words of `words` that some hit of `hits` matched but no reason of
/// `chosen` (the candidates' matches) covers, in order.
pub fn uncovered_words(
    words: &[String],
    hits: &[SearchHit],
    chosen: &[MatchReason],
) -> Vec<String> {
    words
        .iter()
        .filter(|w| hits.iter().any(|h| h.matched.iter().any(|m| &m.term == *w)))
        .filter(|w| !chosen.iter().any(|m| &m.term == *w))
        .cloned()
        .collect()
}

/// The id of a proposal: the lowercase hex SHA-256 of the compact JSON of
/// `{"area":…,"candidates":[plan ids],"text":…,"words":[…]}`, keys sorted.
pub fn proposal_id(text: &str, words: &[String], area: &Area, plan_ids: &[&str]) -> String {
    let canonical = serde_json::json!({
        "area": area,
        "candidates": plan_ids,
        "text": text,
        "words": words,
    });
    let text = serde_json::to_string(&canonical).expect("canonical JSON serializes");
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Catalog, SearchRequest};

    fn search(words: &[String]) -> Vec<SearchHit> {
        Catalog::bundled()
            .search(
                &SearchRequest {
                    filters: Default::default(),
                    cursor: None,
                    text: words.join(" "),
                    area: None,
                    limit: crate::MAX_SEARCH_LIMIT,
                    offset: 0,
                },
                None,
            )
            .unwrap()
            .hits
    }

    #[test]
    fn proposal_words_drop_stop_words_and_keep_the_rest_in_order() {
        assert_eq!(
            proposal_words("Get trails and huts for this valley"),
            ["trails", "huts", "valley"]
        );
        assert_eq!(
            proposal_words("Find huts, viewpoints and water along the route in the current view"),
            ["huts", "viewpoints", "water"]
        );
        // Each word once, no digits-only words, the split the search uses.
        assert_eq!(
            proposal_words("Huts HUTS 2026 sentinel-2"),
            ["huts", "sentinel"]
        );
        assert!(proposal_words("get the data for this map").is_empty());
        let many = (0..20)
            .map(|i| format!("w{i}x"))
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(proposal_words(&many).len(), PROPOSAL_MAX_WORDS);
        // The words past the cap are kept apart, in order, never dropped.
        assert_eq!(
            unsearched_words(&many),
            (PROPOSAL_MAX_WORDS..20)
                .map(|i| format!("w{i}x"))
                .collect::<Vec<_>>()
        );
        assert!(unsearched_words("Get trails and huts for this valley").is_empty());
    }

    #[test]
    fn editable_trails_prioritize_the_reviewable_pbf() {
        let catalog = Catalog::bundled();
        let query = "editable trails here";
        let words = proposal_words(query);
        assert_eq!(words, ["trails"]);
        for (area, expected) in [
            (
                crate::tests::area(9.50, 47.1, 9.55, 47.15),
                "osm.liechtenstein-trails",
            ),
            (
                crate::tests::area(-111.0, 43.5, -110.6, 43.9),
                "overture.transportation",
            ),
            (
                crate::tests::area(9.3, 47.1, 9.55, 47.15),
                "overture.transportation",
            ),
        ] {
            let hits = catalog.proposal_hits_for(
                &words,
                &Default::default(),
                &area,
                &[],
                wants_editable_features(query),
            );
            let chosen = choose_candidates(&hits, PROPOSAL_MAX_CANDIDATES);
            assert_eq!(chosen.len(), 1);
            assert_eq!(chosen[0].dataset_id, expected, "{:?}", area.bounds);
        }
    }

    #[test]
    fn editable_proposals_keep_explicit_osm_terms_and_named_local_ids() {
        let catalog = Catalog::bundled();
        let area = crate::tests::area(-111.0, 43.5, -110.6, 43.9);
        let regional = "osm.liechtenstein-trails";
        for text in ["editable OSM trails", "PBF trails", "OpenStreetMap trails"] {
            let words = proposal_words(text);
            assert_eq!(search(&words)[0].dataset_id, regional);
            let hits = catalog.proposal_hits_for(
                &words,
                &Default::default(),
                &area,
                &[],
                wants_editable_features(text),
            );
            assert_eq!(hits[0].dataset_id, regional);
        }

        // A host-supplied local ID must keep its matching evidence even if
        // a regional PBF already matched the same word.
        let mut local = catalog.describe(regional).unwrap().clone();
        local.provider_id = crate::osm::LOCAL.into();
        local.product = "trails".into();
        local.id = "osm-local.trails".into();
        let catalog = Catalog::from_bundle(crate::DescriptorBundle {
            include_census: false,
            include_hydrosheds: false,
            schema_version: crate::BUNDLE_SCHEMA_VERSION,
            cached_on: catalog.cached_on().into(),
            descriptors: vec![catalog.describe(regional).unwrap().clone(), local],
        })
        .unwrap();
        let hits = catalog.proposal_hits_for(
            &proposal_words("editable trails"),
            &Default::default(),
            &crate::tests::area(9.50, 47.1, 9.55, 47.15),
            &["osm-local.trails".into()],
            true,
        );
        assert!(
            hits.iter().any(|h| h.dataset_id == "osm-local.trails"
                && h.matched.iter().any(|m| m.term == "trails"))
        );
    }

    #[test]
    fn candidates_cover_the_words_without_repeating_one() {
        let words = proposal_words("Get trails and huts for this valley");
        let hits = search(&words);
        let chosen: Vec<&str> = choose_candidates(&hits, PROPOSAL_MAX_CANDIDATES)
            .iter()
            .map(|h| h.dataset_id.as_str())
            .collect();
        assert_eq!(chosen, ["overture.places", "overture.transportation"]);
        assert_eq!(unmatched_words(&words, &hits), ["valley"]);
        // Three datasets of places cover one word: only the first is taken.
        let words = proposal_words("places");
        let hits = search(&words);
        assert!(hits.len() >= 3);
        assert_eq!(choose_candidates(&hits, PROPOSAL_MAX_CANDIDATES).len(), 1);
        // The cap holds.
        let words = proposal_words("huts trails rivers lakes buildings countries");
        let hits = search(&words);
        assert_eq!(choose_candidates(&hits, 2).len(), 2);
        assert_eq!(choose_candidates(&hits, PROPOSAL_MAX_CANDIDATES).len(), 3);
        // No hit, no candidate.
        assert!(choose_candidates(&[], PROPOSAL_MAX_CANDIDATES).is_empty());
    }

    /// Four or more matched words and three datasets: a word whose dataset
    /// the cap left out is `uncovered`, not lost between `unmatched` and the
    /// candidates.
    #[test]
    fn words_the_chosen_candidates_do_not_cover_are_reported() {
        let words = proposal_words("huts trails rivers lakes buildings countries");
        let hits = search(&words);
        let chosen = choose_candidates(&hits, PROPOSAL_MAX_CANDIDATES);
        assert_eq!(chosen.len(), PROPOSAL_MAX_CANDIDATES);
        let reasons: Vec<MatchReason> = chosen.iter().flat_map(|h| h.matched.clone()).collect();
        let uncovered = uncovered_words(&words, &hits, &reasons);
        let unmatched = unmatched_words(&words, &hits);
        assert!(!uncovered.is_empty(), "six words, three datasets");
        // Every word is accounted for exactly once.
        for w in &words {
            let covered = reasons.iter().any(|m| &m.term == w);
            let places = [covered, uncovered.contains(w), unmatched.contains(w)];
            assert_eq!(places.iter().filter(|p| **p).count(), 1, "{w}: {places:?}");
        }
        // Everything chosen covers everything: nothing is uncovered.
        let all: Vec<MatchReason> = hits.iter().flat_map(|h| h.matched.clone()).collect();
        assert!(uncovered_words(&words, &hits, &all).is_empty());
    }
}
