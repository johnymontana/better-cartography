//! A provider of the committed catalog fixture pack (#335), served from a
//! loopback server: how the CLI, the FFI's tests and the app's debug QA
//! root plan something #336's acquisition job can run end to end without a
//! real provider.
//!
//! It is pure data, like every provider: one descriptor, `fixture.places`,
//! whose source is `<base_url>/vector/places-v1.geojson`, with Natural
//! Earth's stages (one pinned file). [`FixtureProvider::pack`] adds a
//! second, `fixture.places_keyed` (#338): the same file under `/keyed`,
//! needing an API key of the `fixture` provider profile, so a keyed
//! provider's Connect… and bearer token run end to end on loopback. Its estimates are the measured numbers
//! it is given, or unknown with a reason; nothing is derived from a design
//! board. It is never bundled: a caller adds it with
//! [`Catalog::from_providers`](crate::Catalog::from_providers).

use crate::area::{Area, GeographicBounds};
use crate::descriptor::{
    Column, Coverage, CredentialNeed, DatasetDescriptor, FeatureKey, Geometry, Licence,
    LicenceStatus, NetworkDisclosure, Release,
};
use crate::plan::{Estimate, Estimates, Stage};
use crate::provider::{NO_AREA, Provider};
use crate::snapshot::ResolvedAsset;

/// The fixture provider's id and its one dataset.
pub const FIXTURE_PROVIDER_ID: &str = "fixture";
pub const FIXTURE_DATASET_ID: &str = "fixture.places";
/// The path of its one file under the base URL.
pub const FIXTURE_ASSET_PATH: &str = "/vector/places-v1.geojson";
/// The keyed dataset of [`FixtureProvider::pack`] (#338), its file's path
/// (`/keyed` + [`FIXTURE_ASSET_PATH`]) and the provider profile it needs.
pub const FIXTURE_KEYED_DATASET_ID: &str = "fixture.places_keyed";
pub const FIXTURE_KEYED_ASSET_PATH: &str = "/keyed/vector/places-v1.geojson";
pub const FIXTURE_PROVIDER_PROFILE: &str = "fixture";

/// `places-v1.geojson` as measured from the committed file
/// (`testdata/catalog-fixtures/manifest.json`; carto-session's tests check
/// these against the manifest).
pub const FIXTURE_ASSET_BYTES: u64 = 1230;
pub const FIXTURE_ASSET_SHA256: &str =
    "7125621074155f409f89ee25497e119d31516300a8a7fefee0d1a37bb4c695d8";
pub const FIXTURE_FEATURE_COUNT: u64 = 8;

/// See the module documentation.
pub struct FixtureProvider {
    descriptors: Vec<DatasetDescriptor>,
}

impl FixtureProvider {
    /// A provider serving `places-v1.geojson` under `base_url`
    /// (`http://127.0.0.1:PORT`, no trailing slash needed). `pinned_assets`
    /// are its measured files (empty: unmeasured), `feature_count` the
    /// features counted in them.
    pub fn new(
        base_url: &str,
        pinned_assets: Vec<ResolvedAsset>,
        feature_count: Option<u64>,
    ) -> FixtureProvider {
        let base = base_url.trim_end_matches('/');
        let host = base
            .split_once("://")
            .map(|(_, rest)| rest.split('/').next().unwrap_or(rest))
            .unwrap_or(base)
            .to_string();
        let column = |name: &str, data_type: &str| Column {
            name: name.into(),
            data_type: data_type.into(),
            doc: None,
        };
        let descriptor = DatasetDescriptor {
            natural_earth: None,
            boundary: None,
            id: FIXTURE_DATASET_ID.into(),
            provider_id: FIXTURE_PROVIDER_ID.into(),
            provider_name: "Catalog fixture pack".into(),
            product: "places".into(),
            title: "Fixture Places".into(),
            summary: "Synthetic places of the catalog fixture pack (#335), served from a local \
                      test server; for testing acquisition only."
                .into(),
            geometry: Geometry::Points,
            coverage: Coverage::Bounds(GeographicBounds {
                west: 10.0,
                south: 50.0,
                east: 10.2,
                north: 50.1,
            }),
            release: Release {
                id: "v1".into(),
                date: None,
                pinned: true,
                verified_on: None,
                note: Some("the committed fixture file places-v1.geojson".into()),
            },
            licence: Licence {
                publication: None,
                status: LicenceStatus::Known,
                name: Some("CC0-1.0".into()),
                url: None,
                attribution: Some("Catalog fixture pack (synthetic)".into()),
                checked_on: None,
                restrictions: Vec::new(),
                note: None,
            },
            attribution_required: false,
            columns: vec![
                column("id", "VARCHAR"),
                column("class", "VARCHAR"),
                column("name", "VARCHAR"),
                column("population", "INTEGER"),
            ],
            sample_rows: Vec::new(),
            elevation: None,
            detail: None,
            source_location: format!("{base}{FIXTURE_ASSET_PATH}"),
            network: NetworkDisclosure {
                destination_host: host,
                sends: "HTTP GET byte-range requests for one file".into(),
                can_reveal_area: false,
            },
            credential: CredentialNeed::None,
            feature_key: Some(FeatureKey {
                column: "id".into(),
                scope: "fixture pack".into(),
                stability: "stable within the pack".into(),
            }),
            keywords: vec!["fixture".into(), "places".into(), "test".into()],
            estimate_basis: "measured from the pinned fixture file when given".into(),
            pinned_assets,
            feature_count,
            xyz: None,
            parts: None,
            part_index: Vec::new(),
            service: None,
            unavailable: None,
        };
        FixtureProvider {
            descriptors: vec![descriptor],
        }
    }
}

