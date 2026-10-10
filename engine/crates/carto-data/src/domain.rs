//! Projection domains (#12, PLAN §3.2 and §8): the part of the globe a map
//! projection can show, so that geographic data is clipped to it, and split
//! where the projection cuts the globe open, before `ST_Transform`. Without
//! this, Antarctica in Web Mercator reaches infinity, polygons that straddle
//! a projection's edge streak across the map, and points near an azimuthal
//! projection's antipode come back as non-finite coordinates.
//!
//! The domain follows from the CRS's projection method and parameters, read
//! from the PROJ string GDAL's OSR exports for it:
//!
//! - Cylindrical, pseudo-cylindrical and conic projections (Mercator, Equal
//!   Earth, Robinson, Albers, …) show the world on one sheet, cut open along
//!   the meridian opposite their central meridian (`lon_0 ± 180°`), with a
//!   latitude limit where a pole is at infinity (±85.0511° for Mercator, 30°
//!   short of a Lambert conformal conic's far pole) and, for interrupted
//!   projections (Goode's homolosine), more cuts in one hemisphere. Where a
//!   conic draws a pole as an arc, the sheet stops a hair short of it, so
//!   that a polygon's edge along the pole (Antarctica's) follows the arc
//!   rather than a straight line across the map.
//! - Azimuthal projections show a spherical cap around their centre
//!   (`lat_0`, `lon_0`): the visible hemisphere for the orthographic, 60°
//!   for the gnomonic and 142° for the stereographic (d3-geo's choices:
//!   beyond them the scale runs away to infinity), and all but 10° around
//!   the antipode, which they spread over the map's rim, for the equal-area
//!   and equidistant ones. Transverse and oblique Mercator projections (UTM,
//!   the Swiss oblique Mercator) are clipped like them, to the cap that
//!   stays 10° from their two points at infinity.
//!
//! Other methods are not clipped. The CRS's area of use (EPSG's, from
//! PROJ) never limits the domain, so Europe's equal-area projection
//! (EPSG:3035) still shows the whole globe but the antipode: it only stands
//! in for a centre the PROJ string leaves out.
//!
//! Clipping removes the region outside the domain with one `ST_Difference`,
//! which keeps the geometry's dimension (polygons stay polygons, lines
//! lines) and leaves an empty geometry for a feature wholly outside, which
//! the queries then drop. A feature whose bounding box is safely inside
//! skips it. The removed region's edges are densified so that clipped edges,
//! once projected, follow the edge of the map. Data may use longitudes from
//! −360° to 360° (0..360, or crossing ±180°).
//!
//! A domain is written in the longitudes of the data it clips: east of
//! Greenwich, or of the layer's own prime meridian when its geographic CRS
//! has another (NTF (Paris) in degrees, Batavia (Jakarta), Madrid 1870), by
//! whose offset the domain is shifted (#121; [`prime_meridian_of`]). The
//! cuts, the caps' centres and the bounding-box tests all follow from the
//! shifted central meridian; latitudes need no shift. A geographic CRS in
//! another angular unit than the degree (NTF (Paris) as EPSG:4807, in
//! grads) gets the domain drawn in degrees with every coordinate then
//! divided by the unit's size in degrees, so that it is in the data's own
//! unit (#132). Where PROJ also shifts the data's datum on the way to the
//! projection's geographic CRS (NTF to WGS 84, some hundred metres), the
//! projection's cuts are curves in the data's longitudes, and a sheet's
//! cuts are moved onto them (#195; `DatumShift`).

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, OnceLock};

use carto_core::Bbox;
use gdal::spatial_ref::{AxisMappingStrategy, CoordTransform, SpatialRef};

use crate::vector::spatial_ref_without_io;

/// A longitude and latitude, in degrees.
type LonLat = (f64, f64);

/// Half the width of the slit cut along a cut meridian, in degrees (about a
/// centimetre). It keeps the two sides separate rings after the cut, and
/// PROJ, which only wraps a longitude more than 1e-12 rad past ±180° from
/// the central meridian, then puts each side on its own edge of the map. It
/// is far above GEOS's snapping tolerance for the excluded region's extent
/// (about 1e-12 of it), so a fallback to snap-rounding cannot close it.
const GAP: f64 = 1e-7;

/// Data longitudes handled, −LON_LIMIT..LON_LIMIT: −360..360 and a margin.
const LON_LIMIT: f64 = 361.0;

/// The latitude the excluded region reaches past the poles, so none of its
/// edges runs along a pole, where polygons such as Antarctica have edges.
const BEYOND_POLE: f64 = 91.0;

/// The "everything" rectangle that the domain is cut out of, larger than
/// every piece of the domain.
const SHELL: Bbox = Bbox {
    min_x: -800.0,
    min_y: -92.0,
    max_x: 800.0,
    max_y: 92.0,
};

/// Latitude limit of the Mercator projections: Web Mercator's square.
const MERCATOR_LAT: f64 = 85.0511;

/// How far from a point at infinity (or, for the equal-area and equidistant
/// azimuthals, the antipode, which they spread over the map's rim) a domain
/// stops, in degrees: the scale there is already enormous.
const SINGULAR_MARGIN: f64 = 10.0;

/// The orthographic projection's cap: the visible hemisphere, a degree
/// short of the horizon.
const ORTHOGRAPHIC_RADIUS: f64 = 89.0;

/// The gnomonic projection's cap, d3-geo's: the scale is 4× the centre's.
const GNOMONIC_RADIUS: f64 = 60.0;

/// The stereographic projection's cap, d3-geo's: the scale is 9× the
/// centre's (263× at 170°), so a world layer in a polar stereographic CRS
/// does not zoom out to a ring of Antarctica around a dot of Arctic.
const STEREOGRAPHIC_RADIUS: f64 = 142.0;

/// How far short of a pole a conic that draws it as an arc stops, in
/// degrees: an edge there, unlike an edge along the pole, is densified.
const POLE_MARGIN: f64 = 1e-6;

/// How far short of its far pole, which is at infinity, a Lambert conformal
/// conic stops, in degrees: the scale there grows fast (about 6× the
/// equator's at 60° S on a cone for Canada, 50× at 80° S).
const CONFORMAL_CONIC_MARGIN: f64 = 30.0;

/// Vertices on a cap's boundary circle (one every 5° of azimuth).
const CAP_VERTICES: usize = 72;

/// Longitude step of a cap boundary that circles a pole, in degrees.
const CURVE_STEP: f64 = 5.0;

/// Latitude step of a clipped meridian edge, in degrees.
const MERIDIAN_STEP: f64 = 2.0;

/// Longitude step of a clipped parallel edge (a conic's latitude limit).
const PARALLEL_STEP: f64 = 5.0;

/// Where a map projection can show the globe; see the [module docs](self).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ProjectionDomain {
    /// The PROJ method, e.g. `laea`.
    method: String,
    shape: Shape,
    /// The region outside the domain, as WKT in longitude and latitude.
    excluded_wkt: String,
    /// When a geometry needs no clipping, by its bounding box; `None` when
    /// every geometry is clipped.
    safe: Option<SafeTest>,
}

#[derive(Debug, Clone, PartialEq)]
enum Shape {
    /// The world on one sheet, cut along the meridian `lon_0 + 180°`.
    Sheet {
        /// Central meridian, in −180..180.
        lon_0: f64,
        /// The latitudes shown, south to north: −90..90 unless a pole is at
        /// infinity.
        lat_range: (f64, f64),
        /// An interrupted projection's further cuts, each along a half
        /// meridian from the equator to a pole: (longitude east of
        /// `lon_0`, whether the cut is in the northern hemisphere).
        interruptions: Vec<(f64, bool)>,
        /// Whether meridians and parallels are straight lines, so clipped
        /// edges need no densifying.
        cylindrical: bool,
    },
    /// A spherical cap: the points within `radius` degrees of `center`.
    Cap { center: LonLat, radius: f64 },
}

/// When a geometry needs no clipping: its bounding box lies within one of
/// the longitude ranges (when there are any) and within the latitude range
/// (when there is one), and overlaps none of the `disjoint_from` boxes.
#[derive(Debug, Clone, PartialEq, Default)]
struct SafeTest {
    lon_ranges: Vec<(f64, f64)>,
    lat_range: Option<(f64, f64)>,
    disjoint_from: Vec<Bbox>,
}

/// A polygon: a closed exterior ring and closed holes.
#[derive(Debug, Clone, PartialEq)]
struct Polygon {
    exterior: Vec<LonLat>,
    holes: Vec<Vec<LonLat>>,
}

impl Polygon {
    fn bbox(&self) -> Bbox {
        let mut b = Bbox::new(
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        );
        for &(x, y) in &self.exterior {
            b.min_x = b.min_x.min(x);
            b.min_y = b.min_y.min(y);
            b.max_x = b.max_x.max(x);
            b.max_y = b.max_y.max(y);
        }
        b
    }
}

impl ProjectionDomain {
    /// The domain of `crs` (anything [`validate_crs`](crate::validate_crs)
    /// accepts), or `None` for a geographic CRS, a method without a known
    /// domain, or a CRS GDAL cannot read. Its longitudes are those of data
    /// on the prime meridian `source_pm`, in degrees east of Greenwich (0
    /// for most geographic CRSs), counted in units of `degrees_per_unit`
    /// degrees (1, or 0.9 for grads; see the [module docs](self)). Domains
    /// are cached by definition, prime meridian and unit, since every render
    /// compiles one query per layer. Layers are clipped to the domain
    /// [`for_layer`](Self::for_layer) gives, which also knows their datum.
    #[cfg(test)]
    pub(crate) fn for_crs(
        crs: &str,
        source_pm: f64,
        degrees_per_unit: f64,
    ) -> Option<Arc<ProjectionDomain>> {
        Self::cached(crs, None, source_pm, degrees_per_unit)
    }

