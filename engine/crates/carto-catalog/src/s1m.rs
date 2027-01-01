//! USGS Seamless 1-m DEM. Albers postings are not survey measurements.
//! The tile production date, source survey dates and TNM record are distinct.
use crate::{ResolvedAsset, valid_survey_date};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const SEAMLESS_1M: &str = "usgs.3dep-s1m";
pub const S1M_CRS: &str = "EPSG:6350";
pub const S1M_DATUM: &str = "NAVD88 (EPSG:5703), GEOID18, metres";
pub const S1M_RULE: &str = "A 1 m posting is grid spacing. Check the footprint for lidar, blends, interpolation or coarser backfill. Without evidence, source quality is unknown.";
pub const S1M_ALTERNATIVES: &str = "Compare a project survey (usgs.3dep-1m) or 1/3 arc-second coverage (usgs.3dep-13as) separately.";
pub const S1M_SIDE: i32 = 10_000;
pub const S1M_MAX_TILES: usize = 4;
pub const S1M_PIXEL_CAP: u64 = 4 * 1024 * 1024;

pub fn is_usgs_window(dataset: &str) -> bool {
    matches!(dataset, SEAMLESS_1M | crate::PROJECT_1M)
}

/// A 10 km tile with nominal north-west corner in NAD83(2011) Conus Albers.
/// Tile names give signed kilometres. East and south boundaries are exclusive.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct S1mGrid {
    pub west: i32,
    pub north: i32,
}

impl S1mGrid {
    pub fn named(name: &str) -> Option<Self> {
        if !name.is_ascii() || name.len() != 10 || !name.starts_with('n') {
            return None;
        }
        let north = name[1..5].parse::<i32>().ok()? * 1000;
        let west = name[6..].parse::<i32>().ok()?
            * if name.as_bytes()[5] == b'w' {
                -1000
            } else {
                1000
            };
        let tile = Self { west, north };
        (tile.name() == name && north > 0 && north % S1M_SIDE == 0 && west % S1M_SIDE == 0)
            .then_some(tile)
    }

    pub fn name(self) -> String {
        format!(
            "n{:04}{}{:04}",
            self.north / 1000,
            if self.west < 0 { 'w' } else { 'e' },
            self.west.unsigned_abs() / 1000
        )
    }

    pub fn path(self, date: &str) -> String {
        let name = self.name();
        format!(
            "{}{}/{name}/S1M_{name}_{}.tif",
            &name[..3],
            &name[5..8],
            date.replace('-', "")
        )
    }

