//! Explicitly chosen public gazetteer extracts. No geocoder or dataset
//! search participates. The sorted alias table is rebuilt once on cold
//! open. Search visits just its prefix range, never the input files.
use icu_normalizer::DecomposingNormalizer;
use icu_properties::{
    CodePointMapData, PropertyNamesLong,
    props::{GeneralCategory, Script},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};

mod parse;
#[cfg(test)]
mod tests;

pub const MAX_FILES: usize = 12;
pub const MAX_BYTES: usize = 48 * 1024 * 1024;
const MAX_PLACES: usize = 200_000;
const MAX_NAMES: usize = 500_000;
const MAX_PER_PLACE: usize = 1_024;
const PAGE: usize = 10;
const LIMIT: &str = "Choose smaller regional extracts (up to 12 files, 48 MiB expanded, 200,000 places and 500,000 names).";
const MALFORMED: &str =
    "Check the extract format, UTF-8 text, source IDs, revision dates and coordinates.";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PlaceFormat {
    Gnis,
    Geonames,
    GeonamesAliases,
}

impl PlaceFormat {
    fn credit(self) -> &'static str {
        match self {
            Self::Gnis => "USGS Geographic Names Information System (GNIS) · public domain",
            _ => {
                "GeoNames.org · CC BY 4.0 · indexed extract · https://creativecommons.org/licenses/by/4.0/"
            }
        }
    }
}

