//! The CRS catalog (#26): every geographic 2D and projected CRS of the
//! Earth in the PROJ database GDAL links, with its name, area of use and
//! projection method, for the projection picker to list and search and for
//! `carto_session::Session::suggest_crs` to pick national grids from.

use std::ffi::{CStr, c_char, c_int};
use std::sync::OnceLock;

use carto_core::Bbox;

/// Whether a CRS has angular (longitude, latitude) or projected coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CrsKind {
    Geographic,
    Projected,
}

impl CrsKind {
    /// `geographic` or `projected`.
    pub fn as_str(self) -> &'static str {
        match self {
            CrsKind::Geographic => "geographic",
            CrsKind::Projected => "projected",
        }
    }
}

/// One CRS of the PROJ database.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct CrsEntry {
    /// `AUTHORITY:CODE`, e.g. `EPSG:2056`: what `Session::set_crs` takes.
    pub crs: String,
    /// E.g. `CH1903+ / LV95`.
    pub name: String,
    pub kind: CrsKind,
    /// Superseded in its authority's register; still usable.
    pub deprecated: bool,
    /// The area of use, e.g. `Liechtenstein; Switzerland.`.
    pub area: Option<String>,
    /// The area of use in longitude and latitude degrees. `min_x` is the
    /// west edge and `max_x` the east one, so `min_x > max_x` for an area
    /// that crosses the antimeridian.
    pub bounds: Option<Bbox>,
    /// The projection method, e.g. `Hotine Oblique Mercator (variant B)`;
    /// `None` for a geographic CRS.
    pub method: Option<String>,
}

impl CrsEntry {
    /// The authority, e.g. `EPSG`.
    pub fn authority(&self) -> &str {
        self.crs.split_once(':').map_or("", |(a, _)| a)
    }

    /// The code within the authority, e.g. `2056`.
    pub fn code(&self) -> &str {
        self.crs.split_once(':').map_or(&self.crs, |(_, c)| c)
    }

    /// The width of [`bounds`](Self::bounds) in degrees of longitude,
    /// across the antimeridian when it crosses it.
    pub fn bounds_width(&self) -> Option<f64> {
        self.bounds.map(|b| lon_span(b.min_x, b.max_x))
    }

    /// The area of [`bounds`](Self::bounds) in square degrees: a measure
    /// of how local the CRS is, for ranking, not a ground area.
    pub fn bounds_area(&self) -> Option<f64> {
        self.bounds.map(|b| lon_span(b.min_x, b.max_x) * b.height())
    }

    /// Whether [`bounds`](Self::bounds) hold `extent` (longitude and
    /// latitude, not crossing the antimeridian), with `tolerance` degrees
    /// to spare on every side. `false` without bounds.
    pub fn bounds_contain(&self, extent: &Bbox, tolerance: f64) -> bool {
        let Some(b) = self.bounds else {
            return false;
        };
        let lat = b.min_y - tolerance <= extent.min_y && extent.max_y <= b.max_y + tolerance;
        let width = lon_span(b.min_x, b.max_x) + 2.0 * tolerance;
        // The extent's west edge measured eastwards from the bounds' west edge.
        let west = b.min_x - tolerance;
        let offset = (extent.min_x - west).rem_euclid(360.0);
        lat && offset + extent.width() <= width
    }
}

/// Degrees from `west` eastwards to `east`, 360 for a whole circle.
fn lon_span(west: f64, east: f64) -> f64 {
    if east >= west {
        east - west
    } else {
        east - west + 360.0
    }
}

/// Every geographic 2D and projected CRS of the Earth in the PROJ database
/// (EPSG, ESRI, IGNF and OGC; the IAU's, of the Earth and other bodies,
/// left out), in a stable
/// order: EPSG first, then ESRI, then the others by name, each by code.
/// Read from GDAL once, on first use, then kept.
pub fn catalog() -> &'static [CrsEntry] {
    crate::runtime::begin_use();
    static CATALOG: OnceLock<Vec<CrsEntry>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut entries = read_catalog();
        entries.sort_by(|a, b| code_order(a).cmp(&code_order(b)));
        entries
    })
}

/// The entry for `crs` (`EPSG:2056`, `epsg:2056`, `2056`), if the catalog
/// has it.
pub fn lookup(crs: &str) -> Option<&'static CrsEntry> {
    let wanted = normalize_code(crs.trim())?;
    catalog()
        .iter()
        .find(|e| e.crs.eq_ignore_ascii_case(&wanted))
}

