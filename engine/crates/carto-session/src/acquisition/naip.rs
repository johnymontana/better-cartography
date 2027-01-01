//! Bounded NAIP native-grid mosaic. Grid operations after projection use
//! integer cells so the two halves of a seam cannot disagree by one pixel.
use super::AcquisitionFailure;
use super::pinned_files::Client;
use super::raster_commit::{RasterDelivered, RasterRunner};
use super::runner::StageContext;
use super::stac_imagery::envelope;
use crate::{SessionError, terrain::TerrainReadControl};
use carto_catalog::{
    AcquisitionPlan, AssetItem, Blocker, Completeness, DatasetDescriptor, Estimate,
    GeographicBounds, Stage,
    naip::{self, NaipProduct, NaipSurvey, NaipTile},
};
use carto_core::{BandStyle, Bbox, RasterStyle, Resampling};
use carto_data::naip::Channels;

pub(super) struct Naip;
const CRS: &str = "EPSG:26913";
const WGS: &str = "EPSG:4326";
const LIMIT: usize = 4_194_304;
const SMALLER: &str = "Select a smaller Boulder extent, up to 4,194,304 native cells and 8,192 per side. No alternate year will be used.";
const OUTSIDE: &str = "No reviewed USDA NAIP tile covers this area. The verified Colorado sample spans the Boulder seam.";

fn invalid(reason: impl Into<String>) -> SessionError {
    AcquisitionFailure::Verify {
        reason: reason.into(),
    }
    .into()
}

#[derive(Clone, Copy, Debug)]
struct Rect {
    left: i64,
    top: i64,
    right: i64,
    bottom: i64,
}
impl Rect {
    fn size(self) -> [usize; 2] {
        [
            (self.right - self.left) as usize,
            (self.bottom - self.top) as usize,
        ]
    }
    fn count(self) -> usize {
        let [w, h] = self.size();
        w.saturating_mul(h)
    }
    fn intersection(self, b: Self) -> Option<Self> {
        let r = Self {
            left: self.left.max(b.left),
            right: self.right.min(b.right),
            top: self.top.max(b.top),
            bottom: self.bottom.min(b.bottom),
        };
        (r.left < r.right && r.top < r.bottom).then_some(r)
    }
    fn offset(self, b: Self) -> [usize; 2] {
        [(self.left - b.left) as usize, (self.top - b.top) as usize]
    }
    fn of(t: &NaipTile) -> Self {
        let left = t.origin_cm[0] / t.gsd_cm;
        let top = -t.origin_cm[1] / t.gsd_cm;
        Self {
            left,
            top,
            right: left + t.shape[1] as i64,
            bottom: top + t.shape[0] as i64,
        }
    }
    fn transform(self, d: f64) -> [f64; 6] {
        [self.left as f64 * d, d, 0., -(self.top as f64) * d, 0., -d]
    }
}

struct Grid {
    survey: NaipSurvey,
    region: Rect,
    extent: GeographicBounds,
    cells: [Option<Rect>; 2],
    overlap: usize,
    gaps: usize,
}

impl Grid {
    fn for_area(id: &str, b: &GeographicBounds) -> Result<Self, &'static str> {
        let survey = naip::review(id, NaipProduct::Analytic, true)?;
        let tiles = &survey.priority;
        if !b.is_valid() || !tiles.iter().any(|t| t.bounds().intersects(b)) {
            return Err(OUTSIDE);
        }
        if b.east - b.west > 0.1 || b.north - b.south > 0.1 {
            return Err(SMALLER);
        }
        let r = envelope(b.to_bbox(), WGS, CRS).ok_or(OUTSIDE)?;
        let d = tiles[0].gsd_cm as f64 / 100.;
        let region = Rect {
            left: (r.min_x / d).floor() as i64,
            right: (r.max_x / d).ceil() as i64,
            top: (-r.max_y / d).floor() as i64,
            bottom: (-r.min_y / d).ceil() as i64,
        };
        if region.count() > LIMIT || region.size().iter().any(|n| !(1..=8192).contains(n)) {
            return Err(SMALLER);
        }
        let output = Bbox::new(
            region.left as f64 * d,
            -(region.bottom as f64) * d,
            region.right as f64 * d,
            -(region.top as f64) * d,
        );
        let extent = GeographicBounds::from_bbox(envelope(output, CRS, WGS).ok_or(OUTSIDE)?);
        let cells = [
            region.intersection(Rect::of(&tiles[0])),
            region.intersection(Rect::of(&tiles[1])),
        ];
        let overlap = cells[0]
            .zip(cells[1])
            .and_then(|(a, b)| a.intersection(b))
            .map_or(0, Rect::count);
        let covered = cells.iter().flatten().map(|c| c.count()).sum::<usize>() - overlap;
        if covered == 0 {
            return Err(OUTSIDE);
        }
        Ok(Self {
            survey,
            region,
            extent,
            cells,
            overlap,
            gaps: region.count() - covered,
        })
    }
    fn summary(&self) -> String {
        let ids = self
            .survey
            .priority
            .iter()
            .zip(self.cells)
            .filter(|(_, c)| c.is_some())
            .map(|(tile, _)| format!("{} ({})", tile.earth_id, tile.date))
            .collect::<Vec<_>>()
            .join(" then ");
        format!(
            "{} cm native RGB + NIR · EPSG:26913 · {ids}. {} overlapping cells, {} outside footprints. NoData within them is measured during Add. {}",
            self.survey.priority[0].gsd_cm,
            self.overlap,
            self.gaps,
            naip::COST
        )
    }
}

