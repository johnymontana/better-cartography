//! Federal STAC is inspected only on explicit Find Surveys or Add. The
//! latter repeats the bounded search to reject changed choices or gaps.
use super::pinned_files::Client;
use super::runner::StageContext;
use super::stac_imagery::{Grid, band_window, envelope};
use super::terrain::{StagedTerrainTile, TerrainDelivered, TerrainMosaic, TerrainRunner};
use super::transfer::failure;
use super::{AcquisitionFailure, AcquisitionLimits};
use crate::catalog_service::{Fetch, ServiceFault};
use crate::stac::{ItemSearch, StacClient};
use crate::terrain::TerrainReadControl;
use crate::{Session, SessionError};
use carto_catalog::swiss::{self, Cell, Choice, Survey};
use carto_catalog::{
    AcquisitionPlan, Area, AreaKind, AreaRule, AssetItem, Completeness, CredentialRef,
    DatasetDescriptor, GeographicBounds, PlanRequest, ServiceOptions, StacMode, Stage,
};
use carto_core::Bbox;
use std::sync::atomic::{AtomicBool, Ordering};

const LV95: &str = "EPSG:2056";
const WGS: &str = "EPSG:4326";
const NODATA: f32 = -9999.0;

fn error(text: &str) -> SessionError {
    SessionError::Other(text.into())
}
fn verify(text: &str) -> SessionError {
    AcquisitionFailure::Verify {
        reason: text.into(),
    }
    .into()
}

/// All values, including the two-pixel processing halo, lie on the same
/// exact 0.5 m or 2 m lattice. The 1 km tile boundary belongs to one pixel only.
fn grid(b: GeographicBounds, choice: Choice) -> Result<Grid, SessionError> {
    choice.validate().map_err(|e| error(&e.to_string()))?;
    let smaller = || {
        error(
            "Choose a smaller area in Switzerland or Liechtenstein. Include at most 36 tiles and 16,777,216 cells with the two-cell halo.",
        )
    };
    if !b.is_valid() || b.west < 5.8 || b.east > 10.7 || b.south < 45.6 || b.north > 48.0 {
        return Err(smaller());
    }
    let box_m = envelope(b.to_bbox(), WGS, LV95).ok_or_else(smaller)?;
    let d = choice.spacing.metres();
    let h = swiss::HALO as f64;
    let x = ((box_m.min_x / d).floor() - h) * d;
    let y = ((box_m.max_y / d).ceil() + h) * d;
    let right = ((box_m.max_x / d).ceil() + h) * d;
    let bottom = ((box_m.min_y / d).floor() - h) * d;
    let width = ((right - x) / d) as usize;
    let height = ((y - bottom) / d) as usize;
    if width.saturating_mul(height) > swiss::MAX_PIXELS
        || width == 0
        || height == 0
        || ((right / 1000.).ceil() - (x / 1000.).floor())
            * ((y / 1000.).ceil() - (bottom / 1000.).floor())
            > swiss::MAX_TILES as f64
    {
        return Err(smaller());
    }
    let lonlat = GeographicBounds::from_bbox(
        envelope(Bbox::new(x, bottom, right, y), LV95, WGS).ok_or_else(smaller)?,
    );
    Ok(Grid {
        crs: LV95.into(),
        resolution: d,
        origin: [x, y],
        width,
        height,
        lonlat,
    })
}

fn cells(g: &Grid) -> Vec<Cell> {
    let b = g.extent();
    let mut cells = vec![];
    for east in (b.min_x / 1000.).floor() as u16..(b.max_x / 1000.).ceil() as u16 {
        for north in (b.min_y / 1000.).floor() as u16..(b.max_y / 1000.).ceil() as u16 {
            cells.push(Cell { east, north });
        }
    }
    cells
}