    /// [`for_crs`](Self::for_crs) for a layer in the geographic CRS
    /// `source_crs`, whose prime meridian and unit are `source_pm` and
    /// `degrees_per_unit`. Where PROJ shifts the layer's datum on its way
    /// to the projection, which moves its longitudes by more than the prime
    /// meridian and unit account for (EPSG:4807's by some hundred metres on
    /// the way to WGS 84), a sheet's cuts follow the shift (#195;
    /// [`DatumShift`]).
    pub(crate) fn for_layer(
        crs: &str,
        source_crs: &str,
        source_pm: f64,
        degrees_per_unit: f64,
    ) -> Option<Arc<ProjectionDomain>> {
        Self::cached(crs, Some(source_crs), source_pm, degrees_per_unit)
    }

    fn cached(
        crs: &str,
        source_crs: Option<&str>,
        source_pm: f64,
        degrees_per_unit: f64,
    ) -> Option<Arc<ProjectionDomain>> {
        type Key = (String, Option<String>, u64, u64);
        type Cache = Mutex<HashMap<Key, Option<Arc<ProjectionDomain>>>>;
        static CACHE: OnceLock<Cache> = OnceLock::new();
        const MAX_ENTRIES: usize = 64;
        let cache = CACHE.get_or_init(Cache::default);
        let lock = || {
            cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
        };
        let key = (
            crs.to_string(),
            source_crs.map(str::to_string),
            source_pm.to_bits(),
            degrees_per_unit.to_bits(),
        );
        if let Some(domain) = lock().get(&key) {
            return domain.clone();
        }
        let domain =
            Self::from_definition(crs, source_crs, source_pm, degrees_per_unit).map(Arc::new);
        match &domain {
            Some(d) => {
                tracing::debug!(crs, source_pm, degrees_per_unit, method = %d.method, shape = ?d.shape, "projection domain")
            }
            None => tracing::debug!(crs, "no projection domain: geometry is not clipped"),
        }
        let mut cache = lock();
        if cache.len() >= MAX_ENTRIES {
            cache.clear();
        }
        cache.insert(key, domain.clone());
        domain
    }

    fn from_definition(
        crs: &str,
        source_crs: Option<&str>,
        source_pm: f64,
        degrees_per_unit: f64,
    ) -> Option<ProjectionDomain> {
        let srs = spatial_ref_without_io(crs)?;
        if !srs.is_projected() {
            return None;
        }
        let proj4 = srs.to_proj4().ok()?;
        let area_centre = srs.area_of_use().map(|a| {
            // An area whose west bound is east of its east bound crosses
            // ±180°.
            let (west, east) = (a.west_lon_degree, a.east_lon_degree);
            let width = if east >= west {
                east - west
            } else {
                east - west + 360.0
            };
            (
                normalize_lon(west + width / 2.0),
                (a.south_lat_degree + a.north_lat_degree) / 2.0,
            )
        });
        let shift = source_crs.and_then(|source| DatumShift::new(source, &srs));
        Self::from_proj4(
            &proj4,
            area_centre,
            source_pm,
            degrees_per_unit,
            shift.as_ref(),
        )
    }

    /// The domain of the projection a PROJ string describes, in longitudes
    /// east of the prime meridian `source_pm` (degrees east of Greenwich),
    /// in units of `degrees_per_unit` degrees. `area_centre`, the centre of
    /// the CRS's area of use, in degrees east of Greenwich, stands in for
    /// `lon_0` or `lat_0` when the string leaves them out. A sheet's cuts
    /// follow the datum `shift`, if any.
    fn from_proj4(
        proj4: &str,
        area_centre: Option<LonLat>,
        source_pm: f64,
        degrees_per_unit: f64,
        shift: Option<&DatumShift>,
    ) -> Option<ProjectionDomain> {
        let params = ProjParams::parse(proj4);
        let method = params.text("proj")?;
        let prime_meridian = match params.text("pm") {
            None => 0.0,
            Some(pm) => prime_meridian(pm)?,
        };
        let utm_meridian = params
            .number("zone")
            .filter(|_| method == "utm")
            .map(|zone| zone * 6.0 - 183.0);
        let lon_0 = params
            .number("lon_0")
            .or(utm_meridian)
            .or(area_centre.map(|c| c.0))
            .unwrap_or(0.0);
        // East of Greenwich, then of the data's prime meridian: every
        // longitude of the domain follows from this one.
        let lon_0 = normalize_lon(lon_0 + prime_meridian - source_pm);
        let lat_0 = params
            .number("lat_0")
            .or(area_centre.map(|c| c.1))
            .unwrap_or(0.0);
        let centre = (lon_0, lat_0);
        let interrupted = |interruptions: Vec<(f64, bool)>| Shape::Sheet {
            lon_0,
            lat_range: (-90.0, 90.0),
            interruptions,
            cylindrical: false,
        };
        let sheet = |lat_range: (f64, f64), cylindrical: bool| Shape::Sheet {
            lon_0,
            lat_range,
            interruptions: Vec::new(),
            cylindrical,
        };
        let cap = |center: LonLat, radius: f64| Shape::Cap { center, radius };
        let shape = match method {
            "merc" | "webmerc" | "tobmerc" => sheet((-MERCATOR_LAT, MERCATOR_LAT), true),
            m if CYLINDRICAL.contains(&m) => sheet((-90.0, 90.0), true),
            m if SHEETS.contains(&m) => sheet((-90.0, 90.0), false),
            // Albers and the equidistant conic draw both poles as arcs.
            "aea" | "eqdc" | "leac" => sheet((POLE_MARGIN - 90.0, 90.0 - POLE_MARGIN), false),
            "lcc" => {
                // The cone's apex is over one pole; the other is at infinity.
                let lat_1 = params.number("lat_1").unwrap_or(lat_0);
                let lat_2 = params.number("lat_2").unwrap_or(lat_1);
                let limit = 90.0 - CONFORMAL_CONIC_MARGIN;
                let lat_range = match (lat_1 + lat_2).partial_cmp(&0.0)? {
                    std::cmp::Ordering::Greater => (-limit, 90.0),
                    std::cmp::Ordering::Less => (-90.0, limit),
                    // Both standard parallels mirror the equator: Mercator.
                    std::cmp::Ordering::Equal => (-MERCATOR_LAT, MERCATOR_LAT),
                };
                sheet(lat_range, false)
            }
            "igh" | "imoll" => interrupted(vec![
                (-40.0, true),
                (-100.0, false),
                (-20.0, false),
                (80.0, false),
            ]),
            "igh_o" | "imoll_o" => interrupted(vec![
                (-90.0, true),
                (60.0, true),
                (-60.0, false),
                (90.0, false),
            ]),
            "laea" | "aeqd" => cap(centre, 180.0 - SINGULAR_MARGIN),
            "stere" | "sterea" => cap(centre, STEREOGRAPHIC_RADIUS),
            "ups" => {
                let pole = if params.flag("south") { -90.0 } else { 90.0 };
                cap((0.0, pole), STEREOGRAPHIC_RADIUS)
            }
            "ortho" => cap(centre, ORTHOGRAPHIC_RADIUS),
            "gnom" => cap(centre, GNOMONIC_RADIUS),
            "tmerc" | "etmerc" | "utm" | "somerc" => cap(centre, 90.0 - SINGULAR_MARGIN),
            "nsper" | "geos" => {
                // A view from `h` metres up: the cap within the horizon.
                let h = params.number("h").filter(|h| *h > 0.0)?;
                let a = params
                    .number("a")
                    .or(params.number("R"))
                    .unwrap_or(6_378_137.0);
                let center = if method == "geos" {
                    (lon_0, 0.0)
                } else {
                    centre
                };
                cap(center, (a / (a + h)).acos().to_degrees() - 0.5)
            }
            _ => return None,
        };
        Some(ProjectionDomain::new(
            method,
            shape,
            source_pm,
            degrees_per_unit,
            shift,
        ))
    }

    /// The domain of `shape`, in longitudes east of the prime meridian
    /// `source_pm` (degrees east of Greenwich), in units of
    /// `degrees_per_unit` degrees: drawn in degrees, a sheet's cuts then
    /// moved to follow the datum `shift` if there is one (#195), and then
    /// scaled (#132). A cap is left as it is: no edge of it is a cut, and
    /// a shift of some hundred metres moves its rim by as little.
    fn new(
        method: &str,
        shape: Shape,
        source_pm: f64,
        degrees_per_unit: f64,
        shift: Option<&DatumShift>,
    ) -> ProjectionDomain {
        let (mut excluded, mut safe) = match &shape {
            Shape::Sheet {
                lon_0,
                lat_range,
                interruptions,
                cylindrical,
            } => {
                let gap = if shift.is_some() { SHIFTED_GAP } else { GAP };
                let (mut excluded, mut safe) = sheet_clip(
                    *lon_0,
                    source_pm,
                    *lat_range,
                    interruptions,
                    !cylindrical,
                    gap,
                );
                if let Some(shift) = shift {
                    let moved = follow_shift(&mut excluded, |p| shift.correction(p));
                    if let Some(safe) = &mut safe {
                        widen_for_shift(safe, moved + gap);
                    }
                    tracing::debug!(method, moved, "the domain's cuts follow a datum shift");
                }
                (excluded, safe)
            }
            Shape::Cap { center, radius } => cap_clip(*center, *radius),
        };
        if degrees_per_unit != 1.0 {
            let unit = |v: f64| v / degrees_per_unit;
            for polygon in &mut excluded {
                for ring in std::iter::once(&mut polygon.exterior).chain(&mut polygon.holes) {
                    for point in ring {
                        *point = (unit(point.0), unit(point.1));
                    }
                }
            }
            if let Some(safe) = &mut safe {
                for range in &mut safe.lon_ranges {
                    *range = (unit(range.0), unit(range.1));
                }
                if let Some(range) = &mut safe.lat_range {
                    *range = (unit(range.0), unit(range.1));
                }
                for b in &mut safe.disjoint_from {
                    *b = Bbox::new(unit(b.min_x), unit(b.min_y), unit(b.max_x), unit(b.max_y));
                }
            }
        }
        ProjectionDomain {
            method: method.to_string(),
            shape,
            excluded_wkt: wkt(&excluded),
            safe,
        }
    }

