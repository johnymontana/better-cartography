//! Natural Earth (#339): one pinned GeoJSON file per layer from the
//! `nvkelso/natural-earth-vector` repository, at the commit
//! `testdata/fetch.sh` pins (byte-identical to tag v5.1.2).
//!
//! The descriptors are data in `assets/descriptors.json`, measured from the
//! pinned files (bytes, SHA-256, feature count, key column); this module
//! holds only the release's constants and the loopback rebasing tests and
//! the debug CLI use. Its acquisition runs on #336's pinned-files runner:
//! `resolve_release → download → verify → clip_write → add_layer`.

use crate::CatalogError;
use crate::catalog::Catalog;
use crate::descriptor::DatasetDescriptor;
use crate::provider::BundledProvider;

/// The provider id, the first segment of every Natural Earth dataset id.
pub const NATURAL_EARTH_PROVIDER_ID: &str = "natural-earth";

/// The pinned `natural-earth-vector` commit (2022-06-02, tag v5.1.2).
pub const NATURAL_EARTH_REV: &str = "ca96624a56bd078437bca8184e78163e5039ad19";

/// Where the pinned files are read from: `<base>/<product>.geojson`.
pub const NATURAL_EARTH_RAW_BASE: &str = "https://raw.githubusercontent.com/nvkelso/natural-earth-vector/ca96624a56bd078437bca8184e78163e5039ad19/geojson";

/// The bundled Natural Earth provider with every file read from
/// `<base_url>/<product>.geojson` instead (`http://127.0.0.1:PORT`): tests
/// and `carto catalog add --natural-earth-base-url` serve the committed
/// files from a loopback server. The release, licence, measured bytes and
/// SHA-256 are kept, so Verify still checks the pinned digest; the network
/// disclosure names the base URL's host. Never a default.
pub fn natural_earth_rebased(base_url: &str) -> Result<BundledProvider, CatalogError> {
    let base = base_url.trim_end_matches('/');
    let Some((scheme, rest)) = base.split_once("://") else {
        return Err(CatalogError::InvalidRequest(format!(
            "the Natural Earth base URL {base_url:?} is not an http(s) URL"
        )));
    };
    let host = rest.split('/').next().unwrap_or_default();
    if !matches!(scheme, "http" | "https") || host.is_empty() || base.contains(['?', '#']) {
        return Err(CatalogError::InvalidRequest(format!(
            "the Natural Earth base URL {base_url:?} is not an http(s) URL without a query"
        )));
    }
    let descriptors: Vec<DatasetDescriptor> = Catalog::bundled()
        .descriptors()
        .filter(|d| d.provider_id == NATURAL_EARTH_PROVIDER_ID)
        .cloned()
        .map(|mut d| {
            let location = format!("{base}/{}.geojson", d.product);
            d.source_location = location.clone();
            for asset in &mut d.pinned_assets {
                asset.location = location.clone();
            }
            d.network.destination_host = host.to_string();
            d
        })
        .collect();
    BundledProvider::new(NATURAL_EARTH_PROVIDER_ID.into(), descriptors).ok_or_else(|| {
        CatalogError::InvalidRequest("no Natural Earth provider in this build".into())
    })
}
