//! Bounded sampling of a privately verified numeric GeoTIFF at unsimplified
//! feature coordinates. The worker's cache is scoped to one raster hash, band,
//! alpha policy and native resolution; it never opens an overview.
use crate::{DataError, raster, raster_prepare, terrain};
use carto_core::{
    Bbox, Crs,
    raster_preparation::{RasterAlphaPolicy, RasterInterpolation, RasterMissing, RasterValueMode},
    raster_samples::{PointSampleEvidence, PointSampling, PointValue, SampleMissing},
    terrain::VerticalReference,
};
use carto_terrain::{TerrainMemoryReservation, TerrainReadControl};
use gdal::Dataset;
use std::{
    fs,
    path::{Path, PathBuf},
};

type Result<T> = std::result::Result<T, DataError>;
fn error(e: impl ToString) -> DataError {
    DataError::Other(e.to_string())
}
const TILE: usize = 128;

/// The interval within which projected corner coordinates are integral/half-
/// integral despite double-precision roundoff. Ties on an interior edge use
/// its eastern/southern cell. For bilinear, zero-weight donors are never read.
const EDGE_TOLERANCE: f64 = 1e-9;

struct Window {
    x: usize,
    y: usize,
    width: usize,
    data: Vec<f64>,
    valid: Option<Vec<u8>>,
    alpha: Option<Vec<f64>>,
}

pub struct PointRaster {
    // Drop the dataset before the private snapshot directory.
    ds: Dataset,
    projection: terrain::projection::Projection,
    pub evidence: PointSampleEvidence,
    control: TerrainReadControl,
    source: terrain::FileStamp,
    _memory: TerrainMemoryReservation,
    _directory: tempfile::TempDir,
    pub snapshot: PathBuf,
    window: Option<Window>,
    alpha_band: Option<u32>,
}

