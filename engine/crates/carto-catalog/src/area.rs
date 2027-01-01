//! The area a plan acquires, frozen when the plan is made (CAT-02A).
//!
//! The map extent, a snapshot of the current view, a named place (#56), a
//! route corridor (the buffer of a line), a selected polygon and typed
//! bounds (#778). Each is frozen at plan time as longitude/latitude bounds
//! with an explicit CRS (`EPSG:4326`) and axis order (`lon_lat`), together
//! with the map CRS and extent it was read from and the document revision
//! it was read at, so panning later never silently changes an acquisition,
//! and #336 can refuse a run whose `frozen_at_revision` no longer matches the
//! plan the user reviewed. A corridor or polygon also keeps its exact shape
//! ([`AreaFootprint`]): the bounds are only its envelope.

use carto_core::Bbox;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The CRS of [`Area::bounds`].
pub const AREA_CRS: &str = "EPSG:4326";
/// The axis order of [`Area::bounds`]: longitude first.
pub const AREA_AXIS_ORDER: &str = "lon_lat";

/// A longitude/latitude rectangle in degrees (`EPSG:4326`, longitude
/// first). `west <= east` on a frozen area: one crossing the antimeridian is
/// not one rectangle, and carto-session blocks or refuses it with the remedy
/// (plan each side of 180° separately) rather than widening or splitting
/// it. Only [`AreaKind::TypedBounds`] may carry `west > east`, as the user
/// typed it, so that the plan can say why it is blocked.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GeographicBounds {
    pub west: f64,
    pub south: f64,
    pub east: f64,
    pub north: f64,
}

impl GeographicBounds {
    /// Finite, ordered and inside -180..180 by -90..90.
    pub fn is_valid(&self) -> bool {
        [self.west, self.south, self.east, self.north]
            .iter()
            .all(|v| v.is_finite())
            && self.west < self.east
            && self.south < self.north
            && self.west >= -180.0
            && self.east <= 180.0
            && self.south >= -90.0
            && self.north <= 90.0
    }

    /// Whether the two rectangles share any area.
    pub fn intersects(&self, other: &GeographicBounds) -> bool {
        self.west < other.east
            && other.west < self.east
            && self.south < other.north
            && other.south < self.north
    }

    /// Whether the two closed rectangles meet: they share area or an edge.
    /// Overture parts and row groups are selected with this rule, so the
    /// plan's part count and the job's reads agree on shared edges.
    pub fn meets(&self, other: &GeographicBounds) -> bool {
        self.west <= other.east
            && other.west <= self.east
            && self.south <= other.north
            && other.south <= self.north
    }

    /// Whether `other` lies entirely inside `self`.
    pub fn contains(&self, other: &GeographicBounds) -> bool {
        self.west <= other.west
            && self.east >= other.east
            && self.south <= other.south
            && self.north >= other.north
    }

    /// The bounds of a lon/lat [`Bbox`].
    pub fn from_bbox(b: Bbox) -> GeographicBounds {
        GeographicBounds {
            west: b.min_x,
            south: b.min_y,
            east: b.max_x,
            north: b.max_y,
        }
    }

    /// The bounds as a lon/lat [`Bbox`]; the inverse of [`Self::from_bbox`].
    pub fn to_bbox(&self) -> Bbox {
        Bbox::new(self.west, self.south, self.east, self.north)
    }

    /// How many whole-degree cells (`floor(lon)`, `floor(lat)`) the bounds
    /// touch: the tiles of a 1° tiled source such as Copernicus GLO-30.
    pub fn degree_cells(&self) -> u64 {
        if !self.is_valid() {
            return 0;
        }
        // A bound on a whole degree touches the cell on its inner side only.
        let span = |lo: f64, hi: f64| {
            let first = lo.floor();
            let last = (hi.ceil() - 1.0).max(first);
            (last - first + 1.0) as u64
        };
        span(self.west, self.east) * span(self.south, self.north)
    }
}

/// The providers a [`AreaKind::Place`] may name: `apple_maps` for a place
/// the app looked up through MapKit (#56), `manual` for bounds typed by
/// hand, or an approximate window around a locally reviewed GNIS or GeoNames point.
pub const PLACE_PROVIDERS: &[&str] = &["apple_maps", "manual", "gnis", "geonames"];

