//! Overture Maps (#340): Places, Buildings and Transportation as
//! partitioned GeoParquet on S3, at one pinned release.
//!
//! The descriptors are data in `assets/descriptors.json`. Their release's
//! parts, with size, ETag, Last-Modified and the bbox of each part's
//! GeoParquet `geo` metadata, are in `assets/overture-parts.json`, written
//! by `scripts/overture-parts.py` from a live listing (the release's
//! `verified_on`). The catalog attaches them as each descriptor's
//! `part_index`, which is never serialized: `describe` shows only its
//! summary (`parts`), so a descriptor stays within the assistant's result
//! limit (Buildings has 512 parts). Plans stay offline: the bundled parts say which ones can
//! meet an area. The job (`carto-session`'s acquisition) asks S3 about those
//! parts only, reads their footers and downloads the row groups whose bbox
//! statistics meet the area: `resolve_release → read_footers → download →
//! verify → clip_write → add_layer`.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::OnceLock;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::CatalogError;
use crate::area::GeographicBounds;
use crate::catalog::Catalog;
use crate::descriptor::DatasetDescriptor;
use crate::provider::BundledProvider;
use crate::snapshot::ResolvedAsset;

/// The exact working-copy columns and a locally computed checksum of the
/// retained rows, after clipping and seam removal. Never a publisher digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OvertureSubset {
    pub options: OvertureOptions,
    pub local_sha256: String,
}

/// A GeoParquet projection. An explicit empty list keeps only the feature
/// key and geometry. Omitting the option keeps the descriptor's full schema.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct OvertureOptions {
    pub fields: Vec<String>,
    /// Divide dense work into smaller local batches, under the same cap.
    pub split: bool,
}

impl OvertureOptions {
    pub(crate) fn normalized(&self, descriptor: &DatasetDescriptor) -> Result<Self, CatalogError> {
        if descriptor.provider_id != OVERTURE_PROVIDER_ID {
            return Err(CatalogError::InvalidRequest(
                "Overture fields apply only to Overture datasets.".into(),
            ));
        }
        let mut seen = std::collections::BTreeSet::new();
        if self.fields.len() > descriptor.columns.len()
            || self.fields.iter().any(|field| {
                !seen.insert(field) || !descriptor.columns.iter().any(|c| c.name == *field)
            })
        {
            return Err(CatalogError::InvalidRequest(
                "Select each field once from this Overture edition’s reviewed columns.".into(),
            ));
        }
        Ok(Self {
            fields: descriptor
                .columns
                .iter()
                .filter(|c| matches!(c.name.as_str(), "id" | "geometry") || seen.contains(&c.name))
                .map(|c| c.name.clone())
                .collect(),
            split: self.split,
        })
    }
}

impl crate::AcquisitionPlan {
    pub fn overture_options(&self) -> Option<&OvertureOptions> {
        self.service_options.as_ref()?.overture.as_ref()
    }
}

/// Compressed sizes measured from the pinned Buildings footers. Keeping
/// per-part totals avoids bundling every column offset of 65,536 groups.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CostGuide {
    release: String,
    fields: Vec<String>,
    parts: Vec<(String, u64, u64, Vec<u64>)>,
}

fn buildings_guide(
    descriptor: &DatasetDescriptor,
    plan: &crate::AcquisitionPlan,
) -> Option<(u64, u64, u64)> {
    static GUIDE: OnceLock<CostGuide> = OnceLock::new();
    let guide = GUIDE.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/overture-building-costs.json"))
            .expect("reviewed Buildings costs")
    });
    if descriptor.id != "overture.buildings"
        || guide.release != plan.release.id
        || guide.parts.len() != descriptor.part_index.len()
    {
        return None;
    }
    let (mut metadata, mut groups, mut projected, mut outlines) = (0, 0, 0, 0);
    for (part, (etag, bytes, n, amounts)) in descriptor.part_index.iter().zip(&guide.parts) {
        if !part.bbox?.meets(&plan.area.bounds) {
            continue;
        }
        if part.etag.as_ref()? != etag || amounts.len() != guide.fields.len() {
            return None;
        }
        metadata += bytes;
        groups += n;
        for (name, size) in guide.fields.iter().zip(amounts) {
            if matches!(name.as_str(), "id" | "geometry") || name.starts_with("bbox.") {
                outlines += size;
                projected += size;
            } else if plan
                .overture_options()
                .is_none_or(|o| o.fields.contains(name))
            {
                projected += size;
            }
        }
    }
    (groups > 0).then(|| (metadata, projected / groups, outlines / groups))
}

