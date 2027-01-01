//! Production swissALTI3D STAC 1.0.0. Only a canonical LV95/LN02 COG
//! identity crosses the plan boundary. No server-supplied URLs are retained.
use crate::{AcquisitionPlan, Blocker, CatalogError, Estimate, GeographicBounds};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

pub const ID: &str = "swisstopo.swissalti3d";
pub const COLLECTION: &str = "ch.swisstopo.swissalti3d";
pub const ROOT: &str = "https://data.geo.admin.ch/api/stac/v1/";
pub const HOST: &str = "https://data.geo.admin.ch";
pub const HALO: usize = 2;
pub const MAX_TILES: usize = 36;
pub const MAX_PIXELS: usize = 16_777_216;
pub const ALPS: GeographicBounds = GeographicBounds {
    west: 7.65793,
    south: 45.97658,
    east: 7.65804,
    north: 45.97666,
};
pub const ACCURACY: &str = "Posting is not measured accuracy. Some 0.5 m cells are oversampled. swisstopo reports 1σ accuracy of 0.3 m for newer LiDAR, 0.5 m for older LiDAR, 1–3 m for stereo and 0.1–1 m for manual updates. The local method is unknown.";
pub const ALPS_METADATA: &str = include_str!("../assets/swissalti3d-alps.json");

type Object = Map<String, Value>;

