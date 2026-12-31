//! WorldCover is a class raster, not an RGB image. Read the exact source
//! grid, keep a single unscaled band and attach a nearest-neighbour style.
use super::AcquisitionFailure;
use super::pinned_files::Client;
use super::raster_commit::{RasterDelivered, RasterRunner};
use super::runner::StageContext;
use super::transfer::failure;
use crate::{SessionError, terrain::TerrainReadControl};
use carto_catalog::{
    AcquisitionPlan, Completeness, DatasetDescriptor, Stage,
    land_cover::{self, Window},
};
#[cfg(test)]
use carto_core::{BandStyle, Resampling};
use carto_core::{RasterStyle, style::Color};

pub(super) const DETAIL: &str = "10 m nominal · 1/12000° · native class codes";
pub(super) struct WorldCover;
fn invalid(reason: impl Into<String>) -> SessionError {
    AcquisitionFailure::Verify {
        reason: reason.into(),
    }
    .into()
}

pub(super) fn style(id: &str) -> Result<RasterStyle, SessionError> {
    let legend = land_cover::legend(id).ok_or_else(|| invalid("Unknown land cover edition."))?;
    carto_core::raster_style::ClassLegend {
        dataset_id: id.into(),
        classes: legend.classes.clone(),
    }
    .style()
    .ok_or_else(|| invalid("Invalid class legend."))
}

/// Return both source and destination offsets. Adjacent 3° windows have
/// disjoint integer cells, including at 0° and west of Greenwich.
fn placement(w: Window, t: Window) -> ([usize; 2], [usize; 2], [usize; 2]) {
    let x = w.left.max(t.left);
    let y = w.top.max(t.top);
    (
        [(x - t.left) as usize, (y - t.top) as usize],
        [(x - w.left) as usize, (y - w.top) as usize],
        [
            (w.right.min(t.right) - x) as usize,
            (w.bottom.min(t.bottom) - y) as usize,
        ],
    )
}

// Only the isolated smoke app can substitute this one final transport.
// Never fall back to ESA when the loopback fixture is missing or the tile changes.
#[cfg(feature = "mac-smoke")]
static SMOKE_PORT: std::sync::OnceLock<std::num::NonZeroU16> = std::sync::OnceLock::new();

#[cfg(feature = "mac-smoke")]
impl crate::Session {
    pub fn install_world_cover_smoke(port: u16) -> Result<(), SessionError> {
        let port =
            std::num::NonZeroU16::new(port).ok_or_else(|| invalid("Missing fixture port."))?;
        if SMOKE_PORT.get_or_init(|| port) != &port {
            return Err(invalid("The WorldCover fixture port changed."));
        }
        Ok(())
    }
}

#[cfg(feature = "mac-smoke")]
fn smoke_route(
    url: &str,
    credential: &carto_catalog::CredentialRef,
) -> Result<String, SessionError> {
    const PATH: &str = "/v200/2021/map/ESA_WorldCover_10m_2021_v200_N39W108_Map.tif";
    let port = SMOKE_PORT
        .get()
        .ok_or_else(|| invalid("Missing WorldCover fixture."))?;
    if url != format!("https://{}{PATH}", land_cover::HOST)
        || !matches!(credential, carto_catalog::CredentialRef::None)
    {
        return Err(invalid("Unexpected WorldCover fixture request."));
    }
    Ok(format!("http://127.0.0.1:{port}{PATH}"))
}