/// A measured reference group is not an estimate of the number of groups
/// a district needs. The latter remains unknown until Add verifies the
/// intersecting row-group envelopes and selected byte spans.
pub(crate) fn guide_plan(descriptor: &DatasetDescriptor, plan: &mut crate::AcquisitionPlan) {
    let Some((metadata, mean, outlines)) = buildings_guide(descriptor, plan) else {
        return;
    };
    plan.estimates.download_bytes = crate::Estimate::unknown(format!(
        "{metadata} bytes of pinned metadata. Measured mean per candidate row group: {mean} bytes with these fields, {outlines} bytes for outlines only. Add checks the total against the cap before reading any group."
    ));
    // Existing uncustomized plans retain their legacy identities. Refuse
    // impossible explicit projections before starting even a metadata read.
    if plan.overture_options().is_some()
        && let Some(budget) = plan
            .transfer
            .as_ref()
            .and_then(|t| t.checkpoint_budget.as_ref())
        && metadata > budget.metadata_bytes.min(budget.body_bytes)
    {
        plan.blockers.push(crate::Blocker::AreaUnsupported {
            reason: "Even the Buildings footers exceed this job’s limit. Choose a smaller district before Add.".into(),
        });
        plan.acquirable = false;
    }
}

/// The provider id, the first segment of every Overture dataset id.
pub const OVERTURE_PROVIDER_ID: &str = "overture";

/// Checked against the STAC release list and S3 on 2026-12-28.
pub const OVERTURE_RELEASE: &str = "2026-12-16.0";

/// The previous bundle's entire S3 prefix was empty on 2026-12-28.
/// A single missing asset or a temporary HTTP failure is not that evidence.
pub const RETIRED_OVERTURE_RELEASE: &str = "2026-09-23.1";

/// Offline comparison for an explicitly requested or saved retired edition.
/// This is a review offer. It never changes a plan or a stored snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OvertureReleaseReview {
    pub retired: String,
    pub replacement: String,
    pub checked_on: String,
    pub replacement_licence: String,
    pub message: String,
}

impl OvertureReleaseReview {
    /// Separate known Overture editions before lexical search. Keep other
    /// version terms intact. A comparison mentioning both still needs review.
    pub fn query_parts(text: &str) -> (Cow<'_, str>, Option<&'static str>) {
        if !text.contains(RETIRED_OVERTURE_RELEASE) && !text.contains(OVERTURE_RELEASE) {
            return (Cow::Borrowed(text), None);
        }
        let mut edition = None;
        let mut terms = Vec::new();
        for word in text.split(|c: char| !c.is_alphanumeric() && c != '-' && c != '.') {
            match word.trim_end_matches('.') {
                RETIRED_OVERTURE_RELEASE => edition = Some(RETIRED_OVERTURE_RELEASE),
                OVERTURE_RELEASE => {
                    edition.get_or_insert(OVERTURE_RELEASE);
                }
                _ if !word.is_empty() => terms.push(word),
                _ => {}
            }
        }
        if edition.is_some() {
            (Cow::Owned(terms.join(" ")), edition)
        } else {
            (Cow::Borrowed(text), None)
        }
    }