    /// Parse by reconstruction so extra components and aliases cannot
    /// redirect metadata or elevation requests to different objects.
    pub fn parse(path: &str, date: &str) -> Option<Self> {
        let tile = Self::named(path.split('/').nth(1)?)?;
        (valid_survey_date(date) && path == tile.path(date)).then_some(tile)
    }
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum S1mKind {
    Survey,
    Blend,
    BackfillBlend,
    Interpolated,
    Backfill,
    Unknown,
}

/// Native cell-edge rectangles, [west,south,east,north), rasterized at
/// cell centres from the source GeoPackage. Excludes neighboring cells.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct S1mFootprint {
    pub kind: S1mKind,
    pub workunit: Option<String>,
    pub secondary: Option<String>,
    pub resolution_m: Option<f64>,
    pub quality_level: Option<f64>,
    pub collected_from: Option<String>,
    pub collected_through: Option<String>,
    pub rectangles: Vec<[i32; 4]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct S1mTile {
    pub grid: S1mGrid,
    pub window: [i32; 4],
    pub production_date: String,
    pub tile_version: u32,
    pub spec: u32,
    pub listed_bytes: u64,
    pub verified_bytes: u64,
    pub footprint_sha256: Option<String>,
    pub footprints: Vec<S1mFootprint>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct S1mCell {
    pub centre: [f64; 2],
    pub tile: String,
    pub production_date: String,
    pub tile_version: u32,
    pub kind: S1mKind,
    pub workunit: Option<String>,
    pub secondary: Option<String>,
    pub resolution_m: Option<f64>,
    pub quality_level: Option<f64>,
    pub collected_from: Option<String>,
    pub collected_through: Option<String>,
}

impl S1mTile {
    /// A bounded overview for text clients. A representative region names
    /// one real strip of each class, never the union bounding box (which
    /// could contain other classes). Exact coverage stays in footprints.
    pub fn evidence_lines(&self) -> Vec<String> {
        let name = self.grid.name();
        let mut lines = vec![format!(
            "{name} v{} produced {}, {} listed / {} verified bytes.",
            self.tile_version, self.production_date, self.listed_bytes, self.verified_bytes
        )];
        if self.footprints.is_empty() {
            lines.push(format!(
                "{name} source quality unknown throughout {:?}.",
                self.window
            ));
            return lines;
        }
        for (kind, label) in [
            (S1mKind::Survey, "survey (lidar)"),
            (S1mKind::Blend, "blend"),
            (S1mKind::BackfillBlend, "backfill blend"),
            (S1mKind::Interpolated, "interpolated fill"),
            (S1mKind::Backfill, "coarser backfill"),
            (S1mKind::Unknown, "unknown"),
        ] {
            let mut count = 0_u64;
            let mut sample = None;
            for f in self.footprints.iter().filter(|f| f.kind == kind) {
                for &[w, s, e, n] in &f.rectangles {
                    let cells = u64::from(e.abs_diff(w)) * u64::from(n.abs_diff(s));
                    count = count.saturating_add(cells);
                    sample.get_or_insert((f, [w, s, e, n]));
                }
            }
            if let Some((f, rect)) = sample {
                let mut line = format!("{name} {label}, {count} cells, example region {rect:?}");
                // Reserve room for all four tiles and six classes in an
                // 8 KiB result. Keep both workunit names together or leave
                // them in the full footprints. Never lose a class or region.
                let base = line.len();
                for unit in [&f.workunit, &f.secondary].into_iter().flatten() {
                    line.push_str(&format!(" · {unit}"));
                }
                if let Some(resolution) = f.resolution_m {
                    line.push_str(&format!(" · source resolution {resolution} m"));
                }
                if line.len() > 256 {
                    line.truncate(base);
                    if let Some(resolution) = f.resolution_m {
                        line.push_str(&format!(" · source resolution {resolution:?} m"));
                    }
                }
                lines.push(line);
            }
        }
        lines
    }

    /// Outside the reviewed window returns None. A posting inside without
    /// matching evidence is explicitly unknown, never a presumed survey.
    pub fn cell(&self, x: i32, y: i32) -> Option<S1mCell> {
        let contains = |[w, s, e, n]: &[i32; 4]| *w <= x && x < *e && *s <= y && y < *n;
        if !contains(&self.window) {
            return None;
        }
        let hit = self
            .footprints
            .iter()
            .find(|r| r.rectangles.iter().any(contains));
        Some(S1mCell {
            centre: [x as f64 + 0.5, y as f64 + 0.5],
            tile: self.grid.name(),
            production_date: self.production_date.clone(),
            tile_version: self.tile_version,
            kind: hit.map_or(S1mKind::Unknown, |f| f.kind),
            workunit: hit.and_then(|f| f.workunit.clone()),
            secondary: hit.and_then(|f| f.secondary.clone()),
            resolution_m: hit.and_then(|f| f.resolution_m),
            quality_level: hit.and_then(|f| f.quality_level),
            collected_from: hit.and_then(|f| f.collected_from.clone()),
            collected_through: hit.and_then(|f| f.collected_through.clone()),
        })
    }
}

pub fn selected_s1m(prefix: &str, files: &[ResolvedAsset]) -> Result<(), &'static str> {
    let fail = "Review the current S1M generation, validated object lengths and projected footprints again.";
    let mut unique = BTreeSet::new();
    if files.is_empty() || files.len() > S1M_MAX_TILES {
        return Err(fail);
    }
    for file in files {
        let item = file.item.as_ref().ok_or(fail)?;
        let tile = item.seamless.as_ref().ok_or(fail)?;
        let [w, s, e, n] = tile.window;
        let grid = tile.grid;
        if item.survey.is_some()
            || file
                .location
                .strip_prefix(prefix)
                .and_then(|path| S1mGrid::parse(path, &tile.production_date))
                != Some(grid)
            || !unique.insert(grid)
            || tile.tile_version == 0
            || tile.verified_bytes == 0
            || tile.listed_bytes == 0
            || file.bytes != Some(tile.verified_bytes)
            || file.etag.as_ref().is_none_or(|v| {
                v.len() < 3
                    || !v.starts_with('"')
                    || !v.ends_with('"')
                    || !v[1..v.len() - 1]
                        .bytes()
                        .all(|b| b.is_ascii_graphic() && b != b'"')
            })
            || w >= e
            || s >= n
            || w < grid.west
            || e > grid.west + S1M_SIDE
            || n > grid.north
            || s < grid.north - S1M_SIDE
            || (!tile.footprints.is_empty()
                && tile.footprint_sha256.as_ref().is_none_or(|hash| {
                    hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit())
                }))
        {
            return Err(fail);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn s1m_is_a_signed_albers_grid_not_a_utm_project_or_degree_cell() {
        let name = "n04e15/n0450e1510/S1M_n0450e1510_20260821.tif";
        let grid = S1mGrid::parse(name, "2026-08-21").unwrap();
        assert_eq!([grid.west, grid.north], [1_510_000, 450_000]);
        assert_eq!(S1mGrid::named("n1570w1100").unwrap().west, -1_100_000);
        assert!(S1mGrid::named("n0451e1510").is_none());
        assert!(S1mGrid::parse(name, "2026-08-22").is_none());
        assert!(S1mGrid::parse(&name.replace("n04e15", "n04w15"), "2026-08-21").is_none());
    }

    #[test]
    fn long_workunits_still_deliver_every_class_in_four_tiles() {
        let kinds = [
            S1mKind::Survey,
            S1mKind::Blend,
            S1mKind::BackfillBlend,
            S1mKind::Interpolated,
            S1mKind::Backfill,
            S1mKind::Unknown,
        ];
        let mut lines = Vec::new();
        for name in ["n1570w1100", "n1570w1090", "n1560w1100", "n1560w1090"] {
            let grid = S1mGrid::named(name).unwrap();
            let [x, y] = [grid.west, grid.north];
            let footprints = kinds
                .iter()
                .zip(x..)
                .map(|(&kind, left)| S1mFootprint {
                    kind,
                    workunit: Some("a".repeat(128)),
                    secondary: Some("b".repeat(128)),
                    resolution_m: Some(0.5),
                    quality_level: None,
                    collected_from: None,
                    collected_through: None,
                    rectangles: vec![[left, y - 1, left + 1, y]],
                })
                .collect();
            let tile = S1mTile {
                grid,
                window: [x, y - 1, x + 6, y],
                production_date: "2026-08-21".into(),
                tile_version: 1,
                spec: 1,
                listed_bytes: 100_000_000,
                verified_bytes: 100_000_000,
                footprint_sha256: Some("a".repeat(64)),
                footprints,
            };
            let evidence = tile.evidence_lines();
            assert_eq!(evidence.len(), 1 + kinds.len());
            assert!(
                evidence[1..]
                    .iter()
                    .all(|s| s.contains("example region") && s.contains("source resolution 0.5 m"))
            );
            lines.extend(evidence);
        }
        // Leave a KiB for the coordinate convention and result envelope.
        assert!(serde_json::to_vec(&lines).unwrap().len() <= 7 * 1024);
    }
}