impl RasterRunner for WorldCover {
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
        let id = &plan.dataset_id;
        let legend = land_cover::legend(id)
            .ok_or_else(|| invalid("Choose a supported WorldCover edition."))?;
        if descriptor.network.destination_host != land_cover::HOST
            || plan.attribution.as_deref() != Some(legend.credit.as_str())
            || !plan.release.pinned
            || id.strip_prefix("worldcover.map-") != Some(plan.release.id.as_str())
        {
            return Err(invalid(
                "The WorldCover edition, credit or host changed. Review the source again.",
            ));
        }
        cx.enter(Stage::ListTiles)?;
        let grid = land_cover::grid(&plan.area.bounds).map_err(invalid)?;
        let bounds = grid.bounds();
        let (width, height) = (grid.width(), grid.height());
        let mut codes = vec![0u8; width * height];
        let mut assets = vec![];
        let mut bytes = 0;
        let control = TerrainReadControl::with_cancellation(
            super::RASTER_READ_BUDGET,
            cx.cancel_flag().clone(),
        )?;
        let palette = legend
            .classes
            .iter()
            .map(|(n, h, _)| {
                let c = Color::from_hex(h).map_err(|_| invalid("Invalid class colour."))?;
                Ok::<_, SessionError>((*n, [c.r, c.g, c.b]))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let client = Client {
            credential: &plan.credential,
        };
        cx.enter(Stage::Download)?;
        for tile in grid.tiles() {
            let url = tile
                .asset(id)
                .ok_or_else(|| invalid("Unknown WorldCover map."))?;
            #[cfg(feature = "mac-smoke")]
            let url = smoke_route(&url, &plan.credential)?;
            let b = tile.bounds();
            let (src, dst, size) = placement(grid, tile);
            let probe = client.probe_capped(cx, &url, None)?;
            let (values, mut asset, _) =
                super::cog::read_window(cx, &client, &url, probe, &control, &mut bytes, |cog| {
                    let path = std::path::Path::new(&cog.vsi_path);
                    Ok(carto_data::raster_crop::worldcover_window(
                        path,
                        [b.west, b.north],
                        &plan.release.id,
                        &palette,
                        src,
                        size,
                    )?)
                })?;
            asset.bbox = Some(b);
            assets.push(asset);
            for (row, vals) in values.chunks_exact(size[0]).enumerate() {
                let i = (row + dst[1]) * width + dst[0];
                codes[i..i + size[0]].copy_from_slice(vals);
            }
        }
        cx.enter(Stage::Verify)?;
        let mut known = [false; 256];
        for (code, _, _) in &legend.classes {
            if let Some(slot) = known.get_mut(*code as usize) {
                *slot = true;
            }
        }
        let mut any = false;
        for &code in &codes {
            if code == 0 {
                continue;
            }
            if !known[code as usize] {
                return Err(invalid(format!(
                    "Code {code} is absent from the selected WorldCover legend."
                )));
            }
            any = true;
        }
        if !any {
            return Err(invalid(
                "No WorldCover observations in this extent. Choose an area on land.",
            ));
        }
        cx.enter(Stage::ClipWrite)?;
        // The staged crop and managed copy coexist until publication.
        super::checkpoint::require_space(cx.staging(), 2 * codes.len() as u64).map_err(failure)?;
        let path = cx.staging().join("worldcover.tif");
        carto_data::raster_crop::write_worldcover(
            &path,
            [bounds.west, bounds.north],
            [width, height],
            codes,
        )?;
        if let Some(cache) = cx.checkpoint {
            cache
                .borrow_mut()
                .staged(std::fs::metadata(&path).map_err(failure)?.len())
                .map_err(failure)?;
        }
        Ok(RasterDelivered {
            geotiff: path,
            bands: 1,
            assets,
            delivered_area: bounds,
            delivered_detail: Some(DETAIL.into()),
            transformations: vec![
                format!(
                    "{} · {width} × {height} native cells, EPSG:4326. Zero is NoData. Single-band crop, nearest sampling.",
                    legend.method
                ),
                land_cover::COMPARISON.into(),
            ],
            completeness: Completeness::Complete,
            style: style(id)?,
            imagery: None,
            ogc_imagery: None,
        })
    }
}

/// A user-selected cutout from a known product. No publisher can be
/// authenticated from pixel values alone. Record the user's choice, the
/// digest and checked value domain, without persisting the local path.
pub struct LocalCover {
    print_terms: Option<carto_catalog::Licence>,
    id: String,
    digest: String,
    raster: super::raster_commit::PreparedRasterAcquisition,
    stats: carto_data::raster_preparation::cover::CoverGrid,
    revision: u64,
}
impl LocalCover {
    /// Host-only, bound to this prepared chip. Import alone grants no print use.
    pub fn confirm_print_terms(mut self) -> Result<Self, SessionError> {
        let terms = land_cover::legend(&self.id)
            .and_then(|entry| entry.local_print_licence(&super::utc_today()))
            .ok_or_else(|| invalid("No reviewed local print policy for this edition."))?;
        self.print_terms = Some(terms);
        Ok(self)
    }