pub(crate) fn offline_options(request: &mut PlanRequest, area: &Area) -> Result<(), SessionError> {
    let options = request.service_options.get_or_insert_with(Default::default);
    let survey = options.survey.get_or_insert_with(Default::default);
    survey
        .choice
        .validate()
        .map_err(|e| error(&e.to_string()))?;
    if !survey.searched {
        let choice = survey.choice;
        *survey = Survey {
            choice,
            ..Default::default()
        };
        if let Ok(grid) = grid(area.bounds, choice) {
            let items = serde_json::from_str::<Vec<_>>(swiss::ALPS_METADATA)?;
            *survey = swiss::select(&cells(&grid), choice, &items, false)
                .map_err(|e| error(&e.to_string()))?;
        }
    }
    Ok(())
}

fn checked_fault(f: ServiceFault) -> SessionError {
    match f {
        ServiceFault::Session(SessionError::Cancelled) => SessionError::Cancelled,
        _ => error(
            "Cannot verify swisstopo STAC metadata. Check the connection and retry Find Surveys.",
        ),
    }
}

// The smoke app searches and adds on different workers. All of its Swiss
// transport must use the same local fixture, even if installation failed.
// Normal builds have neither this setting nor a way to redirect the host.
#[cfg(feature = "mac-smoke")]
static SMOKE_PORT: std::sync::OnceLock<std::num::NonZeroU16> = std::sync::OnceLock::new();

#[cfg(feature = "mac-smoke")]
impl Session {
    pub fn install_swiss_smoke(port: u16) -> Result<(), SessionError> {
        let port = std::num::NonZeroU16::new(port).ok_or_else(|| error("Missing fixture port."))?;
        if SMOKE_PORT.get_or_init(|| port) != &port {
            return Err(error("The Swiss fixture port changed."));
        }
        Ok(())
    }
}

#[cfg(all(feature = "mac-smoke", not(test)))]
fn smoke_route(url: &str) -> Result<String, SessionError> {
    let port = SMOKE_PORT
        .get()
        .ok_or_else(|| error("Missing Swiss fixture."))?;
    let path = url
        .strip_prefix(swiss::HOST)
        .and_then(|path| path.strip_prefix('/'))
        .ok_or_else(|| error("Unexpected Swiss fixture origin."))?;
    Ok(format!("http://127.0.0.1:{port}/{path}"))
}

fn discover(fetch: &mut Fetch<'_>, grid: &Grid, choice: Choice) -> Result<Survey, SessionError> {
    const CAP: usize = 8 * 1024 * 1024;
    let mut remaining = CAP;
    let mut bounded = |url: &str, limit: usize| {
        let refused =
            || error("Invalid or incomplete federal STAC response. Narrow the area or retry.");
        #[cfg(test)]
        let url = tests::route(url);
        #[cfg(all(feature = "mac-smoke", not(test)))]
        let url = smoke_route(url)?;
        #[cfg(any(test, feature = "mac-smoke"))]
        let url = url.as_str();
        let reply = fetch(url, limit.min(remaining))?;
        if reply.status != 200 || reply.headers.contains_key("content-range") {
            return Err(refused());
        }
        remaining = remaining
            .checked_sub(reply.bytes.len())
            .ok_or_else(refused)?;
        Ok(reply)
    };
    let mut client = StacClient::new(swiss::ROOT, StacMode::Api, &mut bounded);
    let (root, _) = client.get(swiss::ROOT).map_err(checked_fault)?;
    let collection = client
        .collection(swiss::COLLECTION)
        .map_err(checked_fault)?;
    if root.get("stac_version").and_then(|v| v.as_str()) != Some("1.0.0")
        || !root
            .get("conformsTo")
            .and_then(|v| v.as_array())
            .is_some_and(|v| {
                v.iter()
                    .any(|v| v == "https://api.stacspec.org/v1.0.0/item-search")
            })
        || collection.get("id").and_then(|v| v.as_str()) != Some(swiss::COLLECTION)
        || collection.get("stac_version").and_then(|v| v.as_str()) != Some("1.0.0")
        || collection.get("license").and_then(|v| v.as_str()) != Some("proprietary")
    {
        return Err(error(
            "The federal STAC version, product or terms changed. Review the provider before adding.",
        ));
    }
    let mut query = ItemSearch::new(swiss::COLLECTION, grid.lonlat);
    query.max_items = 500;
    let search = client.search(&query).map_err(checked_fault)?;
    if search.truncated.is_some()
        || search
            .matched
            .is_some_and(|n| n != search.items.len() as u64)
    {
        return Err(error(
            "Survey coverage is incomplete. Retry Find Surveys over a smaller area.",
        ));
    }
    swiss::select(&cells(grid), choice, &search.items, true).map_err(|e| error(&e.to_string()))
}

