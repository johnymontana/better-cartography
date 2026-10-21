//! Overture Maps (#340): Places, Buildings and Transportation as
//! partitioned GeoParquet on S3, at one pinned release.
//!
//! The descriptors are data in `assets/descriptors.json`. Each lists its
//! release's parts in `pinned_assets` with their size, ETag, Last-Modified
//! and the bbox of the part's GeoParquet `geo` metadata, written by
//! `scripts/overture-parts.py` from a live listing (the release's
//! `verified_on`). Plans stay offline: the bundled parts say which ones can
//! meet an area. The job (`carto-session`'s acquisition) asks S3 about those
//! parts only, reads their footers and downloads the row groups whose bbox
//! statistics meet the area: `resolve_release → read_footers → download →
//! verify → clip_write → add_layer`.

use crate::CatalogError;
use crate::area::GeographicBounds;
use crate::catalog::Catalog;
use crate::descriptor::DatasetDescriptor;
use crate::provider::BundledProvider;
use crate::snapshot::ResolvedAsset;

/// The provider id, the first segment of every Overture dataset id.
pub const OVERTURE_PROVIDER_ID: &str = "overture";

/// The pinned release (checked live 2026-10-21).
pub const OVERTURE_RELEASE: &str = "2026-09-23.1";

/// Anonymous HTTPS to Overture's us-west-2 bucket: `<base>/<key>`.
pub const OVERTURE_HTTPS_BASE: &str = "https://overturemaps-us-west-2.s3.us-west-2.amazonaws.com";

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
/// sizes and bboxes are the fixture manifest's literals. No ETag is pinned,
/// as for a part the job has not seen.
pub fn overture_fixture_parts() -> Vec<ResolvedAsset> {
    let part = |n: u32, bytes: u64, bbox: [f64; 4]| ResolvedAsset {
        location: overture_fixture_key(n),
        bytes: Some(bytes),
        sha256: None,
        etag: None,
        last_modified: None,
        bbox: Some(GeographicBounds {
            west: bbox[0],
            south: bbox[1],
            east: bbox[2],
            north: bbox[3],
        }),
    };
    vec![
        part(0, 68_220, [10.01, 50.01, 10.19, 50.07]),
        part(1, 34_184, [20.01, 60.01, 20.02, 60.02]),
    ]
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
    let descriptors: Vec<DatasetDescriptor> = Catalog::bundled()
        .descriptors()
        .filter(|d| d.provider_id == OVERTURE_PROVIDER_ID)
        .cloned()
        .map(|mut d| {
            if d.product == "places" {
                d.pinned_assets = overture_fixture_parts();
                for asset in &mut d.pinned_assets {
                    asset.location = overture_part_url(base, &asset.location);
                }
            } else {
                for asset in &mut d.pinned_assets {
                    if let Some(key) = asset.location.strip_prefix(OVERTURE_HTTPS_BASE) {
                        asset.location = overture_part_url(base, key);
                    }
                }
            }
            d.network.destination_host = host.to_string();
            d
        })
        .collect();
    BundledProvider::new(OVERTURE_PROVIDER_ID.into(), descriptors)
        .ok_or_else(|| CatalogError::InvalidRequest("no Overture provider in this build".into()))
}