    /// Limit the offer to the three reviewed products and the same dataset.
    pub fn for_release(d: &DatasetDescriptor, release: &str) -> Option<Self> {
        if release != RETIRED_OVERTURE_RELEASE
            || d.provider_id != OVERTURE_PROVIDER_ID
            || d.release.id != OVERTURE_RELEASE
            || !matches!(
                d.product.as_str(),
                "places" | "buildings" | "transportation"
            )
            || d.licence.status != crate::LicenceStatus::Known
            || d.part_index.is_empty()
        {
            return None;
        }
        let licence = d.licence.name.clone()?;
        Some(Self {
            retired: release.into(),
            replacement: d.release.id.clone(),
            checked_on: d.release.verified_on.clone()?,
            replacement_licence: licence.clone(),
            message: format!(
                "Overture retired {release}. Review {} ({licence}) in Catalog. \
                 Keep existing local layers or use Preview Refresh to compare before replacing.",
                d.release.id
            ),
        })
    }
}

/// Anonymous HTTPS to Overture's us-west-2 bucket: `<base>/<key>`.
pub const OVERTURE_HTTPS_BASE: &str = "https://overturemaps-us-west-2.s3.us-west-2.amazonaws.com";

/// The bundled part index, as embedded.
pub const BUNDLED_OVERTURE_PARTS: &str = include_str!("../assets/overture-parts.json");

/// `assets/overture-parts.json`: the pinned release's parts per dataset id.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PartIndexFile {
    release: String,
    parts: BTreeMap<String, Vec<ResolvedAsset>>,
}

fn bundled_index() -> &'static PartIndexFile {
    static INDEX: OnceLock<PartIndexFile> = OnceLock::new();
    INDEX.get_or_init(|| {
        serde_json::from_str(BUNDLED_OVERTURE_PARTS)
            .unwrap_or_else(|e| panic!("assets/overture-parts.json: {e}"))
    })
}

/// The bundled parts of `dataset_id` at `release`; empty when the index has
/// none for that dataset or is for another release.
pub fn overture_bundled_parts(dataset_id: &str, release: &str) -> Vec<ResolvedAsset> {
    let index = bundled_index();
    if index.release != release {
        return Vec::new();
    }
    index.parts.get(dataset_id).cloned().unwrap_or_default()
}

/// Attaches the bundled part index to an Overture descriptor that has
/// none; anything else is left alone.
pub(crate) fn attach_bundled_parts(d: &mut DatasetDescriptor) {
    if d.provider_id == OVERTURE_PROVIDER_ID && d.part_index.is_empty() {
        d.set_part_index(overture_bundled_parts(&d.id, &d.release.id));
    }
}

/// `<base>/<key>`, without a query.
pub fn overture_part_url(base: &str, key: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        key.trim_start_matches('/')
    )
}

/// The object key of the fixture pack's part `n` (`testdata/catalog-
/// fixtures/vector/overture/part-<n>.parquet`), as tests serve it.
pub fn overture_fixture_key(n: u32) -> String {
    format!("release/{OVERTURE_RELEASE}/theme=places/type=place/part-{n}.parquet")
}

/// The two fixture parts as pinned assets, relative to no host (their
/// `location` is the key; [`overture_rebased`] prefixes the base URL):
/// sizes and bboxes are the fixture manifest's literals. The strong ETags
/// are the SHA-256 prefixes served by scripts/catalog-fixture-serve.py.
pub fn overture_fixture_parts() -> Vec<ResolvedAsset> {
    let part = |n: u32, bytes: u64, etag: &str, bbox: [f64; 4]| ResolvedAsset {
        location: overture_fixture_key(n),
        bytes: Some(bytes),
        sha256: None,
        etag: Some(format!("\"{etag}\"")),
        last_modified: None,
        bbox: Some(GeographicBounds {
            west: bbox[0],
            south: bbox[1],
            east: bbox[2],
            north: bbox[3],
        }),
        pinned: None,
        published_checksum: None,
        item: None,
    };
    vec![
        part(0, 68_220, "414e0e4240461a34", [10.01, 50.01, 10.19, 50.07]),
        part(1, 34_184, "465699a4b527502d", [20.01, 60.01, 20.02, 60.02]),
    ]
}