impl FixtureProvider {
    /// The committed `places-v1.geojson` under `base_url`, pinned to its
    /// measured size and SHA-256: what `carto catalog … --fixture-base-url`
    /// and the app's debug QA root plan.
    pub fn pack(base_url: &str) -> FixtureProvider {
        let base = base_url.trim_end_matches('/');
        FixtureProvider::new(
            base,
            vec![ResolvedAsset {
                location: format!("{base}{FIXTURE_ASSET_PATH}"),
                bytes: Some(FIXTURE_ASSET_BYTES),
                sha256: Some(FIXTURE_ASSET_SHA256.into()),
                etag: None,
                last_modified: None,
                bbox: None,
                pinned: None,
                published_checksum: None,
                item: None,
            }],
            Some(FIXTURE_FEATURE_COUNT),
        )
        .with_keyed(base)
    }

    /// Append `fixture.places_keyed`: the first descriptor's file under
    /// `/keyed`, needing a `fixture` API key, sent to the same host.
    fn with_keyed(mut self, base: &str) -> FixtureProvider {
        let mut keyed = self.descriptors[0].clone();
        keyed.id = FIXTURE_KEYED_DATASET_ID.into();
        keyed.product = "places_keyed".into();
        keyed.title = "Fixture Places (keyed)".into();
        keyed.summary = "The fixture places behind an API key (#338), served from a local test \
                         server; for testing connections only."
            .into();
        keyed.source_location = format!("{base}{FIXTURE_KEYED_ASSET_PATH}");
        for asset in &mut keyed.pinned_assets {
            asset.location = format!("{base}{FIXTURE_KEYED_ASSET_PATH}");
        }
        keyed.network.sends =
            "HTTP GET byte-range requests for one file, with the fixture API key".into();
        keyed.credential = CredentialNeed::ApiKey {
            provider_profile: FIXTURE_PROVIDER_PROFILE.into(),
        };
        keyed.keywords.push("keyed".into());
        self.descriptors.push(keyed);
        self
    }
}

impl Provider for FixtureProvider {
    fn id(&self) -> &str {
        FIXTURE_PROVIDER_ID
    }

    fn descriptors(&self) -> &[DatasetDescriptor] {
        &self.descriptors
    }

    fn stages(&self, _descriptor: &DatasetDescriptor) -> Vec<Stage> {
        use Stage::*;
        vec![ResolveRelease, Download, Verify, ClipWrite, AddLayer]
    }

    fn estimate(&self, descriptor: &DatasetDescriptor, area: Option<&Area>) -> Estimates {
        let Some(area) = area else {
            return Estimates::unknown(NO_AREA);
        };
        let bytes: Option<u64> = (!descriptor.pinned_assets.is_empty())
            .then(|| descriptor.pinned_assets.iter().map(|a| a.bytes))
            .and_then(|sizes| sizes.sum());
        let covers = match &descriptor.coverage {
            Coverage::Bounds(coverage) => area.bounds.contains(coverage),
            _ => false,
        };
        Estimates {
            area_km2: None,
            features: match (descriptor.feature_count, covers) {
                (Some(n), true) => Estimate::known(n),
                (Some(n), false) => Estimate::unknown(format!(
                    "the file has {n} features; how many reach into the area is counted when \
                     the job clips it"
                )),
                (None, _) => Estimate::unknown("the fixture file's features were not counted"),
            },
            download_bytes: match bytes {
                Some(n) => Estimate::known_with(n, "the whole fixture file, measured"),
                None => Estimate::unknown("the fixture file was not measured"),
            },
            disk_bytes: Estimate::unknown(
                "the working copy's size depends on what lies inside the area; measured during \
                 the job",
            ),
            requests: Estimate::unknown(
                "one probe, then one request per chunk of the file; counted during the job",
            ),
            tiles: None,
        }
    }
}
