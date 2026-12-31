//! The catalog's shaped and typed areas (#778, CAT-02/CAT-02B): a route
//! corridor (the buffer of a line), a selected polygon and typed bounds.
//!
//! Each is frozen at plan time, as `catalog.rs` freezes the map extent, a
//! view snapshot and a place: lon/lat bounds in `EPSG:4326`, `lon_lat`, the
//! map CRS and the shape's envelope there, and the document revision. A
//! corridor or polygon also keeps its exact shape as the area's
//! [`AreaFootprint`] (lon/lat WKT and its area on the ground), and a
//! feature it was read from is bound to the layer's revision, so a plan
//! made from a feature that has since changed is refused as stale.
//!
//! Input that cannot be an area is refused at its path (`/area/bounds`,
//! `/area/line`, `/area/distance_m`, `/area/feature`, `/area`). An area
//! that is valid but not acquirable as one lon/lat rectangle (across the
//! antimeridian, beyond the map projection, a polygon of more than
//! [`MAX_POLYGON_VERTICES`] vertices) gives a plan blocked with
//! `Blocker::AreaUnsupported` and the remedy; it is never split, widened or
//! simplified behind the user's back.
//!
//! Everything here reads the session's own database (or an in-memory
//! scratch one, for a document without data); nothing reaches the network
//! and nothing is committed.

use carto_catalog::{Area, AreaFootprint, AreaKind, AreaOutline, FeatureBinding, GeographicBounds};
use carto_core::{LayerKind, VectorSource};
use carto_data::{DataError, Database};

use crate::catalog::{Frozen, OUTSIDE, invalid};
use crate::{Session, SessionError};

/// The longest corridor a plan buffers, metres.
pub(crate) const MAX_CORRIDOR_M: f64 = 100_000.0;
/// The shortest, metres.
pub(crate) const MIN_CORRIDOR_M: f64 = 1.0;
/// The most vertices of a line a corridor is buffered from.
pub(crate) const MAX_LINE_VERTICES: usize = 10_000;
/// The most vertices of a polygon area (and of a corridor's outline): the
/// shape is part of the plan, so its size is bounded.
pub(crate) const MAX_POLYGON_VERTICES: usize = 20_000;
/// The most points of a plan's `area_outline`, which only draws the shape
/// over a coverage preview a few hundred pixels wide: a longer outline is
/// thinned to about this many (every ring keeps its first and last point),
/// so the outline does not multiply the size of every plan it rides in.
pub(crate) const MAX_OUTLINE_POINTS: usize = 2_000;

const BOUNDS_RANGE: &str = "typed bounds are west,south,east,north in EPSG:4326 degrees: \
     finite longitudes -180…180, latitudes -90…90, south below north and west not equal to east";

fn antimeridian(what: &str) -> String {
    format!(
        "the {what} crosses the antimeridian (180°), which one lon/lat rectangle cannot hold; \
         plan each side of 180° separately, as typed bounds"
    )
}

impl Session {
    /// A route corridor, selected polygon or typed bounds, frozen now; see
    /// the module documentation. Any other kind is an error: `freeze_area`
    /// freezes those.
    pub(crate) fn freeze_shape_area(&self, kind: AreaKind) -> Result<Frozen, SessionError> {
        match kind {
            AreaKind::TypedBounds { bounds } => self.freeze_typed_bounds(bounds),
            AreaKind::RouteCorridor {
                line,
                distance_m,
                feature,
            } => self.freeze_corridor(line, distance_m, feature),
            AreaKind::SelectedPolygon { feature } => self.freeze_polygon(feature),
            other => Err(SessionError::Other(format!(
                "{} is not a shaped area",
                other.name()
            ))),
        }
    }

    /// A corridor or polygon area drawn in the map CRS for the coverage
    /// preview; `None` for a rectangle, or when the shape cannot be drawn
    /// there (it is presentation only, so that never fails the plan).
    pub(crate) fn area_outline(&self, area: &Area) -> Result<Option<AreaOutline>, SessionError> {
        let Some(footprint) = &area.footprint else {
            return Ok(None);
        };
        let crs = self.crs();
        let drawn = self
            .with_area_db(|db| db.lonlat_shape_in_crs(&footprint.wkt, &crs))
            .ok()
            .flatten();
        Ok(drawn.map(|(extent, rings)| AreaOutline {
            crs,
            extent,
            rings: thin_rings(rings, MAX_OUTLINE_POINTS),
        }))
    }