    pub fn prepare(
        path: &std::path::Path,
        id: &str,
        revision: u64,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<Self, SessionError> {
        use super::raster_commit::{MAX_RASTER_ASSET_BYTES, PreparedRasterAcquisition};
        use crate::raster_prepare::{digest, stamp};
        use carto_core::terrain::ManagedTerrainFile;
        let legend = land_cover::legend(id)
            .ok_or_else(|| invalid("Choose an edition and a matching local chip."))?;
        if !path.is_absolute()
            || path.starts_with("/vsicurl")
            || stamp(path)?.len() > MAX_RASTER_ASSET_BYTES
        {
            return Err(invalid("Select a local GeoTIFF up to 96 MiB."));
        }
        let (hash, _) = digest(path, &stop)?;
        let control =
            TerrainReadControl::with_cancellation(super::RASTER_READ_BUDGET, stop.clone())?;
        let work = tempfile::tempdir().map_err(|_| invalid("Cannot stage this local raster."))?;
        let out = work.path().join("codes.tif");
        let allowed = (0..=u16::MAX)
            .map(|n| legend.accepts(n))
            .collect::<Vec<_>>();
        let stats = if id == carto_catalog::regional::AFRICA {
            carto_data::raster_preparation::cover::import_clear_observations(
                path, &out, &allowed, &control,
            )?
        } else {
            carto_data::raster_preparation::cover::import_cover(path, &out, &allowed, &control)?
        };
        if digest(path, &stop)?.0 != hash {
            return Err(invalid("The source changed. Review it again."));
        }
        let b = stats.lonlat;
        let lonlat = carto_catalog::GeographicBounds {
            west: b.min_x,
            south: b.min_y,
            east: b.max_x,
            north: b.max_y,
        };
        if let Some(region) = carto_catalog::regional::source(id) {
            region.verify(&region.delivery, &lonlat).map_err(invalid)?;
            if id == carto_catalog::regional::BRASIL && stats.epsg != 4326 {
                return Err(invalid("Choose a Collection 11 EPSG:4326 export."));
            }
        }
        let (sha256, info) = digest(&out, &stop)?;
        if info.len() > MAX_RASTER_ASSET_BYTES {
            return Err(invalid("Choose a smaller raster."));
        }
        let file = ManagedTerrainFile {
            path: format!("assets/rasters/{sha256}.tif"),
            sha256,
            bytes: info.len(),
        };
        let store = crate::TerrainAssetStore::new();
        store.import_file(&out, Some(&file), &control)?;
        let style = if legend.kind == land_cover::Kind::Classes {
            style(id)?
        } else {
            let stops = legend
                .classes
                .iter()
                .map(|(n, h, _)| {
                    Color::from_hex(h)
                        .map(|color| (f64::from(*n), color))
                        .map_err(|_| invalid("Invalid display colour."))
                })
                .collect::<Result<_, _>>()?;
            RasterStyle {
                bands: carto_core::BandStyle::SingleBand {
                    band: 1,
                    ramp: carto_core::RampSpec::Stops(stops),
                    min: None,
                    max: None,
                    interpolate: true,
                },
                resampling: carto_core::Resampling::Nearest,
                nodata_transparent: true,
            }
        };
        Ok(Self {
            print_terms: None,
            id: id.into(),
            digest: hash,
            raster: PreparedRasterAcquisition {
                file,
                store,
                style,
                lonlat,
            },
            stats,
            revision,
        })
    }
}
impl crate::Session {
    pub fn add_local_cover(
        &mut self,
        selected: LocalCover,
    ) -> Result<crate::LayerSummary, SessionError> {
        use carto_catalog::{
            Area, AreaKind, CredentialRef, Licence, LicenceStatus, Release, SourceSnapshot,
        };
        if self.revision() != selected.revision {
            return Err(invalid("The map changed. Review the source again."));
        }
        let l =
            land_cover::legend(&selected.id).ok_or_else(|| invalid("Choose a listed edition."))?;
        let b = selected.raster.lonlat;
        let area = Area::freeze(
            AreaKind::Place {
                name: "Local chip".into(),
                provider: "manual".into(),
                bounds: b,
            },
            b,
            &format!("EPSG:{}", selected.stats.epsg),
            selected.stats.extent,
            selected.revision,
        )
        .ok_or_else(|| invalid("Unsupported footprint."))?;
        let credit = Some(l.credit.clone());
        let release = Release {
            id: l.method.clone(),
            date: None,
            pinned: true,
            verified_on: None,
            note: Some("User-selected edition. The source chip is pinned by its SHA-256. Publisher identity was not independently verified.".into()),
        };
        let region = carto_catalog::regional::source(&selected.id);
        let licence = region.map_or_else(
            || Licence {
                publication: None,
                status: LicenceStatus::Check,
                name: None,
                url: Some(l.source.clone()),
                attribution: credit.clone(),
                checked_on: None,
                restrictions: vec![],
                note: Some(
                    "Verify the selected local edition and its terms before publishing.".into(),
                ),
            },
            |r| r.licence(),
        );
        let licence = selected.print_terms.unwrap_or(licence);
        let retrieved_on = licence
            .checked_on
            .clone()
            .filter(|_| licence.publication.is_some())
            .unwrap_or_else(super::utc_today);
        let snapshot = SourceSnapshot {
            firms: None,
            survey: None,
            overture: None,
            class_legend: (l.kind == land_cover::Kind::Classes).then(|| {
                carto_core::raster_style::ClassLegend {
                    dataset_id: l.id.clone(),
                    classes: l.classes.clone(),
                }
            }),
            dataset_id: l.id.clone(),
            provider_id: l.id.split('.').next().unwrap_or_default().into(),
            release,
            plan_id: crate::catalog_service::sha256_hex(
                format!("{}:{}", l.id, selected.digest).as_bytes(),
            ),
            requested_area: area,
            delivered_area: Some(b),
            requested_detail: Some(region.map_or_else(|| l.method.clone(), |r| r.delivery.clone())),
            delivered_detail: Some(l.method.clone()),
            delivered_count: None,
            completeness: Completeness::Complete,
            resolved_assets: vec![],
            transformations: vec![
                format!("Local source SHA-256 {}", selected.digest),
                format!(
                    "Preserved {} raw cells including {} zero values. {} NoData cells.",
                    selected.stats.valid, selected.stats.zero, selected.stats.missing
                ),
                region.map_or_else(
                    || land_cover::COMPARISON.to_owned(),
                    |r| format!("{} · {}. {}", r.host, r.delivery, r.limits),
                ),
            ],
            feature_key: None,
            licence,
            attribution: credit,
            retrieved_on,
            credential: CredentialRef::None,
            imagery: None,
            ogc_imagery: None,
            lookout: None,
        };
        super::raster_commit::commit_raster_acquisition(
            self,
            selected.raster,
            &snapshot,
            &l.title,
            None,
        )
    }
}

#[test]
fn land_cover_local_chip_pins_raw_values_and_declared_edition_without_path() {
    let _offline = carto_data::http::NetworkDenied::enter();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private-location.tif");
    carto_data::raster_crop::write_worldcover(&path, [-105.3, 40.02], [2, 2], vec![11, 41, 0, 95])
        .unwrap();
    let mut s = crate::Session::new("Local cover");
    let revision = s.revision();
    let prepare = |id| LocalCover::prepare(&path, id, revision, std::sync::Arc::default());
    assert!(prepare("worldcover.map-2021-v200").is_err());
    assert!(prepare("jrc.occurrence").is_err());
    let edition = "annual-nlcd.conus-2023";
    let local = prepare(edition).unwrap();
    let stale = prepare(edition).unwrap();
    // Observation counts have no installed local print policy. Zero is valid.
    let other = dir.path().join("observations.tif");
    let mut ds = gdal::DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .create_with_band_type::<u16, _>(&other, 2, 2, 1)
        .unwrap();
    ds.set_spatial_ref(&gdal::spatial_ref::SpatialRef::from_epsg(4326).unwrap())
        .unwrap();
    ds.set_geo_transform(&[-105.3, 0.001, 0., 40.02, 0., -0.001])
        .unwrap();
    ds.close().unwrap();
    let chip =
        LocalCover::prepare(&other, "jrc.observations", revision, Default::default()).unwrap();
    assert_eq!(chip.stats.zero, 4);
    assert!(chip.confirm_print_terms().is_err());
    let relative = local.raster.file.path.clone();
    assert_eq!((local.stats.valid, local.stats.missing), (3, 1));
    let id = s.add_local_cover(local).unwrap().id.parse().unwrap();
    assert!(s.add_local_cover(stale).is_err());
    s.undo().unwrap();
    assert!(s.project().layer(id).is_none());
    s.redo().unwrap();
    let package = dir.path().join("cover.bcarto");
    s.save_package(&package).unwrap();
    drop(s);
    let reopened = crate::Session::open_package(&package).unwrap();
    let layer = reopened.project().layer(id).unwrap();
    let saved = serde_json::to_string(layer).unwrap();
    assert!(!saved.contains("private-location"));
    let unreviewed = reopened
        .layer_source(&id.to_string())
        .unwrap()
        .unwrap()
        .snapshot;
    assert!(unreviewed.survey.is_none());
    assert_eq!(
        unreviewed.licence.status,
        carto_catalog::LicenceStatus::Check
    );
    assert_eq!(
        unreviewed.edition_rights(reopened.catalog()).printing,
        carto_catalog::UseDecision::Unknown
    );
    assert!(saved.contains("USGS Annual NLCD Collection 1.0, 2023"));
    assert_eq!(
        carto_core::raster_style::class_legend(layer)
            .unwrap()
            .dataset_id,
        edition
    );
    let data = carto_data::RasterReader::open_geotiff(&package.join(relative))
        .unwrap()
        .read_window(
            "EPSG:4326",
            carto_core::Bbox::new(-105.3, 40.02 - 2. / 12000., -105.3 + 2. / 12000., 40.02),
            2,
            2,
            &[1],
            carto_core::Resampling::Nearest,
            true,
        )
        .unwrap();
    assert_eq!(data.bands[0][..2], [11., 41.]);
    assert_eq!(data.bands[0][3], 95.);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn worldcover_tile_edges_fill_each_native_cell_once() {
        let w = Window {
            left: -3,
            right: 2,
            top: -2,
            bottom: 1,
        };
        let mut written = vec![0; w.width() * w.height()];
        for t in w.tiles() {
            let (src, dst, size) = placement(w, t);
            for axis in 0..2 {
                assert!(src[axis] + size[axis] <= land_cover::EDGE as usize)
            }
            for y in 0..size[1] {
                for x in 0..size[0] {
                    written[(y + dst[1]) * w.width() + x + dst[0]] += 1;
                }
            }
        }
        assert!(written.iter().all(|&n| n == 1));
    }
    #[test]
    fn worldcover_style_remains_discrete() {
        let s = style("worldcover.map-2021-v200").unwrap();
        assert_eq!(s.resampling, Resampling::Nearest);
        assert!(matches!(
            s.bands,
            BandStyle::SingleBand {
                band: 1,
                interpolate: false,
                ..
            }
        ));
        assert!(style("worldcover.unknown").is_err());
    }
}

#[test]
fn regional_chips_reopen_with_clear_counts_and_matching_portuguese_legend() {
    use carto_catalog::regional::{AFRICA, BRASIL};
    use gdal::{DriverManager, raster::Buffer, spatial_ref::SpatialRef};
    let _offline = carto_data::http::NetworkDenied::enter();
    for id in [AFRICA, BRASIL] {
        let (mut s, dir, page, _frame) = crate::art::attribution_tests::session();
        let file = dir.path().join("example.tif");
        let driver = DriverManager::get_driver_by_name("GTiff").unwrap();
        if id == AFRICA {
            let mut ds = driver
                .create_with_band_type::<i16, _>(&file, 2, 2, 1)
                .unwrap();
            ds.set_spatial_ref(&SpatialRef::from_epsg(6933).unwrap())
                .unwrap();
            ds.set_geo_transform(&[2_000_000., 30., 0., 100_000., 0., -30.])
                .unwrap();
            let mut b = ds.rasterband(1).unwrap();
            b.set_no_data_value(Some(-999.)).unwrap();
            b.write(
                (0, 0),
                (2, 2),
                &mut Buffer::new((2, 2), vec![0_i16, 9, 32767, -999]),
            )
            .unwrap();
            ds.close().unwrap();
        } else {
            let mut ds = driver
                .create_with_band_type::<u8, _>(&file, 2, 2, 1)
                .unwrap();
            ds.set_spatial_ref(&SpatialRef::from_epsg(4326).unwrap())
                .unwrap();
            ds.set_geo_transform(&[-51., 0.00027, 0., -19., 0., -0.00027])
                .unwrap();
            ds.rasterband(1)
                .unwrap()
                .write(
                    (0, 0),
                    (2, 2),
                    &mut Buffer::new((2, 2), vec![3_u8, 33, 3, 33]),
                )
                .unwrap();
            ds.close().unwrap();
        }
        let other = if id == AFRICA { BRASIL } else { AFRICA };
        assert!(LocalCover::prepare(&file, other, s.revision(), Default::default()).is_err());
        let chip = LocalCover::prepare(&file, id, s.revision(), Default::default()).unwrap();
        let relative = chip.raster.file.path.clone();
        let layer = s.add_local_cover(chip).unwrap();
        s.add_attribution(&page, crate::art::attribution_tests::spec())
            .unwrap();
        let package = dir.path().join("region.bcarto");
        s.save_package(&package).unwrap();
        drop(s);
        let mut s = crate::Session::open_package(&package).unwrap();
        let saved = s.layer_source(&layer.id).unwrap().unwrap().snapshot;
        let ds = gdal::Dataset::open(package.join(relative)).unwrap();
        let b = ds.rasterband(1).unwrap();
        let raw = b.read_band_as::<u16>().unwrap();
        if id == AFRICA {
            assert_eq!(raw.data(), &[0, 9, 32767, 65535]);
            assert_eq!(b.no_data_value(), Some(65535.));
        } else {
            assert_eq!(raw.data(), &[3, 33, 3, 33]);
            assert!(
                saved
                    .class_legend
                    .as_ref()
                    .unwrap()
                    .classes
                    .iter()
                    .any(|(code, _, name)| *code == 3 && name == "Formação Florestal")
            );
        }
        super::regional::check_print(&mut s, &page, dir.path(), &saved);
    }
}