pub(crate) fn qualify(plan: &mut AcquisitionPlan) {
    let result = Grid::for_area(&plan.dataset_id, &plan.area.bounds);
    let reason = match result {
        Ok(g) => {
            plan.requested_detail = Some(g.summary());
            plan.estimates.tiles = Some(Estimate::known(g.cells.iter().flatten().count() as u64));
            plan.estimates.disk_bytes = Estimate::known_with(
                4 * g.region.count() as u64,
                "Four raw byte channels before GeoTIFF metadata and compression.",
            );
            if !plan.clip {
                Some("Choose a cropped NAIP extent first.")
            } else if g.gaps > 0 {
                Some(
                    "The reviewed survey leaves gaps. Reduce the extent or choose another survey explicitly.",
                )
            } else {
                None
            }
        }
        Err(reason) => Some(reason),
    };
    if let Some(reason) = reason {
        plan.acquirable = false;
        plan.blockers.push(Blocker::AreaUnsupported {
            reason: reason.into(),
        });
    }
}

fn apply(out: &mut Channels, region: Rect, part: Rect, input: &Channels) -> usize {
    let [x, y] = part.offset(region);
    let w = part.size()[0];
    let mut written = 0;
    for i in 0..part.count() {
        let j = (y + i / w) * region.size()[0] + x + i % w;
        // NAIP analytic declares zero as NoData on each reviewed band.
        if out[0][j] != 0 || input.iter().any(|c| c[i] == 0) {
            continue;
        }
        for (dst, src) in out.iter_mut().zip(input) {
            dst[j] = src[i]
        }
        written += 1;
    }
    written
}

