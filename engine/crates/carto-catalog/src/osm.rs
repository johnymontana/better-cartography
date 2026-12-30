//! Offline, allow-listed Geofabrik metadata. A region listed in the
//! hierarchy is not necessarily a verified release. No URL is read from
//! the hierarchy, the caller or the PBF itself.
use super::*;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

pub const SOURCE: &str =
    "https://download.geofabrik.de/europe/liechtenstein/liechtenstein-260101.osm.pbf";
pub const DIGEST: &str = "38c281920dcf599754a1e58f399b88c35d18b40dff932bd4dd926aa1a79cda76";
pub const BYTES: u64 = 3_255_783;
pub const LOCAL: &str = "osm-local";

/// The local release identifies the ordered files and their header facts.
pub fn local_digest(assets: &[ResolvedAsset]) -> Result<String, serde_json::Error> {
    use sha2::{Digest, Sha256};
    Ok(format!("{:x}", Sha256::digest(serde_json::to_vec(assets)?)))
}

/// Import consent alone does not establish publication rights. Only one
/// exact local copy can use the reviewed regional edition's print terms.
fn reviewed_local(
    id: &str,
    release: &Release,
    licence: &Licence,
    assets: &[ResolvedAsset],
) -> Option<&'static DatasetDescriptor> {
    let preset = id.strip_prefix("osm-local.")?;
    if !matches!(preset, "trails" | "streets" | "water") {
        return None;
    }
    let d = Catalog::bundled().describe(&format!("osm.liechtenstein-{preset}"))?;
    let [pin] = d.pinned_assets.as_slice() else {
        return None;
    };
    let Coverage::Bounds(bounds) = d.coverage else {
        return None;
    };
    if pin.location != SOURCE
        || pin.sha256.as_deref() != Some(DIGEST)
        || pin.bytes != Some(BYTES)
        || licence != &d.licence
        || licence.status != LicenceStatus::Known
        || !d.release.pinned
        || !release.pinned
        || release.date != d.release.date
        || release.verified_on.is_some()
        || assets.len() != 1
    {
        return None;
    }
    let mut local = pin.clone();
    local.location = format!("urn:sha256:{DIGEST}");
    local.last_modified = Some("2026-01-01T21:21:30Z".into());
    local.bbox = Some(bounds);
    (assets[0] == local && release.id == format!("pbf-{}", local_digest(assets).ok()?)).then_some(d)
}

pub(crate) fn reviewed_selection(d: &DatasetDescriptor) -> bool {
    reviewed_local(&d.id, &d.release, &d.licence, &d.pinned_assets).is_some_and(|pin| {
        d.id == format!("{LOCAL}.{}", d.product)
            && d.coverage == pin.coverage
            && d.credential == CredentialNeed::None
            && d.service.is_none()
            && d.attribution_required
            && d.feature_key == pin.feature_key
            && d.release.id.strip_prefix("pbf-") == d.source_location.strip_prefix("urn:sha256:")
    })
}

pub(crate) fn reviewed_snapshot(s: &SourceSnapshot, catalog: &Catalog) -> bool {
    let Some(d) = reviewed_local(&s.dataset_id, &s.release, &s.licence, &s.resolved_assets) else {
        return false;
    };
    let Some(preset) = d.product.strip_prefix("liechtenstein-") else {
        return false;
    };
    catalog.describe(&d.id) == Some(d)
        && s.attribution == d.licence.attribution
        && s.feature_key == d.feature_key
        && s.credential == CredentialRef::None
        && s.completeness == Completeness::Complete
        && s.requested_detail == d.detail
        && s.delivered_detail
            .as_deref()
            .is_some_and(|t| t.starts_with(&format!("OSM {preset} · ")))
        && s.delivered_count.is_some()
        && s.requested_area.is_canonical()
        && s.class_legend.is_none()
        && s.overture.is_none()
        && s.imagery.is_none()
        && s.ogc_imagery.is_none()
        && s.survey.is_none()
        && s.lookout.is_none()
        && s.firms.is_none()
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OsmPreset {
    #[default]
    Trails,
    Streets,
    Water,
}

impl OsmPreset {
    pub fn name(self) -> &'static str {
        match self {
            Self::Trails => "trails",
            Self::Streets => "streets",
            Self::Water => "water",
        }
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OsmRequest {
    /// Omit to see the top-level regions. An explicit selection loads
    /// only that region's children and, if verified, its footprint.
    pub region: Option<String>,
    #[serde(default)]
    pub preset: OsmPreset,
    pub area: Option<GeographicBounds>,
    pub budget_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OsmRegion {
    pub id: String,
    pub name: String,
    pub parent: Option<String>,
    pub geopackage: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OsmReview {
    pub total_regions: usize,
    pub cached_on: String,
    pub region: Option<OsmRegion>,
    pub children: Vec<OsmRegion>,
    pub preset: OsmPreset,
    pub dataset_id: Option<String>,
    pub snapshot: Option<String>,
    pub sha256: Option<String>,
    pub whole_file_bytes: Option<u64>,
    pub bounds: Option<GeographicBounds>,
    pub footprint: Option<Vec<[f64; 2]>>,
    pub coverage: String,
    pub members: String,
    pub terms: String,
    pub format: String,
    pub blocker: Option<String>,
}

fn regions() -> &'static [OsmRegion] {
    static REGIONS: OnceLock<Vec<OsmRegion>> = OnceLock::new();
    REGIONS.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/osm-regions.json"))
            .expect("checked Geofabrik hierarchy")
    })
}

fn footprint() -> &'static [[f64; 2]] {
    static RING: OnceLock<Vec<[f64; 2]>> = OnceLock::new();
    RING.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/osm-liechtenstein.json"))
            .expect("checked Geofabrik footprint")
    })
}

