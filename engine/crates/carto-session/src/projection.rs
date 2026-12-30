//! The projection picker's engine side (#26): searching the CRS catalog,
//! suggesting projections for the data's extent, and previewing the map in
//! a CRS without changing the project.

use carto_core::{Bbox, Crs};
use carto_data::crs_catalog::{self, CrsEntry, CrsKind};
use carto_data::{Database, validate_crs};
use carto_render::SceneOptions;
use serde::{Deserialize, Serialize};

use crate::{ExportSize, RasterExportOptions, Session, SessionError, raster_job};

/// A projection [`Session::suggest_crs`] proposes, and why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrsSuggestion {
    /// What [`Session::set_crs`] takes: `EPSG:2056`, `ESRI:54030` or a PROJ
    /// string.
    pub crs: String,
    /// E.g. `CH1903+ / LV95`, or `Lambert azimuthal equal-area`.
    pub name: String,
    /// E.g. `Equal Earth: world, thematic`.
    pub reason: String,
}

/// The CRS axis unit as reported by the same local library used to measure.
pub fn horizontal_unit(crs: &str) -> Option<String> {
    carto_data::measurement::horizontal_unit(crs)
}

/// The CRS catalog entries that match `query`, best first, at most
/// `limit`; see [`crs_catalog::search`].
pub fn search_crs(query: &str, limit: usize) -> Vec<CrsEntry> {
    crs_catalog::search(query, limit)
        .into_iter()
        .cloned()
        .collect()
}

/// The vertex budget of one layer in a preview: enough for a thumbnail.
const PREVIEW_VERTEX_BUDGET: usize = 300_000;

/// How many catalog CRSs [`suggestions_for`] proposes for a small extent.
const LOCAL_SUGGESTIONS: usize = 5;

impl Session {
    /// Projections for the data's extent in longitude and latitude, best
    /// first; for a project without data, the world's. The rules, after
    /// `skills/projection-selection.md`, each add to the list in turn:
    ///
    /// - spanning 150° of longitude or 100° of latitude or more: Equal Earth
    ///   (`EPSG:8857`), Robinson (`ESRI:54030`) and Winkel Tripel
    ///   (`ESRI:54042`);
    /// - centred 70° or more north or south: the polar stereographic
    ///   (`EPSG:3995`, `EPSG:3031`);
    /// - from 20° to 150° of longitude: a Lambert azimuthal equal-area PROJ
    ///   string centred on the data and, when it is wider than tall, an
    ///   Albers equal-area conic with standard parallels at one and five
    ///   sixths of its latitude range (values to two decimals);
    /// - under 20° of longitude: the five smallest current projected EPSG
    ///   or ESRI CRSs of the catalog whose area of use holds the extent (to
    ///   within 5 % of its larger side, at least 0.1°), so a national grid
    ///   before a UTM zone before a continental CRS. Equal areas go to EPSG
    ///   before ESRI, then the lower code, which in EPSG's register is
    ///   mostly the newer CRS: `EPSG:2056` (LV95) before `EPSG:21781` (LV03).
    pub fn suggest_crs(&self) -> Result<Vec<CrsSuggestion>, SessionError> {
        Ok(suggestions_for(self.data_bounds("EPSG:4326")?))
    }

    /// Render the map, `width` × `height` pixels on white, as it would look
    /// in `definition` (anything [`set_crs`](Self::set_crs) takes) zoomed to
    /// the data, or to the whole projected globe when there is none; to
    /// preview a projection before choosing it. The definition is validated
    /// as `set_crs` validates it, and its errors are the same.
    ///
    /// Nothing changes: not the project, its history, the canvas's scene
    /// cache ([`scene_builds`](Self::scene_builds)) or the warnings of
    /// [`last_render_warnings`](Self::last_render_warnings). Each layer
    /// draws at most 300 000 vertices and no labels are placed.
    ///
    /// It runs on the calling thread and the app calls it holding the engine
    /// lock, so the picker asks for small images (about 240 × 150), off the
    /// main thread, one at a time.
    pub fn preview_in_crs(
        &self,
        definition: &str,
        width: u32,
        height: u32,
    ) -> Result<Vec<u8>, SessionError> {
        let crs = Crs::parse_auth_string(definition);
        let target = crs.to_auth_string();
        validate_crs(&target)?;
        let scratch;
        let db = match &self.db {
            Some(db) => db,
            None => {
                scratch = Database::open_in_memory()?;
                &scratch
            }
        };
        db.check_crs(&target)?;
        let extent = match self.data_extent_in(&target)? {
            Some(extent) => extent,
            None => db
                .world_extent(&target)?
                .map(|world| world.padded(0.02))
                .ok_or_else(|| {
                    SessionError::Other(format!("“{target}” shows no part of the globe"))
                })?,
        };
        let mut project = self.project.clone();
        project.crs = crs;
        project.view.extent = extent;
        let options = RasterExportOptions {
            size: ExportSize::Pixels {
                width,
                height,
                dpi: 72.0,
            },
            ..RasterExportOptions::default()
        };
        let scene = SceneOptions {
            vertex_budget: PREVIEW_VERTEX_BUDGET,
            labels: false,
            ..self.export_scene_options()
        };
        raster_job(db, &project, &options, scene)?.png_bytes()
    }
}