/// Host-only. Hold no session lock across an approved network read.
pub struct SwissSearch {
    request: PlanRequest,
    area: Area,
    grid: Grid,
    choice: Choice,
}
impl SwissSearch {
    pub fn run(&self, cancel: &AtomicBool) -> Result<PlanRequest, SessionError> {
        let limits = AcquisitionLimits::default();
        let mut fetch = crate::stac::network_fetch(&limits, cancel);
        let survey = discover(&mut fetch, &self.grid, self.choice)?;
        if cancel.load(Ordering::Acquire) {
            return Err(SessionError::Cancelled);
        }
        let mut request = self.request.clone();
        request.service_options = Some(ServiceOptions {
            water: None,
            overture: None,
            survey: Some(survey),
            imagery: None,
        });
        // The initiating area is frozen. Recheck it when returning to the session.
        Ok(request)
    }
    pub fn area(&self) -> &Area {
        &self.area
    }
}

impl Session {
    pub fn swiss_recipe(area: AreaKind, choice: Choice) -> PlanRequest {
        PlanRequest {
            dataset_id: swiss::ID.into(),
            area,
            layer_name: None,
            service_options: Some(ServiceOptions {
                water: None,
                overture: None,
                survey: Some(Survey {
                    choice,
                    ..Default::default()
                }),
                imagery: None,
            }),
            clip: true,
            area_rule: AreaRule::Intersect,
            credential: CredentialRef::None,
            zoom: None,
            ogc_imagery: None,
        }
    }

    pub fn finish_swiss_search(
        &self,
        area: &Area,
        request: PlanRequest,
    ) -> Result<AcquisitionPlan, SessionError> {
        let plan = self.catalog_plan(request)?;
        if &plan.area != area {
            return Err(error("The area changed. Find Surveys again."));
        }
        Ok(plan)
    }

    pub fn prepare_swiss_search(&self, request: PlanRequest) -> Result<SwissSearch, SessionError> {
        if request.dataset_id != swiss::ID || !request.clip {
            return Err(error(
                "Choose swissALTI3D and crop to the area before requesting surveys.",
            ));
        }
        let plan = self.catalog_plan(request.clone())?;
        let choice = plan
            .service_options
            .and_then(|o| o.survey)
            .unwrap_or_default()
            .choice;
        let grid = grid(plan.area.bounds, choice)?;
        let descriptor = self.catalog_describe(swiss::ID)?;
        if !matches!(descriptor.coverage,carto_catalog::Coverage::Bounds(b) if b.intersects(&plan.area.bounds))
        {
            return Err(error("Outside swissALTI3D coverage. No search was sent."));
        }
        Ok(SwissSearch {
            request,
            area: plan.area,
            grid,
            choice,
        })
    }

    /// Re-open the saved recipe as an independent edition, preserving
    /// the original terrain document, styles and any manual edits.
    pub fn swiss_refresh_request(&self, layer_id: &str) -> Result<PlanRequest, SessionError> {
        let source = self
            .project
            .layer(Self::parse_id(layer_id)?)
            .and_then(|l| l.source.as_ref());
        let Some(carto_core::LayerSource::Catalog { snapshot }) = source else {
            return Err(error("Choose an imported swissALTI3D layer."));
        };
        let snapshot: carto_catalog::SourceSnapshot = serde_json::from_value(snapshot.clone())?;
        let Some(survey) = snapshot.survey.filter(|_| snapshot.dataset_id == swiss::ID) else {
            return Err(error("This layer has no saved swissALTI3D recipe."));
        };
        Ok(PlanRequest {
            layer_name: Some(format!(
                "swissALTI3D · refreshed from {}",
                snapshot.retrieved_on
            )),
            ..Self::swiss_recipe(
                AreaKind::Place {
                    name: "Saved swissALTI3D bounds".into(),
                    provider: "manual".into(),
                    bounds: snapshot.requested_area.bounds,
                },
                survey.choice,
            )
        })
    }
}

