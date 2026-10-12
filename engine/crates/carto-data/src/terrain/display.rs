//! Pinned inverse map projection for terrain display. Uses the same offline
//! operation/resource selection and bounded grid caches as elevation preparation.
use super::{
    Result, invalid,
    projection::{self, Projection},
};
use carto_core::{
    Crs,
    terrain::{ProcessingGrid, ResolvedHorizontalOperation},
};
use carto_terrain::{TerrainMemoryReservation, TerrainReadControl, TerrainReadError};

/// Worker-owned native operation; never shared across threads. It changes only
/// display sampling, never the fixed processing grid or the authored map scale.
pub struct TerrainDisplayTransform {
    projection: Projection,
    operation: ResolvedHorizontalOperation,
    origin: [f64; 2],
    resolution: f64,
    control: TerrainReadControl,
    _metadata: TerrainMemoryReservation,
}
impl TerrainDisplayTransform {
    pub fn prepare(
        grid: &ProcessingGrid,
        map_crs: &Crs,
        control: &TerrainReadControl,
    ) -> Result<Self> {
        control.check_cancelled()?;
        // Bound the native parser inputs and owned descriptor copies. Native
        // PROJ database/context baseline is separate; grid caches are charged by
        // Projection::open using the existing verified resource inspector.
        for crs in [&grid.crs, map_crs] {
            if let Crs::Proj { definition } = crs
                && definition.len() > 65_536
            {
                return Err(invalid("terrain display CRS definition exceeds 64 KiB"));
            }
        }
        let metadata = control.reserve_bytes(1 << 20)?;
        let horizontal = projection::horizontal(map_crs)?;
        let operation = projection::resolve_display(grid, &horizontal, control)?;
        Self::from_owned(grid, operation, control, metadata)
    }

    /// Reopen exactly the captured display operation, checking its database and
    /// grid identities again. Immutable exports use this instead of selecting a
    /// potentially different operation after the document has closed.
    pub fn open(
        grid: &ProcessingGrid,
        operation: &ResolvedHorizontalOperation,
        control: &TerrainReadControl,
    ) -> Result<Self> {
        control.check_cancelled()?;
        projection::validate_grid(grid)?;
        if operation.processing_crs != grid.crs {
            return Err(invalid(
                "captured display operation has a different processing CRS",
            ));
        }
        let metadata = control.reserve_bytes(1 << 20)?;
        check_descriptor(operation, metadata.bytes())?;
        Self::from_owned(grid, operation.clone(), control, metadata)
    }

    fn from_owned(
        grid: &ProcessingGrid,
        operation: ResolvedHorizontalOperation,
        control: &TerrainReadControl,
        metadata: TerrainMemoryReservation,
    ) -> Result<Self> {
        check_descriptor(&operation, metadata.bytes())?;
        // Forward is fixed processing-world -> map-world. Inverse performs the
        // canvas sample lookup; identity affine avoids raster-address coupling.
        let projection = Projection::open(&operation, [0., 1., 0., 0., 0., 1.], control)?;
        Ok(Self {
            projection,
            operation,
            origin: grid.origin,
            resolution: grid.resolution_m,
            control: control.clone(),
            _metadata: metadata,
        })
    }

    pub fn operation(&self) -> &ResolvedHorizontalOperation {
        &self.operation
    }