    /// Area inspections on an empty map may load an existing spatial
    /// extension, never install one. DuckDB's own installer is outside
    /// the HTTP client's network guard.
    pub(crate) fn with_area_db<T>(
        &self,
        f: impl FnOnce(&Database) -> Result<T, DataError>,
    ) -> Result<T, SessionError> {
        match self.database() {
            Some(db) => Ok(f(db)?),
            None => {
                // DuckDB's load diagnostic can include the user's home path.
                let scratch = Database::open_local_candidate(None).map_err(|_| {
                    DataError::Other(
                        "Could not open the local database to check this area. Check that the DuckDB spatial extension is installed.".into(),
                    )
                })?;
                Ok(f(&scratch)?)
            }
        }
    }

    fn freeze_typed_bounds(&self, bounds: GeographicBounds) -> Result<Frozen, SessionError> {
        let GeographicBounds {
            west,
            south,
            east,
            north,
        } = bounds;
        let in_range = [west, south, east, north].iter().all(|v| v.is_finite())
            && south < north
            && south.abs() <= 90.0
            && north.abs() <= 90.0
            && west.abs() <= 180.0
            && east.abs() <= 180.0
            && west != east;
        if !in_range {
            return Err(invalid("/area/bounds", "range", BOUNDS_RANGE));
        }
        let kind = AreaKind::TypedBounds { bounds };
        if west > east {
            let reason = format!(
                "the bounds cross the antimeridian (180°); plan {}…180 and -180…{} as two areas",
                degrees(west),
                degrees(east)
            );
            let stand_in = GeographicBounds {
                west: -180.0,
                east: 180.0,
                ..bounds
            };
            return self.unsupported(kind, stand_in, reason);
        }
        let crs = self.crs();
        let Some(extent) = self.lonlat_envelope(bounds, &crs)? else {
            return self.unsupported(kind, bounds, OUTSIDE.into());
        };
        Area::freeze(kind, bounds, &crs, extent, self.revision())
            .map(Frozen::Area)
            .ok_or_else(|| invalid("/area/bounds", "range", BOUNDS_RANGE))
    }