/// `AUTH:CODE` for `AUTH:CODE` or a bare number (EPSG).
fn normalize_code(q: &str) -> Option<String> {
    if !q.is_empty() && q.bytes().all(|b| b.is_ascii_digit()) {
        return Some(format!("EPSG:{q}"));
    }
    let (auth, code) = q.split_once(':')?;
    let (auth, code) = (auth.trim(), code.trim());
    (!auth.is_empty() && !code.is_empty() && !auth.contains(' ') && !code.contains(' '))
        .then(|| format!("{}:{code}", auth.to_ascii_uppercase()))
}

/// The catalog's order: authority (EPSG, ESRI, then the others by name),
/// then the code, numerically where it is a number.
fn code_order(e: &CrsEntry) -> (u8, &str, u64, &str) {
    let auth = e.authority();
    let rank = match auth {
        "EPSG" => 0,
        "ESRI" => 1,
        _ => 2,
    };
    let code = e.code();
    (rank, auth, code.parse().unwrap_or(u64::MAX), code)
}

/// The catalog entries that match `query`, best first, at most `limit`:
/// - an exact `AUTH:CODE` or bare EPSG code (`EPSG:2056`, `esri:54030`,
///   `2056`), then
/// - names that start with the query, then
/// - names, areas of use or projection methods that contain it (a country
///   adjective such as `swiss` also finds the country's name),
///
/// case-insensitively, with deprecated entries after current ones (but for
/// an exact code). A projection-method query (`robinson`) ranks world-area
/// entries first, preferring the named World variant to the Sphere variant,
/// and whole name words to substrings. Ties follow catalog order. Several words must each be found, in any order.
/// An empty query matches nothing.
pub fn search(query: &str, limit: usize) -> Vec<&'static CrsEntry> {
    let q = query.trim().to_lowercase();
    if q.is_empty() || limit == 0 {
        return Vec::new();
    }
    let exact = normalize_code(&q);
    let words: Vec<&str> = q.split_whitespace().collect();
    let method_query = catalog().iter().any(|e| {
        e.method
            .as_deref()
            .is_some_and(|method| method.eq_ignore_ascii_case(&q))
            // GDAL's catalog omits method metadata for some ESRI entries.
            // Their World_/Sphere_ names supply the method unambiguously.
            || {
                let name = e.name.to_lowercase();
                is_world(e)
                    && name
                        .strip_prefix("world_")
                        .or_else(|| name.strip_prefix("sphere_"))
                        .is_some_and(|method| method.replace('_', " ") == q)
            }
    });
    let mut hits = Vec::new();
    for (i, e) in catalog().iter().enumerate() {
        let rank = if exact
            .as_deref()
            .is_some_and(|c| e.crs.eq_ignore_ascii_case(c))
        {
            0
        } else {
            let name = e.name.to_lowercase();
            if name.starts_with(&q) {
                1
            } else if method_query && words.iter().all(|w| whole_word_found(&name, w)) {
                2
            } else {
                let mut text = name;
                for extra in [&e.area, &e.method].into_iter().flatten() {
                    text.push('\n');
                    text.push_str(&extra.to_lowercase());
                }
                text.push('\n');
                text.push_str(&e.crs.to_lowercase());
                if words.iter().all(|w| word_found(&text, w)) {
                    3
                } else {
                    continue;
                }
            }
        };
        let area_rank = if method_query {
            match (
                is_world(e),
                whole_word_found(&e.name.to_lowercase(), "world"),
            ) {
                (true, true) => 0,
                (true, false) => 1,
                (false, _) => 2,
            }
        } else {
            0
        };
        hits.push((rank, rank > 0 && e.deprecated, area_rank, i, e));
    }
    hits.sort_by_key(|&(rank, deprecated, area, i, _)| (rank.min(1), deprecated, area, rank, i));
    hits.into_iter().take(limit).map(|(.., e)| e).collect()
}

fn is_world(entry: &CrsEntry) -> bool {
    entry
        .bounds
        .is_some_and(|b| lon_span(b.min_x, b.max_x) >= 360.0 && b.height() >= 180.0)
}

/// Name components use spaces, underscores, slashes and hyphens alike.
fn whole_word_found(text: &str, word: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric())
        .any(|part| part == word)
}

/// Adjectives people search by, and the country names areas of use spell.
const DEMONYMS: &[(&str, &str)] = &[
    ("swiss", "switzerland"),
    ("british", "britain"),
    ("dutch", "netherlands"),
    ("french", "france"),
    ("german", "germany"),
    ("danish", "denmark"),
    ("swedish", "sweden"),
    ("norwegian", "norway"),
    ("finnish", "finland"),
    ("irish", "ireland"),
    ("spanish", "spain"),
    ("portuguese", "portugal"),
    ("italian", "italy"),
    ("austrian", "austria"),
    ("belgian", "belgium"),
    ("polish", "poland"),
    ("japanese", "japan"),
    ("australian", "australia"),
    ("canadian", "canada"),
    ("american", "united states"),
];

