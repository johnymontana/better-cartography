//! Collection 1 pixel review. A prepared read binds one previously returned
//! scene, footprint and purpose. No network address comes from a caller.
use super::*;
use crate::catalog_service::invalid;
use carto_catalog::{
    Area, ClearCoverage, SENTINEL_C1_DATASET, SENTINEL_C1_HOST, SceneAsset, SceneCandidate,
    SceneReadPurpose, SceneReadRequest, SceneReadResult,
};
use carto_data::http::{HttpRequest, partial_hop};
use carto_data::terrain::RemoteCog;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PIXELS: usize = 4_194_304;
const MAX_REQUESTS: usize = 128;
const PREVIEW_EDGE: usize = 512;

pub struct PreparedSceneRead {
    request: SceneReadRequest,
    area: Area,
    scene: SceneCandidate,
    generation: uuid::Uuid,
}

fn refuse(message: &str) -> SessionError {
    invalid("/scene", "unsupported", message)
}

fn checked_asset<'a>(
    scene: &'a SceneCandidate,
    key: &str,
    filename: &str,
) -> Result<&'a SceneAsset, SessionError> {
    let mut choices = scene.assets.iter().filter(|a| a.key == key);
    let asset=choices.next().ok_or_else(||refuse("No requested band or classification mask. Local coverage is unknown. Choose another scene."))?;
    if key != "scl"
        && asset.radiometry.as_ref().is_none_or(|b| {
            b.asset_key != key
                || b.band_index != 1
                || b.data_type != "uint16"
                || !b.scale.is_finite()
                || b.scale <= 0.
                || !b.offset.is_finite()
        })
    {
        return Err(refuse(
            "The reviewed band facts are missing or unsupported. Find scenes again.",
        ));
    }
    let role = if key == "scl" { "info" } else { key };
    let prefix = format!("https://{SENTINEL_C1_HOST}/sentinel-2-c1-l2a/");
    let suffix = format!("/{}/{filename}", scene.item_id);
    if choices.next().is_some()
        || asset.role != role
        || asset.band_index != 1
        || !asset.href.strip_prefix(&prefix).is_some_and(|path| {
            path.ends_with(&suffix)
                && path.split('/').all(|part| {
                    !part.is_empty()
                        && part != "."
                        && part != ".."
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                })
        })
    {
        return Err(refuse(
            "Unapproved asset host or ambiguous Collection 1 band. Recheck the publisher and find scenes again.",
        ));
    }
    Ok(asset)
}

fn assets(
    scene: &SceneCandidate,
    purpose: SceneReadPurpose,
) -> Result<Vec<&SceneAsset>, SessionError> {
    let keys: &[(&str, &str)] = match purpose {
        SceneReadPurpose::ClearCoverage => &[("scl", "SCL.tif")],
        SceneReadPurpose::PreviewBands => &[
            ("red", "B04.tif"),
            ("green", "B03.tif"),
            ("blue", "B02.tif"),
        ],
    };
    keys.iter()
        .map(|(k, f)| checked_asset(scene, k, f))
        .collect()
}

impl crate::Session {
    pub fn prepare_scene_read(
        &self,
        request: SceneReadRequest,
    ) -> Result<PreparedSceneRead, SessionError> {
        let cached = self
            .scene_searches
            .get(SENTINEL_C1_DATASET)
            .filter(|s| !s.search.search_id.is_empty() && s.search.search_id == request.search_id)
            .ok_or_else(|| {
                refuse("Find Collection 1 scenes again before approving a pixel read.")
            })?;
        let search = &cached.search;
        let scene = search
            .candidates
            .iter()
            .find(|c| c.item_id == request.item_id && c.collection == "sentinel-2-c1-l2a")
            .ok_or_else(|| refuse("Choose a returned Collection 1 scene."))?;
        if scene.problem.is_some() || scene.epsg.is_none() {
            return Err(refuse(
                "This scene cannot be verified. Review its metadata and choose a usable scene.",
            ));
        }
        // Reject the entire request before reading any one of its assets.
        assets(scene, request.purpose)?;
        let crate::catalog::Frozen::Area(area) = self.freeze_area(request.area.clone())? else {
            return Err(refuse(
                "The requested area cannot be frozen. Choose a smaller view.",
            ));
        };
        if search.area_key != crate::stac::area_key(&area) {
            return Err(refuse(
                "The area changed. Find scenes again before reading pixels.",
            ));
        }
        Ok(PreparedSceneRead {
            request,
            scene: scene.clone(),
            area,
            generation: cached.generation,
        })
    }