    fn freeze_corridor(
        &self,
        line: Vec<[f64; 2]>,
        distance_m: f64,
        feature: Option<FeatureBinding>,
    ) -> Result<Frozen, SessionError> {
        if !distance_m.is_finite() || !(MIN_CORRIDOR_M..=MAX_CORRIDOR_M).contains(&distance_m) {
            return Err(invalid(
                "/area/distance_m",
                "range",
                format!(
                    "the corridor distance must be {MIN_CORRIDOR_M} to {MAX_CORRIDOR_M} metres"
                ),
            ));
        }
        let (parts, wkt, feature) = match (line.is_empty(), feature) {
            (false, Some(_)) => {
                return Err(invalid(
                    "/area",
                    "conflict",
                    "a route corridor takes line or feature, not both",
                ));
            }
            (true, None) => {
                return Err(invalid(
                    "/area/line",
                    "range",
                    "a route corridor needs line (lon/lat vertices) or feature (a line of a layer)",
                ));
            }
            (false, None) => {
                let valid = (2..=MAX_LINE_VERTICES).contains(&line.len())
                    && line.iter().all(|[lon, lat]| {
                        lon.is_finite()
                            && lat.is_finite()
                            && lon.abs() <= 180.0
                            && lat.abs() <= 90.0
                    });
                if !valid {
                    return Err(invalid(
                        "/area/line",
                        "range",
                        format!(
                            "a corridor's line is 2 to {MAX_LINE_VERTICES} [lon, lat] vertices in \
                             EPSG:4326 degrees"
                        ),
                    ));
                }
                let wkt = linestring_wkt(&line);
                (vec![line], wkt, None)
            }
            (true, Some(binding)) => {
                let (wkt, revision) = self.feature_shape(
                    &binding,
                    &["LINESTRING", "MULTILINESTRING"],
                    "select one line feature",
                )?;
                let bound = FeatureBinding {
                    layer_revision: Some(revision),
                    ..binding
                };
                (wkt_parts(&wkt), wkt, Some(bound))
            }
        };
        let vertices: Vec<[f64; 2]> = parts.iter().flatten().copied().collect();
        let envelope = lonlat_box(&vertices);
        if vertices.len() > MAX_LINE_VERTICES {
            // Only a feature's line can be this long (a typed one is refused
            // above), so the blocked plan keeps the binding, not a vertex
            // list of any length.
            return self.unsupported(
                AreaKind::RouteCorridor {
                    line: Vec::new(),
                    distance_m,
                    feature,
                },
                envelope,
                format!(
                    "the line has {} vertices, more than {MAX_LINE_VERTICES}; simplify it or use \
                     typed bounds",
                    vertices.len()
                ),
            );
        }
        let kind = AreaKind::RouteCorridor {
            line: vertices,
            distance_m,
            feature,
        };
        let jumps = parts
            .iter()
            .any(|part| part.windows(2).any(|p| (p[1][0] - p[0][0]).abs() > 180.0));
        if jumps {
            return self.unsupported(kind, envelope, antimeridian("line"));
        }
        let Some((outline, m2, b)) =
            self.with_area_db(|db| db.lonlat_corridor(&wkt, distance_m))?
        else {
            return self.unsupported(kind, envelope, OUTSIDE.into());
        };
        let bounds = GeographicBounds {
            west: b[0],
            south: b[1],
            east: b[2],
            north: b[3],
        };
        if bounds.east - bounds.west > 180.0 || bounds.west < -180.0 || bounds.east > 180.0 {
            return self.unsupported(kind, envelope, antimeridian("corridor"));
        }
        if bounds.south < -90.0 || bounds.north > 90.0 {
            return self.unsupported(kind, envelope, OUTSIDE.into());
        }
        let outline_vertices = wkt_parts(&outline).iter().map(Vec::len).sum::<usize>();
        if outline_vertices > MAX_POLYGON_VERTICES {
            return self.unsupported(
                kind,
                bounds,
                format!(
                    "the corridor's outline has {outline_vertices} vertices, more than \
                     {MAX_POLYGON_VERTICES}; simplify the line or use typed bounds"
                ),
            );
        }
        self.freeze_shaped(kind, bounds, outline, m2)
    }

    fn freeze_polygon(&self, feature: FeatureBinding) -> Result<Frozen, SessionError> {
        let (wkt, revision) = self.feature_shape(
            &feature,
            &["POLYGON", "MULTIPOLYGON"],
            "select one polygon feature",
        )?;
        let kind = AreaKind::SelectedPolygon {
            feature: FeatureBinding {
                layer_revision: Some(revision),
                ..feature
            },
        };
        let parts = wkt_parts(&wkt);
        let vertices: Vec<[f64; 2]> = parts.iter().flatten().copied().collect();
        let envelope = lonlat_box(&vertices);
        if vertices.len() > MAX_POLYGON_VERTICES {
            return self.unsupported(
                kind,
                envelope,
                format!(
                    "the polygon has {} vertices, more than {MAX_POLYGON_VERTICES}; simplify it or \
                     use typed bounds",
                    vertices.len()
                ),
            );
        }
        let Some((m2, b)) = self.with_area_db(|db| db.lonlat_shape_measure(&wkt))? else {
            return self.unsupported(kind, envelope, OUTSIDE.into());
        };
        let bounds = GeographicBounds {
            west: b[0],
            south: b[1],
            east: b[2],
            north: b[3],
        };
        if bounds.east - bounds.west > 180.0 {
            return self.unsupported(kind, envelope, antimeridian("polygon"));
        }
        self.freeze_shaped(kind, bounds, wkt, m2)
    }