/// `word` in `text`, or, for a country adjective, the country's name.
fn word_found(text: &str, word: &str) -> bool {
    text.contains(word)
        || DEMONYMS
            .iter()
            .any(|&(adjective, country)| adjective == word && text.contains(country))
}

/// `OSRGetCRSInfoListFromDatabase`, which the `gdal` crate does not wrap,
/// for every authority, kept to geographic 2D and projected CRSs of the
/// Earth outside the IAU's register.
fn read_catalog() -> Vec<CrsEntry> {
    let mut count: c_int = 0;
    // SAFETY: a null authority asks for every authority and null parameters
    // for the defaults; `count` is a valid out pointer. The returned list,
    // when not null, holds `count` valid pointers and is freed below, after
    // everything it points to has been copied.
    let list = unsafe {
        gdal_sys::OSRGetCRSInfoListFromDatabase(std::ptr::null(), std::ptr::null(), &mut count)
    };
    if list.is_null() {
        return Vec::new();
    }
    let len = usize::try_from(count).unwrap_or(0);
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        // SAFETY: `i < count` indexes the list GDAL returned; each item is
        // a valid `OSRCRSInfo` until the list is destroyed.
        let info = unsafe { &**list.add(i) };
        // SAFETY (for every `text` call): the strings are NUL-terminated or
        // null, and live as long as the list.
        let kind = match info.eType {
            gdal_sys::OSRCRSType::OSR_CRS_TYPE_GEOGRAPHIC_2D => CrsKind::Geographic,
            gdal_sys::OSRCRSType::OSR_CRS_TYPE_PROJECTED => CrsKind::Projected,
            _ => continue,
        };
        let body = unsafe { text(info.pszCelestialBodyName) };
        if body.as_deref().is_some_and(|b| b != "Earth") {
            continue;
        }
        let auth = unsafe { text(info.pszAuthName) };
        let code = unsafe { text(info.pszCode) };
        let name = unsafe { text(info.pszName) };
        let (Some(auth), Some(code), Some(name)) = (auth, code, name) else {
            continue;
        };
        // The planetary authority's Earth entries duplicate EPSG's on spheres.
        if auth.starts_with("IAU") {
            continue;
        }
        let bounds = (info.bBboxValid != 0).then(|| {
            Bbox::new(
                info.dfWestLongitudeDeg,
                info.dfSouthLatitudeDeg,
                info.dfEastLongitudeDeg,
                info.dfNorthLatitudeDeg,
            )
        });
        out.push(CrsEntry {
            crs: format!("{auth}:{code}"),
            name,
            kind,
            deprecated: info.bDeprecated != 0,
            area: unsafe { text(info.pszAreaName) },
            bounds,
            method: match kind {
                CrsKind::Projected => unsafe { text(info.pszProjectionMethod) },
                CrsKind::Geographic => None,
            },
        });
    }
    // SAFETY: `list` came from OSRGetCRSInfoListFromDatabase, is destroyed
    // once, and nothing borrowed from it is used afterwards.
    unsafe { gdal_sys::OSRDestroyCRSInfoList(list) };
    out
}