pub(crate) struct SwissRunner;

fn source_box(cell: Cell) -> Bbox {
    let (x, y) = (f64::from(cell.east) * 1000., f64::from(cell.north) * 1000.);
    Bbox::new(x, y, x + 1000., y + 1000.)
}

fn window(grid: &Grid, cell: Cell) -> (Grid, usize, usize) {
    let b = grid.extent();
    let src = source_box(cell);
    let origin = [src.min_x.max(b.min_x), src.max_y.min(b.max_y)];
    let d = grid.resolution;
    let width = ((src.max_x.min(b.max_x) - origin[0]) / d) as usize;
    let height = ((origin[1] - src.min_y.max(b.min_y)) / d) as usize;
    let col = ((origin[0] - b.min_x) / d) as usize;
    let row = ((b.max_y - origin[1]) / d) as usize;
    (
        Grid {
            origin,
            width,
            height,
            ..grid.clone()
        },
        col,
        row,
    )
}

impl TerrainRunner for SwissRunner {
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
        _: &DatasetDescriptor,
        cx: &mut StageContext<'_>,
    ) -> Result<TerrainDelivered, SessionError> {
        cx.enter(Stage::ResolveRelease)?;
        let survey = plan
            .service_options
            .as_ref()
            .and_then(|o| o.survey.as_ref())
            .ok_or_else(|| verify("Review a survey first."))?;
        let grid = grid(plan.area.bounds, survey.choice)?;
        let client = Client {
            credential: &plan.credential,
        };
        cx.enter(Stage::ListTiles)?;
        let mut now = discover(
            &mut |url, limit| {
                let reply = client.send_same_origin(cx, client.request(cx, url, limit))?;
                if let Some(cache) = cx.checkpoint {
                    cache
                        .borrow_mut()
                        .metadata_payload(reply.bytes.len() as u64)
                        .map_err(failure)?;
                }
                Ok(reply)
            },
            &grid,
            survey.choice,
        )?;
        now.searched = survey.searched;
        if now != *survey || now.tiles.is_empty() {
            return Err(AcquisitionFailure::Changed {
                location: "swisstopo survey coverage or checksums. Review Find Surveys again"
                    .into(),
            }
            .into());
        }
        if let Some(cache) = cx.checkpoint {
            let digest = super::checkpoint::digest(serde_json::to_vec(&now)?);
            cache
                .borrow_mut()
                .bind("stac:swissalti3d", &digest, now.tiles.len() as u64)
                .map_err(failure)?;
        }
        cx.bytes(now.tiles.len() as u64, Some(now.tiles.len() as u64))?;
        cx.enter(Stage::Download)?;
        let control = TerrainReadControl::with_cancellation(
            cx.limits()
                .max_download_bytes
                .clamp(1, 2 * 1024 * 1024 * 1024),
            cx.cancel_flag().clone(),
        )?;
        let mut read = 0u64;
        super::checkpoint::require_space(cx.staging(), (grid.width * grid.height * 8) as u64)
            .map_err(failure)?;
        let mut output = vec![NODATA; grid.width * grid.height];
        let mut assets = vec![];
        for tile in &now.tiles {
            let (part, col, row) = window(&grid, tile.cell);
            let url = tile.url(now.choice.spacing);
            #[cfg(test)]
            let url = tests::route(&url);
            #[cfg(all(feature = "mac-smoke", not(test)))]
            let url = smoke_route(&url)?;
            let mut win = band_window(
                cx,
                &client,
                super::stac_imagery::BandSource {
                    url: &url,
                    band_index: 1,
                    preview: None,
                },
                &part,
                &control,
                &mut read,
            )?;
            let f = &win.facts;
            if f.epsg != Some(2056)
                || f.bands != 1
                || f.band_type.as_deref() != Some("Float32")
                || f.pixel != Some([grid.resolution; 2])
                || f.scale.is_some_and(|scale| scale != 1.)
                || f.offset.is_some_and(|offset| offset != 0.)
                || f.extent != Some(source_box(tile.cell))
                || f.nodata != Some(f64::from(NODATA))
                || f.unit
                    .as_deref()
                    .is_some_and(|u| !matches!(u, "m" | "metres" | "metre" | "meter" | "meters"))
                || win.values.len() != part.width * part.height
                || win
                    .asset
                    .sha256
                    .as_ref()
                    .is_some_and(|hash| hash != &tile.checksum[4..])
            {
                return Err(verify(
                    "The production tile changed its grid, datum, elevation type or checksum.",
                ));
            }
            for (j, line) in win.values.chunks_exact(part.width).enumerate() {
                if cx.cancelled() {
                    return Err(SessionError::Cancelled);
                }
                let start = (row + j) * grid.width + col;
                for (dst, v) in output[start..start + part.width].iter_mut().zip(line) {
                    if v.is_finite() && *v != NODATA {
                        if !(-500.0..=5500.).contains(v) {
                            return Err(verify(
                                "Unexpected height outside the Swiss elevation range.",
                            ));
                        }
                        *dst = *v;
                    }
                }
            }
            let item = tile.cell.item(tile.year);
            win.asset.published_checksum = Some(tile.checksum.clone());
            win.asset.item = Some(AssetItem {
                survey: None,
                seamless: None,
                title: Some(tile.file(now.choice.spacing)),
                // STAC datetime identifies the edition. No publication date is supplied.
                published: None,
                updated: None,
                metadata_url: Some(format!(
                    "{}collections/{}/items/{item}",
                    swiss::ROOT,
                    swiss::COLLECTION
                )),
                id: item,
            });
            win.asset.bbox =
                envelope(source_box(tile.cell), LV95, WGS).map(GeographicBounds::from_bbox);
            assets.push(win.asset);
        }
        cx.enter(Stage::Verify)?;
        // The halo alone cannot qualify a missing area for publication.
        let h = swiss::HALO;
        if !output
            .chunks_exact(grid.width)
            .skip(h)
            .take(grid.height - 2 * h)
            .any(|line| line[h..grid.width - h].iter().any(|v| *v != NODATA))
        {
            return Err(verify(
                "No heights inside the requested area. No substitute was added.",
            ));
        }
        let path = cx.staging().join("swissalti3d.tif");
        carto_data::write_float32_geotiff(
            &path,
            grid.width,
            grid.height,
            grid.geo_transform(),
            &carto_data::crs_wkt(LV95)?,
            &output,
            NODATA,
        )?;
        if let Some(cache) = cx.checkpoint {
            cache
                .borrow_mut()
                .staged(std::fs::metadata(&path).map_err(failure)?.len())
                .map_err(failure)?;
        }
        let gaps = now.gaps.iter().map(|c| c.name()).collect::<Vec<_>>();
        let b = grid.extent();
        Ok(TerrainDelivered {
            tiles: vec![StagedTerrainTile {
                cropped: true,
                path,
                cell_bounds: grid.lonlat,
                location: format!("{}collections/{}", swiss::ROOT, swiss::COLLECTION),
            }],
            assets,
            delivered_detail: Some(now.summary()),
            completeness: if gaps.is_empty() {
                Completeness::Complete
            } else {
                Completeness::Partial {
                    missing: gaps.join(", "),
                }
            },
            no_tile: gaps,
            no_tile_why: "no chosen survey at the requested posting",
            transformations: vec![format!(
                "LV95 origin {}, {} · {} × {} at {} m · two-cell halo · LN02 metres · NoData -9999. No vertical conversion or cross-survey interpolation.",
                b.min_x, b.max_y, grid.width, grid.height, grid.resolution
            )],
            encoding: None,
            mosaic: Some(TerrainMosaic {
                horizontal_crs: carto_core::Crs::Epsg { code: 2056 },
                resolution_m: grid.resolution,
                bounds: [b.min_x, b.min_y, b.max_x, b.max_y],
                size: [grid.width as u64, grid.height as u64],
                lonlat: grid.lonlat,
            }),
        })
    }
}

