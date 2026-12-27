//! One stable route key, one offline horizontal transform, one sequence of
//! WGS84 distances. Every part resets the sampling grid at its own start.
use super::{Database, ExtractInput, InterruptGuard, invalid, quote_ident};
use crate::{
    DataError, measurement, raster_preparation::sampling::sample_points, terrain::projection,
};
use carto_core::{
    Bbox, Crs,
    art::route_profile::*,
    raster_preparation::RasterScaling,
    raster_sampling::{FieldCollision, MAX_SAMPLE_ROWS, SampleOptions},
    terrain::{VerticalReference, VerticalUnit},
};
use carto_terrain::TerrainReadControl;
use gdal::vector::{Geometry, OGRwkbGeometryType as Ty, geometry_type_flatten};
use geographiclib_rs::{DirectGeodesic, Geodesic, InverseGeodesic};
use sha2::{Digest, Sha256};
use std::{path::Path, sync::Arc};

type Result<T> = std::result::Result<T, DataError>;
fn failed(e: impl ToString) -> DataError {
    invalid(e.to_string())
}

pub struct RouteInput {
    pub table: String,
    pub geometry: String,
    pub crs: String,
    pub source: ProfileSource,
}

pub struct ProfileRead {
    pub positions: Vec<ProfilePosition>,
    pub lineage: ProfileLineage,
}

impl RouteInput {
    /// Reuse the physical-table and key admission of a materialized extract.
    /// Only the chosen shape is read. A missing or ambiguous key cannot
    /// silently retarget the artwork on refresh.
    fn read(&self, db: &Database, control: &TerrainReadControl) -> Result<Vec<u8>> {
        self.source.validate().map_err(invalid)?;
        let _guard = InterruptGuard::new(
            db.conn(),
            Arc::clone(control.cancellation_token()),
            "profile-read",
        )
        .map_err(failed)?;
        let transaction = db.conn().unchecked_transaction()?;
        let input = ExtractInput {
            table: self.table.clone(),
            geometry: self.geometry.clone(),
            key: self.source.key_column.clone(),
        };
        let plan = input.estimate(db)?;
        let wkb = format!("system.main.ST_AsWKB({})", quote_ident(&self.geometry));
        let query = format!(
            "SELECT CASE WHEN system.main.octet_length({wkb})<=4194304 THEN {wkb}::BLOB END
            FROM {} WHERE {}=? LIMIT 2",
            plan.qualified,
            input.key_expr()
        );
        let bytes = {
            let mut stmt = db.conn().prepare(&query)?;
            let mut rows = stmt.query([self.source.key.as_str()])?;
            let row = rows
                .next()?
                .ok_or_else(|| invalid("No route has this key"))?;
            let bytes = row
                .get::<_, Option<Vec<u8>>>(0)?
                .ok_or_else(|| invalid("Choose a non-empty route no larger than 4 MiB"))?;
            if rows.next()?.is_some() {
                return Err(invalid("The route key must identify exactly one feature"));
            }
            bytes
        };
        transaction.commit()?;
        Ok(bytes)
    }