/// An owned copy of a C string; `None` for null or empty.
///
/// # Safety
/// `p` is null or points to a NUL-terminated string.
unsafe fn text(p: *const c_char) -> Option<String> {
    if p.is_null() {
        return None;
    }
    // SAFETY: the caller's contract.
    let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    (!s.is_empty()).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(crs: &str) -> &'static CrsEntry {
        lookup(crs).unwrap_or_else(|| panic!("{crs} is not in the catalog"))
    }

    #[test]
    fn the_catalog_lists_projected_and_geographic_crss() {
        let start = std::time::Instant::now();
        let all = catalog();
        println!("catalog: {} entries in {:?}", all.len(), start.elapsed());
        assert!(all.len() > 5_000, "{}", all.len());

        let lv95 = entry("EPSG:2056");
        assert_eq!(lv95.name, "CH1903+ / LV95");
        assert_eq!(lv95.kind, CrsKind::Projected);
        assert!(!lv95.deprecated);
        assert!(lv95.area.as_deref().unwrap().contains("Switzerland"));
        let bern = Bbox::new(7.44, 46.95, 7.44, 46.95);
        assert!(lv95.bounds_contain(&bern, 0.0), "{:?}", lv95.bounds);
        assert!(lv95.method.as_deref().unwrap().contains("Oblique Mercator"));

        let wgs84 = entry("4326");
        assert_eq!(wgs84.kind, CrsKind::Geographic);
        assert_eq!(wgs84.method, None);
        assert_eq!(entry("esri:54030").name, "World_Robinson");
        let iau: Vec<_> = all
            .iter()
            .filter(|e| e.crs.starts_with("IAU"))
            .take(3)
            .collect();
        assert!(iau.is_empty(), "other bodies: {iau:?}");
        assert_eq!(all[0].authority(), "EPSG");
    }

    #[test]
    fn bounds_across_the_antimeridian() {
        let fiji = CrsEntry {
            crs: "X:1".into(),
            name: "x".into(),
            kind: CrsKind::Projected,
            deprecated: false,
            area: None,
            bounds: Some(Bbox::new(176.0, -20.0, -178.0, -12.0)),
            method: None,
        };
        assert_eq!(fiji.bounds_width(), Some(6.0));
        assert!(fiji.bounds_contain(&Bbox::new(177.0, -19.0, 179.0, -16.0), 0.0));
        assert!(fiji.bounds_contain(&Bbox::new(-179.5, -19.0, -178.5, -16.0), 0.0));
        assert!(!fiji.bounds_contain(&Bbox::new(170.0, -19.0, 179.0, -16.0), 0.0));
        assert!(fiji.bounds_contain(&Bbox::new(175.5, -19.0, 179.0, -16.0), 0.5));
        assert!(!fiji.bounds_contain(&Bbox::new(177.0, -21.0, 179.0, -16.0), 0.5));
    }

    #[test]
    fn search_ranks_codes_then_name_prefixes_then_matches() {
        let first = |q: &str| search(q, 20).first().map(|e| e.crs.as_str());
        assert_eq!(first("lv95"), Some("EPSG:2056"));
        assert_eq!(first("2056"), Some("EPSG:2056"));
        assert_eq!(first("epsg:2056"), Some("EPSG:2056"));
        assert_eq!(first("ESRI:54030"), Some("ESRI:54030"));
        assert_eq!(first("CH1903+"), Some("EPSG:2056"));
        assert_eq!(first("british national"), Some("EPSG:27700"));
        assert_eq!(first("equal earth"), Some("EPSG:8857"));
        // The area of use: "Liechtenstein; Switzerland."
        assert_eq!(first("switzerland"), Some("EPSG:2056"));
        assert_eq!(first("swiss"), Some("EPSG:2056"));
        assert!(search("", 10).is_empty());
        assert!(search("lv95", 0).is_empty());
        assert!(search("no such projection anywhere", 10).is_empty());
        assert_eq!(search("utm zone", 7).len(), 7);
    }

    #[test]
    fn method_search_prefers_world_projections_to_local_namesakes() {
        let hits = search("robinson", 100);
        assert_eq!(hits[0].crs, "ESRI:54030", "{hits:?}");
        let position = |code| hits.iter().position(|e| e.crs == code).unwrap();
        assert!(position("ESRI:53030") < position("EPSG:23328"));
        assert_eq!(search("ROBINSON", 1)[0].crs, "ESRI:54030");
        // An explicit local code remains exact, and a local name is still
        // searchable rather than removed by a world-projection preference.
        assert_eq!(search("EPSG:23328", 1)[0].crs, "EPSG:23328");
        assert_eq!(search("ICS83-Robinson", 1)[0].crs, "EPSG:23328");
        assert!(whole_word_found("world_robinson", "robinson"));
        assert!(!whole_word_found("world_robinson", "robin"));
    }

    #[test]
    fn deprecated_entries_rank_after_current_ones() {
        // Names shared by a current and a deprecated entry.
        let mut shared = None;
        for d in catalog().iter().filter(|e| e.deprecated) {
            if catalog().iter().any(|c| !c.deprecated && c.name == d.name) {
                shared = Some(d);
                break;
            }
        }
        let d = shared.expect("a deprecated CRS with a current namesake");
        let hits = search(&d.name, 50);
        let pos = |want: bool| {
            hits.iter()
                .position(|e| e.name == d.name && e.deprecated == want)
        };
        let (current, deprecated) = (pos(false).unwrap(), pos(true).unwrap());
        assert!(current < deprecated, "{}: {hits:?}", d.name);
        // An exact code still comes first.
        assert_eq!(search(&d.crs, 5)[0].crs, d.crs);
    }
}