    /// Only a successful in-process read can supply this evidence.
    pub fn finish_scene_read(
        &mut self,
        read: VerifiedSceneRead,
    ) -> Result<SceneReadResult, SessionError> {
        let result = read.result;
        let current = self.prepare_scene_read(result.request.clone())?;
        if read.generation != current.generation || read.revision != current.area.frozen_at_revision
        {
            return Err(refuse(
                "The search or document changed. Review the scene again.",
            ));
        }
        let cache = self
            .scene_searches
            .get_mut(SENTINEL_C1_DATASET)
            .ok_or_else(|| refuse("Find scenes again."))?;
        if let Some(keys) = read.preview_keys {
            cache.previews.insert(result.request.item_id.clone(), keys);
        }
        if let Some(coverage) = &result.coverage {
            let search = &mut cache.search;
            let candidate = search
                .candidates
                .iter_mut()
                .find(|c| c.item_id == result.request.item_id)
                .ok_or_else(|| refuse("The scene changed."))?;
            candidate.coverage = Some(coverage.clone());
            search
                .candidates
                .sort_by(carto_catalog::compare_scene_coverage);
        }
        Ok(result)
    }
}

pub struct VerifiedSceneRead {
    result: SceneReadResult,
    generation: uuid::Uuid,
    revision: u64,
    preview_keys: Option<[String; 3]>,
}

struct BandRevision {
    etag: String,
    length: u64,
}

/// Grid-centre, even-odd scan conversion for projected polygon rings. This
/// handles holes and disjoint pieces without sampling the bounding box as
/// if it were the trail or polygon. Bound the work before reading a byte.
fn footprint(grid: &Grid, area: &Area) -> Result<Vec<bool>, SessionError> {
    let size = grid.width.saturating_mul(grid.height);
    if size > MAX_PIXELS {
        return Err(refuse(
            "Pixel review supports up to 4,194,304 cells at 10 m. Narrow the area.",
        ));
    }
    let (_, rings) = carto_data::Database::open_in_memory()?
        .lonlat_shape_in_crs(&crate::catalog_area::clip_shape_wkt(area), &grid.crs)?
        .ok_or_else(|| refuse("The projected footprint is empty."))?;
    if rings
        .iter()
        .map(Vec::len)
        .sum::<usize>()
        .saturating_mul(grid.height)
        > 32_000_000
    {
        return Err(refuse(
            "The footprint is too complex. Simplify it or use a smaller area.",
        ));
    }
    let mut included = vec![false; size];
    let mut xs = Vec::new();
    for (y, row) in included.chunks_exact_mut(grid.width).enumerate() {
        let py = grid.origin[1] - (y as f64 + 0.5) * grid.resolution;
        xs.clear();
        for ring in &rings {
            for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
                if (a[1] > py) != (b[1] > py) {
                    xs.push(a[0] + (py - a[1]) * (b[0] - a[0]) / (b[1] - a[1]));
                }
            }
        }
        xs.sort_by(f64::total_cmp);
        if !xs.len().is_multiple_of(2) {
            return Err(refuse("The projected footprint does not close."));
        }
        let col = |x: f64| {
            (((x - grid.origin[0]) / grid.resolution - 0.5).ceil() as usize).min(grid.width)
        };
        for span in xs.chunks_exact(2) {
            row[col(span[0])..col(span[1])].fill(true);
        }
    }
    if !included.contains(&true) {
        return Err(refuse(
            "No grid centre falls inside this area. Enlarge it and retry.",
        ));
    }
    Ok(included)
}