/// [`Session::suggest_crs`] for data bounded by `extent` in longitude and
/// latitude, or for the world when there is no data.
pub(crate) fn suggestions_for(extent: Option<Bbox>) -> Vec<CrsSuggestion> {
    let extent = extent.unwrap_or(Bbox::new(-180.0, -90.0, 180.0, 90.0));
    let (lon_span, lat_span) = (extent.width(), extent.height());
    let [c_lon, c_lat] = extent.center();
    let mut out: Vec<CrsSuggestion> = Vec::new();
    let mut add = |crs: String, name: &str, reason: &str| {
        if !out.iter().any(|s| s.crs == crs) {
            out.push(CrsSuggestion {
                crs,
                name: name.into(),
                reason: reason.into(),
            });
        }
    };
    if lon_span >= 150.0 || lat_span >= 100.0 {
        add(
            "EPSG:8857".into(),
            "Equal Earth",
            "Equal Earth: world, thematic",
        );
        add(
            "ESRI:54030".into(),
            "Robinson",
            "Robinson: world, reference",
        );
        add(
            "ESRI:54042".into(),
            "Winkel Tripel",
            "Winkel Tripel: world, atlas",
        );
    }
    if c_lat >= 70.0 {
        add(
            "EPSG:3995".into(),
            "Arctic polar stereographic",
            "polar stereographic: the Arctic",
        );
    } else if c_lat <= -70.0 {
        add(
            "EPSG:3031".into(),
            "Antarctic polar stereographic",
            "polar stereographic: the Antarctic",
        );
    }
    if (20.0..150.0).contains(&lon_span) {
        add(
            format!(
                "+proj=laea +lat_0={} +lon_0={} +datum=WGS84 +units=m +no_defs",
                two_decimals(c_lat),
                two_decimals(c_lon)
            ),
            "Lambert azimuthal equal-area",
            "Lambert azimuthal equal-area centred on the data",
        );
        if lon_span > lat_span {
            add(
                format!(
                    "+proj=aea +lat_1={} +lat_2={} +lat_0={} +lon_0={} +datum=WGS84 +units=m \
                     +no_defs",
                    two_decimals(extent.min_y + lat_span / 6.0),
                    two_decimals(extent.min_y + lat_span * 5.0 / 6.0),
                    two_decimals(c_lat),
                    two_decimals(c_lon)
                ),
                "Albers equal-area conic",
                "Albers equal-area conic: wider than tall, standard parallels at 1/6 and 5/6 \
                 of its latitudes",
            );
        }
    }
    if lon_span < 20.0 {
        for entry in local_crss(&extent) {
            let reason = match &entry.area {
                Some(area) => format!("its area of use holds the data: {area}"),
                None => "its area of use holds the data".into(),
            };
            add(entry.crs.clone(), &entry.name, &reason);
        }
    }
    out
}

/// The [`LOCAL_SUGGESTIONS`] smallest current projected EPSG or ESRI CRSs
/// whose area of use holds `extent`; see [`Session::suggest_crs`].
fn local_crss(extent: &Bbox) -> Vec<&'static CrsEntry> {
    let tolerance = (extent.width().max(extent.height()) * 0.05).max(0.1);
    let rank = |e: &CrsEntry| match e.authority() {
        "EPSG" => 0,
        _ => 1,
    };
    let mut hits: Vec<(f64, u8, u64, &'static CrsEntry)> = crs_catalog::catalog()
        .iter()
        .filter(|e| {
            e.kind == CrsKind::Projected
                && !e.deprecated
                && matches!(e.authority(), "EPSG" | "ESRI")
                && e.bounds_contain(extent, tolerance)
        })
        .filter_map(|e| {
            let area = e.bounds_area()?;
            Some((area, rank(e), e.code().parse().unwrap_or(u64::MAX), e))
        })
        .collect();
    hits.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    hits.into_iter()
        .take(LOCAL_SUGGESTIONS)
        .map(|(.., e)| e)
        .collect()
}

