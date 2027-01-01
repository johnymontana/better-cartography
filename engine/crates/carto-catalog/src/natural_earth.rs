//! Natural Earth. The vectors share an immutable commit, each layer has
//! its own edition, and SR_50M is pinned independently. Print intent and
//! boundary policy are local decisions. Adding one layer or a world pack
//! uses the ordinary acquisition and recipe authorization paths.

use crate::{BasemapRecipe, CatalogError, GeographicBounds, RecipeRole};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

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
/// `<base_url>/<file>` instead (`http://127.0.0.1:PORT`): tests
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
            let name = d.source_location.rsplit('/').next().unwrap_or_default();
            let location = format!("{base}/{name}");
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

pub const RELIEF_ID: &str = "natural-earth.ne_50m_shaded_relief";
pub const WORLD: GeographicBounds = GeographicBounds {
    west: -180.,
    south: -90.,
    east: 180.,
    north: 90.,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NaturalEarthTheme {
    Boundaries,
    Places,
    Roads,
    Rail,
    Coastline,
    Rivers,
    Lakes,
    Land,
    Ocean,
    PhysicalLabels,
    ShadedRelief,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryPolicy {
    DeFacto,
    Iso,
    UnitedKingdom,
}

impl BoundaryPolicy {
    pub fn label(self) -> &'static str {
        match self {
            Self::DeFacto => "Natural Earth de facto",
            Self::Iso => "ISO viewpoint",
            Self::UnitedKingdom => "United Kingdom viewpoint",
        }
    }
    fn suffix(self) -> &'static str {
        match self {
            Self::DeFacto => "",
            Self::Iso => "_iso",
            Self::UnitedKingdom => "_gbr",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NaturalEarthEdition {
    pub theme: NaturalEarthTheme,
    pub scale_millions: u16,
    pub version: String,
    pub boundary: Option<BoundaryPolicy>,
}

impl NaturalEarthEdition {
    pub fn detail(&self) -> String {
        let policy = self
            .boundary
            .map(|b| format!(" · {}", b.label()))
            .unwrap_or_default();
        format!(
            "Natural Earth 1:{}M · layer edition {}{policy}",
            self.scale_millions, self.version
        )
    }
}

/// Print intent is independent of the zoom level. Explicit source choices
/// survive later adjustments to the width or extent of the printed map.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NaturalEarthRequest {
    pub theme: NaturalEarthTheme,
    pub ground_width_km: f64,
    pub print_width_mm: f64,
    pub scale_millions: Option<u16>,
    /// None omits political boundaries from a pack and never guesses a
    /// viewpoint for a Countries layer.
    pub boundary: Option<BoundaryPolicy>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NaturalEarthChoice {
    pub scale_millions: u16,
    pub dataset_id: Option<String>,
    pub edition: Option<String>,
    pub bytes: Option<u64>,
    pub unavailable: Option<String>,
    /// A separately reviewed, fixed group of world layers.
    pub pack_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NaturalEarthComparison {
    pub intended_denominator: u64,
    pub recommended_millions: u16,
    pub selected_millions: u16,
    pub boundary: Option<BoundaryPolicy>,
    pub rationale: String,
    pub choices: Vec<NaturalEarthChoice>,
}

impl NaturalEarthComparison {
    /// Every comparison built by the catalog has three scale rows.
    pub fn selected(&self) -> &NaturalEarthChoice {
        self.choices
            .iter()
            .find(|c| c.scale_millions == self.selected_millions)
            .expect("selection is one of 110, 50, 10")
    }
    pub fn explanation(&self) -> String {
        let row = self.selected();
        let resolution = row.unavailable.clone().unwrap_or_else(|| {
            format!(
                "1:{}M · layer edition {}.",
                row.scale_millions,
                row.edition.as_deref().unwrap_or("unknown")
            )
        });
        format!("{} {resolution}", self.rationale)
    }
}

fn pack_id(scale: u16, policy: Option<BoundaryPolicy>) -> Option<String> {
    let kind = match policy {
        None => "physical",
        Some(BoundaryPolicy::DeFacto) => "de-facto",
        Some(BoundaryPolicy::Iso) if scale == 10 => "iso",
        Some(BoundaryPolicy::UnitedKingdom) if scale == 10 => "gbr",
        _ => return None,
    };
    Some(format!("natural-earth-{scale}m-{kind}"))
}

/// Separate from auto-suggested regional recipes. A pack is visible only
/// when comparing Natural Earth scales with an explicit boundary policy.
pub(crate) fn world_packs() -> &'static [BasemapRecipe] {
    static PACKS: std::sync::OnceLock<Vec<BasemapRecipe>> = std::sync::OnceLock::new();
    PACKS.get_or_init(|| {
        let mut packs = Vec::new();
        for scale in [110, 50, 10] {
            for policy in [
                None,
                Some(BoundaryPolicy::DeFacto),
                Some(BoundaryPolicy::Iso),
                Some(BoundaryPolicy::UnitedKingdom),
            ] {
                if let Some(id) = pack_id(scale, policy) {
                    packs.push(world_pack(id, scale, policy));
                }
            }
        }
        packs
    })
}

fn world_pack(id: String, scale: u16, policy: Option<BoundaryPolicy>) -> BasemapRecipe {
    let (label, ground) = match policy {
        Some(policy) => ("Countries", format!("admin_0_countries{}", policy.suffix())),
        None => ("Land", "land".into()),
    };
    let name = policy
        .map(BoundaryPolicy::label)
        .unwrap_or("No political boundaries");
    let title = format!("Natural Earth 1:{scale}M · {name}");
    let roles = [
        ("land", label, ground.as_str()),
        ("lakes", "Lakes", "lakes"),
        ("rivers", "Rivers", "rivers_lake_centerlines"),
        ("coast", "Coastline", "coastline"),
        ("places", "Places", "populated_places"),
    ]
    .into_iter()
    .map(|(role, label, source)| RecipeRole {
        required: true,
        alternatives: vec![],
        role: role.into(),
        title: label.into(),
        layer_name: label.into(),
        dataset_id: format!("natural-earth.ne_{scale}m_{source}"),
        clip: false,
        zoom: None,
    })
    .collect();
    BasemapRecipe {
        scale_denominator: Some(u32::from(scale) * 1_000_000),
        id,
        version: 1,
        title: title.clone(),
        summary: "Whole world, five layers in one group. Verified files are reusable offline."
            .into(),
        group_name: title,
        coverage: WORLD,
        roles,
    }
}

fn unavailable(request: &NaturalEarthRequest, scale: u16) -> String {
    match request.theme {
        NaturalEarthTheme::Boundaries => match request.boundary {
            None => "Choose a viewpoint to add countries. A physical pack omits political boundaries.".into(),
            Some(policy) => format!(
                "{} is unavailable at 1:{scale}M. Choose a supported scale or change viewpoint explicitly.",
                policy.label()
            ),
        },
        NaturalEarthTheme::Roads | NaturalEarthTheme::Rail =>
            "The pinned vector release publishes this transport layer at 1:10M only.".into(),
        NaturalEarthTheme::ShadedRelief =>
            "Only the 1:50M shaded relief archive is verified for this build. No other raster will be substituted.".into(),
        _ => "This release has no verified file for this theme and scale.".into(),
    }
}

impl Catalog {
    pub fn natural_earth_compare(
        &self,
        r: &NaturalEarthRequest,
    ) -> Result<NaturalEarthComparison, CatalogError> {
        if !(0.001..=40_100.).contains(&r.ground_width_km)
            || !(1.0..=10_000.).contains(&r.print_width_mm)
            || r.scale_millions
                .is_some_and(|n| !matches!(n, 110 | 50 | 10))
        {
            return Err(CatalogError::InvalidRequest("Specify 0.001–40,100 km of ground, 1–10,000 mm of paper and 110, 50 or 10 million.".into()));
        }
        let intended_denominator = (r.ground_width_km * 1_000_000. / r.print_width_mm)
            .round()
            .max(1.) as u64;
        let (recommended_millions, reason) = match intended_denominator {
            75_000_000.. => (
                110,
                "Strong generalization keeps a world sheet legible and reduces crowding.",
            ),
            22_000_000.. => (
                50,
                "Intermediate generalization retains regional shape with fewer vertices and labels.",
            ),
            _ => (
                10,
                "Finer generalization retains regional detail. It cannot add street-scale accuracy.",
            ),
        };
        let selected_millions = r.scale_millions.unwrap_or(recommended_millions);
        let choices = [110, 50, 10]
            .into_iter()
            .map(|scale| {
                let d = self.descriptors().find(|d| {
                    d.provider_id == NATURAL_EARTH_PROVIDER_ID
                        && d.natural_earth.as_ref().is_some_and(|e| {
                            e.theme == r.theme
                                && e.scale_millions == scale
                                && (e.theme != NaturalEarthTheme::Boundaries
                                    || e.boundary == r.boundary)
                        })
                });
                NaturalEarthChoice {
                    scale_millions: scale,
                    dataset_id: d.map(|d| d.id.clone()),
                    edition: d.and_then(|d| d.natural_earth.as_ref().map(|e| e.version.clone())),
                    bytes: d.and_then(|d| d.pinned_assets.first()?.bytes),
                    unavailable: match d {
                        Some(d) => d.unavailable.clone(),
                        None => Some(unavailable(r, scale)),
                    },
                    pack_id: pack_id(scale, r.boundary),
                }
            })
            .collect();
        Ok(NaturalEarthComparison {
            intended_denominator,
            recommended_millions,
            selected_millions,
            boundary: r.boundary,
            rationale: format!(
                "{} km on {} mm gives 1:{intended_denominator}. Suggested source 1:{recommended_millions}M. {reason} 10m means 1:10 million.",
                r.ground_width_km, r.print_width_mm
            ),
            choices,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_earth_scales_respect_print_intent_and_explicit_choice() {
        let c = Catalog::bundled();
        let mut r = NaturalEarthRequest {
            theme: NaturalEarthTheme::Rivers,
            ground_width_km: 40_075.,
            print_width_mm: 350.,
            scale_millions: None,
            boundary: None,
        };
        let world = c.natural_earth_compare(&r).unwrap();
        assert_eq!(world.recommended_millions, 110);
        assert_eq!(world.choices[0].edition.as_deref(), Some("5.0.0"));
        assert_eq!(
            world.choices[1].dataset_id.as_deref(),
            Some("natural-earth.ne_50m_rivers_lake_centerlines")
        );
        r.ground_width_km = 1500.;
        r.print_width_mm = 150.;
        r.scale_millions = Some(50);
        let region = c.natural_earth_compare(&r).unwrap();
        assert_eq!(
            (region.recommended_millions, region.selected_millions),
            (10, 50)
        );
        assert_ne!(region.rationale, world.rationale);
        r.theme = NaturalEarthTheme::Coastline;
        assert_eq!(
            c.natural_earth_compare(&r).unwrap().choices[1]
                .edition
                .as_deref(),
            Some("4.1.0")
        );
        r.print_width_mm = 0.;
        assert!(c.natural_earth_compare(&r).is_err());
    }

    #[test]
    fn natural_earth_unavailable_views_and_transport_never_fall_back() {
        let c = Catalog::bundled();
        let mut r = NaturalEarthRequest {
            theme: NaturalEarthTheme::Boundaries,
            ground_width_km: 6000.,
            print_width_mm: 120.,
            scale_millions: None,
            boundary: Some(BoundaryPolicy::UnitedKingdom),
        };
        let comparison = c.natural_earth_compare(&r).unwrap();
        let mid = &comparison.choices[1];
        assert_eq!(comparison.selected_millions, 50);
        assert!(mid.dataset_id.is_none() && mid.pack_id.is_none() && mid.unavailable.is_some());
        assert!(
            comparison.choices[2]
                .dataset_id
                .as_deref()
                .unwrap()
                .ends_with("_gbr")
        );
        r.theme = NaturalEarthTheme::Rail;
        assert!(
            c.natural_earth_compare(&r).unwrap().choices[1]
                .unavailable
                .is_some()
        );
        for pack in world_packs() {
            pack.validate(|_| false).unwrap();
            assert_eq!(c.recipe(&pack.id), Some(pack));
            assert!(pack.roles.iter().all(|role| {
                c.describe(&role.dataset_id)
                    .is_some_and(|d| d.release.pinned && d.pinned_assets[0].sha256.is_some())
            }));
        }
    }
}