    /// A corridor or polygon frozen with its envelope `bounds` and its
    /// shape `wkt` of `m2` square metres; blocked when the envelope reaches
    /// beyond the map projection.
    fn freeze_shaped(
        &self,
        kind: AreaKind,
        bounds: GeographicBounds,
        wkt: String,
        m2: f64,
    ) -> Result<Frozen, SessionError> {
        let crs = self.crs();
        let Some(extent) = self.lonlat_envelope(bounds, &crs)? else {
            return self.unsupported(kind, bounds, OUTSIDE.into());
        };
        let footprint = AreaFootprint {
            wkt,
            area_km2: m2 / 1e6,
        };
        match Area::freeze(kind.clone(), bounds, &crs, extent, self.revision()) {
            Some(area) => Ok(Frozen::Area(area.with_footprint(footprint))),
            None => self.unsupported(kind, bounds, OUTSIDE.into()),
        }
    }

    /// `kind` as a blocked area: `stand_in` (clamped to the world, or the
    /// world when it is not a rectangle) only so that the plan has an area,
    /// read as its envelope in the map CRS where there is one.
    fn unsupported(
        &self,
        kind: AreaKind,
        stand_in: GeographicBounds,
        reason: String,
    ) -> Result<Frozen, SessionError> {
        let crs = self.crs();
        let world = GeographicBounds {
            west: -180.0,
            south: -90.0,
            east: 180.0,
            north: 90.0,
        };
        let clamped = GeographicBounds {
            west: stand_in.west.max(-180.0),
            south: stand_in.south.max(-90.0),
            east: stand_in.east.min(180.0),
            north: stand_in.north.min(90.0),
        };
        let stand_in = if clamped.is_valid() { clamped } else { world };
        let extent = match self.lonlat_envelope(stand_in, &crs)? {
            Some(extent) => extent,
            None => self
                .with_area_db(|db| db.world_extent(&crs))?
                .unwrap_or_else(|| stand_in.to_bbox()),
        };
        let envelope = Area::freeze(kind, stand_in, &crs, extent, self.revision())
            .expect("a valid stand-in rectangle");
        Ok(Frozen::Unsupported { envelope, reason })
    }

    /// The lon/lat WKT of the feature `binding` names, when it is one of
    /// `kinds`, and the layer's current revision. Refused at
    /// `/area/feature` (`missing_target`, `type`) or
    /// `/area/feature/layer_revision` (`stale`).
    fn feature_shape(
        &self,
        binding: &FeatureBinding,
        kinds: &[&str],
        want: &str,
    ) -> Result<(String, u64), SessionError> {
        let missing = |message: String| invalid("/area/feature", "missing_target", message);
        let id = &binding.layer_id;
        let layer_id = self
            .existing_layer(id)
            .map_err(|_| missing(format!("no layer {id} in the document; {want}")))?;
        let revision = self.layer_revision(id)?;
        if let Some(given) = binding.layer_revision
            && given != revision
        {
            return Err(invalid(
                "/area/feature/layer_revision",
                "stale",
                format!(
                    "the layer changed since revision {given} (now {revision}); select the feature \
                     again"
                ),
            ));
        }
        let not_a_table = || {
            invalid(
                "/area/feature",
                "type",
                format!("the layer is not a table of features; {want}"),
            )
        };
        if let Some(layer) = self.project.layer(layer_id)
            && !matches!(
                &layer.kind,
                LayerKind::Vector {
                    source: VectorSource::Table { .. },
                    ..
                }
            )
        {
            return Err(not_a_table());
        }
        let (table, geometry_column, crs) = self.layer_table(id).map_err(|_| not_a_table())?;
        let crs = crs.to_auth_string();
        let db = self
            .database()
            .ok_or_else(|| missing("the document has no data".into()))?;
        let Some((kind, wkt)) =
            db.feature_geometry_lonlat(table, geometry_column, binding.feature_id, &crs)?
        else {
            return Err(missing(format!(
                "the layer has no feature {} with a geometry; {want}",
                binding.feature_id
            )));
        };
        if !kinds.contains(&kind.to_ascii_uppercase().as_str()) {
            return Err(invalid(
                "/area/feature",
                "type",
                format!(
                    "feature {} is a {}; {want}",
                    binding.feature_id,
                    kind.to_ascii_lowercase()
                ),
            ));
        }
        Ok((wkt, revision))
    }
}

