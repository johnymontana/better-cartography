//! USGS 1 m survey identity. A nominal 10 km tile can be published by several
//! projects and in neighbouring UTM zones. Never rank these by date or size.

use std::collections::BTreeSet;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::ResolvedAsset;

pub const PROJECT_1M: &str = "usgs.3dep-1m";
pub const COARSER_3DEP: &str = "usgs.3dep-13as";
pub const PROJECT_HALO: i32 = 6;
pub const PROJECT_TILE_SIDE: i32 = 10_000;
/// At most 64 MiB of decoded native Float32 samples, including the halo.
pub const PROJECT_MAX_PIXELS: u64 = 16 * 1024 * 1024;
pub const PROJECT_PRIORITY: &str = "Nominal 10 km interiors take priority over the 6 m borders. NoData stays empty. Other surveys and zones are never blended.";

pub fn valid_project_id(s: &str) -> bool {
    (1..=120).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// An ISO calendar date in a USGS survey record. Reject impossible
/// publication or acquisition days before ordering records by string.
pub fn valid_survey_date(s: &str) -> bool {
    if s.len() != 10 || !s.is_ascii() || &s[4..5] != "-" || &s[7..8] != "-" {
        return false;
    }
    let numeric = |part: &str| {
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse::<u32>().ok())
            .flatten()
    };
    let (Some(year), Some(month), Some(day)) =
        (numeric(&s[..4]), numeric(&s[5..7]), numeric(&s[8..]))
    else {
        return false;
    };
    let leap = year.is_multiple_of(400) || (year.is_multiple_of(4) && !year.is_multiple_of(100));
    let last = match month {
        2 => 28 + u32::from(leap),
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return false,
    };
    year > 0 && (1..=last).contains(&day)
}

/// The tile's nominal north-west corner in 10 km units of its native grid.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectFootprint {
    pub project_id: String,
    pub utm_zone: u8,
    pub x: u16,
    pub y: u16,
}

impl ProjectFootprint {
    /// A checked relative path below the descriptor's own Projects/ prefix.
    /// Legacy names lacking a zone remain comparison candidates only.
    pub fn parse(path: &str) -> Option<Self> {
        let (project, name) = path.split_once("/TIFF/USGS_1M_")?;
        if !valid_project_id(project) {
            return None;
        }
        let (zone, rest) = name.split_once("_x")?;
        let (x, rest) = rest.split_once('y')?;
        let (y, suffix) = rest.split_once('_')?;
        let tile = Self {
            project_id: project.into(),
            utm_zone: zone.parse().ok()?,
            x: x.parse().ok()?,
            y: y.parse().ok()?,
        };
        ((1..=23).contains(&tile.utm_zone)
            && (1..100).contains(&tile.x)
            && (1..1000).contains(&tile.y)
            && suffix.strip_suffix(".tif") == Some(project)
            && tile.file_stem() == format!("USGS_1M_{}", name.strip_suffix(".tif")?))
        .then_some(tile)
    }

    pub fn file_stem(&self) -> String {
        format!(
            "USGS_1M_{}_x{}y{}_{}",
            self.utm_zone, self.x, self.y, self.project_id
        )
    }

    pub fn xml_path(&self) -> String {
        format!("{}/metadata/{}.xml", self.project_id, self.file_stem())
    }

    pub fn title(&self) -> String {
        format!(
            "USGS 1 Meter {} x{}y{} {}",
            self.utm_zone, self.x, self.y, self.project_id
        )
    }

    pub fn crs(&self) -> String {
        format!("EPSG:269{:02}", self.utm_zone)
    }

    pub fn origin(&self) -> [i32; 2] {
        [
            i32::from(self.x) * PROJECT_TILE_SIDE,
            i32::from(self.y) * PROJECT_TILE_SIDE,
        ]
    }
}

/// Per-tile FGDC time period, distinct from TNM publication and retrieval.
/// Preserve the reported interval, never invent a day of capture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SurveyTile {
    pub footprint: ProjectFootprint,
    pub acquired_from: String,
    pub acquired_through: String,
    pub time_basis: String,
    pub metadata_location: String,
    pub metadata_sha256: String,
    pub vertical_reference: String,
    pub vertical_unit: String,
    pub object_bytes: u64,
}