    pub fn analyze(
        &self,
        db: &Database,
        dem: &Path,
        raster_sha256: String,
        revision: u64,
        control: &TerrainReadControl,
    ) -> Result<ProfileRead> {
        control.check_cancelled().map_err(failed)?;
        let shape = self.read(db, control)?;
        let geometry = Geometry::from_wkb(&shape)?;
        let multipart = match geometry_type_flatten(geometry.geometry_type()) {
            Ty::wkbLineString => false,
            Ty::wkbMultiLineString => true,
            _ => {
                return Err(invalid(
                    "Select one line or multipart track. Polygons and point layers cannot supply a profile.",
                ));
            }
        };
        let parts = if multipart {
            geometry.geometry_count()
        } else {
            1
        };
        if geometry.is_empty() || parts == 0 || parts > MAX_SAMPLE_ROWS / 2 {
            return Err(invalid("Choose a nonempty route with at most 2048 parts"));
        }
        let horizontal =
            projection::horizontal(&Crs::parse_auth_string(&self.crs)).map_err(failed)?;
        let e = geometry.envelope();
        let area =
            measurement::locate_extent(&horizontal, Bbox::new(e.MinX, e.MinY, e.MaxX, e.MaxY))
                .map_err(failed)?;
        let (operation, record) =
            measurement::operation(&self.crs, "EPSG:4326", area, None).map_err(failed)?;
        let mut hash = Sha256::new();
        hash.update(serde_json::to_vec(&record).map_err(failed)?);
        hash.update(&shape);
        let mut grid = Grid::default();
        let mut count = 0;
        for i in 0..parts {
            let child;
            let line = if multipart {
                child = geometry.get_geometry(i);
                &*child
            } else {
                &geometry
            };
            count += line.point_count();
            if line.point_count() < 2 || count > 100_000 {
                return Err(invalid(
                    "Use 2 or more vertices per part, at most 100,000 in total",
                ));
            }
            let mut locations = Vec::with_capacity(line.point_count());
            for k in 0..line.point_count() {
                control.check_cancelled().map_err(failed)?;
                let (x, y, _) = line.get_point(k as i32);
                let [lon, lat] = operation.processing_to_source([x, y]).map_err(failed)?;
                if !(-180.0..=180.).contains(&lon) || !(-90.0..=90.).contains(&lat) {
                    return Err(invalid("A route coordinate is outside WGS84"));
                }
                locations.push([lon, lat]);
            }
            grid.add(&locations, i as u32 + 1, self.source.interval_m, control)?;
        }
        let options = SampleOptions {
            raster: self.source.dem,
            band: self.source.band,
            sampling: self.source.interpolation,
            scaling: RasterScaling::Apply,
            prefix: "profile".into(),
            collision: FieldCollision::Reject,
        };
        let read = sample_points(dem, &options, &Crs::WGS84, &grid.locations, control)?;
        let band = &read.input.bands[self.source.band as usize - 1];
        let detected = VerticalUnit::from_band(&band.unit);
        let vertical_unit = match (detected, self.source.missing_unit) {
            (VerticalUnit::Unknown, Some(unit)) if band.unit.trim().is_empty() => unit,
            (VerticalUnit::Unknown, _) => {
                return Err(invalid(
                    "The DEM needs a length unit. Supply metres or feet for a band without a declared unit.",
                ));
            }
            (unit, Some(other)) if unit != other => {
                return Err(invalid("The chosen height unit contradicts the DEM band"));
            }
            (unit, _) => unit,
        };
        let factor = vertical_unit
            .metres_per_unit()
            .ok_or_else(|| invalid("Choose known height units"))?;
        for (p, value) in grid.positions.iter_mut().zip(read.values) {
            match value {
                Ok(height) => p.elevation_m = Some(height * factor),
                Err(reason) => p.gap = Some(reason),
            }
        }
        Ok(ProfileRead {
            positions: grid.positions,
            lineage: ProfileLineage {
                source_revision: revision,
                route_sha256: format!("{:x}", hash.finalize()),
                raster_sha256,
                route_crs: self.crs.clone(),
                raster_epsg: read.input.epsg,
                band_unit: band.unit.clone(),
                scale: band.scale,
                offset: band.offset,
                vertical_unit,
                vertical_reference: VerticalReference::Unknown,
                policy: ProfilePolicy::Wgs84StoredPartsRawV1,
            },
        })
    }
}

#[derive(Default)]
struct Grid {
    positions: Vec<ProfilePosition>,
    locations: Vec<Option<[f64; 2]>>,
}

impl Grid {
    fn push(&mut self, segment: u32, distance_m: f64, xy: [f64; 2]) -> Result<()> {
        if self.positions.len() >= MAX_SAMPLE_ROWS {
            return Err(invalid(
                "More than 4096 positions. Increase the sample interval.",
            ));
        }
        self.positions.push(ProfilePosition {
            segment,
            distance_m,
            elevation_m: None,
            gap: None,
        });
        self.locations.push(Some(xy));
        Ok(())
    }
    fn add(
        &mut self,
        locations: &[[f64; 2]],
        segment: u32,
        interval: f64,
        control: &TerrainReadControl,
    ) -> Result<()> {
        let geoid = Geodesic::wgs84();
        let start = self.positions.last().map_or(0., |p| p.distance_m);
        self.push(segment, start, locations[0])?;
        let mut walked = 0.;
        let mut index = 1;
        for pair in locations.windows(2) {
            control.check_cancelled().map_err(failed)?;
            let [lon, lat] = pair[0];
            let [end_lon, end_lat] = pair[1];
            let (length, azimuth, _, _): (f64, f64, f64, f64) =
                geoid.inverse(lat, lon, end_lat, end_lon);
            if !length.is_finite() {
                return Err(invalid("The route has an invalid geodesic length"));
            }
            let edge_end = walked + length;
            while f64::from(index) * interval < edge_end {
                let step = f64::from(index) * interval;
                let (y, x): (f64, f64) = geoid.direct(lat, lon, azimuth, step - walked);
                self.push(segment, start + step, [x, y])?;
                index += 1;
            }
            walked = edge_end;
        }
        if walked <= 1e-6 {
            return Err(invalid("The route has a zero-length part"));
        }
        // Coalesce a final regular sample within a micrometre of the
        // endpoint. Use the source coordinate exactly at both endpoints.
        if self
            .positions
            .last()
            .is_some_and(|p| (p.distance_m - (start + walked)).abs() < 1e-6)
        {
            self.positions.pop();
            self.locations.pop();
        }
        self.push(segment, start + walked, locations[locations.len() - 1])
    }
}