    /// SQL for `geom_sql`, a geometry in longitude and latitude, clipped to
    /// the domain: the geometry itself when its bounding box is safely
    /// inside, else the geometry minus the region outside, which is empty
    /// when nothing of it is inside. The difference keeps only the parts of
    /// the highest dimension: GEOS's overlay of an invalid polygon (Natural
    /// Earth's United States, Sudan) can add a stray line.
    ///
    /// GEOS cannot overlay some invalid geometries at all (a
    /// `TopologyException`, as for Russia's polygon once moved into NTF
    /// (Paris) in grads, #178), and one such feature would fail the whole
    /// query. The difference is therefore taken under `TRY`, so that such a
    /// geometry clips to `NULL`. With `repair` it is then taken again of the
    /// geometry made valid (`ST_MakeValid`), and is `NULL` only if that fails
    /// too. Geometries GEOS overlays as they are, valid or not, are clipped
    /// exactly as before.
    ///
    /// A render leaves `repair` off and repairs the few `NULL`s in a second
    /// query (`Database::query_styled`): the SQL of the region outside is
    /// long (densified edges), and a second copy of it in every query costs
    /// more to parse and bind than the whole clip of a world map otherwise
    /// does (#178).
    pub(crate) fn clip_sql(&self, geom_sql: &str, repair: bool) -> String {
        let excluded = format!("ST_GeomFromText('{}')", self.excluded_wkt);
        let mut difference = format!("TRY(ST_Difference({geom_sql}, {excluded}))");
        if repair {
            difference = format!(
                "COALESCE({difference}, TRY(ST_Difference(ST_MakeValid({geom_sql}), {excluded})))"
            );
        }
        let difference = format!("ST_CollectionExtract({difference})");
        match self.safe_sql(geom_sql) {
            Some(safe) => format!("CASE WHEN {safe} THEN {geom_sql} ELSE {difference} END"),
            None => difference,
        }
    }

    fn safe_sql(&self, g: &str) -> Option<String> {
        let safe = self.safe.as_ref()?;
        let mut conditions = Vec::new();
        let lon_ranges: Vec<String> = safe
            .lon_ranges
            .iter()
            .map(|(west, east)| {
                format!(
                    "ST_XMin({g}) >= {} AND ST_XMax({g}) <= {}",
                    num(*west),
                    num(*east)
                )
            })
            .collect();
        match lon_ranges.as_slice() {
            [] => {}
            [one] => conditions.push(one.clone()),
            many => conditions.push(format!("(({}))", many.join(") OR ("))),
        }
        if let Some((south, north)) = safe.lat_range {
            conditions.push(format!(
                "ST_YMin({g}) >= {} AND ST_YMax({g}) <= {}",
                num(south),
                num(north)
            ));
        }
        for b in &safe.disjoint_from {
            conditions.push(format!(
                "NOT (ST_XMax({g}) >= {} AND ST_XMin({g}) <= {} AND ST_YMax({g}) >= {} AND ST_YMin({g}) <= {})",
                num(b.min_x),
                num(b.max_x),
                num(b.min_y),
                num(b.max_y)
            ));
        }
        (!conditions.is_empty()).then(|| conditions.join(" AND "))
    }
}

/// Cylindrical projections: straight meridians and parallels, finite poles.
const CYLINDRICAL: &[&str] = &["mill", "eqc", "cea", "gall", "comill", "patterson", "times"];

/// Pseudo-cylindrical, pseudo-conic and other whole-world projections whose
/// only cut is the meridian opposite `lon_0` and whose poles are finite
/// points or straight lines.
#[rustfmt::skip]
const SHEETS: &[&str] = &[
    "aitoff", "august", "boggs", "bonne", "collg", "crast", "denoy", "eck1", "eck2", "eck3",
    "eck4", "eck5", "eck6", "eqearth", "fahey", "fouc", "fouc_s", "gins8", "gn_sinu", "goode",
    "hammer", "hatano", "kav5", "kav7", "lagrng", "larr", "lask", "loxim", "mbt_fps", "mbt_s",
    "mbtfpp", "mbtfpq", "mbtfps", "moll", "natearth", "natearth2", "nell", "nell_h", "poly",
    "putp1", "putp2", "putp3", "putp3p", "putp4p", "putp5", "putp5p", "putp6", "putp6p",
    "qua_aut", "robin", "sinu", "urm5", "urmfps", "vandg", "vandg2", "vandg3", "vandg4", "wag1",
    "wag2", "wag3", "wag4", "wag5", "wag6", "wag7", "weren", "wink1", "wink2", "wintri",
];

/// The `+key=value` and `+flag` parameters of a PROJ string.
struct ProjParams<'a>(Vec<(&'a str, Option<&'a str>)>);

impl<'a> ProjParams<'a> {
    fn parse(proj4: &'a str) -> Self {
        ProjParams(
            proj4
                .split_whitespace()
                .filter_map(|token| token.strip_prefix('+'))
                .map(|token| match token.split_once('=') {
                    Some((key, value)) => (key, Some(value)),
                    None => (token, None),
                })
                .collect(),
        )
    }

    fn text(&self, key: &str) -> Option<&'a str> {
        self.0.iter().find(|(k, _)| *k == key).and_then(|(_, v)| *v)
    }

    fn number(&self, key: &str) -> Option<f64> {
        self.text(key)?.parse().ok().filter(|v: &f64| v.is_finite())
    }

    fn flag(&self, key: &str) -> bool {
        self.0.iter().any(|(k, _)| *k == key)
    }
}

/// The prime meridian of `srs`, in degrees east of Greenwich, as the PROJ
/// string GDAL exports for it gives it (`+pm`: a number, or one of PROJ's
/// named meridians, as for a projection's own `+pm`): 0 without one, `None`
/// when GDAL cannot export the CRS or names a meridian PROJ does not.
pub(crate) fn prime_meridian_of(srs: &SpatialRef) -> Option<f64> {
    let proj4 = srs.to_proj4().ok()?;
    ProjParams::parse(&proj4)
        .text("pm")
        .map_or(Some(0.0), prime_meridian)
        .filter(|degrees| degrees.is_finite())
}

/// A `+pm` value in degrees east of Greenwich: a number or one of PROJ's
/// named prime meridians.
fn prime_meridian(pm: &str) -> Option<f64> {
    if let Ok(degrees) = pm.parse::<f64>() {
        return Some(degrees);
    }
    NAMED_PRIME_MERIDIANS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(pm))
        .map(|(_, degrees)| *degrees)
}

/// PROJ's named prime meridians in degrees east of Greenwich, exactly as the
/// CRS PROJ builds for `+pm=<name>` has them: its EPSG prime meridian, the
/// sexagesimal definitions converted without rounding and Paris's 2.5969213
/// grads (#159). `sheet_clip` compares PROJ's output with the meridian, so
/// a rounded value can put a vertex PROJ wrote exactly on the cut on the
/// wrong side of it. The crate reaches PROJ only through GDAL, so the values
/// live here and a test checks each against PROJ.
const NAMED_PRIME_MERIDIANS: [(&str, f64); 14] = [
    ("greenwich", 0.0),
    ("lisbon", -dms(9.0, 7.0, 54.862)),
    ("paris", 2.596_921_3 * 0.9),
    ("bogota", -dms(74.0, 4.0, 51.3)),
    ("madrid", -dms(3.0, 41.0, 16.58)),
    ("rome", dms(12.0, 27.0, 8.4)),
    ("bern", dms(7.0, 26.0, 22.5)),
    ("jakarta", dms(106.0, 48.0, 27.79)),
    ("ferro", -dms(17.0, 40.0, 0.0)),
    ("brussels", dms(4.0, 22.0, 4.71)),
    ("stockholm", dms(18.0, 3.0, 29.8)),
    ("athens", dms(23.0, 42.0, 58.815)),
    ("oslo", dms(10.0, 43.0, 22.5)),
    ("copenhagen", dms(12.0, 34.0, 40.35)),
];

/// Degrees, minutes and seconds, in degrees.
const fn dms(degrees: f64, minutes: f64, seconds: f64) -> f64 {
    degrees + minutes / 60.0 + seconds / 3600.0
}

/// `lon` in −180..180.
fn normalize_lon(lon: f64) -> f64 {
    let l = (lon + 180.0).rem_euclid(360.0) - 180.0;
    if l == -180.0 && lon > 0.0 { 180.0 } else { l }
}