/// `v` rounded to two decimals and written without trailing zeros: `52.5`,
/// `15`, `-40.83`.
fn two_decimals(v: f64) -> String {
    let r = (v * 100.0).round() / 100.0;
    // No `-0`.
    format!("{}", if r == 0.0 { 0.0 } else { r })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crss(s: &[CrsSuggestion]) -> Vec<&str> {
        s.iter().map(|s| s.crs.as_str()).collect()
    }

    const WORLD: [&str; 3] = ["EPSG:8857", "ESRI:54030", "ESRI:54042"];

    #[test]
    fn the_world_and_an_empty_project_get_world_projections() {
        assert_eq!(crss(&suggestions_for(None)), WORLD);
        let ne = Bbox::new(-180.0, -90.0, 180.0, 83.6);
        assert_eq!(crss(&suggestions_for(Some(ne))), WORLD);
        assert!(suggestions_for(None)[0].reason.contains("world"));
    }

    #[test]
    fn switzerland_gets_lv95_first() {
        let s = suggestions_for(Some(Bbox::new(5.9, 45.8, 10.5, 47.8)));
        let c = crss(&s);
        assert_eq!(c[0], "EPSG:2056", "{s:#?}");
        assert_eq!(s[0].name, "CH1903+ / LV95");
        assert!(s[0].reason.contains("Switzerland"), "{}", s[0].reason);
        // LV03 has the same area of use; the tie goes to LV95.
        let lv03 = c.iter().position(|&c| c == "EPSG:21781");
        assert!(lv03.is_some_and(|p| p > 0), "{c:?}");
        assert!(c.len() <= LOCAL_SUGGESTIONS);
        assert!(
            c.iter()
                .all(|c| crs_catalog::lookup(c).is_some_and(|e| !e.deprecated)),
            "{c:?}"
        );
    }

    #[test]
    fn europe_gets_equal_area_projections_centred_on_it() {
        let s = suggestions_for(Some(Bbox::new(-10.0, 35.0, 40.0, 70.0)));
        assert_eq!(
            crss(&s),
            [
                "+proj=laea +lat_0=52.5 +lon_0=15 +datum=WGS84 +units=m +no_defs",
                "+proj=aea +lat_1=40.83 +lat_2=64.17 +lat_0=52.5 +lon_0=15 +datum=WGS84 \
                 +units=m +no_defs",
            ]
        );
        for suggestion in &s {
            validate_crs(&suggestion.crs).unwrap();
        }
    }

    #[test]
    fn antarctica_gets_the_south_polar_stereographic() {
        let s = suggestions_for(Some(Bbox::new(-180.0, -90.0, 180.0, -60.0)));
        let c = crss(&s);
        assert!(c.contains(&"EPSG:3031"), "{c:?}");
        assert!(!c.contains(&"EPSG:3995"), "{c:?}");
    }

    #[test]
    fn greenland_gets_equal_area_and_polar_projections_not_a_grid() {
        let s = suggestions_for(Some(Bbox::new(-73.0, 59.8, -11.3, 83.6)));
        let c = crss(&s);
        // Centred north of 70°: the polar rule comes before the LAEA one.
        assert_eq!(c[0], "EPSG:3995", "{c:?}");
        assert!(
            c[1].starts_with("+proj=laea +lat_0=71.7 +lon_0=-42.15"),
            "{c:?}"
        );
        assert!(
            c.iter()
                .all(|c| c.starts_with("+proj=") || *c == "EPSG:3995"),
            "no national grid: {c:?}"
        );
    }

    #[test]
    fn tasmania_gets_a_utm_zone_or_a_gda_grid() {
        let s = suggestions_for(Some(Bbox::new(144.6, -43.6, 148.5, -40.6)));
        let c = crss(&s);
        assert!(!c.is_empty() && c.len() <= LOCAL_SUGGESTIONS, "{c:?}");
        assert!(
            s.iter()
                .any(|s| s.name.contains("UTM zone") || s.name.contains("GDA")),
            "{s:#?}"
        );
        for crs in c {
            let entry = crs_catalog::lookup(crs).unwrap();
            assert!(
                !entry.deprecated && entry.kind == CrsKind::Projected,
                "{entry:?}"
            );
        }
    }

    #[test]
    fn two_decimals_drops_trailing_zeros() {
        assert_eq!(two_decimals(52.5), "52.5");
        assert_eq!(two_decimals(15.0), "15");
        assert_eq!(two_decimals(40.833_333), "40.83");
        assert_eq!(two_decimals(-0.001), "0");
        assert_eq!(two_decimals(-12.345_6), "-12.35");
    }
}