struct Ranges {
    cancel: Arc<AtomicBool>,
    bytes: u64,
    requests: usize,
}
impl Ranges {
    fn fetch(
        &mut self,
        asset: &SceneAsset,
        start: u64,
        len: usize,
        pin: Option<(&str, u64)>,
    ) -> Result<(Vec<u8>, String, u64), SessionError> {
        let end = start
            .checked_add(len as u64)
            .and_then(|v| v.checked_sub(1))
            .ok_or_else(|| refuse("Invalid byte range."))?;
        if len == 0
            || self.bytes.saturating_add(len as u64) > MAX_BYTES
            || self.requests >= MAX_REQUESTS
        {
            return Err(refuse(
                "The 64 MiB or 128-request review limit was reached. Narrow the area.",
            ));
        }
        if self.cancel.load(Ordering::Acquire) {
            return Err(SessionError::Cancelled);
        }
        self.requests += 1;
        let response = partial_hop(
            &HttpRequest {
                url: &asset.href,
                range: Some((start, end)),
                if_match: pin.map(|p| p.0),
                bearer: None,
                limit: len,
                timeout: std::time::Duration::from_secs(15),
            },
            &self.cancel,
        )
        .map_err(|_| {
            if self.cancel.load(Ordering::Acquire) {
                SessionError::Cancelled
            } else {
                refuse("Could not read the requested COG range. Retry this scene.")
            }
        })?;
        let prefix = format!("bytes {start}-{end}/");
        let length = response
            .header("content-range")
            .and_then(|v| v.strip_prefix(&prefix))
            .and_then(|v| v.parse::<u64>().ok())
            .ok_or_else(|| {
                refuse("The publisher did not verify this byte range. Choose another scene.")
            })?;
        let etag = response
            .header("etag")
            .filter(|t| {
                t.len() <= 128
                    && t.starts_with('"')
                    && t.ends_with('"')
                    && t.len() > 2
                    && t[1..t.len() - 1]
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() || b == b'-')
            })
            .ok_or_else(|| refuse("A strong asset ETag is required for review."))?;
        if response.status != 206
            || response.bytes.len() != len
            || end >= length
            || pin.is_some_and(|p| p != (etag, length))
            || asset.published_size.is_some_and(|n| n != length)
        {
            return Err(refuse(
                "The asset changed or did not honor its range. Find scenes again.",
            ));
        }
        self.bytes += len as u64;
        let tag = etag.to_owned();
        Ok((response.bytes, tag, length))
    }

    fn window(
        &mut self,
        asset: &SceneAsset,
        grid: &Grid,
        epsg: u32,
        control: &TerrainReadControl,
    ) -> Result<(Vec<f32>, BandRevision), SessionError> {
        let (_, tag, length) = self.fetch(asset, 0, 1, None)?;
        let mask = asset.key == "scl";
        let (res, kind) = if mask {
            (20.0, "Byte")
        } else {
            (10.0, "UInt16")
        };
        let values = RemoteCog::with_range_reader(
            &tag,
            length,
            control,
            |start, len| {
                self.fetch(asset, start, len, Some((&tag, length)))
                    .map(|v| v.0)
            },
            |cog| -> Result<_, SessionError> {
                let path = Path::new(&cog.vsi_path);
                let reader = carto_data::RasterReader::open_geotiff(path)?;
                let facts = carto_data::raster_crop::geotiff_grid_facts(path)?;
                if facts.bands != 1
                    || facts.band_type.as_deref() != Some(kind)
                    || facts.epsg != Some(epsg)
                    || facts.pixel != Some([res, res])
                    || facts.nodata.is_some_and(|n| {
                        Some(n)
                            != if mask {
                                Some(0.)
                            } else {
                                asset.radiometry.as_ref().and_then(|b| b.nodata)
                            }
                    })
                {
                    return Err(refuse(
                        "The grid does not match the Collection 1 recipe. Inspect its resolution, type and CRS.",
                    ));
                }
                let data = reader.read_window(
                    &grid.crs,
                    grid.extent(),
                    grid.width,
                    grid.height,
                    &[1],
                    Resampling::Nearest,
                    true,
                )?;
                data.bands
                    .into_iter()
                    .next()
                    .ok_or_else(|| refuse("Empty image window."))
            },
        )?;
        Ok((values, BandRevision { etag: tag, length }))
    }
}