fn invalid(text: &str) -> CatalogError {
    CatalogError::InvalidRequest(text.into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Spacing {
    #[serde(rename = "0.5")]
    Half,
    #[serde(rename = "2")]
    Two,
}
impl Spacing {
    pub fn metres(self) -> f64 {
        match self {
            Self::Half => 0.5,
            Self::Two => 2.0,
        }
    }
}

/// A fallback year is always explicit. It can fill an absent tile only,
/// never an invalid tile, a NoData pixel or a change of spacing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub year: u16,
    pub spacing: Spacing,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<u16>,
}
impl Default for Choice {
    fn default() -> Self {
        Self {
            year: 2024,
            spacing: Spacing::Half,
            fallback: None,
        }
    }
}
impl Choice {
    pub fn validate(self) -> Result<(), CatalogError> {
        if !(2019..=2026).contains(&self.year)
            || self
                .fallback
                .is_some_and(|f| !(2019..self.year).contains(&f))
        {
            return Err(invalid(
                "Choose a 2019–2026 survey and, optionally, one earlier fallback year.",
            ));
        }
        Ok(())
    }
}

/// South-west corner of a 1 km federal grid cell in LV95 kilometres.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct Cell {
    pub east: u16,
    pub north: u16,
}
impl Cell {
    pub fn name(self) -> String {
        format!("{}-{}", self.east, self.north)
    }
    pub fn item(self, year: u16) -> String {
        format!("swissalti3d_{year}_{}", self.name())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Tile {
    pub cell: Cell,
    pub year: u16,
    pub checksum: String,
}
impl Tile {
    pub fn file(&self, spacing: Spacing) -> String {
        format!(
            "{}_{}_2056_5728.tif",
            self.cell.item(self.year),
            spacing.metres()
        )
    }
    pub fn url(&self, spacing: Spacing) -> String {
        format!(
            "{HOST}/{COLLECTION}/{}/{}",
            self.cell.item(self.year),
            self.file(spacing)
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Survey {
    pub choice: Choice,
    #[serde(default)]
    pub tiles: Vec<Tile>,
    #[serde(default)]
    pub gaps: Vec<Cell>,
    /// False with an empty selection means no offline evidence for this area.
    #[serde(default)]
    pub searched: bool,
}

fn checksum_ok(s: &str) -> bool {
    s.len() == 68 && s.starts_with("1220") && s.bytes().all(|b| b.is_ascii_hexdigit())
}
impl Survey {
    fn validate(&self) -> Result<(), CatalogError> {
        self.choice.validate()?;
        let mut cells = BTreeSet::new();
        if self.tiles.len() + self.gaps.len() > MAX_TILES
            || self.tiles.iter().any(|t| {
                !checksum_ok(&t.checksum)
                    || !(t.year == self.choice.year || Some(t.year) == self.choice.fallback)
            })
            || self
                .tiles
                .iter()
                .map(|t| &t.cell)
                .chain(&self.gaps)
                .any(|c| {
                    !(2400..=2850).contains(&c.east)
                        || !(1050..=1310).contains(&c.north)
                        || !cells.insert(c)
                })
        {
            return Err(invalid(
                "Invalid or repeated swissALTI3D tile. Review the area and survey again.",
            ));
        }
        Ok(())
    }

    pub fn summary(&self) -> String {
        let priority = match self.choice.fallback {
            Some(f) => format!("{} first, {f} only for missing tiles", self.choice.year),
            None => format!("{}-01-01 edition only", self.choice.year),
        };
        let coverage = if self.tiles.is_empty() && self.gaps.is_empty() {
            "Coverage and gaps unknown. Choose Find Surveys for this area.".into()
        } else {
            format!(
                "{} production tiles, {} gaps left as NoData.",
                self.tiles.len(),
                self.gaps.len()
            )
        };
        format!(
            "{} m posting · LV95 (EPSG:2056), LN02 metres (EPSG:5728) · {priority}. {coverage} Two-cell halo. {ACCURACY}",
            self.choice.spacing.metres()
        )
    }
}

pub(crate) fn qualify(mut plan: AcquisitionPlan) -> Result<AcquisitionPlan, CatalogError> {
    let survey = plan
        .service_options
        .as_ref()
        .and_then(|o| o.survey.as_ref());
    if let Some(s) = survey {
        s.validate()?;
        plan.requested_detail = Some(s.summary());
        if !s.tiles.is_empty() || !s.gaps.is_empty() {
            plan.estimates.tiles = Some(Estimate::known(s.tiles.len() as u64));
        }
    }
    let reason = if !plan.clip {
        Some("Choose a cropped extent. swissALTI3D reads only bounded windows and a two-cell halo.")
    } else if survey.is_none_or(|s| s.tiles.is_empty()) {
        Some(
            if survey.is_some_and(|s| s.searched || !s.gaps.is_empty()) {
                "No production tiles for this area, year and spacing. Choose another survey or area."
            } else {
                "Choose a survey and use Find Surveys to review coverage. The offline recipe covers two Matterhorn tiles."
            },
        )
    } else {
        None
    };
    if let Some(reason) = reason {
        plan.blockers.push(Blocker::AreaUnsupported {
            reason: reason.into(),
        });
        plan.acquirable = false;
    }
    Ok(plan)
}

/// STAC metadata is untrusted. In particular, reject another asset claiming
/// the same role even if its key sorts after the production tile.
fn production(
    item: &Object,
    mut tile: Tile,
    spacing: Spacing,
) -> Result<Option<Tile>, CatalogError> {
    let bad = || {
        invalid(
            "The survey has ambiguous or inconsistent elevation metadata. No alternate asset was used.",
        )
    };
    let is = |k: &str, v: &str| item.get(k).and_then(Value::as_str) == Some(v);
    if !is("type", "Feature")
        || !is("collection", COLLECTION)
        || !is("stac_version", "1.0.0")
        || item
            .get("properties")
            .and_then(|p| p.get("datetime"))
            .and_then(Value::as_str)
            != Some(format!("{}-01-01T00:00:00Z", tile.year).as_str())
    {
        return Err(bad());
    }
    let assets = item
        .get("assets")
        .and_then(Value::as_object)
        .ok_or_else(bad)?;
    let mut found = false;
    let key = tile.file(spacing);
    for (name, asset) in assets {
        let mime = asset.get("type").and_then(Value::as_str).unwrap_or("");
        let gsd = asset.get("gsd").and_then(Value::as_f64);
        let roles = asset.get("roles");
        let eligible = roles.is_some_and(|v| {
            v.as_array().is_some_and(|r| {
                r.iter()
                    .any(|s| s == "data" || s == "elevation" || s == "dem")
            })
        });
        if name != &key
            && (gsd != Some(spacing.metres()) || (!mime.starts_with("image/tiff") && !eligible))
        {
            continue;
        }
        if found
            || name != &key
            || gsd != Some(spacing.metres())
            || mime != "image/tiff; application=geotiff; profile=cloud-optimized"
            || asset.get("proj:epsg").and_then(Value::as_u64) != Some(2056)
            || asset.get("href").and_then(Value::as_str) != Some(tile.url(spacing).as_str())
            || roles.is_some() && !eligible
        {
            return Err(bad());
        }
        let checksum = asset
            .get("file:checksum")
            .and_then(Value::as_str)
            .filter(|s| checksum_ok(s))
            .ok_or_else(bad)?;
        tile.checksum = checksum.to_ascii_lowercase();
        found = true;
    }
    Ok(found.then_some(tile))
}

pub fn select(
    cells: &[Cell],
    choice: Choice,
    items: &[Object],
    live: bool,
) -> Result<Survey, CatalogError> {
    choice.validate()?;
    if cells.is_empty() || cells.len() > MAX_TILES {
        return Err(invalid(
            "Choose an area covering at most 36 swissALTI3D tiles.",
        ));
    }
    let mut index = BTreeMap::new();
    for item in items {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("Missing STAC item identifier."))?;
        if index.insert(id, item).is_some() {
            return Err(invalid("Repeated STAC item. Review survey coverage again."));
        }
    }
    let mut out = Survey {
        choice,
        searched: live,
        ..Default::default()
    };
    // The bundled inventory is complete only over these two cells.
    if !live
        && cells
            .iter()
            .any(|c| c.north != 1091 || !matches!(c.east, 2616 | 2617))
    {
        return Ok(out);
    }
    for &cell in cells {
        let mut chosen = None;
        for year in std::iter::once(choice.year).chain(choice.fallback) {
            if let Some(item) = index.get(cell.item(year).as_str())
                && let Some(tile) = production(
                    item,
                    Tile {
                        cell,
                        year,
                        checksum: String::new(),
                    },
                    choice.spacing,
                )?
            {
                chosen = Some(tile);
                break;
            }
        }
        if let Some(tile) = chosen {
            out.tiles.push(tile)
        } else {
            out.gaps.push(cell)
        }
    }
    out.validate()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn alps() -> Vec<Object> {
        serde_json::from_str(ALPS_METADATA).unwrap()
    }
    const WEST: Cell = Cell {
        east: 2616,
        north: 1091,
    };
    const EAST: Cell = Cell {
        east: 2617,
        north: 1091,
    };

    #[test]
    fn swiss_seam_priority_and_gaps_are_explicit() {
        let mut items = alps();
        items.retain(|i| i["id"] != EAST.item(2024));
        let mut choice = Choice::default();
        let s = select(&[WEST, EAST], choice, &items, true).unwrap();
        assert_eq!(s.tiles.len(), 1);
        assert_eq!(s.gaps, [EAST]);
        choice.fallback = Some(2019);
        let s = select(&[WEST, EAST], choice, &items, true).unwrap();
        assert_eq!(
            s.tiles.iter().map(|t| t.year).collect::<Vec<_>>(),
            [2024, 2019]
        );
        assert!(s.gaps.is_empty());
        assert!(
            s.tiles[0]
                .url(choice.spacing)
                .ends_with("_0.5_2056_5728.tif")
        );
        assert!(s.summary().contains("oversampled"));
    }

    #[test]
    fn swiss_refuses_ambiguous_signed_and_wrong_spacing() {
        let choice = Choice::default();
        let mut items = alps();
        let assets = items[2].get_mut("assets").unwrap().as_object_mut().unwrap();
        let key = "swissalti3d_2024_2616-1091_0.5_2056_5728.tif";
        let original = assets.remove(key).unwrap();
        assert!(
            select(&[WEST], choice, &items, true)
                .unwrap()
                .tiles
                .is_empty()
        );
        for (name, value) in [
            (
                "href",
                Value::from("https://example.org/test.tif?key=private"),
            ),
            ("proj:epsg", Value::from(4326)),
            ("gsd", Value::from(2.0)),
            ("roles", serde_json::json!(["thumbnail"])),
        ] {
            let mut bad = original.clone();
            bad[name] = value;
            items[2].get_mut("assets").unwrap()[key] = bad;
            let err = select(&[WEST], choice, &items, true)
                .unwrap_err()
                .to_string();
            assert!(!err.contains("private"));
        }
        let assets = items[2].get_mut("assets").unwrap().as_object_mut().unwrap();
        assets.insert(key.into(), original.clone());
        assets.insert("another".into(), original);
        assert!(select(&[WEST], choice, &items, true).is_err());
    }
}