/// The separate, synthetic district pack shares the real projection,
/// geometry, validator and range paths with all enabled themes. Its data
/// lives only in testdata. No URL is accepted from the fixture metadata.
fn district_parts(base: &str, product: &str) -> Vec<ResolvedAsset> {
    #[derive(Deserialize)]
    struct Pin {
        etag: String,
        bytes: u64,
        bbox: GeographicBounds,
    }
    let pins: BTreeMap<String, Pin> =
        serde_json::from_str(include_str!("../assets/overture-district-pins.json"))
            .expect("district fixture metadata");
    let names: &[&str] = match product {
        "places" | "addresses" | "connectors" => &["points"],
        "transportation" => &["lines"],
        _ => &["west", "east"],
    };
    names
        .iter()
        .map(|name| {
            let pin = &pins[*name];
            ResolvedAsset {
                location: format!("{base}/{name}.parquet"),
                bytes: Some(pin.bytes),
                etag: Some(pin.etag.clone()),
                bbox: Some(pin.bbox),
                last_modified: None,
                sha256: None,
                pinned: None,
                published_checksum: None,
                item: None,
            }
        })
        .collect()
}

/// The bundled Overture provider read from `base_url`
/// (`http://127.0.0.1:PORT`) instead of S3: tests and `carto catalog add
/// --overture-base-url` serve the fixture pack's two parts at their
/// [`overture_fixture_key`]s. Places gets the fixture parts; the other
/// datasets keep their pinned parts, rehosted. The release, licence and
/// stages are kept; the network disclosure names the base URL's host.
/// Never a default.
pub fn overture_rebased(base_url: &str) -> Result<BundledProvider, CatalogError> {
    let base = base_url.trim_end_matches('/');
    let Some((scheme, rest)) = base.split_once("://") else {
        return Err(CatalogError::InvalidRequest(format!(
            "the Overture base URL {base_url:?} is not an http(s) URL"
        )));
    };
    let host = rest.split('/').next().unwrap_or_default();
    if !matches!(scheme, "http" | "https") || host.is_empty() || base.contains(['?', '#']) {
        return Err(CatalogError::InvalidRequest(format!(
            "the Overture base URL {base_url:?} is not an http(s) URL without a query"
        )));
    }
    let district = base
        .strip_prefix("http://127.0.0.1:")
        .and_then(|s| s.strip_suffix("/district-v1"))
        .and_then(|s| s.parse::<u16>().ok())
        .is_some_and(|port| port > 0);
    let descriptors: Vec<DatasetDescriptor> = Catalog::bundled()
        .descriptors()
        .filter(|d| d.provider_id == OVERTURE_PROVIDER_ID)
        .cloned()
        .map(|mut d| {
            let parts = if district {
                d.release.note = Some("Synthetic district fixture on loopback.".into());
                district_parts(base, &d.product)
            } else if d.product == "places" {
                let mut parts = overture_fixture_parts();
                for asset in &mut parts {
                    asset.location = overture_part_url(base, &asset.location);
                }
                parts
            } else {
                let mut parts = std::mem::take(&mut d.part_index);
                for asset in &mut parts {
                    if let Some(key) = asset.location.strip_prefix(OVERTURE_HTTPS_BASE) {
                        asset.location = overture_part_url(base, key);
                    }
                }
                parts
            };
            d.set_part_index(parts);
            d.network.destination_host = host.to_string();
            d
        })
        .collect();
    BundledProvider::new(OVERTURE_PROVIDER_ID.into(), descriptors)
        .ok_or_else(|| CatalogError::InvalidRequest("no Overture provider in this build".into()))
}
