//! The publisher's separate HydroSHEDS vector products. The archive inventory
//! was measured on 2026-12-29 from the public headers, ZIP directory, SHP and
//! DBF headers. Coverage is a bounding box, never a promise of a connected
//! network or complete watershed. No core raster is an elevation source here.
use crate::{
    Column, Coverage, CredentialNeed, DatasetDescriptor, FeatureKey, GeographicBounds, Geometry,
    Licence, LicenceStatus, NetworkDisclosure, Release, ResolvedAsset,
};
use serde::Deserialize;
use std::{collections::BTreeMap, io::Read, sync::OnceLock};

pub const PROVIDER: &str = "hydrosheds";
const CHECKED: &str = "2026-12-29";
const HOST: &str = "data.hydrosheds.org";
const AGREEMENT: &str =
    "https://data.hydrosheds.org/file/technical-documentation/HydroSHEDS_TechDoc_v1_4.pdf";
const WWF: &str = "This product Better Cartography incorporates data from the HydroSHEDS version 1 database which is © World Wildlife Fund, Inc. (2006-2022) and has been used herein under license. WWF has not evaluated the data as altered and incorporated within Better Cartography, and therefore gives no warranty regarding its accuracy, completeness, currency or suitability for any particular purpose. Portions of the HydroSHEDS v1 database incorporate data which are the intellectual property rights of © USGS (2006-2008), NASA (2000-2005), ESRI (1992-1998), CIAT (2004-2006), UNEP-WCMC (1993), WWF (2004), Commonwealth of Australia (2007), and Her Royal Majesty and the British Crown and are used under license. The HydroSHEDS v1 database and more information are available at https://www.hydrosheds.org.";
pub const LINK_LIMIT: &str = "Link compatibility is unknown. Keep mismatched releases separate. No HydroATLAS joins or navigation.";
const REGIONS: &[(&str, &str)] = &[
    ("af", "Africa"),
    ("eu", "Europe and Middle East"),
    ("si", "Siberia"),
    ("as", "Asia"),
    ("au", "Australasia"),
    ("sa", "South America"),
    ("na", "North and Central America"),
    ("ar", "Arctic Canada"),
    ("gr", "Greenland"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Rivers,
    Basins(u8),
    Lakes,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Archive {
    path: String,
    pub stem: String,
    pub sha1: Option<String>,
    pub bytes: u64,
    pub expanded: u64,
    pub features: u64,
    bounds: [f64; 4],
}

pub fn archives() -> &'static BTreeMap<String, Archive> {
    static ARCHIVES: OnceLock<BTreeMap<String, Archive>> = OnceLock::new();
    ARCHIVES.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/hydrosheds.json"))
            .expect("HydroSHEDS archive index")
    })
}

impl Archive {
    pub fn family(&self) -> Family {
        if self.stem.starts_with("HydroRIVERS_") {
            Family::Rivers
        } else if self.stem.starts_with("hybas_") {
            Family::Basins(if self.stem.contains("_lev06_") { 6 } else { 12 })
        } else {
            Family::Lakes
        }
    }

    pub fn location(&self) -> String {
        format!("https://{HOST}/file/{}", self.path)
    }

