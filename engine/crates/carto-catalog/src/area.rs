//! The area a plan acquires, frozen when the plan is made (CAT-02A).
//!
//! M4's first slice offers two areas: the map extent and a snapshot of the
//! current view. Corridor, polygon and typed bounds come in #778. Either is
//! frozen at plan time as longitude/latitude bounds with an explicit CRS
//! (`EPSG:4326`) and axis order (`lon_lat`), together with the map CRS and
//! extent it was read from and the document revision it was read at, so
//! panning later never silently changes an acquisition, and #336 can refuse
//! a run whose `frozen_at_revision` no longer matches the plan the user
//! reviewed.

use carto_core::Bbox;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The CRS of [`Area::bounds`].
pub const AREA_CRS: &str = "EPSG:4326";
/// The axis order of [`Area::bounds`]: longitude first.
pub const AREA_AXIS_ORDER: &str = "lon_lat";

/// A longitude/latitude rectangle in degrees (`EPSG:4326`, longitude
/// first). `west <= east`: an area crossing the antimeridian is not
/// representable in this slice (#778 adds split areas). carto-session
/// detects one and blocks or refuses it rather than widening it.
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
/// hand (the CLI, which never contacts a geocoder).
pub const PLACE_PROVIDERS: &[&str] = &["apple_maps", "manual"];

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
}

impl AreaKind {
    /// `map_extent`, `current_view` or `place`, as the capability rows and
    /// the app name it.
    pub fn name(&self) -> &'static str {
        match self {
            AreaKind::MapExtent => "map_extent",
            AreaKind::CurrentView { .. } => "current_view",
            AreaKind::Place { .. } => "place",
        }
    }
}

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
        })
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
