#![allow(dead_code)]
use carto_core::{
    Crs,
    terrain::{
        FootprintCubicV1, ProcessingGrid, TerrainPreprocessing, TerrainResampling, VerticalUnit,
    },
};
use carto_data::terrain::{TerrainPrepareRequest, TerrainSourceRequest};
use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};
use std::path::Path;

pub fn grid(width: u64, height: u64) -> ProcessingGrid {
    ProcessingGrid {
        crs: Crs::Epsg { code: 2056 },
        origin: [2_600_000.0, 1_200_000.0],
        resolution_m: 10.0,
        width,
        height,
    }
}
pub fn preprocessing() -> TerrainPreprocessing {
    TerrainPreprocessing {
        resampling: TerrainResampling::FootprintCubicV1(FootprintCubicV1 {
            max_axis_samples: 256,
            max_contributors: 65_536,
            max_stencil_residual_px: 0.01,
        }),
        void_fill: None,
    }
}
pub fn request(path: &Path) -> TerrainSourceRequest {
    let mut r = TerrainSourceRequest::linked(path.to_str().unwrap());
    r.vertical_unit = Some(VerticalUnit::Metres);
    r
}
pub fn prepare(paths: &[&Path], width: u64, height: u64) -> TerrainPrepareRequest {
    TerrainPrepareRequest {
        sources: paths.iter().map(|p| request(p)).collect(),
        grid: grid(width, height),
        preprocessing: preprocessing(),
    }
}
pub fn write_raster(
    path: &Path,
    width: usize,
    height: usize,
    values: Vec<f32>,
    nodata: Option<f64>,
) {
    let mut ds = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<f32, _>(path, width, height, 1)
        .unwrap();
    ds.set_spatial_ref(&SpatialRef::from_epsg(2056).unwrap())
        .unwrap();
    ds.set_geo_transform(&[2_600_000.0, 10.0, 0.0, 1_200_000.0, 0.0, -10.0])
        .unwrap();
    let mut band = ds.rasterband(1).unwrap();
    band.set_no_data_value(nodata).unwrap();
    band.write(
        (0, 0),
        (width, height),
        &mut Buffer::new((width, height), values),
    )
    .unwrap();
    ds.close().unwrap();
}
pub fn relative_vrt(child: &str, width: u32, height: u32) -> String {
    format!(
        r#"<VRTDataset rasterXSize="{width}" rasterYSize="{height}">
<SRS>EPSG:2056</SRS><GeoTransform>2600000,10,0,1200000,0,-10</GeoTransform>
<VRTRasterBand dataType="Float32" band="1"><SimpleSource><SourceFilename relativeToVRT="1">{child}</SourceFilename><SourceBand>1</SourceBand>
<SrcRect xOff="0" yOff="0" xSize="{width}" ySize="{height}"/><DstRect xOff="0" yOff="0" xSize="{width}" ySize="{height}"/></SimpleSource></VRTRasterBand></VRTDataset>"#
    )
}