/// `v` degrees as typed, without trailing zeros: `170`, `-179.5`.
fn degrees(v: f64) -> String {
    let text = format!("{v:.6}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".into()
    } else {
        text.into()
    }
}

/// A lon/lat line as WKT, coordinates in Rust's shortest round-trip form
/// (the same text in every process for the same numbers).
fn linestring_wkt(line: &[[f64; 2]]) -> String {
    let points: Vec<String> = line.iter().map(|[x, y]| format!("{x} {y}")).collect();
    format!("LINESTRING ({})", points.join(", "))
}

/// The coordinate lists of a WKT geometry (each line, or ring), `[x, y]`
/// of each tuple; a third or fourth ordinate is ignored.
fn wkt_parts(wkt: &str) -> Vec<Vec<[f64; 2]>> {
    let mut parts = Vec::new();
    let mut start = None;
    for (i, c) in wkt.char_indices() {
        match c {
            '(' => start = Some(i + 1),
            ')' => {
                if let Some(s) = start.take() {
                    let points = wkt[s..i]
                        .split(',')
                        .filter_map(|tuple| {
                            let mut numbers = tuple.split_whitespace().map(str::parse::<f64>);
                            match (numbers.next(), numbers.next()) {
                                (Some(Ok(x)), Some(Ok(y))) => Some([x, y]),
                                _ => None,
                            }
                        })
                        .collect::<Vec<_>>();
                    if !points.is_empty() {
                        parts.push(points);
                    }
                }
            }
            _ => {}
        }
    }
    parts
}

/// `rings` with at most about `max` points in all: when there are more,
/// every ring keeps each `step`-th point and its last (so it stays closed),
/// and a ring keeps at least four points. Presentation only.
fn thin_rings(rings: Vec<Vec<[f64; 2]>>, max: usize) -> Vec<Vec<[f64; 2]>> {
    let total: usize = rings.iter().map(Vec::len).sum();
    if total <= max {
        return rings;
    }
    let step = total.div_ceil(max);
    rings
        .into_iter()
        .map(|ring| {
            if ring.len() <= 4 {
                return ring;
            }
            let step = step.min((ring.len() - 1) / 3).max(1);
            let last = ring.len() - 1;
            ring.iter()
                .enumerate()
                .filter(|(i, _)| i % step == 0 || *i == last)
                .map(|(_, p)| *p)
                .collect()
        })
        .collect()
}

/// The lon/lat envelope of `points`; the world when there are none.
fn lonlat_box(points: &[[f64; 2]]) -> GeographicBounds {
    if points.is_empty() {
        return GeographicBounds {
            west: -180.0,
            south: -90.0,
            east: 180.0,
            north: 90.0,
        };
    }
    let init = (
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    );
    let (west, south, east, north) = points.iter().fold(init, |(w, s, e, n), [x, y]| {
        (w.min(*x), s.min(*y), e.max(*x), n.max(*y))
    });
    GeographicBounds {
        west,
        south,
        east,
        north,
    }
}

/// The area's rectangle as a lon/lat `POLYGON`, for cutting a working copy
/// to an area without a footprint.
pub(crate) fn bounds_polygon_wkt(b: &GeographicBounds) -> String {
    let (w, s, e, n) = (b.west, b.south, b.east, b.north);
    format!("POLYGON (({w} {s}, {e} {s}, {e} {n}, {w} {n}, {w} {s}))")
}

/// What the working copy of `area` is cut to (#778): its footprint, else
/// its rectangle.
pub(crate) fn clip_shape_wkt(area: &Area) -> String {
    match &area.footprint {
        Some(footprint) => footprint.wkt.clone(),
        None => bounds_polygon_wkt(&area.bounds),
    }
}

/// The transformation a raster commit records when its area has a shape
/// (#778): a raster is cropped to the area's envelope, never to the shape.
pub(crate) fn raster_envelope_note(area: &Area) -> Option<String> {
    area.footprint.as_ref().map(|_| {
        format!(
            "cropped to the area's envelope; the {} shape is not applied to rasters",
            area.kind.name().replace('_', " ")
        )
    })
}

#[cfg(test)]
#[path = "catalog_area_tests.rs"]
mod tests;