/// Where PROJ puts longitude `lon` on a map centred on `lon_0`, in degrees
/// east of it, both in degrees east of the source's prime meridian `pm`
/// (degrees east of Greenwich; 0 for most data). PROJ applies the prime
/// meridian first: it wraps the longitude east of Greenwich, `lon + pm`,
/// into −180..180, subtracts the central meridian east of Greenwich,
/// `lon_0 + pm`, and wraps again, each time leaving a value within 1e-12 rad
/// of ±180° as it is (`adjlon`). So `lon_0 + 180°` lands on the east edge
/// when it is Greenwich's 180° and on the west edge when it is Greenwich's
/// −180° or wrapped there: the first wrap is at Greenwich's ±180°, not the
/// source's (#136).
fn projected_lon(lon: f64, lon_0: f64, pm: f64) -> f64 {
    const TOLERANCE: f64 = 1e-12 * 180.0 / std::f64::consts::PI;
    let adjlon = |l: f64| {
        if l.abs() < 180.0 + TOLERANCE {
            l
        } else {
            (l + 180.0).rem_euclid(360.0) - 180.0
        }
    };
    adjlon(adjlon(lon + pm) - (lon_0 + pm))
}

/// The region outside a sheet and when a geometry is safely inside it.
///
/// The sheet repeats every 360° of longitude, so the domain is one piece
/// per copy between consecutive cuts (`lon_0 + 180° + k·360°`), each a slit
/// narrower, minus the interruptions' slits, between the latitude limits.
/// A geometry needs no clipping when it lies within one copy, between the
/// limits, away from the interruptions. A copy's edge counts as inside
/// where PROJ puts that cut meridian on the matching edge of the map
/// ([`projected_lon`], which wraps where PROJ does, at Greenwich's ±180°
/// whatever the source's prime meridian `source_pm`): Fiji's, Russia's and
/// Antarctica's vertices on ±180° need no clip on a map centred on
/// Greenwich, nor do the same vertices on the Paris meridian, at −182.34°
/// or 177.66° east of Paris. Elsewhere the copy stops a slit short of the
/// cut. A slit is `gap` wide on either side of its meridian: [`GAP`], or
/// [`SHIFTED_GAP`] for cuts that will follow a datum shift.
fn sheet_clip(
    lon_0: f64,
    source_pm: f64,
    (south, north): (f64, f64),
    interruptions: &[(f64, bool)],
    densify: bool,
    gap: f64,
) -> (Vec<Polygon>, Option<SafeTest>) {
    // A latitude limit at a pole moves past it, where no data is.
    let y0 = if south <= -90.0 { -BEYOND_POLE } else { south };
    let y1 = if north >= 90.0 { BEYOND_POLE } else { north };
    let mut pieces = Vec::new();
    for k in -2..=1 {
        let west = lon_0 + 180.0 + 360.0 * f64::from(k);
        let east = west + 360.0;
        if east <= -LON_LIMIT || west >= LON_LIMIT {
            continue;
        }
        let centre = west + 180.0;
        let x0 = (west + gap).max(-LON_LIMIT);
        let x1 = (east - gap).min(LON_LIMIT);
        let slits = |north_half: bool| {
            let mut xs: Vec<f64> = interruptions
                .iter()
                .filter(|(_, n)| *n == north_half)
                .map(|(offset, _)| centre + offset)
                .filter(|x| *x - gap > x0 && *x + gap < x1)
                .collect();
            xs.sort_by(f64::total_cmp);
            xs
        };
        // Corners, counter-clockwise from the south-west, with a notch
        // down to the equator for each northern slit and up for each
        // southern one.
        let mut corners = vec![(x0, y0), (x0, y1)];
        for x in slits(true) {
            corners.extend([(x - gap, y1), (x - gap, 0.0), (x + gap, 0.0), (x + gap, y1)]);
        }
        corners.extend([(x1, y1), (x1, y0)]);
        for x in slits(false).into_iter().rev() {
            corners.extend([(x + gap, y0), (x + gap, 0.0), (x - gap, 0.0), (x - gap, y0)]);
        }
        corners.push((x0, y0));
        pieces.push(densify_ring(&corners, densify));
    }
    let excluded = Polygon {
        exterior: rectangle(SHELL),
        holes: pieces,
    };
    // The copy centred on `lon_0` and its neighbours: −360..360 and more.
    let copies = [0.0, -360.0, 360.0];
    let lon_ranges = copies
        .iter()
        .map(|shift| {
            let (west, east) = (lon_0 - 180.0 + shift, lon_0 + 180.0 + shift);
            let inset = |lon: f64, edge: f64| {
                let on_edge = (projected_lon(lon, lon_0, source_pm) - edge).abs() < 1e-9;
                if on_edge { 0.0 } else { gap }
            };
            (west + inset(west, -180.0), east - inset(east, 180.0))
        })
        .collect();
    let disjoint_from = copies
        .iter()
        .flat_map(|shift| {
            interruptions.iter().map(move |&(offset, north_half)| {
                let x = lon_0 + offset + shift;
                let (lo, hi) = if north_half {
                    (0.0, BEYOND_POLE)
                } else {
                    (-BEYOND_POLE, 0.0)
                };
                Bbox::new(x - gap, lo, x + gap, hi)
            })
        })
        .collect();
    let safe = SafeTest {
        lon_ranges,
        lat_range: (south > -90.0 || north < 90.0).then_some((south, north)),
        disjoint_from,
    };
    (vec![excluded], Some(safe))
}

/// How far PROJ moves a layer's longitudes, beyond what its prime meridian
/// and unit account for, on their way to the geographic CRS a projection
/// is based on: a datum shift, such as the Helmert transformation that
/// takes NTF (EPSG:4807, NTF (Paris) in grads) to WGS 84, by some hundred
/// metres (#195). The projection cuts the globe along a meridian of its own
/// geographic CRS, which in the layer's longitudes is a curve that far off
/// the meridian a sheet is drawn with, varying with latitude. A polygon
/// that reaches past the drawn cut but not the real one, as Fiji's eastern
/// islands written from WGS 84 into EPSG:4807 do, came out of the clip as
/// a piece with vertices on both sides of the real cut, which streaked
/// across the map; so the sheet's cuts are moved onto the curve
/// ([`follow_shift`]).
///
/// The shift is read from GDAL's transformation between the two CRSs,
/// which PROJ picks as it does for `ST_Transform`. A layer whose datum
/// PROJ does not shift (WGS 84 for a map on WGS 84, NAD83 to WGS 84, or a
/// CRS without a datum shift to WGS 84 such as a bare `+pm=paris`) has none,
/// and its domain is drawn exactly as before.
struct DatumShift {
    transform: CoordTransform,
    /// The layer's prime meridian, degrees east of Greenwich, and unit, in
    /// degrees.
    source: (f64, f64),
    /// The same for the projection's geographic CRS.
    target: (f64, f64),
}

/// Half the width of a slit along a cut that follows a datum shift, in
/// degrees (about a metre): a hundred times [`GAP`], so that the moved cut,
/// which is straight between its vertices, may stray from the curve by
/// [`SHIFT_TOLERANCE`] with a few hundred vertices per cut rather than
/// thousands, and a slit's sides still lie on either side of the real cut.
/// What the slit removes would be drawn along the map's edge, where a metre
/// is never seen.
const SHIFTED_GAP: f64 = 100.0 * GAP;

/// How far a cut that follows a datum shift may stray from the curve:
/// where the moved cut strays more than this, a vertex is added between,
/// down to [`SHIFT_MIN_STEP`] of latitude apart.
const SHIFT_TOLERANCE: f64 = SHIFTED_GAP / 4.0;

/// The closest, in degrees of latitude, that vertices are added to a cut
/// that follows a datum shift. Near a pole, where a shift of some hundred
/// metres moves longitudes by tenths of a degree, the cut then follows the
/// shift less closely than [`SHIFT_TOLERANCE`].
const SHIFT_MIN_STEP: f64 = 1.0 / 16.0;

/// The latitude, in degrees, beyond which a datum shift is read as at it:
/// at a pole a shift moves every longitude to one.
const SHIFT_PROBE_LAT: f64 = 89.5;

/// How far a datum must move a longitude, in degrees, to count as shifted:
/// a tenth of [`GAP`]. Below it, a slit still holds the real cut. PROJ
/// itself strays by about 3e-9° when it writes `+pm=paris` as 2.5969213
/// grads in a CRS and as 2°20′14.025″ in the transformation it builds from
/// that CRS.
const SHIFT_THRESHOLD: f64 = GAP / 10.0;

impl DatumShift {
    /// The shift on the way from the geographic CRS `source_crs` to the
    /// geographic CRS of `projection`, or `None` when PROJ moves no
    /// longitude by more than [`SHIFT_THRESHOLD`] beyond the prime meridian
    /// and unit, or GDAL cannot transform between them.
    fn new(source_crs: &str, projection: &SpatialRef) -> Option<DatumShift> {
        let mut source = crate::vector::quiet_spatial_ref(source_crs)?;
        if !source.is_geographic() {
            return None;
        }
        let mut target = projection.geog_cs().ok()?;
        source.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
        target.set_axis_mapping_strategy(AxisMappingStrategy::TraditionalGisOrder);
        let frame = |srs: &SpatialRef| Some((prime_meridian_of(srs)?, degrees_per_unit(srs)?));
        let shift = DatumShift {
            source: frame(&source)?,
            target: frame(&target)?,
            transform: quietly(|| CoordTransform::new(&source, &target).ok())?,
        };
        let shifted = (-4..=4)
            .flat_map(|i| (-4..=4).map(move |j| (f64::from(i) * 45.0, f64::from(j) * 20.0)))
            .any(|(lon, lat)| {
                shift
                    .at(lon, lat)
                    .is_some_and(|d| d.abs() > SHIFT_THRESHOLD)
            });
        shifted.then_some(shift)
    }