    /// Map-world -> absolute processing pixel-corner coordinates (rows south).
    /// A point beyond the selected projection domain is transparent coverage.
    /// Other transform/preparation failures remain explicit errors.
    pub fn map_to_pixel(&self, point: [f64; 2]) -> Result<Option<[f64; 2]>> {
        self.control.check_cancelled()?;
        if !point.iter().all(|v| v.is_finite()) {
            return Err(TerrainReadError::InvalidTransform(
                "terrain display point is nonfinite".into(),
            ));
        }
        let seed = match self.projection.source_to_processing(point) {
            Ok(point) => point,
            Err(TerrainReadError::InvalidTransform(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        // Some PROJ inverses (notably Equal Earth) clamp latitude at the
        // projection rim rather than report a domain error. Admit only a
        // consistent inverse/forward pair through this same pinned operation.
        // A horizontal datum pipeline can discard transformed ellipsoid height
        // (push/cart/Helmert/inverse-cart/pop), so its nominal 2D inverse is only
        // approximate. Refine that nearby seed instead of widening the domain
        // tolerance: Swiss2056 ->3857 otherwise rejects a valid 1.7mm residual.
        // The tolerance is in map coordinates: 1e-9 absolute plus 1e-12
        // relative (about 20 micrometres at a 20-million-metre world edge).
        // This is a numerical consistency test, not exact domain clipping.
        let Some(world) = self.refine_inverse(point, seed)? else {
            return Ok(None);
        };
        let pixel = [
            (world[0] - self.origin[0]) / self.resolution,
            (self.origin[1] - world[1]) / self.resolution,
        ];
        if pixel
            .iter()
            .any(|v| !v.is_finite() || v.abs() >= 4_503_599_627_370_496.)
        {
            return Err(TerrainReadError::InvalidTransform(
                "terrain display address is not exactly representable".into(),
            ));
        }
        Ok(Some(pixel))
    }

    /// Invert the actual two-dimensional forward mapping near PROJ's inverse
    /// seed. At most three Newton corrections, each and cumulatively <=1m per
    /// ordinate in the projected-metre processing CRS. The final map-coordinate
    /// check decides admission; a singular/folded or nonconverging neighborhood
    /// is not turned into coverage. No operation/resource is selected here.
    fn refine_inverse(&self, target: [f64; 2], seed: [f64; 2]) -> Result<Option<[f64; 2]>> {
        let forward = |world| {
            self.control.check_cancelled()?;
            match self.projection.processing_to_source(world) {
                Ok(point) => Ok(Some(point)),
                Err(TerrainReadError::InvalidTransform(_)) => Ok(None),
                Err(error) => Err(error),
            }
        };
        let mut world = seed;
        for iteration in 0..=3 {
            let Some(restored) = forward(world)? else {
                return Ok(None);
            };
            if target
                .into_iter()
                .zip(restored)
                .all(|(a, b)| (a - b).abs() <= 1e-9 + 1e-12 * a.abs().max(b.abs()))
            {
                return Ok(Some(world));
            }
            if iteration == 3 {
                break;
            }
            // A small representable physical step, independent of processing
            // resolution. The relative component avoids cancellation at large
            // projected origins. Work and native calls are fixed per probe.
            let h = world.map(|v| (v.abs() * f64::EPSILON.sqrt()).clamp(0.01, 1.));
            if world.into_iter().zip(h).any(|(v, step)| v + step == v) {
                return Ok(None);
            }
            let Some(east) = forward([world[0] + h[0], world[1]])? else {
                return Ok(None);
            };
            let Some(north) = forward([world[0], world[1] + h[1]])? else {
                return Ok(None);
            };
            let jacobian = [
                (east[0] - restored[0]) / h[0],
                (north[0] - restored[0]) / h[1],
                (east[1] - restored[1]) / h[0],
                (north[1] - restored[1]) / h[1],
            ];
            let scale = jacobian.iter().fold(0.0_f64, |a, b| a.max(b.abs()));
            if !scale.is_finite() || scale == 0. || jacobian.iter().any(|v| !v.is_finite()) {
                return Ok(None);
            }
            let [a, b, c, d] = jacobian.map(|v| v / scale);
            let determinant = a * d - b * c;
            // Reject an ill-conditioned local inverse, including a projection
            // fold/rim. Normalize first so degree and metre maps share the gate.
            if !determinant.is_finite() || determinant.abs() <= 1e-12 {
                return Ok(None);
            }
            let residual = [
                (target[0] - restored[0]) / scale,
                (target[1] - restored[1]) / scale,
            ];
            let delta = [
                (d * residual[0] - b * residual[1]) / determinant,
                (a * residual[1] - c * residual[0]) / determinant,
            ];
            let next = [world[0] + delta[0], world[1] + delta[1]];
            if delta.iter().any(|v| !v.is_finite() || v.abs() > 1.)
                || next
                    .into_iter()
                    .zip(seed)
                    .any(|(a, b)| !a.is_finite() || (a - b).abs() > 1.)
                || next == world
            {
                return Ok(None);
            }
            world = next;
        }
        Ok(None)
    }

    /// Useful for placement/round-trip tests and conservative visible bounds.
    pub fn pixel_to_map(&self, pixel: [f64; 2]) -> Result<Option<[f64; 2]>> {
        self.control.check_cancelled()?;
        if pixel
            .iter()
            .any(|v| !v.is_finite() || v.abs() >= 4_503_599_627_370_496.)
        {
            return Err(TerrainReadError::InvalidTransform(
                "terrain display address is not exactly representable".into(),
            ));
        }
        let world = [
            self.origin[0] + pixel[0] * self.resolution,
            self.origin[1] - pixel[1] * self.resolution,
        ];
        if !world.iter().all(|v| v.is_finite()) {
            return Err(invalid("terrain display coordinate overflow"));
        }
        match self.projection.processing_to_source(world) {
            Ok(point) => Ok(Some(point)),
            Err(TerrainReadError::InvalidTransform(_)) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn check_descriptor(operation: &ResolvedHorizontalOperation, available: u64) -> Result<()> {
    let mut bytes = size_of::<ResolvedHorizontalOperation>();
    let mut add = |value: usize| -> Result<()> {
        bytes = bytes
            .checked_add(value)
            .ok_or_else(|| invalid("display descriptor size overflow"))?;
        Ok(())
    };
    add(operation.pipeline.capacity())?;
    add(operation.proj_version.capacity())?;
    add(operation.proj_db_sha256.capacity())?;
    add(operation
        .grids
        .capacity()
        .checked_mul(size_of::<carto_core::terrain::TerrainProjectionResource>())
        .ok_or_else(|| invalid("display grid descriptor size overflow"))?)?;
    for crs in [&operation.source_crs, &operation.processing_crs] {
        if let Crs::Proj { definition } = crs {
            if definition.len() > 65_536 {
                return Err(invalid("terrain display CRS definition exceeds 64 KiB"));
            }
            add(definition.capacity())?;
        }
    }
    for grid in &operation.grids {
        add(grid.name.capacity())?;
        add(grid.sha256.capacity())?;
        if let Some(file) = &grid.managed_file {
            add(file.path.capacity())?;
            add(file.sha256.capacity())?;
        }
    }
    if bytes as u64 > available {
        return Err(TerrainReadError::BudgetExceeded {
            requested: bytes as u64,
            available,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn grid() -> ProcessingGrid {
        ProcessingGrid {
            crs: Crs::Epsg { code: 32632 },
            origin: [500000., 5100000.],
            resolution_m: 10.,
            width: 64,
            height: 48,
        }
    }
    #[test]
    fn identity_and_two_map_crs_roundtrip_keep_absolute_cell_centres() {
        let control = TerrainReadControl::new(128 << 20).unwrap();
        let grid = grid();
        for crs in [grid.crs.clone(), Crs::WGS84, Crs::Epsg { code: 8857 }] {
            let transform = TerrainDisplayTransform::prepare(&grid, &crs, &control).unwrap();
            assert_eq!(transform.operation().processing_crs, grid.crs);
            assert_eq!(transform.operation().proj_db_sha256.len(), 64);
            let reopened =
                TerrainDisplayTransform::open(&grid, transform.operation(), &control).unwrap();
            assert_eq!(reopened.operation(), transform.operation());
            for pixel in [[0., 0.], [0.5, 0.5], [31.5, 17.5], [64., 48.]] {
                let world = transform.pixel_to_map(pixel).unwrap().unwrap();
                let restored = transform.map_to_pixel(world).unwrap().unwrap();
                assert_eq!(reopened.map_to_pixel(world).unwrap().unwrap(), restored);
                assert!(
                    (restored[0] - pixel[0]).abs() < 1e-6,
                    "{crs:?}: {restored:?}"
                );
                assert!(
                    (restored[1] - pixel[1]).abs() < 1e-6,
                    "{crs:?}: {restored:?}"
                );
            }
        }
        assert_eq!(control.used_bytes(), 0);
    }
    #[test]
    fn swiss_datum_display_keeps_valid_centres_inside_the_projection_domain() {
        let control = TerrainReadControl::new(128 << 20).unwrap();
        let grid = ProcessingGrid {
            crs: Crs::Epsg { code: 2056 },
            origin: [2_600_000., 1_200_000.],
            resolution_m: 10.,
            width: 64,
            height: 64,
        };
        let mut rejected = Vec::new();
        for code in [3857, 8857, 4326] {
            let transform =
                TerrainDisplayTransform::prepare(&grid, &Crs::Epsg { code }, &control).unwrap();
            let point = transform.pixel_to_map([32.5, 32.5]).unwrap().unwrap();
            let world = transform.projection.source_to_processing(point).unwrap();
            let restored = transform.projection.processing_to_source(world).unwrap();
            let residual = [restored[0] - point[0], restored[1] - point[1]];
            eprintln!(
                "EPSG:{code} Swiss center map={point:?} raw roundtrip={residual:?}; pipeline={}",
                transform.operation.pipeline
            );
            match transform.map_to_pixel(point).unwrap() {
                Some(pixel) => {
                    let after = transform.pixel_to_map(pixel).unwrap().unwrap();
                    eprintln!(
                        "EPSG:{code} refined pixel={pixel:?}, roundtrip={:?}",
                        [after[0] - point[0], after[1] - point[1]]
                    );
                    assert!((pixel[0] - 32.5).abs() < 1e-6);
                    assert!((pixel[1] - 32.5).abs() < 1e-6);
                }
                None => rejected.push((code, residual)),
            }
        }
        assert!(
            rejected.is_empty(),
            "ordinary interior Swiss datum transforms were rejected: {rejected:?}"
        );
    }

    #[test]
    fn cancellation_and_nonfinite_addresses_do_not_become_transparent_success() {
        let control = TerrainReadControl::new(128 << 20).unwrap();
        let transform = TerrainDisplayTransform::prepare(&grid(), &Crs::WGS84, &control).unwrap();
        assert!(transform.map_to_pixel([f64::NAN, 0.]).is_err());
        control.cancel();
        assert!(matches!(
            transform.map_to_pixel([9., 46.]),
            Err(TerrainReadError::Cancelled)
        ));
        drop(transform);
        assert_eq!(control.used_bytes(), 0);
    }

    #[test]
    fn refinement_stays_near_its_seed_and_refuses_clamped_equal_earth_rims() {
        let control = TerrainReadControl::new(128 << 20).unwrap();
        let transform =
            TerrainDisplayTransform::prepare(&grid(), &Crs::Epsg { code: 8857 }, &control).unwrap();
        let pixel = [32.5, 24.5];
        let map = transform.pixel_to_map(pixel).unwrap().unwrap();
        let seed = transform.projection.source_to_processing(map).unwrap();
        assert!(transform.refine_inverse(map, seed).unwrap().is_some());
        // This is a local correction, never a search for another coordinate
        // branch. A distant finite seed is not admitted even at a valid target.
        assert!(
            transform
                .refine_inverse(map, [seed[0] + 100., seed[1]])
                .unwrap()
                .is_none()
        );
        for outside in [
            [20_000_000., 0.],
            [0., 10_000_000.],
            [20_000_000., 10_000_000.],
        ] {
            assert!(
                transform.map_to_pixel(outside).unwrap().is_none(),
                "{outside:?}"
            );
        }
        control.cancel();
        assert!(matches!(
            transform.refine_inverse(map, seed),
            Err(TerrainReadError::Cancelled)
        ));
    }
}
