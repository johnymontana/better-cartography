//! Pinned shaded relief. Its source is a whole world ZIP, never a tile
//! endpoint. Clip on complete source cells after the archive hash matches.
use super::raster_commit::{RasterDelivered, RasterRunner};
use super::{AcquisitionFailure, pinned_files, runner::StageContext};
use crate::SessionError;
use carto_catalog::{
    AcquisitionPlan, Completeness, DatasetDescriptor, GeographicBounds, Stage, natural_earth::WORLD,
};
use carto_core::{Bbox, RasterStyle};

pub(super) struct ReliefRunner;
impl RasterRunner for ReliefRunner {
    fn stages(&self) -> &'static [Stage] {
        &[
            Stage::ResolveRelease,
            Stage::Download,
            Stage::Verify,
            Stage::ClipWrite,
            Stage::AddLayer,
        ]
    }
    fn run(
        &self,
        plan: &AcquisitionPlan,
        descriptor: &DatasetDescriptor,
        cx: &mut StageContext<'_>,
    ) -> Result<RasterDelivered, SessionError> {
        let (archive, asset) = pinned_files::verified_file(plan, descriptor, cx, None)?;
        cx.enter(Stage::ClipWrite)?;
        let geotiff = cx.staging().join("relief.tif");
        let b = if plan.clip { plan.area.bounds } else { WORLD };
        let extent = carto_data::natural_earth::shaded_relief(
            &archive,
            &cx.staging().join("grid.tif"),
            &geotiff,
            Bbox::new(b.west, b.south, b.east, b.north),
            || cx.cancelled(),
        )
        .map_err(|error| {
            if cx.cancelled() {
                SessionError::Cancelled
            } else {
                AcquisitionFailure::Verify {
                    reason: error.to_string(),
                }
                .into()
            }
        })?;
        Ok(RasterDelivered{
            geotiff,bands:3,assets:vec![asset],
            delivered_detail:descriptor.natural_earth.as_ref().map(|e|e.detail()),
            delivered_area:GeographicBounds{west:extent.min_x,south:extent.min_y,east:extent.max_x,north:extent.max_y},
            transformations:vec!["Verified WGS 84 pixel centres against SR_50M.tfw. Kept whole 2′ source cells and replicated grey into RGB without resampling.".into()],
            completeness:Completeness::Complete,style:RasterStyle::default_for(3,None),imagery:None,ogc_imagery:None,
        })
    }
}
