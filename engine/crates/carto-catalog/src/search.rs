//! Offline search shared by Catalog, proposal generation and interpretation.
//! Build the postings once for an immutable descriptor set. Only estimate and
//! clone the requested page or the few rows needed to explain a proposal.
use std::collections::{BTreeMap, HashMap};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::catalog::{qualify_for_shape, tokens};
use crate::{
    Area, Catalog, Coverage, DatasetDescriptor, Geometry, LicenceStatus, MAX_SEARCH_LIMIT,
    MatchReason, Provider, SearchHit, SearchPage, SearchRequest,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SearchRole {
    Elevation,
    Imagery,
    Services,
    NaturalEarth,
    Acs,
    AdministrativeBoundaries,
    Vector,
    /// The small built-in index used for the sidebar, never connected services.
    Bundled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ListingStatus {
    /// No build or rights restriction recorded. Always consult the actual plan.
    Supported,
    Blocked,
    Review,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CoverageMatch {
    NoArea,
    Contains,
    Partial,
    Outside,
    Unknown,
}

fn coverage(d: &DatasetDescriptor, area: Option<&Area>) -> CoverageMatch {
    let Some(area) = area else {
        return CoverageMatch::NoArea;
    };
    match &d.coverage {
        Coverage::Global => CoverageMatch::Contains,
        Coverage::Bounds(b) if b.contains(&area.bounds) => CoverageMatch::Contains,
        Coverage::Bounds(b) if b.intersects(&area.bounds) => CoverageMatch::Partial,
        Coverage::Bounds(_) => CoverageMatch::Outside,
        Coverage::Described(_) => CoverageMatch::Unknown,
    }
}

fn retired_match(d: &DatasetDescriptor, requested_retired: bool) -> bool {
    requested_retired
        && crate::OvertureReleaseReview::for_release(d, crate::RETIRED_OVERTURE_RELEASE).is_some()
}

fn listing(d: &DatasetDescriptor, retired: bool) -> ListingStatus {
    if d.unavailable.is_some()
        || (d.provider_id == crate::USGS_PROVIDER_ID
            && crate::three_dep_product(&d.product).is_some_and(|p| !p.addable))
    {
        ListingStatus::Blocked
    } else if retired
        || d.licence.status != LicenceStatus::Known
        || d.id == crate::LANDSAT_DATASET
        || d.provider_id == "naip"
    {
        ListingStatus::Review
    } else {
        ListingStatus::Supported
    }
}

/// All specified filters must match. Dates refer to the release, never the
/// observation time. An unknown release date or footprint cannot prove a match.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct SearchFilters {
    pub role: Option<SearchRole>,
    pub provider: Option<String>,
    #[schemars(length(max = 3))]
    pub dataset_ids: Vec<String>,
    pub intersects_area: bool,
    pub released_since: Option<String>,
    pub released_until: Option<String>,
    pub rights: Option<LicenceStatus>,
    pub availability: Option<ListingStatus>,
}

impl SearchFilters {
    pub fn validate(&self, area: Option<&Area>) -> Result<(), &'static str> {
        if self.intersects_area && area.is_none() {
            return Err("choose one supported area to filter by footprint");
        }
        if self.provider.as_ref().is_some_and(|id| {
            id.is_empty()
                || !id
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        }) {
            return Err("use a provider ID, such as natural-earth or usgs");
        }
        if self.dataset_ids.len() > 3 || self.dataset_ids.iter().any(|id| !crate::is_dataset_id(id))
        {
            return Err("choose at most three valid dataset IDs");
        }
        for date in [&self.released_since, &self.released_until]
            .into_iter()
            .flatten()
        {
            if date.len() != 10
                || crate::stac::validate_datetime(&format!("{date}T00:00:00Z")).is_err()
            {
                return Err("release dates must be YYYY-MM-DD");
            }
        }
        if matches!((&self.released_since,&self.released_until),(Some(start),Some(end)) if start > end)
        {
            return Err("release start must not follow release end");
        }
        Ok(())
    }

    pub fn matches(&self, d: &DatasetDescriptor, area: Option<&Area>) -> bool {
        self.matches_for_request(d, area, false)
    }

    /// Explicitly named candidates must pass the same edition-aware
    /// availability check as ranked results.
    pub fn matches_for_request(
        &self,
        d: &DatasetDescriptor,
        area: Option<&Area>,
        requested_retired: bool,
    ) -> bool {
        let retired = retired_match(d, requested_retired);
        (!requested_retired || retired) && self.matches_listing(d, area, listing(d, retired))
    }

    fn matches_listing(
        &self,
        d: &DatasetDescriptor,
        area: Option<&Area>,
        status: ListingStatus,
    ) -> bool {
        let role = match self.role {
            Some(SearchRole::Elevation) => is_elevation_listing(d),
            Some(SearchRole::Imagery) => {
                d.provider_id == crate::STAC_PROVIDER_ID || d.provider_id == "naip"
            }
            Some(SearchRole::Services) => matches!(
                d.provider_id.as_str(),
                "wms" | "wmts" | "wfs" | "ogc-features" | "arcgis"
            ),
            Some(SearchRole::NaturalEarth) => d.provider_id == crate::NATURAL_EARTH_PROVIDER_ID,
            Some(SearchRole::Acs) => {
                crate::census::archive(&d.id).is_some_and(crate::acs::compatible_boundary)
            }
            Some(SearchRole::AdministrativeBoundaries) => d.boundary.is_some(),
            Some(SearchRole::Vector) => !matches!(d.geometry, Geometry::Raster { .. }),
            Some(SearchRole::Bundled) => Catalog::bundled()
                .describe(&d.id)
                .is_some_and(|trusted| trusted.title == d.title),
            None => true,
        };
        role && self.provider.as_ref().is_none_or(|p| p == &d.provider_id)
            && (self.dataset_ids.is_empty() || self.dataset_ids.contains(&d.id))
            && (!self.intersects_area
                || matches!(
                    coverage(d, area),
                    CoverageMatch::Contains | CoverageMatch::Partial
                ))
            && self.rights.is_none_or(|r| r == d.licence.status)
            && self.availability.is_none_or(|a| a == status)
            && self
                .released_since
                .as_ref()
                .is_none_or(|min| d.release.date.as_ref().is_some_and(|date| date >= min))
            && self
                .released_until
                .as_ref()
                .is_none_or(|max| d.release.date.as_ref().is_some_and(|date| date <= max))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SearchError {
    #[error("{0}")]
    Filters(&'static str),
    #[error("search accepts up to 64 distinct terms and 4096 bytes")]
    Text,
    #[error("invalid, stale or conflicting cursor. Restart the search")]
    Cursor,
}

/// Join spaced metric units for both search and the Assistant. Only actual
/// elevation facts generate indexed metre terms, never map scales like 1:10m.
pub(crate) fn search_words(text: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for word in tokens(text) {
        if matches!(word.as_str(), "m" | "meter" | "meters" | "metre" | "metres")
            && let Some(n) = words.last_mut()
            && n.bytes().all(|b| b.is_ascii_digit())
        {
            n.push('m');
            continue;
        }
        words.push(word);
    }
    words
}

const FIELDS: [&str; 7] = [
    "title",
    "product",
    "provider_name",
    "keywords",
    "columns",
    "geometry",
    "native_resolution_m",
];

#[derive(Default)]
pub(crate) struct SearchIndex {
    postings: HashMap<String, Vec<(usize, u8)>>,
    revision: String,
}

impl SearchIndex {
    pub(crate) fn new(providers: &[Box<dyn Provider>]) -> Self {
        let mut index = Self::default();
        let mut digest = Sha256::new();
        for (row, d) in providers.iter().flat_map(|p| p.descriptors()).enumerate() {
            // A cursor is a position within this exact descriptor snapshot.
            serde_json::to_writer(&mut digest, d).expect("descriptor serializes");
            let mut add = |field: usize, word: String| {
                let list = index.postings.entry(word).or_default();
                if let Some((last, fields)) = list.last_mut()
                    && *last == row
                {
                    *fields |= 1 << field;
                } else {
                    list.push((row, 1 << field));
                }
            };
            for (i, value) in [&d.title, &d.product, &d.provider_name].iter().enumerate() {
                for word in tokens(value) {
                    add(i, word)
                }
            }
            for word in d.keywords.iter().flat_map(|k| tokens(k)) {
                add(3, word)
            }
            for word in d.columns.iter().flat_map(|c| tokens(&c.name)) {
                add(4, word)
            }
            add(5, d.geometry.word().into());
            if let Some(m) = d.elevation.as_ref().and_then(|e| e.native_resolution_m) {
                add(6, format!("{m}m"));
            }
        }
        index.revision = format!("{:x}", digest.finalize());
        index
    }
}

struct Ranked<'a> {
    descriptor: &'a DatasetDescriptor,
    provider: &'a dyn Provider,
    // One bit per query term in each field. No descriptor clones while ranking.
    fields: [u64; FIELDS.len()],
    matched: u64,
    listing: ListingStatus,
    retired: bool,
    rank: (bool, u32, bool, bool, bool, u32, u32, bool, bool, bool, u8),
}

impl Ranked<'_> {
    fn hit(&self, words: &[String], area: Option<&Area>) -> SearchHit {
        let d = self.descriptor;
        let mut matched = Vec::new();
        for (field, mask) in FIELDS.iter().zip(self.fields) {
            for (i, term) in words.iter().enumerate() {
                if mask & (1 << i) != 0 {
                    matched.push(MatchReason {
                        field: (*field).into(),
                        term: term.clone(),
                    });
                }
            }
        }
        let mut estimates = self.provider.estimate(d, area);
        if let Some(area) = area {
            qualify_for_shape(&mut estimates, area)
        }
        SearchHit {
            dataset_id: d.id.clone(),
            title: d.title.clone(),
            provider_name: d.provider_name.clone(),
            geometry: d.geometry,
            licence_status: d.licence.status,
            licence_name: d.licence.name.clone(),
            credential: d.credential.clone(),
            release_id: d.release.id.clone(),
            estimates,
            matched,
            score: self.fields.iter().filter(|&&mask| mask != 0).count() as u32,
            unavailable: d.unavailable.clone(),
            coverage_match: coverage(d, area),
            listing: self.listing,
        }
    }
}

// Eligibility belongs in Elevation even though the upstream grid and
// its vertical reference are unverified and cannot be used as terrain.
fn is_elevation_listing(d: &DatasetDescriptor) -> bool {
    d.elevation.is_some() || d.id == crate::opentopography::DATASET
}

fn collection(d: &DatasetDescriptor) -> &str {
    match d.provider_id.as_str() {
        crate::OVERTURE_PROVIDER_ID => &d.id,
        crate::NATURAL_EARTH_PROVIDER_ID => "natural-earth",
        _ if d.boundary.is_some() => "administrative-boundaries",
        _ if is_elevation_listing(d) => "elevation",
        _ => "other",
    }
}

impl Catalog {
    fn ranked(
        &self,
        words: &[String],
        filters: &SearchFilters,
        area: Option<&Area>,
        edition: Option<&str>,
    ) -> Vec<Ranked<'_>> {
        let requested_retired = edition == Some(crate::RETIRED_OVERTURE_RELEASE);
        let count = self.providers.iter().map(|p| p.descriptors().len()).sum();
        let mut masks = vec![[0u64; FIELDS.len()]; count];
        let mut provider_words = 0u64;
        for (i, word) in words.iter().enumerate() {
            let mut apply = |term: &str| {
                if let Some(postings) = self.index.postings.get(term) {
                    for &(row, mut fields) in postings {
                        if fields & (1 << 2) != 0 {
                            provider_words |= 1 << i;
                        }
                        while fields != 0 {
                            masks[row][fields.trailing_zeros() as usize] |= 1 << i;
                            fields &= fields - 1;
                        }
                    }
                }
            };
            apply(word);
            if word.len() > 2 {
                for suffix in ["s", "es"] {
                    if let Some(term) = word.strip_suffix(suffix) {
                        apply(term);
                    }
                    apply(&format!("{word}{suffix}"));
                }
            }
            match word.as_str() {
                // Preserve the original search term in the match reason.
                "image" | "images" => apply("imagery"),
                "país" | "países" | "paises" => apply("countries"),
                "límites" | "limites" => apply("boundaries"),
                "río" | "ríos" | "rios" => apply("rivers"),
                "gebäude" => apply("buildings"),
                "s2" => apply("sentinel"),
                "elevations" | "height" => apply("elevation"),
                "hydrology" => apply("hydrography"),
                _ => {}
            }
        }
        // A single verified region should not displace worldwide trails
        // for generic requests without matching geography.
        let wants_osm = words.iter().any(|w| {
            matches!(
                w.as_str(),
                "osm" | "editable" | "openstreetmap" | "pbf" | "geofabrik" | "liechtenstein"
            )
        });
        let imagery = words
            .iter()
            .any(|w| matches!(w.as_str(), "imagery" | "satellite"));
        // A match on the generic word "imagery" must not turn a
        // satellite-only query into an offer of aerial photography.
        let satellite_only = words.iter().any(|w| w == "satellite")
            && !words
                .iter()
                .any(|w| matches!(w.as_str(), "aerial" | "naip"));
        // A title containing "and" or "the" is not evidence for a
        // subject. Keep literal one-word and connector-only searches.
        let mut subjects = 0u64;
        let mut topics = 0u64;
        let mut qualifiers = 0u64;
        for (i, term) in words.iter().enumerate() {
            if !crate::PROPOSAL_STOP_WORDS.contains(&term.as_str())
                && !matches!(
                    term.as_str(),
                    "historical" | "historic" | "latest" | "recent"
                )
            {
                subjects |= 1 << i;
                // Coverage and timeliness describe the requested data. They
                // cannot by themselves identify its subject. Keep standalone
                // column searches such as Res_time distinct from "real time".
                if matches!(
                    term.as_str(),
                    "global" | "worldwide" | "regional" | "local" | "realtime"
                ) {
                    qualifiers |= 1 << i;
                }
                if term == "time" && i > 0 && words[i - 1] == "real" {
                    qualifiers |= 3 << (i - 1);
                }
                // A request to list a provider's offerings has no extra topic.
                if !matches!(
                    term.as_str(),
                    "are"
                        | "available"
                        | "do"
                        | "does"
                        | "has"
                        | "have"
                        | "offer"
                        | "offers"
                        | "product"
                        | "products"
                        | "provide"
                        | "provides"
                        | "what"
                ) {
                    topics |= 1 << i;
                }
            }
        }
        // A query can mention publishers or qualifiers without a topic.
        let context = provider_words | qualifiers;
        let independent = topics & !context;
        let question = subjects.count_ones() as usize != words.len() && subjects != 0;
        let mut rows = Vec::new();
        let all = self
            .providers
            .iter()
            .flat_map(|p| p.descriptors().iter().map(move |d| (p.as_ref(), d)));
        for ((provider, descriptor), fields) in all.zip(masks) {
            if satellite_only && descriptor.provider_id == "naip" {
                continue;
            }
            let matched = fields.iter().fold(0, |acc, v| acc | v);
            if (!words.is_empty() && matched == 0) || (question && matched & subjects == 0) {
                continue;
            }
            // Preserve context-only searches, but require a subject match
            // when the request specifies an independent topic.
            if context != 0 && independent != 0 && matched & independent == 0 {
                continue;
            }
            let retired = retired_match(descriptor, requested_retired);
            // Filtering away the reviewed replacement must never substitute
            // a different source for an explicitly retired release.
            if requested_retired && !retired {
                continue;
            }
            if words.is_empty()
                && filters.dataset_ids.is_empty()
                && edition == Some(crate::OVERTURE_RELEASE)
                && (descriptor.provider_id != crate::OVERTURE_PROVIDER_ID
                    || descriptor.release.id != crate::OVERTURE_RELEASE)
            {
                continue;
            }
            let status = listing(descriptor, retired);
            if !filters.matches_listing(descriptor, area, status) {
                continue;
            }
            let rank = (
                fields[6] != 0,
                if question {
                    (matched & subjects).count_ones()
                } else {
                    matched.count_ones()
                } + u32::from(retired),
                (imagery || question) && status == ListingStatus::Supported,
                question && matched & (1u64 << subjects.trailing_zeros()) != 0,
                descriptor.provider_id != "osm"
                    || wants_osm
                    || words.is_empty()
                    || matches!(coverage(descriptor, area), CoverageMatch::Contains),
                // Prefer subject evidence to a publisher name repeated in
                // keywords, e.g. "National Hydrography" on a watershed layer
                // is weaker than both "national" and "boundaries" on countries.
                (fields[0] | fields[1] | (fields[3] & !fields[2]) | fields[4] | fields[5])
                    .count_ones(),
                fields.iter().filter(|&&mask| mask != 0).count() as u32,
                fields[0] != 0,
                words.len() > 1 && matched & 1 != 0 && fields[0] != 0,
                // A complete title ("Buildings") beats a tied partial one ("Building parts").
                fields[0] != 0
                    && words
                        .iter()
                        .any(|word| descriptor.title.eq_ignore_ascii_case(word)),
                // Regional archives often match exactly the same words. Keep
                // a stronger named match, but don't break a tie by choosing
                // an unsupported or out-of-area HydroSHEDS archive by ID.
                if descriptor.provider_id == crate::hydrosheds::PROVIDER
                    && area.is_some()
                    && !words.is_empty()
                {
                    match coverage(descriptor, area) {
                        CoverageMatch::Contains if status == ListingStatus::Supported => 2,
                        CoverageMatch::Contains | CoverageMatch::Partial => 1,
                        _ => 0,
                    }
                } else {
                    2
                },
            );
            rows.push(Ranked {
                descriptor,
                provider,
                fields,
                matched,
                listing: status,
                retired,
                rank,
            });
        }
        rows.sort_unstable_by(|a, b| {
            b.rank
                .cmp(&a.rank)
                .then_with(|| a.descriptor.id.cmp(&b.descriptor.id))
        });
        rows
    }

    /// The first representative of every matching term, in rank order, and
    /// the named IDs. This preserves all coverage evidence for #362 without
    /// materialising unrelated pages or re-ranking for each offset.
    pub fn proposal_hits(
        &self,
        words: &[String],
        filters: &SearchFilters,
        area: &Area,
        named: &[String],
    ) -> Vec<SearchHit> {
        self.proposal_hits_for(words, filters, area, named, false)
    }

    /// Filter before selecting a representative for each term. A WMS
    /// display match must never hide a connected, editable WFS layer.
    pub fn proposal_hits_for(
        &self,
        words: &[String],
        filters: &SearchFilters,
        area: &Area,
        named: &[String],
        editable: bool,
    ) -> Vec<SearchHit> {
        self.proposal_hits_for_edition(words, filters, area, named, false, editable)
    }

    /// An explicit retired release is a qualifier, not a content word
    /// in the Assistant's coverage calculation.
    pub fn proposal_hits_for_edition(
        &self,
        words: &[String],
        filters: &SearchFilters,
        area: &Area,
        named: &[String],
        requested_retired: bool,
        editable: bool,
    ) -> Vec<SearchHit> {
        if words.is_empty() || words.len() > crate::PROPOSAL_MAX_WORDS {
            return Vec::new();
        }
        let mut matched = 0;
        let edition = requested_retired.then_some(crate::RETIRED_OVERTURE_RELEASE);
        let mut rows = self.ranked(words, filters, Some(area), edition);
        if editable {
            rows.retain(|row| !matches!(row.descriptor.geometry, Geometry::Raster { .. }));
            // Prefer editable connected collections, then a regional PBF
            // whose declared coverage contains the entire frozen area.
            rows.sort_by_key(|row| {
                let d = row.descriptor;
                (
                    d.service.is_none(),
                    !(d.provider_id == "osm"
                        && matches!(coverage(d, Some(area)), CoverageMatch::Contains)),
                )
            });
        }
        rows.into_iter()
            .filter(|row| {
                let new = row.matched & !matched;
                matched |= row.matched;
                new != 0 || named.contains(&row.descriptor.id)
            })
            .map(|row| row.hit(words, None))
            .collect()
    }

    /// Prefer exact resolution and distinct subject terms. For questions
    /// prefer supported matches for the leading subject before field/title
    /// tie breakers. Favor regional OSM and HydroSHEDS data in coverage.
    /// Preserve stable dataset ID order for equal scores. The full filtered
    /// result determines both counts and interpretation, independent of page.
    pub fn search(
        &self,
        request: &SearchRequest,
        area: Option<&Area>,
    ) -> Result<SearchPage, SearchError> {
        request
            .filters
            .validate(area)
            .map_err(SearchError::Filters)?;
        if request.text.len() > 4096 {
            return Err(SearchError::Text);
        }
        let (content, edition) = crate::OvertureReleaseReview::query_parts(&request.text);
        let mut words = search_words(&content);
        let mut seen = std::collections::BTreeSet::new();
        words.retain(|w| seen.insert(w.clone()));
        if words.len() > 64 {
            return Err(SearchError::Text);
        }
        let mut digest = Sha256::new();
        serde_json::to_writer(
            &mut digest,
            &(
                &self.index.revision,
                self.cached_on(),
                &request.text,
                &request.filters,
                &request.area,
                area,
            ),
        )
        .expect("search inputs serialize");
        let key = format!("{:x}", digest.finalize());
        let offset = match request.cursor.as_deref() {
            Some(cursor) => {
                let Some((snapshot, skip)) = cursor.split_once('.') else {
                    return Err(SearchError::Cursor);
                };
                if request.offset != 0 || snapshot != key {
                    return Err(SearchError::Cursor);
                }
                skip.parse::<u32>().map_err(|_| SearchError::Cursor)?
            }
            None => request.offset,
        };
        let rows = self.ranked(&words, &request.filters, area, edition);
        let total = rows.len() as u32;
        let mut terms = BTreeMap::new();
        let mut title_match = false;
        if !words.is_empty() {
            for row in &rows {
                *terms.entry(collection(row.descriptor)).or_insert(0u64) |= row.matched;
                if !title_match && row.fields[0].count_ones() as usize == words.len() {
                    title_match = tokens(&row.descriptor.title).starts_with(&words);
                }
            }
        }
        let collection_terms = terms
            .into_iter()
            .map(|(group, mask)| {
                let matched = words
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| mask & (1 << i) != 0)
                    .map(|(_, w)| w.clone())
                    .collect();
                (group.to_string(), matched)
            })
            .collect();
        let limit = request.limit.clamp(1, MAX_SEARCH_LIMIT);
        let end = offset.saturating_add(limit);
        let hits = rows
            .into_iter()
            .skip(offset as usize)
            .take(limit as usize)
            .map(|row| {
                let mut hit = row.hit(&words, area);
                // Proposals have their own typed release review. Search
                // reports the exact matched edition alongside the pinned ID.
                if row.retired {
                    hit.matched.push(MatchReason {
                        field: "retired_release".into(),
                        term: crate::RETIRED_OVERTURE_RELEASE.into(),
                    });
                    hit.score += 1;
                }
                hit
            })
            .collect();
        Ok(SearchPage {
            text: request.text.clone(),
            cached_on: self.cached_on().to_owned(),
            total,
            offset,
            hits,
            next_cursor: (end < total).then(|| format!("{key}.{end}")),
            collection_terms,
            title_match,
        })
    }
}