impl RasterRunner for Naip {
    fn stages(&self) -> &'static [Stage] {
        &[
            Stage::ResolveRelease,
            Stage::ListTiles,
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
        cx.enter(Stage::ResolveRelease)?;
        if descriptor.network.destination_host != naip::HOST
            || cx.aws.is_none()
            || !plan.clip
            || !plan.release.pinned
            || plan.dataset_id.strip_prefix("naip.") != Some(plan.release.id.as_str())
        {
            return Err(invalid(
                "Review the exact NAIP survey, area and payer before adding.",
            ));
        }
        let grid = Grid::for_area(&plan.dataset_id, &plan.area.bounds).map_err(invalid)?;
        if grid.gaps > 0 || plan.requested_detail.as_deref() != Some(grid.summary().as_str()) {
            return Err(invalid(
                "The approved survey coverage changed. Review the area.",
            ));
        }
        cx.enter(Stage::ListTiles)?;
        let client = Client {
            credential: &plan.credential,
        };
        let control = TerrainReadControl::with_cancellation(
            super::RASTER_READ_BUDGET,
            cx.cancel_flag().clone(),
        )?;
        let count = grid.region.count();
        super::checkpoint::require_space(cx.staging(), (count * 5 + 65536) as u64)
            .map_err(super::transfer::failure)?;
        let mut output: Channels = std::array::from_fn(|_| vec![0; count]);
        let mut read = 0;
        let mut assets = vec![];
        let mut missing = count;
        let step = grid.survey.priority[0].gsd_cm as f64 / 100.;
        let mut transformations = vec![grid.survey.policy.clone(), naip::TERMS.into()];
        cx.enter(Stage::Download)?;
        for (tile, part) in grid.survey.priority.iter().zip(grid.cells) {
            let Some(part) = part else { continue };
            if missing == 0 {
                break;
            }
            let source = Rect::of(tile);
            let expected = [tile.shape[1], tile.shape[0]];
            let url = tile.url();
            let probe = client.probe_capped(cx, &url, None)?;
            let (bands, mut asset, _) =
                super::cog::read_window(cx, &client, &url, probe, &control, &mut read, |cog| {
                    Ok(carto_data::naip::read(
                        std::path::Path::new(&cog.vsi_path),
                        expected,
                        source.transform(step),
                        part.offset(source),
                        part.size(),
                    )?)
                })?;
            if cx.cancelled() {
                return Err(SessionError::Cancelled);
            }
            let written = apply(&mut output, grid.region, part, &bands);
            missing -= written;
            asset.bbox = Some(tile.bounds());
            asset.item = Some(AssetItem {
                id: tile.earth_id.clone(),
                survey: None,
                seamless: None,
                title: Some(format!(
                    "USDA NAIP {} · {} cm RGBIR · {} · {}",
                    tile.date,
                    tile.gsd_cm,
                    naip::HOST,
                    naip::TERMS
                )),
                published: None,
                updated: None,
                metadata_url: Some(format!(
                    "https://earth-search.aws.element84.com/v1/collections/naip/items/{}",
                    tile.earth_id
                )),
            });
            transformations.push(format!(
                "{} contributed {written} native cells. No channel substitution.",
                tile.earth_id
            ));
            assets.push(asset);
        }
        cx.enter(Stage::Verify)?;
        if missing > 0 {
            return Err(invalid(format!(
                "{missing} survey cells have no complete RGBIR sample. Choose a smaller area."
            )));
        }
        cx.enter(Stage::ClipWrite)?;
        let path = cx.staging().join("naip.tif");
        carto_data::naip::write(
            &path,
            grid.region.transform(step),
            grid.region.size(),
            output,
        )?;
        let style = RasterStyle {
            bands: BandStyle::Rgb {
                red: 1,
                green: 2,
                blue: 3,
                alpha: None,
                levels: Default::default(),
            },
            resampling: Resampling::Nearest,
            nodata_transparent: true,
        };
        Ok(RasterDelivered {
            geotiff: path,
            bands: 4,
            assets,
            delivered_detail: Some(grid.summary()),
            delivered_area: grid.extent,
            transformations,
            completeness: Completeness::Complete,
            style,
            imagery: None,
            ogc_imagery: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn naip_seam_uses_one_source_and_treats_nir_as_data() {
        let area = Rect {
            left: 0,
            right: 3,
            top: 0,
            bottom: 1,
        };
        let mut out: Channels = std::array::from_fn(|_| vec![0; 3]);
        assert_eq!(
            apply(
                &mut out,
                area,
                area,
                &[
                    vec![1, 0, 3],
                    vec![4, 5, 6],
                    vec![7, 8, 9],
                    vec![101, 102, 103]
                ]
            ),
            2
        );
        assert_eq!(
            apply(
                &mut out,
                area,
                area,
                &[vec![10; 3], vec![20; 3], vec![30; 3], vec![170; 3]]
            ),
            1
        );
        assert_eq!(
            out,
            [
                vec![1, 10, 3],
                vec![4, 20, 6],
                vec![7, 30, 9],
                vec![101, 170, 103]
            ]
        );
    }
    #[test]
    fn naip_both_surveys_cross_the_boulder_seam_and_refuse_unknown_coverage() {
        // Cross both outer edges of the shared strip. A box entirely inside
        // it could succeed using just one tile and never exercise a seam.
        let area = GeographicBounds {
            west: -105.29,
            east: -105.2895,
            north: 40.0035,
            south: 39.9965,
        };
        for (id, shared_rows) in [("naip.co-2023-30cm", 2056), ("naip.co-2021-60cm", 700)] {
            let g = Grid::for_area(id, &area).unwrap();
            let [Some(north), Some(south)] = g.cells else {
                panic!("{id} must span both survey tiles")
            };
            assert_eq!(north.top, g.region.top);
            assert_eq!(south.bottom, g.region.bottom);
            assert!(north.top < south.top && north.bottom < south.bottom);
            assert_eq!(north.bottom - south.top, shared_rows);
            assert_eq!(g.overlap, shared_rows as usize * g.region.size()[0]);
            assert_eq!(north.count() + south.count() - g.overlap, g.region.count());
            assert_eq!(g.gaps, 0);
            assert!(g.summary().contains("Requester Pays"));
            for tile in &g.survey.priority {
                assert!(tile.origin_cm.iter().all(|v| v % tile.gsd_cm == 0));
            }
        }
        assert!(
            Grid::for_area(
                naip::IDS[0],
                &GeographicBounds {
                    west: -104.,
                    east: -103.,
                    ..area
                }
            )
            .is_err()
        );
    }
}