/// Host-only authorization to open a selected local file. The request is
/// never returned as a result, persisted or exposed to an Assistant tool.
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlaceExtract {
    pub path: String,
    pub format: PlaceFormat,
    /// Source edition supplied by the user, not the file modification time.
    pub edition: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PlaceText {
    pub format: PlaceFormat,
    pub edition: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlaceSource {
    pub format: PlaceFormat,
    pub edition: String,
    pub credit: String,
    /// Hash of the uncompressed source text including original line endings.
    pub sha256: String,
    pub indexed: usize,
    pub skipped: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct PlaceQuery {
    /// Empty text inspects source summaries without listing the entire index.
    pub text: String,
    pub offset: usize,
    pub source_id: Option<String>,
    pub feature_class: Option<String>,
    pub jurisdiction: Option<String>,
    pub edition: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlaceSpelling {
    pub text: String,
    pub language: Option<String>,
    pub script: String,
    pub status: String,
    pub alternate_id: Option<String>,
    pub used_from: Option<String>,
    pub used_to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlaceCandidate {
    pub source_id: String,
    pub feature_class: String,
    pub jurisdiction: String,
    pub edition: String,
    pub revision: Option<String>,
}

/// The Assistant sees only bounded distinguishing fields. In particular
/// it never receives free-form imported names, labels, coordinates or paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlaceCandidates {
    pub total: usize,
    pub candidates: Vec<PlaceCandidate>,
    pub guidance: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PlaceHit {
    pub candidate: PlaceCandidate,
    pub title: String,
    pub matched: PlaceSpelling,
    pub credit: String,
    pub latitude: f64,
    pub longitude: f64,
    pub datum: String,
    pub manual_label: Option<String>,
    /// Approximate search window, never an administrative boundary. Present
    /// to the user before passing it into any dataset plan.
    pub review_area: crate::AreaKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PlacePage {
    pub version: String,
    pub sources: Vec<PlaceSource>,
    pub total: usize,
    pub offset: usize,
    pub hits: Vec<PlaceHit>,
}

impl PlacePage {
    pub fn candidates(self) -> PlaceCandidates {
        let guidance = if self.sources.is_empty() {
            "Choose extracts in Catalog → Place names and Prepare Offline first."
        } else if self.total == 0 {
            "No local match. Check spelling or prepare another regional extract."
        } else {
            "Ask which source ID and jurisdiction to use. Only the user can choose an area or save a label in Catalog → Place names."
        };
        PlaceCandidates {
            total: self.total,
            candidates: self
                .hits
                .into_iter()
                .map(|h| {
                    let mut candidate = h.candidate;
                    for field in [&mut candidate.feature_class, &mut candidate.jurisdiction] {
                        if !field
                            .split(" · ")
                            .all(|part| carto_core::catalog_library::valid_label(part, 96))
                        {
                            *field = "Withheld".into();
                        }
                    }
                    candidate
                })
                .collect(),
            guidance: guidance.into(),
        }
    }
}

struct Record {
    candidate: PlaceCandidate,
    format: PlaceFormat,
    latitude: f64,
    longitude: f64,
    names: Vec<PlaceSpelling>,
}

impl Record {
    fn review_area(&self) -> crate::AreaKind {
        // Keep the stable identifier in every frozen plan. The local
        // override never leaks into a layer, a plan or its provenance.
        let id = &self.candidate.source_id;
        let title = format!("{} · {id}", self.names[0].text);
        crate::AreaKind::Place {
            name: if title.chars().count() <= 200 {
                title
            } else {
                id.clone()
            },
            provider: if self.format == PlaceFormat::Gnis {
                "gnis"
            } else {
                "geonames"
            }
            .into(),
            bounds: crate::GeographicBounds {
                west: (self.longitude - 0.01).max(-180.0),
                east: (self.longitude + 0.01).min(180.0),
                south: (self.latitude - 0.01).max(-90.0),
                north: (self.latitude + 0.01).min(90.0),
            },
        }
    }
}

struct Posting {
    key: String,
    record: usize,
    name: usize,
}

#[derive(Default)]
pub struct PlaceIndex {
    sources: Vec<PlaceSource>,
    records: Vec<Record>,
    ids: HashMap<String, usize>,
    postings: Vec<Posting>,
}

fn search_key(text: &str) -> String {
    // Preserve marks in scripts where removing them changes letters or
    // vowels. Only Latin accent folding supplements publisher transliterations.
    let scripts = CodePointMapData::<Script>::new();
    let categories = CodePointMapData::<GeneralCategory>::new();
    let mut latin = false;
    let mut out = String::new();
    for c in DecomposingNormalizer::new_nfkd().normalize_iter(text.chars()) {
        match categories.get(c) {
            GeneralCategory::NonspacingMark
            | GeneralCategory::SpacingMark
            | GeneralCategory::EnclosingMark => {
                if !latin {
                    out.push(c);
                }
            }
            _ if c.is_alphanumeric() => {
                latin = scripts.get(c) == Script::Latin;
                out.extend(c.to_lowercase());
            }
            _ if !out.is_empty() && !out.ends_with(' ') => out.push(' '),
            _ => {}
        }
    }
    out.trim_end().into()
}

fn script(text: &str) -> String {
    let scripts = CodePointMapData::<Script>::new();
    let mut distinct = Vec::new();
    for c in text.chars() {
        let s = scripts.get(c);
        if !matches!(s, Script::Inherited | Script::Common | Script::Unknown)
            && !distinct.contains(&s)
        {
            distinct.push(s);
        }
    }
    let names = PropertyNamesLong::<Script>::new();
    let values: Vec<_> = distinct.iter().filter_map(|s| names.get(*s)).collect();
    if values.is_empty() {
        "Undetermined".into()
    } else {
        values.join(" + ")
    }
}

impl PlaceIndex {
    pub fn build(inputs: &[PlaceText]) -> Result<Self> {
        if inputs.is_empty()
            || inputs.len() > MAX_FILES
            || inputs.iter().map(|t| t.text.len()).sum::<usize>() > MAX_BYTES
        {
            return Err(LIMIT);
        }
        let mut index = Self::default();
        let mut names = 0;
        // Process alias files after all main files, regardless of picker order.
        let mut sorted = inputs.iter().collect::<Vec<_>>();
        sorted.sort_by_key(|t| t.format == PlaceFormat::GeonamesAliases);
        for input in sorted {
            if !parse::iso_date(&input.edition) {
                return Err("Enter each source edition as YYYY-MM-DD.");
            }
            let mut source = PlaceSource {
                format: input.format,
                edition: input.edition.clone(),
                credit: input.format.credit().into(),
                sha256: format!("{:x}", Sha256::digest(input.text.as_bytes())),
                indexed: 0,
                skipped: 0,
            };
            parse::append(&mut index, &mut names, &mut source, &input.text)?;
            if source.indexed == 0 {
                return Err(
                    "No matching places. Use a nonempty regional extract and pair alternateNamesV2 with GeoNames places from the same edition.",
                );
            }
            index.sources.push(source);
        }
        // alternateNameId identifies one spelling globally, even across
        // extracts and places. Ignore unindexed records such as web links.
        let mut alternate_ids = HashSet::new();
        for (record, row) in index.records.iter().enumerate() {
            for (name, spelling) in row.names.iter().enumerate() {
                if let Some(id) = spelling.alternate_id.as_deref()
                    && !alternate_ids.insert(id)
                {
                    return Err(
                        "Duplicate GeoNames alternate name ID. Choose non-overlapping alias extracts.",
                    );
                }
                let key = search_key(&spelling.text);
                if !key.is_empty() {
                    index.postings.push(Posting { key, record, name });
                }
            }
        }
        index.postings.sort_unstable_by(|a, b| a.key.cmp(&b.key));
        Ok(index)
    }

    pub fn contains(&self, source_id: &str) -> bool {
        self.ids.contains_key(source_id)
    }

    pub fn query(
        &self,
        q: &PlaceQuery,
        version: String,
        labels: &BTreeMap<String, String>,
    ) -> Result<PlacePage> {
        if [
            Some(&q.text),
            q.source_id.as_ref(),
            q.feature_class.as_ref(),
            q.jurisdiction.as_ref(),
            q.edition.as_ref(),
        ]
        .into_iter()
        .flatten()
        .any(|s| s.len() > 512 || s.chars().any(char::is_control))
            || q.offset > MAX_PLACES
        {
            return Err("Use a shorter place name and a valid page offset.");
        }
        let key = search_key(&q.text);
        if key.is_empty() && !q.text.trim().is_empty() {
            return Err("Enter a name with letters or numbers.");
        }
        let mut matches = HashMap::new();
        let mut visit = |record, name, prefix| {
            let row: &Record = &self.records[record];
            let c = &row.candidate;
            if q.source_id.as_ref().is_some_and(|v| v != &c.source_id)
                || q.edition.as_ref().is_some_and(|v| v != &c.edition)
                || q.feature_class
                    .as_ref()
                    .is_some_and(|v| !v.eq_ignore_ascii_case(&c.feature_class))
                || q.jurisdiction
                    .as_ref()
                    .is_some_and(|v| !v.eq_ignore_ascii_case(&c.jurisdiction))
            {
                return;
            }
            let spelling: &PlaceSpelling = &row.names[name];
            // Exact keys before prefixes. Prefer a literal spelling and an
            // annotated alias to an unlabelled copy of the very same name.
            let rank = (
                prefix,
                !spelling.text.eq_ignore_ascii_case(q.text.trim()),
                spelling.text != row.names[0].text,
                spelling.alternate_id.is_none(),
                name,
            );
            let best = matches.entry(record).or_insert(rank);
            *best = rank.min(*best);
        };
        if !key.is_empty() {
            let start = self.postings.partition_point(|p| p.key < key);
            for p in self.postings[start..]
                .iter()
                .take_while(|p| p.key.starts_with(&key))
            {
                visit(p.record, p.name, p.key != key);
            }
        } else if let Some(id) = &q.source_id
            && let Some(&record) = self.ids.get(id)
        {
            visit(record, 0, false);
        }
        let mut page = PlacePage {
            version,
            sources: self.sources.clone(),
            total: matches.len(),
            offset: q.offset,
            hits: Vec::new(),
        };
        if q.offset >= page.total {
            return Ok(page);
        }
        let mut ranked = matches.into_iter().collect::<Vec<_>>();
        let order = |&(record, (prefix, folded, alias, _, _)): &_| {
            let row: &Record = &self.records[record];
            let c = &row.candidate;
            (
                prefix,
                folded,
                alias,
                &c.jurisdiction,
                &c.feature_class,
                &c.source_id,
            )
        };
        // Keep the best offset + PAGE rows first so the second partition
        // visits only that prefix. Unique source IDs break ties at both ends.
        let end = q.offset + PAGE;
        if end < ranked.len() {
            ranked.select_nth_unstable_by_key(end, order);
            ranked.truncate(end);
        }
        if q.offset > 0 {
            ranked.select_nth_unstable_by_key(q.offset, order);
        }
        let window = &mut ranked[q.offset..];
        window.sort_unstable_by_key(order);
        page.hits = window
            .iter()
            .map(|&(record, (_, _, _, _, name))| {
                let r = &self.records[record];
                PlaceHit {
                    candidate: r.candidate.clone(),
                    title: r.names[0].text.clone(),
                    matched: r.names[name].clone(),
                    credit: r.format.credit().into(),
                    latitude: r.latitude,
                    longitude: r.longitude,
                    datum: if r.format == PlaceFormat::Gnis {
                        "NAD83"
                    } else {
                        "WGS84"
                    }
                    .into(),
                    manual_label: labels.get(&r.candidate.source_id).cloned(),
                    review_area: r.review_area(),
                }
            })
            .collect();
        Ok(page)
    }
}

/// Decode one explicitly granted regular file. ZIP contents are streamed
/// directly into the bounded UTF-8 reader, never unpacked to disk.
pub fn extract_text<R: std::io::Read + std::io::Seek>(
    reader: R,
    zipped: bool,
    remaining: usize,
) -> Result<String> {
    use std::io::Read;
    fn utf8(source: impl Read, remaining: usize) -> Result<String> {
        let mut bytes = Vec::new();
        source
            .take(remaining as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| MALFORMED)?;
        if bytes.len() > remaining {
            return Err(LIMIT);
        }
        String::from_utf8(bytes).map_err(|_| MALFORMED)
    }
    let remaining = remaining.min(MAX_BYTES);
    if !zipped {
        return utf8(reader, remaining);
    }
    const INVALID_ZIP: &str = "Choose a regional ZIP with one regular text extract. Unpack large archives and select a smaller subset.";
    let mut zip = zip::ZipArchive::new(reader).map_err(|_| INVALID_ZIP)?;
    if zip.len() > 16
        || zip.has_overlapping_files().map_err(|_| INVALID_ZIP)?
        || zip
            .decompressed_size()
            .is_none_or(|n| n > MAX_BYTES as u128)
    {
        return Err(INVALID_ZIP);
    }
    let mut output = None;
    for i in 0..zip.len() {
        let item = zip.by_index(i).map_err(|_| INVALID_ZIP)?;
        let path = item.enclosed_name().ok_or(INVALID_ZIP)?;
        if item.is_symlink() {
            return Err(INVALID_ZIP);
        }
        if item.is_dir() {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(INVALID_ZIP)?
            .to_ascii_lowercase();
        if name == "readme.txt"
            || name == "iso-languagecodes.txt"
            || name.ends_with(".xml")
            || name.ends_with(".jpg")
        {
            continue;
        }
        if !item.is_file()
            || output.is_some()
            || ![".txt", ".tsv", ".psv"]
                .iter()
                .any(|ext| name.ends_with(ext))
        {
            return Err(INVALID_ZIP);
        }
        if item.size() > remaining as u64 {
            return Err(LIMIT);
        }
        output = Some(utf8(item, remaining)?);
    }
    output.ok_or(INVALID_ZIP)
}