    /// How far east PROJ moves the longitude `lon`, in degrees east of the
    /// layer's prime meridian, at the latitude `lat`, in degrees, beyond
    /// the prime meridians.
    fn at(&self, lon: f64, lat: f64) -> Option<f64> {
        let ((source_pm, source_unit), (target_pm, target_unit)) = (self.source, self.target);
        let mut x = [normalize_lon(lon) / source_unit];
        let mut y = [lat / source_unit];
        quietly(|| {
            self.transform
                .transform_coords(&mut x, &mut y, &mut [])
                .ok()
        })?;
        let moved = normalize_lon(x[0] * target_unit + target_pm - (lon + source_pm));
        moved.is_finite().then_some(moved)
    }

    /// How far west of `point` (degrees east of the layer's prime meridian,
    /// and latitude) the longitude lies that PROJ moves onto it: what a
    /// cut drawn through `point` moves by.
    fn correction(&self, (lon, lat): LonLat) -> f64 {
        let lat = lat.clamp(-SHIFT_PROBE_LAT, SHIFT_PROBE_LAT);
        let Some(first) = self.at(lon, lat) else {
            return 0.0;
        };
        // Once more from where the first guess lands: the shift hardly
        // changes over its own size.
        self.at(lon - first, lat).unwrap_or(first)
    }
}

/// `f` with GDAL's error handler silenced: a point or CRS PROJ cannot
/// transform is an answer here, not a message.
fn quietly<T>(f: impl FnOnce() -> Option<T>) -> Option<T> {
    // SAFETY: CPLQuietErrorHandler is a valid handler, and the push is
    // popped on this thread right after the call (handlers are per thread).
    unsafe { gdal_sys::CPLPushErrorHandler(Some(gdal_sys::CPLQuietErrorHandler)) };
    let result = f();
    unsafe { gdal_sys::CPLPopErrorHandler() };
    result
}

/// The size of a geographic CRS's angular unit, in degrees: exactly 1 for
/// degrees, 0.9 for grads; `None` when GDAL gives no usable unit.
pub(crate) fn degrees_per_unit(srs: &SpatialRef) -> Option<f64> {
    let unit = srs.angular_units().to_degrees();
    let unit = if (unit - 1.0).abs() < 1e-9 { 1.0 } else { unit };
    (unit.is_finite() && unit > 0.0).then_some(unit)
}

/// Moves every vertex of `polygons` inside the handled longitudes west by
/// `correction` of it, adding vertices along meridian edges (the cuts and
/// slits) where the moved edge would otherwise stray from the curve by more
/// than [`SHIFT_TOLERANCE`]. Returns the most any vertex moved, in degrees.
fn follow_shift(polygons: &mut [Polygon], correction: impl Fn(LonLat) -> f64) -> f64 {
    let most = std::cell::Cell::new(0.0_f64);
    let place = |p: LonLat| -> LonLat {
        if p.0.abs() >= LON_LIMIT {
            return p;
        }
        let c = correction(p);
        most.set(most.get().max(c.abs()));
        (p.0 - c, p.1)
    };
    for polygon in polygons {
        for ring in std::iter::once(&mut polygon.exterior).chain(&mut polygon.holes) {
            let placed: Vec<LonLat> = ring.iter().map(|&p| place(p)).collect();
            let mut out = vec![placed[0]];
            for i in 1..ring.len() {
                let (a, b) = (ring[i - 1], ring[i]);
                if a.0 == b.0 && a.0.abs() < LON_LIMIT {
                    let n = ((b.1 - a.1).abs() / MERIDIAN_STEP).ceil().max(1.0) as usize;
                    let mut previous = (a, placed[i - 1]);
                    for k in 1..=n {
                        let (q, pq) = if k == n {
                            (b, placed[i])
                        } else {
                            let q = (a.0, a.1 + (b.1 - a.1) * k as f64 / n as f64);
                            (q, place(q))
                        };
                        refine(previous, (q, pq), &place, &mut out);
                        out.push(pq);
                        previous = (q, pq);
                    }
                } else {
                    out.push(placed[i]);
                }
            }
            *ring = out;
        }
    }
    most.get()
}

/// The vertices to add between `a` and `b` (each a vertex on a meridian
/// edge and where it moved to), so that the moved edge follows `place`
/// within [`SHIFT_TOLERANCE`], down to [`SHIFT_MIN_STEP`].
fn refine(
    (a, placed_a): (LonLat, LonLat),
    (b, placed_b): (LonLat, LonLat),
    place: &impl Fn(LonLat) -> LonLat,
    out: &mut Vec<LonLat>,
) {
    if (b.1 - a.1).abs() <= SHIFT_MIN_STEP {
        return;
    }
    let m = (a.0, (a.1 + b.1) / 2.0);
    let placed_m = place(m);
    if (placed_m.0 - (placed_a.0 + placed_b.0) / 2.0).abs() <= SHIFT_TOLERANCE {
        return;
    }
    refine((a, placed_a), (m, placed_m), place, out);
    out.push(placed_m);
    refine((m, placed_m), (b, placed_b), place, out);
}

/// A sheet's safe test once its cuts moved: each copy's longitudes stop
/// `margin` degrees (how far the cuts moved, and a slit's width) further
/// short of its cuts, and the interruptions' boxes grow by as much.
fn widen_for_shift(safe: &mut SafeTest, margin: f64) {
    for range in &mut safe.lon_ranges {
        *range = (range.0 + margin, range.1 - margin);
    }
    for b in &mut safe.disjoint_from {
        *b = Bbox::new(b.min_x - margin, b.min_y, b.max_x + margin, b.max_y);
    }
}

/// The region outside a cap and when a geometry is safely inside it.
///
/// A cap of up to 90° is convex: the region outside is everything but the
/// cap's copies every 360° of longitude, or, when the cap holds a pole, the
/// part of the globe beyond its boundary. A larger cap is the globe minus
/// the small cap around the antipode, whose copies (or polar part) are the
/// region outside; then a geometry whose bounding box misses them all needs
/// no clipping.
fn cap_clip(center: LonLat, radius: f64) -> (Vec<Polygon>, Option<SafeTest>) {
    if radius <= 90.0 {
        let excluded = match small_cap(center, radius) {
            SmallCap::Rings(rings) => Polygon {
                exterior: rectangle(SHELL),
                holes: rings,
            },
            SmallCap::Polar { curve, north } => {
                beyond_curve(curve, if north { -BEYOND_POLE } else { BEYOND_POLE })
            }
        };
        return (vec![excluded], None);
    }
    let antipode = (normalize_lon(center.0 + 180.0), -center.1);
    let excluded: Vec<Polygon> = match small_cap(antipode, 180.0 - radius) {
        SmallCap::Rings(rings) => rings
            .into_iter()
            .map(|exterior| Polygon {
                exterior,
                holes: Vec::new(),
            })
            .collect(),
        SmallCap::Polar { curve, north } => {
            vec![beyond_curve(
                curve,
                if north { BEYOND_POLE } else { -BEYOND_POLE },
            )]
        }
    };
    let safe = SafeTest {
        disjoint_from: excluded.iter().map(Polygon::bbox).collect(),
        ..SafeTest::default()
    };
    (excluded, Some(safe))
}

/// A cap of at most 90° in longitude and latitude.
enum SmallCap {
    /// A cap clear of the poles: its boundary, as closed rings with
    /// continuous longitudes, once per 360° copy that reaches the data.
    Rings(Vec<Vec<LonLat>>),
    /// A cap holding a pole: its boundary from west to east across every
    /// copy, one latitude per longitude.
    Polar { curve: Vec<LonLat>, north: bool },
}

fn small_cap(center: LonLat, radius: f64) -> SmallCap {
    // A boundary through a pole has no longitude there; move it off.
    let to_north = 90.0 - center.1;
    let to_south = 90.0 + center.1;
    let radius = if (to_north - radius).abs() < 1e-6 || (to_south - radius).abs() < 1e-6 {
        radius - 1e-5
    } else {
        radius
    };
    let north = to_north < radius;
    if north || to_south < radius {
        // From west of −LON_LIMIT to east of LON_LIMIT, on whole steps.
        let half = (LON_LIMIT / CURVE_STEP).ceil() as i32;
        let curve = (-half..=half)
            .map(|i| {
                let lon = f64::from(i) * CURVE_STEP;
                (lon, boundary_lat(center, radius, lon, north))
            })
            .collect();
        return SmallCap::Polar { curve, north };
    }
    let mut ring = Vec::with_capacity(CAP_VERTICES + 1);
    let mut previous = center.0;
    for i in 0..CAP_VERTICES {
        let azimuth = 360.0 * i as f64 / CAP_VERTICES as f64;
        let (lon, lat) = destination(center, radius, azimuth);
        // Continuous longitudes: no step between neighbours exceeds 180°.
        let lon = previous + normalize_lon(lon - previous);
        ring.push((lon, lat));
        previous = lon;
    }
    ring.push(ring[0]);
    let reaches_data =
        |r: &Vec<LonLat>| r.iter().any(|p| p.0 > -LON_LIMIT) && r.iter().any(|p| p.0 < LON_LIMIT);
    let rings = (-2..=2)
        .map(|k| {
            let shift = 360.0 * f64::from(k);
            ring.iter().map(|&(x, y)| (x + shift, y)).collect()
        })
        .filter(reaches_data)
        .collect();
    SmallCap::Rings(rings)
}

/// The polygon between a west-to-east `curve` and the latitude `to`.
fn beyond_curve(curve: Vec<LonLat>, to: f64) -> Polygon {
    let (first, last) = (curve[0], curve[curve.len() - 1]);
    let mut exterior = curve;
    exterior.extend([(last.0, to), (first.0, to), first]);
    Polygon {
        exterior,
        holes: Vec::new(),
    }
}