// One simple ring. If an edge's bounding box might intersect the requested
// envelope, report potential missing coverage conservatively. A positive
// result requires a point inside with no edge reaching the envelope.
pub(crate) fn coverage(area: GeographicBounds) -> &'static str {
    let (x, y) = (area.west, area.south);
    let mut inside = false;
    for edge in footprint().windows(2) {
        let [x0, y0] = edge[0];
        let [x1, y1] = edge[1];
        if x0.max(x1) >= area.west
            && x0.min(x1) <= area.east
            && y0.max(y1) >= area.south
            && y0.min(y1) <= area.north
        {
            return "Border overlap possible. Coverage may be missing beyond the cached boundary. Add adjacent local PBFs together.";
        }
        if (y0 > y) != (y1 > y) && x < (x1 - x0) * (y - y0) / (y1 - y0) + x0 {
            inside = !inside
        }
    }
    if inside {
        "Inside the cached region footprint. Extract boundaries may vary by edition."
    } else {
        "Outside the cached region. Choose a local PBF covering this area."
    }
}

pub fn review(request: OsmRequest) -> Result<OsmReview, CatalogError> {
    if request.area.is_some_and(|a| !a.is_valid()) {
        return Err(CatalogError::InvalidRequest(
            "Use valid WGS84 bounds.".into(),
        ));
    }
    let selected = request
        .region
        .as_ref()
        .map(|id| {
            regions()
                .iter()
                .find(|r| r.id == *id)
                .cloned()
                .ok_or_else(|| {
                    CatalogError::InvalidRequest(
                        "Choose a region from the cached hierarchy.".into(),
                    )
                })
        })
        .transpose()?;
    let children = regions()
        .iter()
        .filter(|r| r.parent == request.region)
        .cloned()
        .collect();
    let mut result=OsmReview{
        total_regions:regions().len(),cached_on:"2026-12-29".into(),
        region:selected,children,preset:request.preset,dataset_id:None,snapshot:None,sha256:None,
        whole_file_bytes:None,bounds:None,footprint:None,
        coverage:"No verified footprint in this build.".into(),
        members:"Missing relation members are counted during Add. Gaps are never connected.".into(),
        terms:"© OpenStreetMap contributors · openstreetmap.org/copyright. Credit published maps. ODbL share-alike and data availability obligations can apply to edited databases.".into(),
        format:"PBF retains original way and relation tags. Geofabrik GeoPackage distributions expose a reduced field set.".into(),
        blocker:None,
    };
    if request.region.as_deref() == Some("liechtenstein") {
        let id = format!("osm.liechtenstein-{}", request.preset.name());
        let descriptor = Catalog::bundled()
            .describe(&id)
            .expect("checked OSM preset");
        let Coverage::Bounds(bounds) = descriptor.coverage else {
            unreachable!()
        };
        result.dataset_id = Some(id);
        result.snapshot = Some("2026-01-01T21:21:30Z".into());
        result.sha256 = Some(DIGEST.into());
        result.whole_file_bytes = Some(BYTES);
        result.bounds = Some(bounds);
        result.footprint = Some(footprint().to_vec());
        result.coverage = request
            .area
            .map(coverage)
            .unwrap_or("Review the full regional extent before Add.")
            .into();
        if request.area.is_some_and(|a| !a.intersects(&bounds)) {
            result.blocker = Some("Area outside the pinned PBF. Choose a local extract.".into())
        } else if request.budget_bytes.is_some_and(|cap| cap < BYTES) {
            result.blocker=Some("The entire 3,255,783-byte file exceeds this budget. Choose a local PBF or review the budget.".into())
        }
    } else if result.region.is_some() {
        result.blocker = Some(
            "No verified regional edition here. Browse subregions or choose local OSM PBF files."
                .into(),
        )
    }
    Ok(result)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod cache_tests {
    use super::*;
    #[test]
    fn osm_cache_excludes_links_and_reports_whole_file_budget_and_border_risk() {
        assert_eq!(regions().len(), 554);
        for region in regions() {
            if let Some(id) = &region.parent {
                assert!(regions().iter().any(|parent| parent.id == *id), "{id}")
            }
        }
        let text = include_str!("../assets/osm-regions.json");
        assert!(!text.contains("://") && !text.contains("internal"));
        assert_eq!(footprint().first(), footprint().last());
        assert!(
            review(OsmRequest {
                region: Some("http://unsafe.test".into()),
                ..Default::default()
            })
            .is_err()
        );
        assert!(
            review(OsmRequest::default())
                .unwrap()
                .children
                .iter()
                .any(|r| r.id == "europe")
        );
        let mut req = OsmRequest {
            region: Some("liechtenstein".into()),
            area: Some(GeographicBounds {
                west: 9.4,
                south: 47.12,
                east: 9.55,
                north: 47.15,
            }),
            budget_bytes: Some(BYTES - 1),
            ..Default::default()
        };
        for preset in [OsmPreset::Trails, OsmPreset::Streets, OsmPreset::Water] {
            req.preset = preset;
            let r = review(req.clone()).unwrap();
            let d = Catalog::bundled()
                .describe(r.dataset_id.as_deref().unwrap())
                .unwrap();
            assert_eq!(d.source_location, SOURCE);
            assert_eq!(d.pinned_assets[0].bytes, Some(BYTES));
            assert_eq!(d.pinned_assets[0].sha256.as_deref(), Some(DIGEST));
            assert!(r.coverage.contains("missing") && r.blocker.unwrap().contains("budget"));
        }
    }
}