    pub fn region(&self) -> &'static str {
        let code = self
            .stem
            .split('_')
            .nth(if self.family() == Family::Rivers {
                2
            } else {
                1
            });
        REGIONS
            .iter()
            .find(|(k, _)| Some(*k) == code)
            .map_or("Global", |(_, v)| v)
    }

    /// Compare the downloaded ZIP with the publisher's Backblaze checksum.
    /// This is independent of the locally calculated SHA-256 on the receipt.
    pub fn verify(&self, mut reader: impl Read, mut cancelled: impl FnMut() -> bool) -> bool {
        let Some(expected) = &self.sha1 else {
            return false;
        };
        let mut digest = ring::digest::Context::new(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY);
        let mut buf = [0u8; 65536];
        let mut count = 0;
        while !cancelled() {
            let Ok(n) = reader.read(&mut buf) else {
                return false;
            };
            if n == 0 {
                let result = digest
                    .finish()
                    .as_ref()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>();
                return count == self.bytes && &result == expected;
            }
            count += n as u64;
            if count > self.bytes {
                break;
            }
            digest.update(&buf[..n]);
        }
        false
    }

    fn coverage(&self) -> GeographicBounds {
        let [west, south, east, north] = self.bounds;
        GeographicBounds {
            west,
            south,
            east,
            north,
        }
    }

    fn descriptor(&self, product: &str) -> DatasetDescriptor {
        let (name, version, geometry, summary, detail, key, tags, columns) = match self.family() {
            Family::Rivers => (
                "HydroRIVERS",
                "v1.0",
                Geometry::Lines,
                "Rivers with catchment ≥10 km² or mean flow ≥0.1 m³/s. Smaller streams may be absent. A downstream reach outside the selection is marked external.",
                "15 arc-second drainage grid. Coarser source north of 60°N.",
                "HYRIV_ID",
                "river rivers reaches streams flow watershed",
                RIVERS,
            ),
            Family::Basins(level) => (
                "HydroBASINS",
                "v1c",
                Geometry::Polygons,
                "Standard sub-basins without lake splits. Text Pfafstetter codes and original IDs. Some endorheic links are virtual. A downstream basin outside the selection is marked external.",
                if level == 6 {
                    "Level 06 · 15 arc-second drainage grid. Coarser north of 60°N."
                } else {
                    "Level 12 · 15 arc-second drainage grid. Coarser north of 60°N."
                },
                "HYBAS_ID",
                "basin basins watershed catchment drainage pfafstetter",
                BASINS,
            ),
            Family::Lakes => (
                "HydroLAKES",
                "v1.0",
                Geometry::Points,
                "Lake and reservoir pour points for water bodies ≥10 ha. Small ponds may be absent. Selection uses outlets, not shorelines. Average depths include model estimates and cannot serve as soundings.",
                "Global pour points from mixed-resolution outlines, ≥0.1 km².",
                "Hylak_id",
                "lake lakes pond ponds reservoir reservoirs watershed outlets",
                LAKES,
            ),
        };
        let region = self.region();
        let title = match self.family() {
            Family::Basins(n) => format!("{name} · Level {n:02} · {region}"),
            Family::Rivers => format!("{name} · {region} rivers"),
            Family::Lakes => format!("{name} · Global pour points"),
        };
        let location = self.location();
        let bbox = self.coverage();
        let licence = if self.family() == Family::Lakes {
            Licence {
                status: LicenceStatus::Known, publication: None,
                name: Some("CC BY 4.0".into()),
                url: Some("https://creativecommons.org/licenses/by/4.0/".into()),
                attribution: Some("HydroLAKES v1.0 pour points © Messager et al. (2016), doi:10.1038/ncomms13603. https://www.hydrosheds.org/products/hydrolakes · CC BY 4.0 https://creativecommons.org/licenses/by/4.0/ · Adapted in Better Cartography.".into()),
                checked_on: Some(CHECKED.into()), restrictions: vec!["Credit the authors, link the licence and indicate changes.".into()],
                note: Some("Lake depth is derived from estimated or reported volume divided by area.".into()),
            }
        } else {
            Licence {
                status: LicenceStatus::Known, publication: None,
                name: Some("HydroSHEDS version 1 licence".into()), url: Some(AGREEMENT.into()),
                attribution: Some(format!("{title} {version}. Lehner & Grill (2013), doi:10.1002/hyp.9740. {WWF}")),
                checked_on: Some(CHECKED.into()), restrictions: vec!["Do not redistribute standalone data. Keep the required notice with derived products. Review the agreement before use or distribution.".into()],
                note: Some("Downloading or using this archive accepts the HydroSHEDS v1 licence in Appendix A.".into()),
            }
        };
        let available = self.sha1.is_some();
        let id = format!("{PROVIDER}.{product}");
        DatasetDescriptor {
            id, natural_earth: None, boundary: None, provider_id: PROVIDER.into(), provider_name: "HydroSHEDS".into(),
            product: product.into(), title,
            summary: format!("{summary} {LINK_LIMIT}"),
            geometry, coverage: Coverage::Bounds(bbox),
            release: Release {
                id: self.sha1.as_ref().map_or_else(|| "unpinned".into(), |h| format!("{name}-{version}-{product}-{h}")),
                date: None, pinned: available, verified_on: Some(CHECKED.into()),
                note: Some(format!("{name} {version} · EPSG:4326 · Header extent only. The complete archive is read before selection.")),
            },
            licence, attribution_required: true,
            columns: columns.iter().map(|(column, units)| Column {
                name: (*column).into(),
                data_type: if matches!(*column,"PFAF_ID"|"Lake_name"|"Country"|"Continent"|"Poly_src") { "text" } else { "number" }.into(),
                doc: Some((*units).into()),
            }).collect(),
            sample_rows: vec![], elevation: None, detail: Some(detail.into()),
            source_location: location.clone(),
            network: NetworkDisclosure {
                destination_host: HOST.into(),
                sends: "Archive name and byte ranges. No map coordinates. Regional names reveal the region.".into(),
                can_reveal_area: self.family()!=Family::Lakes,
            },
            credential: CredentialNeed::None,
            feature_key: Some(FeatureKey {
                column: key.into(), scope: format!("{name} {version} · {product}"),
                stability: "This product, region and release only. No cross-product join verified.".into(),
            }),
            keywords: tags.split_ascii_whitespace().map(str::to_owned).collect(),
            estimate_basis: format!("Publisher archive size and DBF row count. Decoding requires another {} bytes before clipping.", self.expanded),
            pinned_assets: vec![ResolvedAsset {
                location, bytes: Some(self.bytes), sha256: None, etag: None, last_modified: None,
                bbox: Some(bbox), pinned: None,
                published_checksum: self.sha1.as_ref().map(|h| format!("sha1:{h}")), item: None,
            }],
            feature_count: Some(self.features), xyz: None, parts: None, part_index: vec![], service: None,
            unavailable: (!available).then(|| "The publisher supplied no archive checksum for this region and edition. Select a verified product.".into()),
        }
    }
}