/// The latitude at which the meridian `lon` crosses the boundary of the
/// cap of `radius` around `center`, which holds the north pole (`north`)
/// or the south pole and not the other: the meridian runs from inside the
/// cap at that pole to outside at the other and crosses the boundary once.
fn boundary_lat(center: LonLat, radius: f64, lon: f64, north: bool) -> f64 {
    let (mut inside, mut outside) = if north { (90.0, -90.0) } else { (-90.0, 90.0) };
    for _ in 0..64 {
        let mid = (inside + outside) / 2.0;
        if angular_distance((lon, mid), center) <= radius {
            inside = mid;
        } else {
            outside = mid;
        }
    }
    (inside + outside) / 2.0
}

/// The great-circle distance between two points, in degrees.
fn angular_distance(a: LonLat, b: LonLat) -> f64 {
    let (lat_a, lat_b) = (a.1.to_radians(), b.1.to_radians());
    let half_dlat = (lat_b - lat_a) / 2.0;
    let half_dlon = (b.0 - a.0).to_radians() / 2.0;
    let h = half_dlat.sin().powi(2) + lat_a.cos() * lat_b.cos() * half_dlon.sin().powi(2);
    (2.0 * h.sqrt().min(1.0).asin()).to_degrees()
}

/// The point `distance` degrees from `from` along `azimuth` (degrees
/// clockwise from north), on the sphere.
fn destination(from: LonLat, distance: f64, azimuth: f64) -> LonLat {
    let (lat, lon) = (from.1.to_radians(), from.0.to_radians());
    let (d, az) = (distance.to_radians(), azimuth.to_radians());
    let sin_lat = (lat.sin() * d.cos() + lat.cos() * d.sin() * az.cos()).clamp(-1.0, 1.0);
    let dlon = (az.sin() * d.sin() * lat.cos()).atan2(d.cos() - lat.sin() * sin_lat);
    ((lon + dlon).to_degrees(), sin_lat.asin().to_degrees())
}

/// The closed ring around a rectangle.
fn rectangle(b: Bbox) -> Vec<LonLat> {
    vec![
        (b.min_x, b.min_y),
        (b.max_x, b.min_y),
        (b.max_x, b.max_y),
        (b.min_x, b.max_y),
        (b.min_x, b.min_y),
    ]
}

/// The closed ring through `corners` (axis-parallel edges), with points
/// added along each edge that can border data when `densify`: meridian
/// edges inside the handled longitudes, and parallel edges short of the
/// poles. Projected, such an edge then follows the curved edge of the map.
fn densify_ring(corners: &[LonLat], densify: bool) -> Vec<LonLat> {
    let mut ring = vec![corners[0]];
    for pair in corners.windows(2) {
        let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
        let step = if !densify {
            None
        } else if x0 == x1 && x0.abs() < LON_LIMIT {
            Some(MERIDIAN_STEP)
        } else if y0 == y1 && y0.abs() < 90.0 {
            Some(PARALLEL_STEP)
        } else {
            None
        };
        if let Some(step) = step {
            let length = (x1 - x0).abs().max((y1 - y0).abs());
            let n = (length / step).ceil() as usize;
            for i in 1..n {
                let t = i as f64 / n as f64;
                ring.push((x0 + (x1 - x0) * t, y0 + (y1 - y0) * t));
            }
        }
        ring.push((x1, y1));
    }
    ring
}

/// `POLYGON` or `MULTIPOLYGON` WKT for `polygons`.
fn wkt(polygons: &[Polygon]) -> String {
    let polygon = |p: &Polygon| {
        let mut out = String::from("(");
        for (i, ring) in std::iter::once(&p.exterior).chain(&p.holes).enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push('(');
            for (j, &(x, y)) in ring.iter().enumerate() {
                let sep = if j > 0 { ", " } else { "" };
                let _ = write!(out, "{sep}{} {}", num(x), num(y));
            }
            out.push(')');
        }
        out.push(')');
        out
    };
    match polygons {
        [one] => format!("POLYGON {}", polygon(one)),
        many => format!(
            "MULTIPOLYGON ({})",
            many.iter().map(polygon).collect::<Vec<_>>().join(", ")
        ),
    }
}

