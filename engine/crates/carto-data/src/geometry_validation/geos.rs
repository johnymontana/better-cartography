//! The job owns a re-entrant GEOS context. No process-global interrupt or
//! precision setting can affect rendering or a second validation job.
use super::{GeometryFacts, Result, problem};
use carto_terrain::TerrainReadControl;
use geos_sys as g;
use std::{
    ffi::{CStr, c_void},
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};

pub(super) struct CoverageEdges {
    pub mismatch: Option<[f64; 4]>,
    pub gap: Option<[f64; 4]>,
}
pub(super) struct Context<'a> {
    handle: g::GEOSContextHandle_t,
    control: &'a TerrainReadControl,
}
struct Geometry<'a> {
    ctx: &'a Context<'a>,
    raw: *mut g::GEOSGeometry,
}
impl Drop for Geometry<'_> {
    fn drop(&mut self) {
        unsafe { g::GEOSGeom_destroy_r(self.ctx.handle, self.raw) }
    }
}
impl Drop for Context<'_> {
    fn drop(&mut self) {
        unsafe { g::GEOS_finish_r(self.handle) }
    }
}
unsafe extern "C" fn interrupted(token: *mut c_void) -> i32 {
    // SAFETY: the context borrows the TerrainReadControl, which owns this
    // immutable Arc allocation until synchronous GEOS calls have finished.
    i32::from(unsafe { &*token.cast::<AtomicBool>() }.load(Ordering::Acquire))
}
impl<'a> Context<'a> {
    pub(super) fn new(control: &'a TerrainReadControl) -> Result<Self> {
        control.check_cancelled().map_err(problem)?;
        let handle = unsafe { g::GEOS_init_r() };
        if handle.is_null() {
            return Err(problem("GEOS could not initialize"));
        }
        let flag: *const AtomicBool = control.cancellation_token().as_ref();
        unsafe {
            g::GEOSContext_setInterruptCallback_r(handle, Some(interrupted), flag.cast_mut().cast())
        };
        Ok(Self { handle, control })
    }
    fn failure(&self, message: &str) -> crate::DataError {
        self.control
            .check_cancelled()
            .err()
            .map(problem)
            .unwrap_or_else(|| problem(message))
    }
    fn owned(&self, raw: *mut g::GEOSGeometry) -> Result<Geometry<'_>> {
        if raw.is_null() {
            Err(self.failure("GEOS could not construct this geometry"))
        } else {
            Ok(Geometry { ctx: self, raw })
        }
    }
    fn read(&self, bytes: &[u8]) -> Result<Geometry<'_>> {
        self.owned(unsafe { g::GEOSGeomFromWKB_buf_r(self.handle, bytes.as_ptr(), bytes.len()) })
    }
    fn bytes(&self, raw: *const g::GEOSGeometry) -> Result<Vec<u8>> {
        let mut size = 0;
        let buf = unsafe { g::GEOSGeomToWKB_buf_r(self.handle, raw, &mut size) };
        if buf.is_null() {
            return Err(self.failure("GEOS could not encode the result"));
        }
        // Copy only an admitted repair. In either case GEOS releases its buffer.
        let value = if size <= super::MAX_FEATURE_BYTES {
            Ok(unsafe { std::slice::from_raw_parts(buf, size) }.to_vec())
        } else {
            Err(problem("Repair exceeds the per-feature size limit"))
        };
        unsafe { g::GEOSFree_r(self.handle, buf.cast()) };
        value
    }
    fn extent(&self, raw: *const g::GEOSGeometry) -> Result<[f64; 4]> {
        let (mut x0, mut y0, mut x1, mut y1) = (0., 0., 0., 0.);
        let ok = unsafe {
            g::GEOSGeom_getExtent_r(self.handle, raw, &mut x0, &mut y0, &mut x1, &mut y1)
        };
        let bounds = [x0, y0, x1, y1];
        if ok == 1 && bounds.iter().all(|x| x.is_finite()) {
            Ok(bounds)
        } else {
            Err(self.failure("Nonfinite diagnostic location"))
        }
    }
    fn facts(&self, raw: *const g::GEOSGeometry) -> Result<GeometryFacts> {
        let h = self.handle;
        let family = unsafe { g::GEOSGeomTypeId_r(h, raw) };
        let empty = unsafe { g::GEOSisEmpty_r(h, raw) };
        let (mut area, mut length) = (0., 0.);
        let n = unsafe { g::GEOSGetNumGeometries_r(h, raw) };
        if !(0..=7).contains(&family)
            || !(0..=1).contains(&empty)
            || n < 0
            || unsafe { g::GEOSArea_r(h, raw, &mut area) } != 1
            || unsafe { g::GEOSLength_r(h, raw, &mut length) } != 1
            || !area.is_finite()
            || !length.is_finite()
        {
            return Err(self.failure("Cannot measure this geometry in its source plane"));
        }
        let family = [
            "Point",
            "LineString",
            "LinearRing",
            "Polygon",
            "MultiPoint",
            "MultiLineString",
            "MultiPolygon",
            "GeometryCollection",
        ][family as usize]
            .to_owned();
        Ok(GeometryFacts {
            family,
            components: n as u32,
            empty: empty == 1,
            planar_area: area,
            planar_length: length,
            extent: if empty == 1 {
                None
            } else {
                Some(self.extent(raw)?)
            },
        })
    }
    fn validity(&self, raw: *const g::GEOSGeometry) -> Result<Option<(String, Option<[f64; 4]>)>> {
        let mut reason = ptr::null_mut();
        let mut point = ptr::null_mut();
        let valid = unsafe { g::GEOSisValidDetail_r(self.handle, raw, 0, &mut reason, &mut point) };
        let detail = if reason.is_null() {
            None
        } else {
            let text = unsafe { CStr::from_ptr(reason) }
                .to_string_lossy()
                .into_owned();
            unsafe { g::GEOSFree_r(self.handle, reason.cast()) };
            Some(text)
        };
        let location = (!point.is_null()).then(|| Geometry {
            ctx: self,
            raw: point,
        });
        match valid {
            1 => Ok(None),
            0 => {
                let reason = detail.unwrap_or_else(|| "Invalid geometry".into());
                let extent = if reason == "Invalid Coordinate" {
                    None
                } else {
                    location.as_ref().map(|p| self.extent(p.raw)).transpose()?
                };
                Ok(Some((reason, extent)))
            }
            _ => Err(self.failure("GEOS could not inspect validity")),
        }
    }
    pub(super) fn feature(&self, wkb: &[u8], repair: bool) -> Result<super::FeatureCheck> {
        let geom = self.read(wkb)?;
        let invalid = self.validity(geom.raw)?;
        // Invalid ordinates may make every position and planar measurement undefined.
        // Preserve the feature-level diagnosis and avoid inventing a location.
        let before = if invalid
            .as_ref()
            .is_some_and(|(why, _)| why == "Invalid Coordinate")
        {
            if repair {
                return Err(problem(
                    "Invalid Coordinate: correct the nonfinite source position before linework repair",
                ));
            }
            None
        } else {
            Some(self.facts(geom.raw)?)
        };
        let mut check = super::FeatureCheck {
            before,
            invalid,
            repair: None,
        };
        if repair && check.invalid.is_some() {
            // The linework method retains collapsed edges/points as lower-dimensional
            // members. GEOS may reconstruct ordinates, so refuse Z/M rewrites.
            if unsafe { g::GEOSHasZ_r(self.handle, geom.raw) } != 0
                || unsafe { g::GEOSHasM_r(self.handle, geom.raw) } != 0
            {
                return Err(problem(
                    "Make Valid linework supports two-dimensional repair. Source Z/M ordinates are retained.",
                ));
            }
            // A small self-crossing ring can generate quadratic numbers of nodes,
            // split edges and faces. WKB bytes alone do not bound MakeValid's work.
            let coordinates =
                u64::try_from(unsafe { g::GEOSGetNumCoordinates_r(self.handle, geom.raw) })
                    .map_err(|_| self.failure("Cannot bound the repair segment count"))?;
            let segments = coordinates.saturating_sub(1);
            let pairs = segments.saturating_mul(segments.saturating_sub(1)) / 2;
            // Reserve space for intermediate noding and polygonization per possible
            // segment pair, before entering GEOS. This intentionally overestimates
            // large invalid rings; already-valid geometries never take this path.
            let _noding = self.control.reserve_bytes(pairs.saturating_mul(16 << 10).saturating_add(32 << 10))
                .map_err(|e| problem(format!("Linework repair exceeds the current noding budget ({segments} possible segments). Simplify or split this feature before repair: {e}")))?;
            // GEOSMakeValid's original, explicitly selected linework algorithm.
            let params = unsafe { g::GEOSMakeValidParams_create_r(self.handle) };
            if params.is_null() {
                return Err(self.failure("GEOS could not allocate repair parameters"));
            }
            let raw = unsafe {
                let set = g::GEOSMakeValidParams_setMethod_r(
                    self.handle,
                    params,
                    g::GEOSMakeValidMethods_GEOS_MAKE_VALID_LINEWORK,
                );
                let result = if set == 1 {
                    g::GEOSMakeValidWithParams_r(self.handle, geom.raw, params)
                } else {
                    ptr::null_mut()
                };
                g::GEOSMakeValidParams_destroy_r(self.handle, params);
                result
            };
            let result = self.owned(raw)?;
            if self.validity(result.raw)?.is_some() {
                return Err(problem(
                    "The repaired geometry still fails individual validity",
                ));
            }
            check.repair = Some((self.facts(result.raw)?, self.bytes(result.raw)?));
        }
        Ok(check)
    }
    /// The valid individual Polygon/MultiPolygon inputs arrive in stable key order.
    /// GEOS returns an empty or offending multiline in the same order.
    fn invalid_edges(
        &self,
        polygons: &Geometry<'_>,
        count: usize,
        gap: f64,
    ) -> Result<Option<Geometry<'_>>> {
        let mut raw = ptr::null_mut();
        let valid = unsafe { g::GEOSCoverageIsValid_r(self.handle, polygons.raw, gap, &mut raw) };
        let edges = (!raw.is_null()).then(|| Geometry { ctx: self, raw });
        match (valid, edges) {
            (1, _) => Ok(None),
            (0, Some(g))
                if unsafe { g::GEOSGetNumGeometries_r(self.handle, g.raw) } == count as i32 =>
            {
                Ok(Some(g))
            }
            _ => Err(self.failure("GEOS could not provide all polygon coverage diagnostics")),
        }
    }
    fn nonempty(&self, raw: *const g::GEOSGeometry) -> Result<bool> {
        if raw.is_null() {
            return Err(self.failure("Missing coverage edge"));
        }
        match unsafe { g::GEOSisEmpty_r(self.handle, raw) } {
            0 => Ok(true),
            1 => Ok(false),
            _ => Err(self.failure("Unavailable coverage edge")),
        }
    }
    pub(super) fn coverage(
        &self,
        collection: &[u8],
        n: usize,
        width: f64,
    ) -> Result<Vec<CoverageEdges>> {
        let polygons = self.read(collection)?;
        let exact = self.invalid_edges(&polygons, n, 0.)?;
        let expanded = if width > 0. {
            self.invalid_edges(&polygons, n, width)?
        } else {
            None
        };
        (0..n)
            .map(|i| {
                self.control.check_cancelled().map_err(problem)?;
                // Both owning collections outlive every borrowed edge in this iteration.
                let member =
                    |collection: Option<&Geometry<'_>>| -> Result<Option<*const g::GEOSGeometry>> {
                        let Some(collection) = collection else {
                            return Ok(None);
                        };
                        let edge =
                            unsafe { g::GEOSGetGeometryN_r(self.handle, collection.raw, i as i32) };
                        Ok(self.nonempty(edge)?.then_some(edge))
                    };
                let baseline = member(exact.as_ref())?;
                let mismatch = baseline.map(|edge| self.extent(edge)).transpose()?;
                let gap = match (member(expanded.as_ref())?, baseline) {
                    (Some(all), Some(exact)) => {
                        let only_gap =
                            self.owned(unsafe { g::GEOSDifference_r(self.handle, all, exact) })?;
                        self.nonempty(only_gap.raw)?
                            .then(|| self.extent(only_gap.raw))
                            .transpose()?
                    }
                    (Some(all), None) => Some(self.extent(all)?),
                    (None, _) => None,
                };
                Ok(CoverageEdges { mismatch, gap })
            })
            .collect()
    }
}