pub(crate) fn descriptors() -> impl Iterator<Item = DatasetDescriptor> {
    archives().iter().map(|(product, a)| a.descriptor(product))
}

const RIVERS: &[(&str, &str)] = &[
    ("HYRIV_ID", "Reach ID"),
    ("NEXT_DOWN", "Downstream reach ID, 0 at terminus"),
    ("MAIN_RIV", "Outlet reach ID"),
    ("LENGTH_KM", "Original length (km)"),
    ("DIST_DN_KM", "To outlet (km)"),
    ("DIST_UP_KM", "To headwaters (km)"),
    ("CATCH_SKM", "Local catchment (km²)"),
    ("UPLAND_SKM", "Contributing area (km²)"),
    ("ENDORHEIC", "Inland basin flag"),
    ("DIS_AV_CMS", "Modelled mean discharge (m³/s)"),
    ("ORD_STRA", "Strahler order"),
    ("ORD_CLAS", "Classical order"),
    ("ORD_FLOW", "Flow class, 1 largest"),
    ("HYBAS_L12", "Standard level 12 basin reference"),
];
const BASINS: &[(&str, &str)] = &[
    ("HYBAS_ID", "Standard basin ID"),
    ("NEXT_DOWN", "Downstream basin ID, 0 at terminus"),
    ("NEXT_SINK", "Next sink ID"),
    ("MAIN_BAS", "Main basin ID"),
    ("DIST_SINK", "To sink (km)"),
    ("DIST_MAIN", "To main outlet (km)"),
    ("SUB_AREA", "Original area (km²)"),
    ("UP_AREA", "Upstream area (km²)"),
    ("PFAF_ID", "Pfafstetter code as text"),
    ("ENDO", "2 with downstream target denotes a virtual link"),
    ("COAST", "Coastal basin flag"),
    ("ORDER", "River order"),
    ("SORT", "Publisher sort order"),
];
const LAKES: &[(&str, &str)] = &[
    ("Hylak_id", "Lake ID"),
    ("Lake_name", "Name"),
    ("Country", "Country"),
    ("Continent", "Continent"),
    ("Poly_src", "Outline source"),
    ("Lake_type", "Water body class"),
    ("Grand_id", "GRanD reference"),
    ("Lake_area", "Area (km²)"),
    ("Shore_len", "Shore length (km)"),
    ("Shore_dev", "Shoreline development ratio"),
    ("Vol_total", "Total volume (million m³)"),
    ("Vol_res", "Reservoir volume (million m³)"),
    ("Vol_src", "Volume source, 3 modelled"),
    ("Depth_avg", "Derived mean depth (m), never a sounding"),
    ("Dis_avg", "Modelled flow (m³/s), -9999 missing"),
    ("Res_time", "Residence (days), -1 undefined, -9999 missing"),
    ("Elevation", "Surface elevation (m)"),
    ("Slope_100", "Mean adjacent slope (degrees)"),
    ("Wshd_area", "Watershed area (km²)"),
    ("Pour_long", "Outlet longitude (degrees)"),
    ("Pour_lat", "Outlet latitude (degrees)"),
];

/// Pick a regional source only where one archive uniquely covers the
/// requested envelope. Overlapping regional envelopes are not geography.
pub fn watershed_products(
    words: &[String],
    bounds: GeographicBounds,
) -> Result<Option<Vec<String>>, &'static str> {
    let has = |names: &[&str]| words.iter().any(|word| names.contains(&word.as_str()));
    let rivers = has(&["hydrorivers", "river", "rivers", "stream", "streams"]);
    let lakes = has(&["hydrolakes", "lake", "lakes", "pond", "ponds"]);
    if (!rivers && !lakes)
        || !has(&[
            "watershed",
            "hydrosheds",
            "hydrorivers",
            "hydrolakes",
            "pond",
            "ponds",
            "stream",
            "streams",
        ])
        || has(&[
            "overture",
            "natural",
            "atlas",
            "hydroatlas",
            "basin",
            "basins",
            "hydrobasins",
        ])
    {
        return Ok(None);
    }
    let mut products = Vec::new();
    if rivers {
        let mut regions = archives()
            .iter()
            .filter(|(_, a)| a.family() == Family::Rivers && a.coverage().intersects(&bounds));
        let Some((product, archive)) = regions.next() else {
            return Err(
                "No HydroRIVERS archive overlaps this area. Choose another area in Catalog.",
            );
        };
        if regions.next().is_some() || !archive.coverage().contains(&bounds) {
            return Err(
                "Choose a HydroSHEDS region in Catalog. This area spans or overlaps regional archive extents.",
            );
        }
        products.push(format!("{PROVIDER}.{product}"));
    }
    if lakes {
        products.push(format!("{PROVIDER}.lakes"));
    }
    Ok(Some(products))
}