/// A coordinate for WKT and SQL: nine decimals (a hundredth of [`GAP`]),
/// without trailing zeros.
fn num(v: f64) -> String {
    let s = format!("{v:.9}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" {
        "0".to_string()
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn domain(crs: &str) -> Arc<ProjectionDomain> {
        ProjectionDomain::for_crs(crs, 0.0, 1.0).unwrap_or_else(|| panic!("{crs} has no domain"))
    }

    fn sheet(d: &ProjectionDomain) -> (f64, (f64, f64), &[(f64, bool)]) {
        match &d.shape {
            Shape::Sheet {
                lon_0,
                lat_range,
                interruptions,
                ..
            } => (*lon_0, *lat_range, interruptions),
            other => panic!("{} is not a sheet: {other:?}", d.method),
        }
    }

    fn cap(d: &ProjectionDomain) -> (LonLat, f64) {
        match &d.shape {
            Shape::Cap { center, radius } => (*center, *radius),
            other => panic!("{} is not a cap: {other:?}", d.method),
        }
    }

    /// The corpus of #12 and the method, centre and limits read for each.
    #[test]
    fn methods_and_parameters_come_from_proj() {
        let mercator = domain("EPSG:3857");
        assert_eq!(mercator.method, "merc");
        assert_eq!(
            sheet(&mercator),
            (0.0, (-MERCATOR_LAT, MERCATOR_LAT), &[][..])
        );
        for (crs, method, lon_0) in [
            ("EPSG:8857", "eqearth", 0.0),
            ("ESRI:54030", "robin", 0.0),
            ("+proj=robin +lon_0=150", "robin", 150.0),
            ("+proj=moll +lon_0=-200", "moll", 160.0),
        ] {
            let d = domain(crs);
            assert_eq!(d.method, method, "{crs}");
            assert_eq!(sheet(&d), (lon_0, (-90.0, 90.0), &[][..]), "{crs}");
        }
        // EPSG:3832 (PDC Mercator) is centred on 150° E.
        assert_eq!(sheet(&domain("EPSG:3832")).0, 150.0);
        // Albers draws the poles as arcs: it stops just short of them.
        let albers = domain("EPSG:5070");
        assert_eq!(albers.method, "aea");
        assert_eq!(
            sheet(&albers),
            (-96.0, (POLE_MARGIN - 90.0, 90.0 - POLE_MARGIN), &[][..])
        );

        // Europe's LAEA shows the globe but the antipode's surroundings,
        // not its area of use.
        let europe = domain("EPSG:3035");
        assert_eq!(europe.method, "laea");
        assert_eq!(cap(&europe), ((10.0, 52.0), 170.0));
        let polar = domain("EPSG:3413");
        assert_eq!(polar.method, "stere");
        assert_eq!(cap(&polar), ((-45.0, 90.0), STEREOGRAPHIC_RADIUS));
        assert_eq!(cap(&domain("+proj=ortho +lat_0=40 +lon_0=-100")).1, 89.0);
        assert_eq!(cap(&domain("+proj=gnom +lat_0=90")).1, 60.0);

        // UTM gives its zone rather than a central meridian.
        let (center, radius) = cap(&domain("EPSG:32633"));
        assert_eq!((center.0, radius), (15.0, 80.0));

        // A conformal conic's far pole is at infinity.
        assert_eq!(sheet(&domain("EPSG:3347")).1, (-60.0, 90.0));
        assert_eq!(
            sheet(&domain("+proj=lcc +lat_1=-30 +lat_2=-60")).1,
            (-90.0, 60.0)
        );
        // Goode's homolosine is cut at one meridian in the north and three
        // in the south.
        assert_eq!(sheet(&domain("ESRI:54052")).2.len(), 4);
        // A Paris-based CRS is centred on the Paris meridian.
        let paris = sheet(&domain("EPSG:27572")).0;
        assert!((paris - 2.33722917).abs() < 1e-12, "{paris}");

        for none in [
            "EPSG:4326",
            "EPSG:4269",
            "+proj=cass +lat_0=50",
            "not a crs",
        ] {
            assert!(
                ProjectionDomain::for_crs(none, 0.0, 1.0).is_none(),
                "{none}"
            );
        }
    }

    #[test]
    fn the_area_of_use_only_stands_in_for_a_missing_centre() {
        let given = ProjectionDomain::from_proj4(
            "+proj=laea +lat_0=52 +lon_0=10",
            Some((100.0, -30.0)),
            0.0,
            1.0,
            None,
        );
        assert_eq!(cap(&given.unwrap()).0, (10.0, 52.0));
        let missing =
            ProjectionDomain::from_proj4("+proj=laea", Some((100.0, -30.0)), 0.0, 1.0, None)
                .unwrap();
        assert_eq!(cap(&missing), ((100.0, -30.0), 170.0));
        assert_eq!(
            cap(&ProjectionDomain::from_proj4("+proj=laea", None, 0.0, 1.0, None).unwrap()).0,
            (0.0, 0.0)
        );
        assert!(ProjectionDomain::from_proj4("+proj=longlat", None, 0.0, 1.0, None).is_none());
        assert!(
            ProjectionDomain::from_proj4("+proj=robin +pm=nowhere", None, 0.0, 1.0, None).is_none()
        );
        assert!(ProjectionDomain::from_proj4("+no_defs", None, 0.0, 1.0, None).is_none());
    }

    /// The SQL each kind of domain clips with.
    #[test]
    fn clip_sql_per_crs() {
        let g = "g";
        let difference = "ST_CollectionExtract(TRY(ST_Difference(g, ST_GeomFromText('";
        // Mercator: unclipped within a copy of the world between the
        // latitude limits, else minus everything outside the copies.
        let sql = domain("EPSG:3857").clip_sql(g, false);
        let safe = "CASE WHEN ((ST_XMin(g) >= -180 AND ST_XMax(g) <= 180) \
                    OR (ST_XMin(g) >= -540 AND ST_XMax(g) <= -180.0000001) \
                    OR (ST_XMin(g) >= 180.0000001 AND ST_XMax(g) <= 539.9999999)) \
                    AND ST_YMin(g) >= -85.0511 AND ST_YMax(g) <= 85.0511 THEN g ELSE ";
        assert!(
            sql.starts_with(&format!("{safe}{difference}POLYGON ((-800 -92, ")),
            "{sql}"
        );
        assert!(
            sql.contains(
                "(-179.9999999 -85.0511, -179.9999999 85.0511, 179.9999999 85.0511, \
                 179.9999999 -85.0511, -179.9999999 -85.0511)"
            ),
            "Mercator's straight edges need no densifying: {sql}"
        );
        assert!(sql.ends_with("')))) END"), "{sql}");
        // Repairing, where the difference fails it is taken again of the
        // geometry made valid.
        let repaired = domain("EPSG:3857").clip_sql(g, true);
        assert!(
            repaired.starts_with(&format!(
                "{safe}ST_CollectionExtract(COALESCE(TRY(ST_Difference(g, ST_GeomFromText('\
                 POLYGON ((-800 -92, "
            )),
            "{repaired}"
        );
        assert!(
            repaired.contains(
                "'))), TRY(ST_Difference(ST_MakeValid(g), ST_GeomFromText('POLYGON ((-800 -92, "
            ),
            "{repaired}"
        );
        assert!(repaired.ends_with("'))))) END"), "{repaired}");

        // Robinson centred on 150° E: no latitude limit, a cut at 30° W,
        // densified because Robinson's edge is curved.
        let sql = domain("+proj=robin +lon_0=150").clip_sql(g, false);
        assert!(
            sql.starts_with(
                "CASE WHEN ((ST_XMin(g) >= -30 AND ST_XMax(g) <= 329.9999999) \
                 OR (ST_XMin(g) >= -390 AND ST_XMax(g) <= -30.0000001) \
                 OR (ST_XMin(g) >= 330 AND ST_XMax(g) <= 689.9999999)) THEN g ELSE "
            ),
            "{sql}"
        );
        assert!(
            sql.contains("(-29.9999999 -91, -29.9999999 -89, -29.9999999 -87"),
            "{sql}"
        );
        assert!(
            sql.contains("(-361 -91, -361 91, -30.0000001 91, -30.0000001 89, "),
            "{sql}"
        );

        // Europe's LAEA: two copies of the disc around the antipode, which
        // a geometry's bounding box must miss to skip the clip.
        let sql = domain("EPSG:3035").clip_sql(g, false);
        assert!(
            sql.contains(&format!("{difference}MULTIPOLYGON (((-170 -42, ")),
            "{sql}"
        );
        assert_eq!(sql.matches("NOT (ST_XMax").count(), 2, "{sql}");

        // North polar stereographic: everything south of 52° S.
        let sql = domain("EPSG:3413").clip_sql(g, false);
        assert!(
            sql.starts_with(
                "CASE WHEN NOT (ST_XMax(g) >= -365 AND ST_XMin(g) <= 365 \
                 AND ST_YMax(g) >= -91 AND ST_YMin(g) <= -52) THEN g ELSE "
            ),
            "{sql}"
        );
        // The orthographic shows less than a hemisphere, so every geometry
        // is clipped: to the cap's copies, or beyond the curve of a cap
        // around a pole.
        let sql = domain("+proj=ortho").clip_sql(g, false);
        assert!(
            sql.starts_with(&format!("{difference}POLYGON ((-800 -92, ")),
            "{sql}"
        );
        let sql = domain("+proj=ortho +lat_0=40 +lon_0=-100").clip_sql(g, false);
        assert!(
            sql.starts_with(&format!("{difference}POLYGON ((-365 ")),
            "{sql}"
        );
        assert!(sql.contains(", 365 -91, -365 -91, -365 "), "{sql}");
    }

    #[test]
    fn caps_and_their_boundaries() {
        // A cap clear of the poles: every boundary vertex at the radius,
        // longitudes continuous, one copy per 360° that reaches the data.
        let SmallCap::Rings(rings) = small_cap((-170.0, -52.0), 10.0) else {
            panic!("no pole in the cap");
        };
        assert_eq!(rings.len(), 2);
        for ring in &rings {
            assert_eq!(ring.len(), CAP_VERTICES + 1);
            assert_eq!(ring[0], ring[CAP_VERTICES]);
            for pair in ring.windows(2) {
                assert!((pair[1].0 - pair[0].0).abs() < 10.0, "{pair:?}");
            }
        }
        for &(lon, lat) in &rings[0] {
            let d = angular_distance((lon, lat), (-170.0, -52.0));
            assert!((d - 10.0).abs() < 1e-9, "{lon} {lat}: {d}");
        }
        let west = rings[0].iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
        assert!(west < -180.0, "the disc crosses the antimeridian: {west}");

        // A cap around a pole: its boundary is a parallel.
        let SmallCap::Polar { curve, north } = small_cap((135.0, -90.0), 10.0) else {
            panic!("the cap holds the south pole");
        };
        assert!(!north);
        assert!(curve.iter().all(|&(_, lat)| (lat + 80.0).abs() < 1e-9));
        assert!(curve[0].0 < -LON_LIMIT && curve[curve.len() - 1].0 > LON_LIMIT);

        // An off-centre cap holding the north pole: one crossing per
        // meridian, at the radius.
        let SmallCap::Polar { curve, north } = small_cap((-100.0, 40.0), 89.0) else {
            panic!("the cap holds the north pole");
        };
        assert!(north);
        for &(lon, lat) in &curve {
            let d = angular_distance((lon, lat), (-100.0, 40.0));
            assert!((d - 89.0).abs() < 1e-6, "{lon} {lat}: {d}");
        }
    }

    #[test]
    fn coordinates_and_longitudes() {
        assert_eq!(num(-180.0 + GAP), "-179.9999999");
        assert_eq!(num(85.0511), "85.0511");
        assert_eq!(num(-0.0), "0");
        assert_eq!(num(-1e-12), "0");
        assert_eq!(normalize_lon(190.0), -170.0);
        assert_eq!(normalize_lon(-200.0), 160.0);
        assert_eq!(normalize_lon(180.0), 180.0);
        assert_eq!(normalize_lon(-180.0), -180.0);
        // PROJ keeps ±180° where it is, after wrapping the input.
        assert_eq!(projected_lon(180.0, 0.0, 0.0), 180.0);
        assert_eq!(projected_lon(-180.0, 0.0, 0.0), -180.0);
        assert_eq!(projected_lon(190.0, 0.0, 0.0), -170.0);
        assert_eq!(projected_lon(-30.0, 150.0, 0.0), -180.0);
        assert_eq!(projected_lon(330.0, 150.0, 0.0), -180.0);
        assert_eq!(projected_lon(30.0, -150.0, 0.0), 180.0);
        let (lon, lat) = destination((0.0, 0.0), 90.0, 90.0);
        assert!((lon - 90.0).abs() < 1e-9 && lat.abs() < 1e-9);
        assert!((angular_distance((10.0, 52.0), (-170.0, -52.0)) - 180.0).abs() < 1e-9);
    }

    /// PROJ's Paris meridian (2.5969213 grads), as `prime_meridian` has it.
    const PARIS: f64 = 2.596_921_3 * 0.9;

    /// Every named prime meridian is the one PROJ gives the CRS it builds
    /// for `+pm=<name>` (through GDAL, which hands `+pm` to PROJ), to 1e-12°
    /// (#159).
    #[test]
    fn named_prime_meridians_are_projs() {
        for (name, degrees) in NAMED_PRIME_MERIDIANS {
            let crs = format!("+proj=longlat +ellps=WGS84 +pm={name} +type=crs");
            let srs = crate::vector::quiet_spatial_ref(&crs).unwrap_or_else(|| panic!("{crs}"));
            let mut pm_name = std::ptr::null_mut();
            // SAFETY: `srs` is a live handle, and the name GDAL points
            // `pm_name` at is owned by it and not read here.
            let proj = unsafe { gdal_sys::OSRGetPrimeMeridian(srs.to_c_hsrs(), &mut pm_name) };
            assert!(
                (degrees - proj).abs() < 1e-12,
                "{name}: {degrees} vs PROJ's {proj}"
            );
            assert_eq!(prime_meridian(name), Some(degrees));
            assert_eq!(prime_meridian_of(&srs), Some(degrees), "{name}");
        }
        assert!((prime_meridian("copenhagen").unwrap() - 12.577875).abs() < 1e-12);
        assert!((prime_meridian("Paris").unwrap() - 2.33722917).abs() < 1e-12);
    }

    /// A source's prime meridian is the `+pm` of the PROJ string GDAL
    /// exports for it, a number or a name, and Greenwich without one (#121).
    #[test]
    fn prime_meridians_come_from_the_proj_string() {
        let pm = |crs: &str| {
            let srs = crate::vector::quiet_spatial_ref(crs).unwrap_or_else(|| panic!("{crs}"));
            prime_meridian_of(&srs).unwrap_or_else(|| panic!("{crs}: no prime meridian"))
        };
        assert_eq!(pm("EPSG:4326"), 0.0);
        assert_eq!(pm("OGC:CRS84"), 0.0);
        assert_eq!(
            pm("+proj=longlat +ellps=clrk80ign +pm=paris +type=crs"),
            PARIS
        );
        // Madrid 1870 (Madrid) gives its meridian as a number, Batavia
        // (Jakarta) and NGO 1948 (Oslo) by name.
        assert_eq!(pm("EPSG:4903"), -3.687375);
        assert_eq!(pm("EPSG:4813"), dms(106.0, 48.0, 27.79));
        assert_eq!(pm("EPSG:4817"), dms(10.0, 43.0, 22.5));
    }

    /// The domain for data on the Paris meridian is the Greenwich one moved
    /// 2.34° west, into Paris longitudes: the sheet's cut, a cap's centre
    /// and the longitudes a geometry needs no clip within (#121).
    #[test]
    fn domains_move_to_the_sources_prime_meridian() {
        let on = |crs: &str, pm: f64| {
            ProjectionDomain::for_crs(crs, pm, 1.0).unwrap_or_else(|| panic!("{crs} has no domain"))
        };
        for crs in ["EPSG:8857", "EPSG:3857", "+proj=robin +lon_0=150"] {
            let (greenwich, paris) = (on(crs, 0.0), on(crs, PARIS));
            let (lon_0, lat_range, _) = sheet(&greenwich);
            let (shifted, shifted_lat_range, _) = sheet(&paris);
            assert!((shifted - (lon_0 - PARIS)).abs() < 1e-9, "{crs}: {shifted}");
            assert_eq!(shifted_lat_range, lat_range, "{crs}");
            let ranges = |d: &ProjectionDomain| d.safe.as_ref().unwrap().lon_ranges.clone();
            for (g, p) in ranges(&greenwich).iter().zip(ranges(&paris)) {
                // Within a slit's width: PROJ wraps ±180° itself, so an
                // edge is open or closed by where it puts that meridian.
                assert!(
                    (p.0 - (g.0 - PARIS)).abs() <= GAP * 1.001,
                    "{crs}: {g:?} {p:?}"
                );
                assert!(
                    (p.1 - (g.1 - PARIS)).abs() <= GAP * 1.001,
                    "{crs}: {g:?} {p:?}"
                );
            }
        }
        // Europe's LAEA is centred on 10° E of Greenwich: 7.66° E of Paris.
        let (center, radius) = cap(&on("EPSG:3035", PARIS));
        assert!((center.0 - (10.0 - PARIS)).abs() < 1e-9, "{center:?}");
        assert_eq!((center.1, radius), (52.0, 170.0));
        // A projection on the Paris meridian (Lambert II étendu) is centred
        // on it, and data on it is cut at its own 180°.
        assert!((sheet(&on("EPSG:27572", 0.0)).0 - PARIS).abs() < 1e-9);
        assert_eq!(sheet(&on("EPSG:27572", PARIS)).0, 0.0);
        // Domains are kept per prime meridian.
        assert_ne!(on("EPSG:8857", 0.0), on("EPSG:8857", PARIS));
    }

    /// The rings of a `POLYGON` or `MULTIPOLYGON` WKT, in its units.
    fn rings(wkt: &str) -> Vec<Vec<LonLat>> {
        wkt.split(['(', ')'])
            .filter(|part| part.chars().any(|c| c.is_ascii_digit()))
            .map(|ring| {
                ring.split(", ")
                    .map(|point| {
                        let (x, y) = point.trim().split_once(' ').unwrap();
                        (x.parse().unwrap(), y.parse().unwrap())
                    })
                    .collect()
            })
            .collect()
    }

    /// PROJ shifts NTF to WGS 84 by some hundred metres, so EPSG:4807's
    /// (NTF (Paris), in grads) longitudes reach Greenwich's 180°, where
    /// Equal Earth cuts the globe, about 0.0006° west of 180° east of
    /// Greenwich less Paris's meridian (#195). A layer in it gets a domain
    /// whose cuts follow the shift: every vertex of a cut, and every point
    /// between two, lands a slit's width from Greenwich's 180°, on the
    /// side of it the vertex is on. A layer PROJ does not shift has no
    /// shift, and the domain of #121 and #132.
    #[test]
    fn cuts_follow_a_datum_shift() {
        let equal_earth = spatial_ref_without_io("EPSG:8857").unwrap();
        let shift = DatumShift::new("EPSG:4807", &equal_earth).expect("NTF is shifted");
        let moved = shift.at(180.0 - PARIS, -16.0).unwrap();
        assert!((moved - 5.6e-4).abs() < 0.5e-4, "{moved}");
        for unshifted in [
            "EPSG:4326",
            "OGC:CRS84",
            "+proj=longlat +ellps=clrk80ign +pm=paris +type=crs",
        ] {
            assert!(
                DatumShift::new(unshifted, &equal_earth).is_none(),
                "{unshifted}"
            );
        }
        let unshifted = |source: &str, pm: f64, unit: f64| {
            ProjectionDomain::for_layer("EPSG:8857", source, pm, unit).unwrap()
        };
        assert_eq!(unshifted("EPSG:4326", 0.0, 1.0), domain("EPSG:8857"));

        let shifted = unshifted("EPSG:4807", PARIS, 0.9);
        let plain = ProjectionDomain::for_crs("EPSG:8857", PARIS, 0.9).unwrap();
        assert_ne!(shifted.excluded_wkt, plain.excluded_wkt);
        assert!(
            shifted.excluded_wkt.len() < 4 * plain.excluded_wkt.len(),
            "{} vs {}",
            shifted.excluded_wkt.len(),
            plain.excluded_wkt.len()
        );
        // How far east of Greenwich's 180° PROJ puts a point in grads east
        // of Paris, in degrees.
        let past_cut = |(x, y): LonLat| {
            let lon = x * 0.9;
            let greenwich = lon + PARIS + shift.at(lon, y * 0.9).unwrap();
            normalize_lon(greenwich - 180.0)
        };
        let mut checked = 0;
        for ring in rings(&shifted.excluded_wkt) {
            for pair in ring.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                let on_cut = |p: LonLat| p.1.abs() <= 85.0 / 0.9 && past_cut(p).abs() < 1e-3;
                if !(on_cut(a) && on_cut(b)) {
                    continue;
                }
                let side = past_cut(a).signum();
                let mid = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
                for p in [a, b, mid] {
                    let d = past_cut(p);
                    assert_eq!(d.signum(), side, "{a:?} {b:?}: {p:?} at {d}");
                    assert!(
                        (d.abs() - SHIFTED_GAP).abs() < 1.5 * SHIFT_TOLERANCE,
                        "{a:?} {b:?}: {p:?} at {d}"
                    );
                }
                checked += 1;
            }
        }
        assert!(checked > 100, "{checked} edges of the cuts");
        // A geometry within a slit's width plus the shift of a cut is
        // clipped.
        let ranges = &shifted.safe.as_ref().unwrap().lon_ranges;
        let cut = (180.0 - PARIS) / 0.9;
        assert!(
            ranges[0].1 < cut - (5.6e-4 + SHIFTED_GAP) / 0.9,
            "{ranges:?}"
        );
    }

    /// PROJ wraps a longitude at Greenwich's ±180°, after applying the
    /// source's prime meridian, not at the source's own (#136). On a map
    /// centred on Greenwich, Paris −182.34° (Greenwich −180°) is on the
    /// west edge, as WGS 84's −180° is, and Paris 177.66° (Greenwich 180°)
    /// on the east edge; so the main copy's edges are both closed, and the
    /// copies beside it stop a slit short of them, as for WGS 84.
    #[test]
    fn edges_are_judged_where_proj_wraps() {
        let west = -180.0 - PARIS;
        let east = 180.0 - PARIS;
        let at = |lon: f64, lon_0: f64, pm: f64, edge: f64| {
            let x = projected_lon(lon, lon_0, pm);
            assert!((x - edge).abs() < 1e-9, "{lon} on {lon_0} (pm {pm}): {x}");
        };
        at(west, -PARIS, PARIS, -180.0);
        at(east, -PARIS, PARIS, 180.0);
        // Past Greenwich's 180°: wrapped to the west edge, as in WGS 84.
        at(east + 360.0, -PARIS, PARIS, -180.0);
        at(180.0 + 360.0, 0.0, 0.0, -180.0);
        // Judged in Paris' own degrees, as before #136, −182.34° was wrapped
        // to the east edge.
        at(west, -PARIS, 0.0, 180.0);
        // Robinson on 150° E: Greenwich 30° W on the west edge, however it
        // is written.
        at(-30.0 - PARIS, 150.0 - PARIS, PARIS, -180.0);
        at(330.0 - PARIS, 150.0 - PARIS, PARIS, -180.0);

        for crs in ["EPSG:8857", "EPSG:3857", "+proj=robin +lon_0=150"] {
            let ranges = |pm: f64| {
                ProjectionDomain::for_crs(crs, pm, 1.0)
                    .unwrap()
                    .safe
                    .as_ref()
                    .unwrap()
                    .lon_ranges
                    .clone()
            };
            // Which edges are closed is the same on either meridian.
            for (g, p) in ranges(0.0).iter().zip(ranges(PARIS)) {
                assert!((p.0 - (g.0 - PARIS)).abs() < 1e-9, "{crs}: {g:?} {p:?}");
                assert!((p.1 - (g.1 - PARIS)).abs() < 1e-9, "{crs}: {g:?} {p:?}");
            }
        }
        let paris = ProjectionDomain::for_crs("EPSG:8857", PARIS, 1.0).unwrap();
        let ranges = &paris.safe.as_ref().unwrap().lon_ranges;
        assert!((ranges[0].0 - west).abs() < 1e-9, "{ranges:?}");
        assert!((ranges[0].1 - east).abs() < 1e-9, "{ranges:?}");
        assert!((ranges[1].1 - (west - GAP)).abs() < 1e-9, "{ranges:?}");
    }
}