/// Which area the caller asked for, before it is frozen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AreaKind {
    /// The document's view extent (`Session::view_extent`), in the map CRS.
    MapExtent,
    /// A snapshot of what the canvas shows, in the map CRS: the app passes
    /// `HostContext.view_extent` at the moment of the snapshot.
    CurrentView { extent: Bbox },
    /// A named place resolved by the host (Apple Maps) or entered by hand
    /// (#56): `bounds` in [`AREA_CRS`], [`AREA_AXIS_ORDER`], `west < east`.
    /// The name is part of the plan id; the lookup happened before the
    /// plan, which contacts nothing.
    Place {
        name: String,
        /// One of [`PLACE_PROVIDERS`].
        provider: String,
        bounds: GeographicBounds,
    },
    /// The buffer of a line (#778): every point within `distance_m` metres
    /// of it. Request `line` (lon/lat `[lon, lat]` vertices, EPSG:4326) or
    /// `feature` (a line of a layer), not both; the frozen kind has both,
    /// `line` filled from the feature (every part's vertices, in order; the
    /// footprint is buffered from the parts themselves) and
    /// `feature.layer_revision` set.
    RouteCorridor {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        line: Vec<[f64; 2]>,
        /// 1 to 100000 metres.
        distance_m: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        feature: Option<FeatureBinding>,
    },
    /// A polygon feature of a layer (#778), bound to the layer's revision.
    SelectedPolygon { feature: FeatureBinding },
    /// Bounds typed by the user in EPSG:4326 lon/lat degrees (#778);
    /// `west > east` crosses 180° and is blocked with the remedy.
    TypedBounds { bounds: GeographicBounds },
}

impl AreaKind {
    /// `map_extent`, `current_view`, `place`, `route_corridor`,
    /// `selected_polygon` or `typed_bounds`, as the capability rows and the
    /// app name it.
    pub fn name(&self) -> &'static str {
        match self {
            AreaKind::MapExtent => "map_extent",
            AreaKind::CurrentView { .. } => "current_view",
            AreaKind::Place { .. } => "place",
            AreaKind::RouteCorridor { .. } => "route_corridor",
            AreaKind::SelectedPolygon { .. } => "selected_polygon",
            AreaKind::TypedBounds { .. } => "typed_bounds",
        }
    }
}

/// A feature of a layer, by the layer's id and the feature's `rowid` (the
/// attribute table's feature id). `layer_revision` is the layer's revision
/// (`Session::layer_revision`) the shape was read at: the frozen kind always
/// has it; a request may give it, and is refused as stale when the layer
/// has changed since.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FeatureBinding {
    pub layer_id: String,
    /// The feature's `rowid` in the layer's table.
    pub feature_id: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer_revision: Option<u64>,
}

/// The exact shape of a corridor or polygon area, in [`AREA_CRS`],
/// [`AREA_AXIS_ORDER`]: what a plan with clip keeps (intersecting) or cuts
/// to. [`Area::bounds`] is its envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AreaFootprint {
    /// `POLYGON` or `MULTIPOLYGON` well-known text, lon/lat.
    pub wkt: String,
    /// Its area on the ground, square kilometres.
    pub area_km2: f64,
}

/// The mean Earth radius (IUGG), kilometres: what [`Area::size_km2`]
/// measures a rectangle on.
const EARTH_RADIUS_KM: f64 = 6371.0088;

/// An area frozen at plan time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Area {
    pub kind: AreaKind,
    /// Longitude/latitude bounds in [`AREA_CRS`], [`AREA_AXIS_ORDER`]: the
    /// rectangle read, mapped along its edge and not padded (carto-session
    /// freezes it; it is not a render's padded query envelope). A plan
    /// clips to it. On a plan blocked with
    /// [`Blocker::AreaUnsupported`](crate::Blocker::AreaUnsupported) it is
    /// only an envelope for an area that is not one rectangle.
    pub bounds: GeographicBounds,
    /// Always `EPSG:4326`.
    pub crs: String,
    /// Always `lon_lat`.
    pub axis_order: String,
    /// The map CRS the area was read in (`EPSG:8857`).
    pub source_crs: String,
    /// The rectangle read, in `source_crs` units.
    pub source_extent: Bbox,
    /// The document revision the area was read at.
    pub frozen_at_revision: u64,
    /// The exact shape of a route corridor or selected polygon; `None` for
    /// a rectangle (every other kind), so their plan ids are unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub footprint: Option<AreaFootprint>,
}