fn preview(
    grid: &Grid,
    bands: &[Vec<f32>],
    facts: &[(f64, f64, Option<f64>)],
) -> Result<(String, [[f64; 2]; 3]), SessionError> {
    use base64::Engine as _;
    let cells = grid.width * grid.height;
    if facts.len() != 3 || bands.len() != 3 || bands.iter().any(|b| b.len() != cells) {
        return Err(refuse("RGB windows do not align."));
    }
    let stride = grid.width.max(grid.height).div_ceil(PREVIEW_EDGE);
    let (w, h) = (grid.width.div_ceil(stride), grid.height.div_ceil(stride));
    let mut rgba = vec![0u8; w * h * 4];
    let mut limits = [[f64::INFINITY, f64::NEG_INFINITY]; 3];
    // Styled output uses the entire snapped rectangular delivery grid.
    // Only local clear coverage is restricted to the vector footprint.
    for i in 0..cells {
        if bands
            .iter()
            .zip(facts)
            .any(|(b, f)| !b[i].is_finite() || f.2 == Some(f64::from(b[i])))
        {
            continue;
        }
        let (x, y) = (i % grid.width, i / grid.width);
        let j = ((y / stride) * w + (x / stride)) * 4;
        for (c, band) in bands.iter().enumerate() {
            let v = reflectance(band[i], facts[c].0, facts[c].1);
            limits[c][0] = limits[c][0].min(f64::from(v));
            limits[c][1] = limits[c][1].max(f64::from(v));
            // Choose one valid pixel per preview cell. Never blend channels
            // from different samples or alter the analytical range.
            if rgba[j + 3] == 0 {
                rgba[j + c] = display_channel(v, [0., 0.3]);
            }
        }
        rgba[j + 3] = 255;
    }
    if !limits[0][0].is_finite() {
        return Err(refuse("No valid RGB samples inside this area."));
    }
    let mut data = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut data, w as u32, h as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut out = encoder
            .write_header()
            .map_err(|_| refuse("Cannot prepare the preview."))?;
        out.write_image_data(&rgba)
            .map_err(|_| refuse("Cannot encode the preview."))?;
    }
    Ok((
        base64::engine::general_purpose::STANDARD.encode(data),
        limits,
    ))
}