/// An explicit choice in a products search. Source ids join to candidates
/// for each footprint, object length, publication and reported time period.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SurveyChoice {
    pub project_id: String,
    pub utm_zone: u8,
    pub horizontal_crs: String,
    pub vertical_reference: String,
    pub vertical_unit: String,
    pub acquired_from: String,
    pub acquired_through: String,
    pub source_ids: Vec<String>,
    pub uncovered: Vec<String>,
    pub overlap_priority: String,
    pub blocker: Option<String>,
}

/// Validate again at the provider boundary. Malformed, mixed, superseded
/// or duplicated files cannot turn into an acquirable plan by deserialization.
pub fn selected_project<'a>(
    prefix: &str,
    files: &'a [ResolvedAsset],
) -> Result<&'a SurveyTile, &'static str> {
    let mut first: Option<&SurveyTile> = None;
    let mut cells = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for file in files {
        let item = file.item.as_ref().ok_or("missing project item")?;
        let survey = item.survey.as_ref().ok_or("missing survey metadata")?;
        let tile = &survey.footprint;
        if file
            .location
            .strip_prefix(prefix)
            .and_then(ProjectFootprint::parse)
            .as_ref()
            != Some(tile)
            || survey.metadata_location != format!("{prefix}{}", tile.xml_path())
            || survey.metadata_sha256.len() != 64
            || !survey
                .metadata_sha256
                .bytes()
                .all(|b| b.is_ascii_hexdigit())
            || survey.vertical_unit != "metres"
            || survey.vertical_reference != "NAVD88"
            || survey.acquired_from > survey.acquired_through
            || !valid_survey_date(&survey.acquired_from)
            || !valid_survey_date(&survey.acquired_through)
            || item
                .published
                .as_ref()
                .is_none_or(|date| !valid_survey_date(date) || date < &survey.acquired_through)
            || item.title.as_deref() != Some(tile.title().as_str())
            || survey.object_bytes == 0
            || Some(survey.object_bytes) != file.bytes
            || !ids.insert(&item.id)
            || !cells.insert((tile.x, tile.y))
            || first.is_some_and(|s| {
                s.footprint.project_id != tile.project_id || s.footprint.utm_zone != tile.utm_zone
            })
        {
            return Err(
                "choose one verified NAD83 / UTM survey with distinct tiles, NAVD88 heights in metres and reported dates",
            );
        }
        first = Some(survey);
    }
    first.ok_or("choose a 1 m survey")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survey_dates_are_calendar_days() {
        for good in ["2020-02-29", "2000-02-29", "2023-07-26", "2023-10-30"] {
            assert!(valid_survey_date(good));
        }
        for bad in [
            "1900-02-29",
            "2023-02-29",
            "2024-06-31",
            "2024-12-00",
            "2023-+1-15",
            "€23-11-12",
        ] {
            assert!(!valid_survey_date(bad));
        }
    }

    #[test]
    fn project_footprint_binds_project_zone_and_grid() {
        let path = "CO_DRCOG_2020_B20/TIFF/USGS_1M_13_x47y443_CO_DRCOG_2020_B20.tif";
        let tile = ProjectFootprint::parse(path).unwrap();
        assert_eq!(tile.origin(), [470000, 4430000]);
        assert_eq!(tile.crs(), "EPSG:26913");
        assert_eq!(
            tile.xml_path(),
            "CO_DRCOG_2020_B20/metadata/USGS_1M_13_x47y443_CO_DRCOG_2020_B20.xml"
        );
        for bad in [
            path.replace("_13_", "_24_"),
            path.replace("_13_", "_"),
            path.replace("_B20.tif", "_D23.tif"),
            path.replace("CO_", "%2e%2e"),
            path.replace("CO_", "../"),
            format!("{path}?key=secret"),
        ] {
            assert_eq!(ProjectFootprint::parse(&bad), None);
        }
    }
}