impl Area {
    /// Freeze `kind`, read as `source_extent` in `source_crs` at document
    /// revision `revision` and mapped to `bounds` in lon/lat. The bounds are
    /// clamped to the world; `None` when they are not a valid rectangle.
    pub fn freeze(
        kind: AreaKind,
        bounds: GeographicBounds,
        source_crs: &str,
        source_extent: Bbox,
        revision: u64,
    ) -> Option<Area> {
        let clamped = GeographicBounds {
            west: bounds.west.max(-180.0),
            south: bounds.south.max(-90.0),
            east: bounds.east.min(180.0),
            north: bounds.north.min(90.0),
        };
        clamped.is_valid().then(|| Area {
            kind,
            bounds: clamped,
            crs: AREA_CRS.into(),
            axis_order: AREA_AXIS_ORDER.into(),
            source_crs: source_crs.into(),
            source_extent,
            frozen_at_revision: revision,
            footprint: None,
        })
    }

    /// The area with the exact shape `footprint` (a corridor or polygon).
    pub fn with_footprint(self, footprint: AreaFootprint) -> Area {
        Area {
            footprint: Some(footprint),
            ..self
        }
    }

    /// The requested area on the ground, square kilometres: the footprint's
    /// when there is one, else the rectangle's on a sphere of the mean
    /// Earth radius, `R²·Δλ·(sin φn − sin φs)`.
    pub fn size_km2(&self) -> f64 {
        if let Some(footprint) = &self.footprint {
            return footprint.area_km2;
        }
        self.envelope_km2()
    }

    /// Size of the full request rectangle, even for a narrow corridor.
    pub fn envelope_km2(&self) -> f64 {
        let b = &self.bounds;
        let dlon = (b.east - b.west).max(0.0).to_radians();
        let band = b.north.to_radians().sin() - b.south.to_radians().sin();
        EARTH_RADIUS_KM * EARTH_RADIUS_KM * dlon * band.max(0.0)
    }