impl PreparedSceneRead {
    pub fn run(self, cancel: Arc<AtomicBool>) -> Result<VerifiedSceneRead, SessionError> {
        let control = TerrainReadControl::with_cancellation(MAX_BYTES, cancel.clone())?;
        if cancel.load(Ordering::Acquire) {
            return Err(SessionError::Cancelled);
        }
        let grid = composite_grid(&self.area.bounds, 10.)?;
        if grid.width.saturating_mul(grid.height) > MAX_PIXELS {
            return Err(refuse(
                "Pixel review supports up to 4,194,304 cells at 10 m. Narrow the area.",
            ));
        }
        let mut ranges = Ranges {
            cancel,
            bytes: 0,
            requests: 0,
        };
        let sources = assets(&self.scene, self.request.purpose)?;
        let epsg = self.scene.epsg.ok_or_else(|| refuse("Scene has no CRS."))?;
        let mut result = SceneReadResult {
            request: self.request,
            bytes_read: 0,
            coverage: None,
            preview_png: None,
            band_ranges: None,
        };
        let mut preview_keys = None;
        match result.request.purpose {
            SceneReadPurpose::ClearCoverage => {
                let inside = footprint(&grid, &self.area)?;
                let (classes, revision) = ranges.window(sources[0], &grid, epsg, &control)?;
                result.coverage = Some(
                    ClearCoverage::from_scl(
                        crate::stac::area_key(&self.area),
                        self.scene.item_id.clone(),
                        revision.etag,
                        ranges.bytes,
                        &classes,
                        &inside,
                    )
                    .map_err(refuse)?,
                );
            }
            SceneReadPurpose::PreviewBands => {
                let mut bands = Vec::with_capacity(3);
                let mut keys: [String; 3] = Default::default();
                for (asset, key) in sources.iter().zip(&mut keys) {
                    let (pixels, revision) = ranges.window(asset, &grid, epsg, &control)?;
                    *key = preview_key(&asset.href, &revision.etag, revision.length);
                    bands.push(pixels);
                }
                let facts = sources
                    .iter()
                    .filter_map(|a| a.radiometry.as_ref())
                    .map(|b| (b.scale, b.offset, b.nodata))
                    .collect::<Vec<_>>();
                let (png, limits) = preview(&grid, &bands, &facts)?;
                result.preview_png = Some(png);
                result.band_ranges = Some(limits);
                preview_keys = Some(keys);
            }
        }
        if ranges.cancel.load(Ordering::Acquire) {
            return Err(SessionError::Cancelled);
        }
        result.bytes_read = ranges.bytes;
        Ok(VerifiedSceneRead {
            result,
            generation: self.generation,
            revision: self.area.frozen_at_revision,
            preview_keys,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sentinel_c1_preview_uses_export_scaling_before_stretch() {
        assert!((reflectance(2000., 0.0001, -0.1) - 0.1).abs() < 1e-6);
        assert_eq!(
            display_channel(reflectance(2000., 0.0001, -0.1), [0., 0.3]),
            85
        );
        let a = GeographicBounds {
            west: -105.3,
            south: 40.,
            east: -105.28,
            north: 40.02,
        };
        let mut grid = composite_grid(&a, 10.).unwrap();
        grid.width = 2;
        grid.height = 1;
        let (png, stats) = preview(
            &grid,
            &[vec![2000., 65535.], vec![1000., 0.], vec![3000., 0.]],
            &[(0.0001, -0.1, Some(0.)); 3],
        )
        .unwrap();
        assert!(png.starts_with("iVBOR"));
        let (_, changed) = preview(
            &grid,
            &vec![vec![2000., 65535.]; 3],
            &[(0.0001, 0., Some(65535.)); 3],
        )
        .unwrap();
        assert!((changed[0][0] - 0.2).abs() < 1e-6 && changed[0][0] == changed[0][1]);
        assert!((stats[0][0] - 0.1).abs() < 1e-6 && (stats[2][1] - 0.2).abs() < 1e-6);
    }

    #[test]
    fn sentinel_c1_refuses_other_hosts_and_stale_review_before_any_pixel_read() {
        use crate::stac::tests::{AREA, serve_api};
        use carto_catalog::AreaKind;
        use carto_testkit::catalog::server::FaultServer;
        let server = FaultServer::start();
        let base = serve_api(&server);
        let mut session = crate::Session::new("Clouds");
        session.set_crs("EPSG:4326").unwrap();
        session
            .set_view_extent(Bbox::new(AREA[0], AREA[1], AREA[2], AREA[3]))
            .unwrap();
        let description = session.catalog_describe_service(&base).unwrap();
        let mut search = session
            .catalog_stac_search(carto_catalog::SceneSearchRequest {
                dataset_id: description.datasets[0].id.clone(),
                area: AreaKind::MapExtent,
                datetime: None,
                max_cloud: None,
                limit: None,
            })
            .unwrap();
        assert_eq!(search.requests, 2);
        let before = server.requests().len();
        let _offline = carto_data::http::NetworkDenied::enter();
        search.dataset_id = SENTINEL_C1_DATASET.into();
        let mut earlier = search.candidates[0].clone();
        let mut later = search.candidates.last().unwrap().clone();
        for row in [&mut earlier, &mut later] {
            row.collection = "sentinel-2-c1-l2a".into();
            row.problem = None;
            row.assets = vec![SceneAsset {
                radiometry: None,
                key: "scl".into(),
                role: "info".into(),
                band_index: 1,
                href: format!(
                    "https://{SENTINEL_C1_HOST}/sentinel-2-c1-l2a/32/T/ABC/2026/07/{}/SCL.tif",
                    row.item_id
                ),
                media_type: None,
                published_size: None,
                published_checksum: None,
            }];
        }
        earlier.cloud_cover = Some(2.);
        later.cloud_cover = Some(78.);
        let mut no_mask = search.candidates[1].clone();
        no_mask.assets.clear();
        no_mask.collection = earlier.collection.clone();
        search.candidates = vec![earlier.clone(), later.clone(), no_mask.clone()];
        let request = |row: &SceneCandidate| SceneReadRequest {
            search_id: search.search_id.clone(),
            item_id: row.item_id.clone(),
            purpose: SceneReadPurpose::ClearCoverage,
            area: AreaKind::MapExtent,
        };
        let mut hostile = search.clone();
        hostile.candidates[0].assets[0].href =
            "https://elsewhere.invalid/private?token=secret".into();
        session.catalog_add_scene_search(hostile);
        assert!(session.prepare_scene_read(request(&earlier)).is_err());
        session.catalog_add_scene_search(search.clone());
        assert!(session.prepare_scene_read(request(&no_mask)).is_err());
        // The same day, filters and metadata produce an identical public
        // search id. A result from the previous read still cannot finish.
        let pending = session.prepare_scene_read(request(&earlier)).unwrap();
        session.catalog_add_scene_search(search.clone());
        assert!(
            session
                .finish_scene_read(VerifiedSceneRead {
                    generation: pending.generation,
                    revision: pending.area.frozen_at_revision,
                    preview_keys: None,
                    result: SceneReadResult {
                        request: pending.request,
                        coverage: None,
                        preview_png: None,
                        bytes_read: 32,
                        band_ranges: None,
                    },
                })
                .is_err()
        );
        for (row, classes) in [(&earlier, [9., 9., 4., 9.]), (&later, [4., 6., 4., 9.])] {
            let r = request(row);
            let prepared = session.prepare_scene_read(r.clone()).unwrap();
            let generation = prepared.generation;
            assert!(matches!(
                prepared.run(Arc::new(AtomicBool::new(true))),
                Err(SessionError::Cancelled)
            ));
            let coverage = ClearCoverage::from_scl(
                search.area_key.clone(),
                row.item_id.clone(),
                "etag".into(),
                32,
                &classes,
                &[true; 4],
            )
            .unwrap();
            session
                .finish_scene_read(VerifiedSceneRead {
                    generation,
                    revision: session.revision(),
                    preview_keys: None,
                    result: SceneReadResult {
                        request: r,
                        coverage: Some(coverage),
                        preview_png: None,
                        bytes_read: 32,
                        band_ranges: None,
                    },
                })
                .unwrap();
        }
        let report = session.catalog_scene_evidence(0);
        assert_eq!(report.scenes[0].item_id, later.item_id);
        assert_eq!(report.scenes[0].local_clear_percent, Some(75.));
        assert_eq!(report.scenes[1].local_clear_percent, Some(25.));
        assert_eq!(report.scenes[2].local_clear_percent, None);
        check_mask_provenance(&mut session, &later.item_id);
        session.set_view_extent(Bbox::new(1., 2., 3., 4.)).unwrap();
        assert!(session.prepare_scene_read(request(&later)).is_err());
        assert_eq!(server.requests().len(), before);
    }

    fn check_mask_provenance(s: &mut crate::Session, item_id: &str) {
        use crate::acquisition::stac_imagery_tests::imagery;
        use carto_catalog::{AreaKind, CredentialRef, PlanRequest};

        let mut request = PlanRequest {
            dataset_id: SENTINEL_C1_DATASET.into(),
            area: AreaKind::MapExtent,
            area_rule: Default::default(),
            clip: true,
            layer_name: None,
            credential: CredentialRef::None,
            zoom: None,
            service_options: imagery(ImageryRequest {
                scenes: vec![item_id.into()],
                ..Default::default()
            }),
            ogc_imagery: None,
        };
        let plan = s.catalog_plan(request.clone()).unwrap();
        assert!(plan.acquirable, "{:?}", plan.blockers);
        let refused = |s: &crate::Session, p: AcquisitionPlan| {
            let Err(error) = s.begin_acquisition(p, Default::default(), Default::default()) else {
                panic!("unverified mask accepted");
            };
            assert!(error.to_string().contains("Check Mask"), "{error}");
        };

        // A plausible count, even with the same footprint, ETag and a
        // recomputed plan id, is not evidence of what was actually read.
        let mut forged = plan.clone();
        let mut edited = plan.service_options.clone().unwrap().imagery.unwrap();
        let scene = &mut edited.selection.as_mut().unwrap().scenes[0];
        let mask = scene.coverage.as_mut().unwrap();
        assert_eq!(mask.clear_percent, Some(75.));
        mask.clear = 4;
        mask.clear_percent = Some(100.);
        forged.service_options = imagery(edited.clone());
        forged.plan_id = forged.expected_id();
        request.service_options = forged.service_options.clone();
        let error = s.catalog_plan(request.clone()).unwrap_err();
        assert!(error.to_string().contains("Check Mask"), "{error}");
        refused(s, forged);

        let mut moved = request.clone();
        moved.service_options = plan.service_options.clone();
        moved.area = AreaKind::CurrentView {
            extent: Bbox::new(10., 50., 10.01, 50.01),
        };
        let error = s.catalog_plan(moved).unwrap_err();
        assert!(error.to_string().contains("Check Mask"), "{error}");

        // A replayed search cannot restore a mask. An ordinary saved scene
        // choice without a coverage claim remains valid.
        let replay = s.scene_searches[SENTINEL_C1_DATASET].search.clone();
        s.catalog_add_scene_search(replay);
        refused(s, plan);
        edited.selection.as_mut().unwrap().scenes[0].coverage = None;
        request.service_options = imagery(edited);
        assert!(s.catalog_plan(request).unwrap().acquirable);
    }
}

#[cfg(test)]
mod pixel_tests;
