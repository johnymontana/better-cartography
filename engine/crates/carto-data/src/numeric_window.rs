//! A small north-up, signed, native-resolution terrain raster. Preserve the
//! optional categorical band in the same file as band 1. No overviews or
//! resampling are involved in writing, reading or exporting these samples.
use std::path::Path;

use gdal::raster::Buffer;
use gdal::{DriverManager, Metadata};

use crate::DataError;

#[derive(Debug, PartialEq)]
pub struct NativeGrid {
    pub size: (usize, usize),
    pub transform: [f64; 6],
    pub nodata: i16,
    pub product: String,
    pub credit: String,
    pub warning: String,
    pub categorical: bool,
}

#[derive(Debug, PartialEq)]
pub struct NativeSamples {
    pub metres: Vec<i16>,
    pub codes: Option<Vec<i16>>,
}

/// Terrain preparation records the resolved horizontal CRS as WKT2.
/// Compare its definition to EPSG:4326, never just the displayed name.
pub fn is_wgs84(crs: &carto_core::Crs) -> bool {
    use carto_core::Crs;
    use gdal::spatial_ref::SpatialRef;
    match crs {
        Crs::Epsg { .. } => *crs == Crs::WGS84,
        Crs::Proj { definition } => SpatialRef::from_wkt(definition).is_ok_and(|actual| {
            SpatialRef::from_epsg(4326).is_ok_and(|reference| actual == reference)
        }),
    }
}

impl NativeGrid {
    fn invalid(&self) -> DataError {
        DataError::Raster {
            path: "managed numeric grid".into(),
            message: "Unexpected band, size, registration, missing value or source identity".into(),
        }
    }

    fn cells(&self) -> Result<usize, DataError> {
        let (w, h) = self.size;
        w.checked_mul(h)
            .filter(|n| (1..=1_048_576).contains(n))
            .ok_or_else(|| self.invalid())
    }

    fn metadata(&self) -> [(&'static str, &str); 4] {
        [
            ("AREA_OR_POINT", "Area"),
            ("SOURCE_PRODUCT", self.product.as_str()),
            ("CREDIT", self.credit.as_str()),
            ("LIMITATIONS", self.warning.as_str()),
        ]
    }

    /// Create one local GeoTIFF. Verify the persisted bands before returning.
    pub fn write_checked(&self, path: &Path, values: NativeSamples) -> Result<(), DataError> {
        let cells = self.cells()?;
        if values.metres.len() != cells
            || values.codes.as_ref().map(Vec::len) != self.categorical.then_some(cells)
        {
            return Err(self.invalid());
        }
        let (w, h) = self.size;
        let driver = DriverManager::get_driver_by_name("GTiff")?;
        let mut ds = driver.create_with_band_type::<i16, _>(
            path,
            w,
            h,
            1 + usize::from(self.categorical),
        )?;
        ds.set_spatial_ref(&gdal::spatial_ref::SpatialRef::from_epsg(4326)?)?;
        ds.set_geo_transform(&self.transform)?;
        for (key, value) in self.metadata() {
            ds.set_metadata_item(key, value, "")?;
        }
        for (i, data) in std::iter::once(&values.metres)
            .chain(values.codes.iter())
            .enumerate()
        {
            let mut band = ds.rasterband(i + 1)?;
            band.set_no_data_value(Some(f64::from(self.nodata)))?;
            if i == 0 {
                band.set_description("Elevation (metres, positive up)")?;
                // SAFETY: GDAL copies the constant, NUL-terminated unit while the band is live.
                unsafe { gdal_sys::GDALSetRasterUnitType(band.c_rasterband(), c"m".as_ptr()) };
            } else {
                band.set_description("Type Identifier (categorical, nearest neighbour only)")?;
            }
            band.write((0, 0), self.size, &mut Buffer::new(self.size, data.clone()))?;
        }
        ds.close()?;
        if self.read_checked(path)? != values {
            return Err(self.invalid());
        }
        Ok(())
    }

    /// Only the expected local GeoTIFF. Check both exact shapes before
    /// allocating. Reading at native resolution avoids category interpolation.
    pub fn read_checked(&self, path: &Path) -> Result<NativeSamples, DataError> {
        self.cells()?;
        let ds = crate::raster::open_geotiff_only(path)?;
        if ds.raster_size() != self.size
            || ds.raster_count() != 1 + usize::from(self.categorical)
            || ds.spatial_ref()?.auth_code()? != 4326
            || !ds
                .geo_transform()?
                .iter()
                .zip(self.transform)
                .all(|(a, b)| (a - b).abs() <= 1e-12)
            || self
                .metadata()
                .iter()
                .any(|(key, value)| ds.metadata_item(key, "").as_deref() != Some(*value))
        {
            return Err(self.invalid());
        }
        let band = |i: usize| -> Result<Vec<i16>, DataError> {
            let b = ds.rasterband(i)?;
            if b.band_type().name() != "Int16"
                || b.no_data_value() != Some(f64::from(self.nodata))
                || b.scale().unwrap_or(1.0) != 1.0
                || b.offset().unwrap_or(0.0) != 0.0
                || (i == 1 && b.unit() != "m")
            {
                return Err(self.invalid());
            }
            Ok(b.read_as::<i16>((0, 0), self.size, self.size, None)?
                .into_shape_and_vec()
                .1)
        };
        Ok(NativeSamples {
            metres: band(1)?,
            codes: self.categorical.then(|| band(2)).transpose()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_the_prepared_horizontal_definition_but_not_a_different_datum() {
        use carto_core::Crs;
        let normalized = |crs: Crs| crate::terrain::projection::horizontal(&crs).unwrap();
        assert!(is_wgs84(&normalized(Crs::WGS84)));
        assert!(!is_wgs84(&normalized(Crs::Epsg { code: 4269 })));
        assert!(!is_wgs84(&Crs::WEB_MERCATOR));
    }

    #[test]
    fn preserves_physical_sign_zero_missing_and_exact_categories() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("coast.tif");
        let mut grid = NativeGrid {
            size: (2, 2),
            transform: [-1., 1. / 240., 0., 50., 0., -1. / 240.],
            nodata: -32767,
            product: "grid".into(),
            credit: "credit".into(),
            warning: "never navigate".into(),
            categorical: true,
        };
        let samples = || NativeSamples {
            metres: vec![-49, 0, 77, -32767],
            codes: Some(vec![16, 40, 0, -32767]),
        };
        grid.write_checked(&path, samples()).unwrap();
        assert_eq!(grid.read_checked(&path).unwrap(), samples());
        grid.transform[0] += 0.5 / 240.;
        assert!(grid.read_checked(&path).is_err());
    }
}