    /// Whether the CRS and axis order are the canonical ones and the bounds
    /// are valid: what a plan built from deserialized input must hold.
    pub fn is_canonical(&self) -> bool {
        self.crs == AREA_CRS && self.axis_order == AREA_AXIS_ORDER && self.bounds.is_valid()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn area_is_frozen_with_crs_and_axis_order() {
        let extent = Bbox::new(1_000_000.0, 5_000_000.0, 1_100_000.0, 5_100_000.0);
        let area = Area::freeze(
            AreaKind::CurrentView { extent },
            GeographicBounds {
                west: 8.9,
                south: 40.9,
                east: 9.9,
                north: 41.6,
            },
            "EPSG:3857",
            extent,
            7,
        )
        .expect("a valid area");
        assert_eq!(area.crs, "EPSG:4326");
        assert_eq!(area.axis_order, "lon_lat");
        assert_eq!(area.source_crs, "EPSG:3857");
        assert_eq!(area.source_extent, extent);
        assert_eq!(area.frozen_at_revision, 7);
        assert!(area.is_canonical());
        let json = serde_json::to_value(&area).unwrap();
        assert_eq!(json["kind"]["kind"], "current_view");
        assert_eq!(json["bounds"]["west"], 8.9);
        // Longitudes past the world are clamped; an empty rectangle is refused.
        let world = Area::freeze(
            AreaKind::MapExtent,
            GeographicBounds {
                west: -200.0,
                south: -95.0,
                east: 200.0,
                north: 95.0,
            },
            "EPSG:4326",
            extent,
            0,
        )
        .unwrap();
        assert_eq!(world.bounds.west, -180.0);
        assert_eq!(world.bounds.north, 90.0);
        let empty = GeographicBounds {
            west: 5.0,
            south: 1.0,
            east: 5.0,
            north: 2.0,
        };
        assert!(Area::freeze(AreaKind::MapExtent, empty, "EPSG:4326", extent, 0).is_none());
    }

    #[test]
    fn a_place_round_trips_with_its_name() {
        let bounds = GeographicBounds {
            west: -110.80,
            south: 43.45,
            east: -110.72,
            north: 43.51,
        };
        let kind = AreaKind::Place {
            name: "Jackson, WY".into(),
            provider: "apple_maps".into(),
            bounds,
        };
        assert_eq!(kind.name(), "place");
        let json = serde_json::to_value(&kind).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "kind": "place",
                "name": "Jackson, WY",
                "provider": "apple_maps",
                "bounds": {"west": -110.80, "south": 43.45, "east": -110.72, "north": 43.51}
            })
        );
        let back: AreaKind = serde_json::from_value(json).unwrap();
        assert_eq!(back, kind);
        assert_eq!(GeographicBounds::from_bbox(bounds.to_bbox()), bounds);
        assert!(PLACE_PROVIDERS.contains(&"apple_maps") && PLACE_PROVIDERS.contains(&"manual"));
    }

    /// The three kinds of #778 round-trip as exactly this JSON.
    #[test]
    fn area_choices_round_trip_as_tagged_json() {
        let binding = |id: i64| FeatureBinding {
            layer_id: "4d1c".into(),
            feature_id: id,
            layer_revision: None,
        };
        let cases = [
            (
                AreaKind::RouteCorridor {
                    line: Vec::new(),
                    distance_m: 500.0,
                    feature: Some(binding(0)),
                },
                serde_json::json!({"kind":"route_corridor","distance_m":500.0,
                    "feature":{"layer_id":"4d1c","feature_id":0}}),
                "route_corridor",
            ),
            (
                AreaKind::RouteCorridor {
                    line: vec![[-110.8, 43.4], [-110.7, 43.5]],
                    distance_m: 250.0,
                    feature: Some(FeatureBinding {
                        layer_revision: Some(4),
                        ..binding(2)
                    }),
                },
                serde_json::json!({"kind":"route_corridor","line":[[-110.8,43.4],[-110.7,43.5]],
                    "distance_m":250.0,
                    "feature":{"layer_id":"4d1c","feature_id":2,"layer_revision":4}}),
                "route_corridor",
            ),
            (
                AreaKind::SelectedPolygon {
                    feature: binding(3),
                },
                serde_json::json!({"kind":"selected_polygon",
                    "feature":{"layer_id":"4d1c","feature_id":3}}),
                "selected_polygon",
            ),
            (
                AreaKind::TypedBounds {
                    bounds: GeographicBounds {
                        west: -110.9,
                        south: 43.4,
                        east: -110.6,
                        north: 43.6,
                    },
                },
                serde_json::json!({"kind":"typed_bounds",
                    "bounds":{"west":-110.9,"south":43.4,"east":-110.6,"north":43.6}}),
                "typed_bounds",
            ),
        ];
        for (kind, json, name) in cases {
            assert_eq!(kind.name(), name);
            assert_eq!(serde_json::to_value(&kind).unwrap(), json);
            assert_eq!(serde_json::from_value::<AreaKind>(json).unwrap(), kind);
        }
    }

    /// A rectangle's size is the spherical band's share; a footprint's is
    /// its own, and a rectangle area serializes no footprint.
    #[test]
    fn size_km2_measures_the_rectangle_or_the_footprint() {
        let extent = Bbox::new(0.0, 0.0, 1.0, 1.0);
        let square = GeographicBounds {
            west: 0.0,
            south: 0.0,
            east: 1.0,
            north: 1.0,
        };
        let area = Area::freeze(AreaKind::MapExtent, square, "EPSG:4326", extent, 0).unwrap();
        // One degree square at the equator: about 111.2 km a side.
        assert!(
            (area.size_km2() - 12_364.0).abs() < 2.0,
            "{}",
            area.size_km2()
        );
        assert!(
            serde_json::to_value(&area)
                .unwrap()
                .get("footprint")
                .is_none()
        );
        let globe = GeographicBounds {
            west: -180.0,
            south: -90.0,
            east: 180.0,
            north: 90.0,
        };
        let world = Area::freeze(AreaKind::MapExtent, globe, "EPSG:4326", extent, 0).unwrap();
        let sphere = 4.0 * std::f64::consts::PI * EARTH_RADIUS_KM * EARTH_RADIUS_KM;
        assert!((world.size_km2() - sphere).abs() < 1.0);
        let shaped = area.with_footprint(AreaFootprint {
            wkt: "POLYGON ((0 0, 1 0, 0 1, 0 0))".into(),
            area_km2: 6_000.0,
        });
        assert_eq!(shaped.size_km2(), 6_000.0);
        let back: Area = serde_json::from_value(serde_json::to_value(&shaped).unwrap()).unwrap();
        assert_eq!(back, shaped);
    }

    #[test]
    fn degree_cells_count_touched_tiles() {
        let b = |west, south, east, north| GeographicBounds {
            west,
            south,
            east,
            north,
        };
        assert_eq!(b(7.2, 46.1, 7.6, 46.3).degree_cells(), 1);
        assert_eq!(b(7.0, 46.0, 8.0, 47.0).degree_cells(), 1);
        assert_eq!(b(6.5, 45.5, 8.5, 46.5).degree_cells(), 6);
        assert_eq!(b(-0.5, -0.5, 0.5, 0.5).degree_cells(), 4);
    }
}