/// The trusted catalog route passes the complete human goal. Do not infer
/// precision from text stripped of numbers by ordinary keyword search.
pub(crate) fn proposal_choice(text: &str, ids: &[String]) -> Result<Option<Choice>, SessionError> {
    use swiss::Spacing;
    let text = text.to_lowercase().replace("0,5", "0.5");
    let terms: Vec<&str> = text
        .split(|c: char| !c.is_alphanumeric() && c != '.')
        .map(|s| s.trim_matches('.'))
        .filter(|s| !s.is_empty())
        .collect();
    let has = |list: &[&str]| terms.iter().any(|w| list.contains(w));
    // Keep unsupported postings on the survey route so "1m" is refused just like "1 m".
    let units = ["metres", "meters", "metre", "meter", "cm", "m"];
    let swiss = has(&["swissalti3d", "swisstopo"])
        || ids.iter().any(|id| id == swiss::ID)
        || (has(&["alpine", "alps", "switzerland", "swiss", "matterhorn"])
            && has(&["terrain", "dtm", "dem", "heights", "elevation"])
            && (has(&["half"])
                || terms.iter().any(|term| {
                    let suffix = term.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
                    units.contains(&suffix)
                })));
    if !swiss {
        return Ok(None);
    }
    let refuse = || {
        crate::catalog::invalid(
            "/text",
            "conflict",
            "Use one swissALTI3D survey year and either 0.5 m or 2 m posting. A half-metre grid does not guarantee half-metre accuracy. No substitute was selected.",
        )
    };
    if ids.iter().any(|id| id != swiss::ID)
        || ids.len() > 1
        || has(&["accuracy", "accurate", "precision", "guarantee"])
        || has(&[
            "copernicus",
            "gebco",
            "3dep",
            "usgs",
            "terrarium",
            "overture",
            "hydrosheds",
            "sentinel",
            "landsat",
        ])
        || text.contains(['=', '/', '@'])
        || has(&["token", "secret", "password", "key", "credential"])
    {
        return Err(refuse());
    }
    let mut year = None;
    let mut spacing = None;
    for (i, word) in terms.iter().enumerate() {
        if word.len() == 4
            && let Ok(y) = word.parse::<u16>()
        {
            if year.replace(y).is_some_and(|old| old != y) {
                return Err(refuse());
            }
            continue;
        }
        let mut number = *word;
        let mut unit = terms.get(i + 1).copied();
        if word.starts_with(|c: char| c.is_ascii_digit())
            && let Some(u) = units.iter().find(|u| word.ends_with(**u))
        {
            number = word.trim_end_matches(*u);
            unit = Some(*u);
        }
        let found = match (number, unit) {
            ("half", _) => Spacing::Half,
            ("50", Some("cm")) => Spacing::Half,
            ("0.5", Some("metres" | "meters" | "metre" | "meter" | "m")) => Spacing::Half,
            ("two" | "2", Some("metres" | "meters" | "metre" | "meter" | "m")) => Spacing::Two,
            (number, Some(unit))
                if (number.parse::<f64>().is_ok()
                    || matches!(number, "one" | "three" | "four" | "five" | "ten"))
                    && units.contains(&unit) =>
            {
                return Err(refuse());
            }
            _ => continue,
        };
        if spacing.replace(found).is_some_and(|old| old != found) {
            return Err(refuse());
        }
    }
    let choice = Choice {
        spacing: spacing.unwrap_or(Spacing::Half),
        year: year.unwrap_or(2024),
        fallback: None,
    };
    choice.validate().map_err(|_| refuse())?;
    Ok(Some(choice))
}

#[cfg(test)]
mod tests;