impl PointRaster {
    pub fn open(
        input: &Path,
        staging: &Path,
        points_crs: &Crs,
        sampling: PointSampling,
        vertical_reference: VerticalReference,
        control: &TerrainReadControl,
    ) -> Result<Self> {
        if sampling.band == 0 {
            return Err(error("Choose a one-based numeric raster band"));
        }
        raster_prepare::self_contained(input)?;
        let source = terrain::FileStamp::read(input).map_err(error)?;
        let needed = fs::metadata(input)
            .map_err(error)?
            .len()
            .checked_mul(2)
            .ok_or_else(|| error("The private raster snapshot exceeds the staging limit"))?;
        if needed > raster_prepare::available_bytes(staging)? {
            return Err(error(format!(
                "Point sampling needs {needed} bytes of snapshot staging"
            )));
        }
        let dir = tempfile::tempdir_in(staging).map_err(error)?;
        let snapshot = dir.path().join("sample-input.tif");
        let (source_sha256, source_bytes) = raster_prepare::fingerprint(
            input,
            Some(&mut fs::File::create_new(&snapshot).map_err(error)?),
            control,
        )?;
        source.check().map_err(error)?;
        let ds = raster::open_geotiff_only(&snapshot)?;
        let h = raster_prepare::source_header(
            &ds,
            &[sampling.band],
            sampling.alpha,
            raster_prepare::ValidityReader::Sample,
        )?;
        let block_bytes = terrain::tiff_scratch_bound(&snapshot, control).map_err(error)?;
        let allocation = block_bytes
            .checked_add((TILE * TILE * 32) as u64)
            .ok_or_else(|| error("Source block working set exceeds the sampling budget"))?;
        let memory = control.reserve_bytes(allocation).map_err(error)?;
        let [w, height] = h.size.map(f64::from);
        let [x0, dx, rx, y0, ry, dy] = h.affine;
        let corners = [(0., 0.), (w, 0.), (0., height), (w, height)]
            .map(|(x, y)| [x0 + x * dx + y * rx, y0 + x * ry + y * dy]);
        let bounds = Bbox::new(
            corners.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min),
            corners.iter().map(|p| p[1]).fold(f64::INFINITY, f64::min),
            corners
                .iter()
                .map(|p| p[0])
                .fold(f64::NEG_INFINITY, f64::max),
            corners
                .iter()
                .map(|p| p[1])
                .fold(f64::NEG_INFINITY, f64::max),
        );
        let aoi = terrain::projection::locate_bounds(&h.crs, bounds).map_err(error)?;
        let (operation, _, domain) = terrain::projection::resolve_in_area(
            points_crs,
            &h.crs,
            control,
            aoi,
            terrain::projection::Selection::WholeExtent,
        )
        .map_err(error)?;
        if domain.is_some_and(|d| !crate::measurement::contains(d, aoi)) {
            return Err(error(
                "The pinned horizontal operation does not cover this raster footprint",
            ));
        }
        let projection =
            terrain::projection::Projection::open(&operation, h.affine, control).map_err(error)?;
        let alpha_band = if sampling.alpha == RasterAlphaPolicy::Coverage {
            h.alpha_band
        } else {
            None
        };
        let evidence = PointSampleEvidence {
            source_sha256,
            source_bytes,
            raster_size: h.size,
            affine: h.affine,
            points_crs: points_crs.clone(),
            raster_crs: h.crs,
            operation,
            band: h
                .bands
                .into_iter()
                .next()
                .ok_or_else(|| error("Missing selected band"))?,
            sampling,
            vertical_reference,
        };
        Ok(Self {
            ds,
            projection,
            _memory: memory,
            _directory: dir,
            control: control.clone(),
            source,
            snapshot,
            evidence,
            window: None,
            alpha_band,
        })
    }

    pub fn check_source(&self) -> Result<()> {
        self.source.check().map_err(error)
    }

    fn donor(&mut self, x: i64, y: i64) -> Result<PointValue> {
        let [w, h] = self.evidence.raster_size.map(|v| v as usize);
        if x < 0 || y < 0 || x as usize >= w || y as usize >= h {
            return Ok(SampleMissing::OutsideCoverage.into());
        }
        let (x, y) = (x as usize, y as usize);
        let (bx, by) = (x / TILE * TILE, y / TILE * TILE);
        if self.window.as_ref().is_none_or(|b| b.x != bx || b.y != by) {
            // The working reservation covers one tile of samples, dataset mask
            // and optional alpha. Release the previous tile before reading.
            self.window = None;
            let band = self.ds.rasterband(self.evidence.sampling.band as usize)?;
            let size = (TILE.min(w - bx), TILE.min(h - by));
            let origin = (bx as isize, by as isize);
            let data = band
                .read_as::<f64>(origin, size, size, None)?
                .into_shape_and_vec()
                .1;
            let flags = band.mask_flags()?;
            // Keep presentation alpha independent. Only validity masks are required
            // here; the optional alpha-as-coverage policy checks its own source band.
            let valid = if !flags.is_all_valid() && !flags.is_nodata() && !flags.is_alpha() {
                Some(
                    band.open_mask_band()?
                        .read_as::<u8>(origin, size, size, None)?
                        .into_shape_and_vec()
                        .1,
                )
            } else {
                None
            };
            let alpha = self
                .alpha_band
                .map(|n| {
                    self.ds
                        .rasterband(n as usize)?
                        .read_as::<f64>(origin, size, size, None)
                        .map(|b| b.into_shape_and_vec().1)
                })
                .transpose()?;
            self.window = Some(Window {
                x: bx,
                y: by,
                width: size.0,
                data,
                valid,
                alpha,
            });
        }
        let block = self.window.as_ref().expect("loaded matching sample window");
        let i = (y - by) * block.width + x - bx;
        let raw = block.data[i];
        let nodata = match self.evidence.band.nodata {
            Some(RasterMissing::Nan) => raw.is_nan(),
            Some(RasterMissing::Value { value }) => raw == value,
            None => false,
        };
        if nodata
            || block.valid.as_ref().is_some_and(|v| v[i] == 0)
            || block
                .alpha
                .as_ref()
                .is_some_and(|a| !a[i].is_finite() || a[i] <= 0.)
        {
            return Ok(SampleMissing::Nodata.into());
        }
        if raw.is_finite() {
            Ok(PointValue::Valid { value: raw })
        } else {
            Ok(SampleMissing::NonfiniteSample.into())
        }
    }

    pub fn sample(&mut self, xy: Option<[f64; 2]>) -> Result<PointValue> {
        self.control.check_cancelled().map_err(error)?;
        let Some(xy) = xy else {
            return Ok(SampleMissing::MissingPoint.into());
        };
        let Ok(p) = self.projection.map(xy) else {
            return Ok(SampleMissing::TransformFailure.into());
        };
        let p = p.map(|x| {
            let half = (x * 2.).round() / 2.;
            if (x - half).abs() <= EDGE_TOLERANCE {
                half
            } else {
                x
            }
        });
        let [w, h] = self.evidence.raster_size.map(f64::from);
        if !(0. ..w).contains(&p[0]) || !(0. ..h).contains(&p[1]) {
            return Ok(SampleMissing::OutsideCoverage.into());
        }
        let value = match self.evidence.sampling.method {
            RasterInterpolation::Nearest => self.donor(p[0].floor() as i64, p[1].floor() as i64)?,
            RasterInterpolation::Bilinear => {
                let shifted = p.map(|p| p - 0.5);
                let first = shifted.map(|p| p.floor() as i64);
                let f = [shifted[0] - first[0] as f64, shifted[1] - first[1] as f64];
                let mut rows = [0.; 2];
                for (j, row) in rows.iter_mut().enumerate() {
                    if j == 1 && f[1] == 0. {
                        break;
                    }
                    let left = self.donor(first[0], first[1] + j as i64)?;
                    let PointValue::Valid { value: left } = left else {
                        return Ok(left);
                    };
                    *row = if f[0] == 0. {
                        left
                    } else {
                        let right = self.donor(first[0] + 1, first[1] + j as i64)?;
                        let PointValue::Valid { value: right } = right else {
                            return Ok(right);
                        };
                        lerp(left, right, f[0])
                    };
                }
                PointValue::Valid {
                    value: if f[1] == 0. {
                        rows[0]
                    } else {
                        lerp(rows[0], rows[1], f[1])
                    },
                }
            }
        };
        let PointValue::Valid { value: raw } = value else {
            return Ok(value);
        };
        let value = match self.evidence.sampling.values {
            RasterValueMode::PreserveRaw => raw,
            RasterValueMode::ApplyScaleOffset => {
                raw.mul_add(self.evidence.band.scale, self.evidence.band.offset)
            }
        };
        self.control.check_cancelled().map_err(error)?;
        if value.is_finite() {
            Ok(PointValue::Valid { value })
        } else {
            Ok(SampleMissing::NonfiniteSample.into())
        }
    }
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    // Opposite-sign finite extremes can overflow b-a. For like signs the
    // difference form also preserves a constant surface exactly.
    if a.is_sign_negative() == b.is_sign_negative() {
        t.mul_add(b - a, a)
    } else {
        (1. - t) * a + t * b
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gdal::{
        DriverManager,
        raster::{Buffer, ColorInterpretation},
        spatial_ref::SpatialRef,
    };

    fn sampler(
        path: &Path,
        crs: &Crs,
        method: RasterInterpolation,
        scaled: bool,
        coverage: bool,
    ) -> PointRaster {
        let spec = PointSampling {
            band: 1,
            method,
            values: if scaled {
                RasterValueMode::ApplyScaleOffset
            } else {
                RasterValueMode::PreserveRaw
            },
            alpha: if coverage {
                RasterAlphaPolicy::Coverage
            } else {
                RasterAlphaPolicy::Separate
            },
        };
        PointRaster::open(
            path,
            path.parent().unwrap(),
            crs,
            spec,
            VerticalReference::Unknown,
            &TerrainReadControl::new(32 << 20).unwrap(),
        )
        .unwrap()
    }

    fn terrain(path: &Path) {
        let mut ds = DriverManager::get_driver_by_name("GTiff")
            .unwrap()
            .create_with_band_type::<i16, _>(path, 3, 3, 2)
            .unwrap();
        ds.set_spatial_ref(&SpatialRef::from_epsg(3857).unwrap())
            .unwrap();
        ds.set_geo_transform(&[0., 1., 0., 3., 0., -1.]).unwrap();
        let mut band = ds.rasterband(1).unwrap();
        band.write(
            (0, 0),
            (3, 3),
            &mut Buffer::new((3, 3), vec![-4i16, 0, 4, 8, -9999, 16, 20, 24, 28]),
        )
        .unwrap();
        band.set_no_data_value(Some(-9999.)).unwrap();
        band.set_scale(2.).unwrap();
        band.set_offset(-10.).unwrap();
        let mut alpha = ds.rasterband(2).unwrap();
        alpha
            .set_color_interpretation(ColorInterpretation::AlphaBand)
            .unwrap();
        alpha
            .write(
                (0, 0),
                (3, 3),
                &mut Buffer::new((3, 3), vec![255i16, 0, 255, 255, 255, 255, 255, 255, 255]),
            )
            .unwrap();
        ds.close().unwrap();
    }

    #[test]
    fn point_sampling_values_zero_edges_missing_and_interpolation() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("terrain.tif");
        terrain(&p);
        let mut r = sampler(
            &p,
            &Crs::WEB_MERCATOR,
            RasterInterpolation::Nearest,
            false,
            false,
        );
        for (xy, expected) in [
            (Some([0.5, 2.5]), PointValue::Valid { value: -4. }),
            (Some([1., 2.5]), PointValue::Valid { value: 0. }),
            (Some([3., 2.5]), SampleMissing::OutsideCoverage.into()),
            (Some([1., 0.]), SampleMissing::OutsideCoverage.into()),
            (Some([1.5, 1.5]), SampleMissing::Nodata.into()),
            (None, SampleMissing::MissingPoint.into()),
            (Some([f64::NAN, 1.]), SampleMissing::TransformFailure.into()),
        ] {
            assert_eq!(r.sample(xy).unwrap(), expected, "{xy:?}");
        }
        assert_eq!(r.evidence.vertical_reference, VerticalReference::Unknown);
        let mut weighted = sampler(
            &p,
            &Crs::WEB_MERCATOR,
            RasterInterpolation::Bilinear,
            true,
            false,
        );
        for (xy, expected) in [
            ([1., 2.5], PointValue::Valid { value: -14. }), // (-4 + 0)/2 scaled by 2, offset -10
            ([1.5, 2.5], PointValue::Valid { value: -10. }), // zero-weight nodata below
            ([1.5, 2.], SampleMissing::Nodata.into()),
            ([0.2, 2.5], SampleMissing::OutsideCoverage.into()),
        ] {
            assert_eq!(weighted.sample(Some(xy)).unwrap(), expected, "{xy:?}");
        }
        let mut covered = sampler(
            &p,
            &Crs::WEB_MERCATOR,
            RasterInterpolation::Nearest,
            false,
            true,
        );
        assert_eq!(
            covered.sample(Some([1.5, 2.5])).unwrap(),
            SampleMissing::Nodata.into()
        );
        let c = covered.control.clone();
        c.cancel();
        assert!(covered.sample(Some([0.5, 2.5])).is_err());
    }

    #[test]
    fn point_sampling_respects_both_the_explicit_gdal_mask_and_the_nodata_value() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("supported.tif");
        let mut ds = DriverManager::get_driver_by_name("GTiff")
            .unwrap()
            .create_with_band_type::<f64, _>(&path, 3, 1, 1)
            .unwrap();
        ds.set_spatial_ref(&gdal::spatial_ref::SpatialRef::from_epsg(3857).unwrap())
            .unwrap();
        ds.set_geo_transform(&[0., 1., 0., 1., 0., -1.]).unwrap();
        let mut b = ds.rasterband(1).unwrap();
        b.set_no_data_value(Some(f64::NAN)).unwrap();
        b.write(
            (0, 0),
            (3, 1),
            &mut Buffer::new((3, 1), vec![0., 100., f64::NAN]),
        )
        .unwrap();
        b.create_mask_band(true).unwrap();
        b.open_mask_band()
            .unwrap()
            .write(
                (0, 0),
                (3, 1),
                &mut Buffer::new((3, 1), vec![255u8, 0, 255]),
            )
            .unwrap();
        ds.close().unwrap();
        let mut raster = sampler(
            &path,
            &Crs::WEB_MERCATOR,
            RasterInterpolation::Nearest,
            false,
            false,
        );
        assert_eq!(
            raster.sample(Some([0.5, 0.5])).unwrap(),
            PointValue::Valid { value: 0. }
        );
        for x in [1.5, 2.5] {
            assert_eq!(
                raster.sample(Some([x, 0.5])).unwrap(),
                SampleMissing::Nodata.into()
            );
        }
    }
    #[test]
    fn point_sampling_replaces_masked_alpha_windows_across_block_edges() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mask-and-alpha.tif");
        let size = (2 * TILE, TILE);
        let mut ds = DriverManager::get_driver_by_name("GTiff")
            .unwrap()
            .create_with_band_type::<u8, _>(&path, size.0, size.1, 2)
            .unwrap();
        ds.set_spatial_ref(&SpatialRef::from_epsg(3857).unwrap())
            .unwrap();
        ds.set_geo_transform(&[0., 1., 0., TILE as f64, 0., -1.])
            .unwrap();
        let mut height = ds.rasterband(1).unwrap();
        height.fill(42., None).unwrap();
        height.create_mask_band(true).unwrap();
        let mut mask = height.open_mask_band().unwrap();
        mask.fill(255., None).unwrap();
        mask.write(
            (TILE as isize - 1, 0),
            (1, 1),
            &mut Buffer::new((1, 1), vec![0u8]),
        )
        .unwrap();
        let mut alpha = ds.rasterband(2).unwrap();
        alpha
            .set_color_interpretation(ColorInterpretation::AlphaBand)
            .unwrap();
        alpha.fill(255., None).unwrap();
        alpha
            .write(
                (TILE as isize, 0),
                (1, 1),
                &mut Buffer::new((1, 1), vec![0u8]),
            )
            .unwrap();
        ds.close().unwrap();
        let mut r = sampler(
            &path,
            &Crs::WEB_MERCATOR,
            RasterInterpolation::Nearest,
            false,
            true,
        );
        for (column, expected) in [
            (TILE - 2, Some(42.)),
            (TILE, None),
            (TILE - 1, None),
            (TILE + 1, Some(42.)),
        ] {
            let v = r
                .sample(Some([column as f64 + 0.5, TILE as f64 - 0.5]))
                .unwrap();
            assert_eq!(
                v,
                expected.map_or(SampleMissing::Nodata.into(), |value| PointValue::Valid {
                    value
                })
            );
            let block = r.window.as_ref().unwrap();
            assert!(block.valid.is_some() && block.alpha.is_some());
            assert_eq!(block.x, column / TILE * TILE);
        }
    }
    #[test]
    fn point_sampling_reprojects_known_geographic_centres_and_retains_verified_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("terrain.tif");
        terrain(&p);
        let mut r = sampler(&p, &Crs::WGS84, RasterInterpolation::Nearest, false, false);
        let lon = (2.5_f64 / 6378137.).to_degrees();
        let lat = (0.5_f64 / 6378137.).sinh().atan().to_degrees();
        assert_eq!(
            r.sample(Some([lon, lat])).unwrap(),
            PointValue::Valid { value: 28. }
        );
        assert_eq!(r.evidence.source_sha256.len(), 64);
        assert_eq!(r.evidence.raster_size, [3, 3]);
        assert_eq!(r.evidence.affine, [0., 1., 0., 3., 0., -1.]);
        assert_eq!(r.evidence.points_crs, Crs::WGS84);
        assert_ne!(r.evidence.points_crs, r.evidence.raster_crs);
        assert_eq!(r.evidence.band.scale, 2.);
        assert_eq!(r.evidence.band.offset, -10.);
        // A worker holds its frozen file even if a later ordinary disk change
        // invalidates admission. Neither check mutates the source.
        fs::write(&p, b"new bytes").unwrap();
        assert!(r.check_source().is_err());
        assert_eq!(
            r.sample(Some([lon, lat])).unwrap(),
            PointValue::Valid { value: 28. }
        );
    }
}

/// Cheap use-at-publication identity for the original file. This does not hold
/// GDAL/PROJ handles or move their thread-confined contexts into the Session.
pub struct SampleSourceStamp(terrain::FileStamp);
impl SampleSourceStamp {
    pub fn check(&self) -> Result<()> {
        self.0.check().map_err(error)
    }
}
impl PointRaster {
    pub fn source_stamp(&self) -> SampleSourceStamp {
        SampleSourceStamp(self.source.clone())
    }
}
