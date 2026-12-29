//! S1M discovery. TNM geographic boxes overlap, even at a simple seam.
//! Join the reviewed NW Albers grid to the current USGS index, then pin
//! the actual layer identity with an independent one-byte range request.
use std::collections::BTreeMap;

use carto_catalog::{
    AssetItem, ElevationCandidate, GeographicBounds, ResolvedAsset, S1M_ALTERNATIVES, S1M_CRS,
    S1M_DATUM, S1M_MAX_TILES, S1M_PIXEL_CAP, S1M_RULE, S1M_SIDE, S1mFootprint, S1mGrid, S1mKind,
    S1mTile, valid_survey_date,
};
use carto_core::Bbox;
use carto_data::s1m::Evidence;
use serde::Deserialize;

use super::PreparedElevationQuery;
use crate::{
    SessionError,
    catalog_service::{Fetch, invalid, sha256_hex},
};

const INDEX: &str =
    "https://index.nationalmap.gov/arcgis/rest/services/USGS_Seamless1m_Index/MapServer/0/query";
const INDEX_LIMIT: usize = 128 * 1024;

pub(crate) fn window(bounds: &GeographicBounds) -> Option<[i32; 4]> {
    let rect = crate::acquisition::project_envelope(
        Bbox::new(bounds.west, bounds.south, bounds.east, bounds.north),
        "EPSG:4326",
        S1M_CRS,
    )?;
    if rect.min_x < -3_000_000.
        || rect.max_x > 3_000_000.
        || rect.min_y < 0.
        || rect.max_y > 4_000_000.
    {
        return None;
    }
    let [w, s, e, n] = [
        rect.min_x.floor() as i32,
        rect.min_y.floor() as i32,
        rect.max_x.ceil() as i32,
        rect.max_y.ceil() as i32,
    ];
    (e > w && n > s && (e - w) as u64 * (n - s) as u64 <= S1M_PIXEL_CAP).then_some([w, s, e, n])
}

fn cells([w, s, e, n]: [i32; 4]) -> Option<BTreeMap<S1mGrid, [i32; 4]>> {
    let mut result = BTreeMap::new();
    for x in w.div_euclid(S1M_SIDE)..=(e - 1).div_euclid(S1M_SIDE) {
        for y in s.div_euclid(S1M_SIDE)..=(n - 1).div_euclid(S1M_SIDE) {
            let west = x * S1M_SIDE;
            let north = (y + 1) * S1M_SIDE;
            result.insert(
                S1mGrid { west, north },
                [
                    w.max(west),
                    s.max(north - S1M_SIDE),
                    e.min(west + S1M_SIDE),
                    n.min(north),
                ],
            );
            if result.len() > S1M_MAX_TILES {
                return None;
            }
        }
    }
    Some(result)
}

pub(crate) fn index_url(base: &str, names: &[String]) -> String {
    let endpoint = if base == carto_catalog::TNM_PRODUCTS_URL {
        INDEX.to_string()
    } else {
        format!("{}/s1m/index", base.trim_end_matches("/api/v1/products"))
    };
    let names = names
        .iter()
        .map(|s| format!("'{s}'"))
        .collect::<Vec<_>>()
        .join(",");
    let filter = super::query_value(&format!("nwcorner in ({names})"));
    format!("{endpoint}?where={filter}&outFields=*&returnGeometry=false&f=json")
}

#[derive(Deserialize)]
struct Listing {
    features: Vec<Row>,
    #[serde(rename = "exceededTransferLimit", default)]
    truncated: bool,
}
#[derive(Deserialize)]
struct Row {
    attributes: Entry,
}
#[derive(Deserialize)]
struct Entry {
    x_nwcorner: i32,
    y_nwcorner: i32,
    nwcorner: String,
    tile: String,
    production_date: String,
    tile_version: u32,
    current: u8,
    spec: u32,
    horiz_crs_epsg: u32,
    vert_crs_epsg: u32,
    horiz_units: String,
    vert_units: String,
    dataset_link: String,
    spatial_metadata_link: Option<String>,
}

fn footprints(
    at: &str,
    rect: [i32; 4],
    fetch: &mut Fetch<'_>,
) -> Result<(Option<String>, Vec<S1mFootprint>), SessionError> {
    let body = match fetch(at, 2 * 1024 * 1024) {
        Ok(reply) if reply.status == 200 => reply.bytes,
        Err(SessionError::Cancelled) => return Err(SessionError::Cancelled),
        _ => return Ok((None, Vec::new())),
    };
    let digest = sha256_hex(&body);
    let Ok(records) = carto_data::s1m::footprints(body, rect) else {
        return Ok((None, Vec::new()));
    };
    let records = records
        .into_iter()
        .map(|f| {
            let kind = match f.evidence {
                Evidence::Lidar => S1mKind::Survey,
                Evidence::Blend => S1mKind::Blend,
                Evidence::BackfillBlend => S1mKind::BackfillBlend,
                Evidence::Interpolation => S1mKind::Interpolated,
                Evidence::Backfill => S1mKind::Backfill,
                Evidence::Unknown => S1mKind::Unknown,
            };
            S1mFootprint {
                kind,
                workunit: f.primary,
                secondary: f.secondary,
                resolution_m: f.resolution,
                quality_level: f.level,
                collected_from: f.start.filter(|s| valid_survey_date(s)),
                collected_through: f.end.filter(|s| valid_survey_date(s)),
                rectangles: f.rectangles,
            }
        })
        .collect();
    Ok((Some(digest), records))
}

pub(super) struct Found {
    pub files: Vec<ResolvedAsset>,
    pub note: String,
    pub blocker: Option<String>,
}

fn blocked(reason: impl AsRef<str>) -> Found {
    Found {
        files: Vec::new(),
        note: String::new(),
        blocker: Some(format!("{} {}", reason.as_ref(), S1M_ALTERNATIVES)),
    }
}

pub(super) fn search(
    p: &PreparedElevationQuery,
    candidates: &mut [ElevationCandidate],
    fetch: &mut Fetch<'_>,
) -> Result<Found, SessionError> {
    if candidates.is_empty() {
        return Ok(blocked("No S1M coverage listed for this area."));
    }
    let Some(windows) = window(&p.area.bounds).and_then(cells) else {
        return Ok(blocked(
            "Choose a smaller area in limited S1M coverage, up to four tiles and 4,194,304 native cells.",
        ));
    };
    let names = windows.keys().map(|g| g.name()).collect::<Vec<_>>();
    let response = fetch(&index_url(&p.api_url, &names), INDEX_LIMIT)?;
    if response.status != 200 {
        return Ok(blocked(
            "USGS tile index unavailable. Check coverage again.",
        ));
    }
    let Ok(list) = serde_json::from_slice::<Listing>(&response.bytes) else {
        return Ok(blocked("USGS tile index has unrecognized metadata."));
    };
    if list.truncated {
        return Ok(blocked("USGS returned an incomplete tile index."));
    }
    let mut source_ids = std::collections::BTreeSet::new();
    let mut chosen = Vec::new();
    let mut files = Vec::new();
    let mut notes = vec![format!("S1M · {S1M_CRS} · {S1M_DATUM}. {S1M_RULE}")];
    for (grid, rect) in windows {
        let name = grid.name();
        let mut rows = list
            .features
            .iter()
            .map(|r| &r.attributes)
            .filter(|e| e.current == 1 && e.nwcorner == name);
        let Some(entry) = rows.next() else {
            return Ok(blocked(format!("No current S1M tile for {name}.")));
        };
        let date = &entry.production_date;
        let location = format!("{}{}", p.prefix, grid.path(date));
        if rows.next().is_some()
            || entry.tile != format!("S1M_{name}")
            || (entry.x_nwcorner, entry.y_nwcorner) != (grid.west, grid.north)
            || (entry.horiz_crs_epsg, entry.vert_crs_epsg) != (6350, 5703)
            || entry.horiz_units != "Meters"
            || entry.vert_units != "Meters"
            || entry.tile_version == 0
            || !valid_survey_date(date)
            || entry.dataset_link != location
        {
            return Ok(blocked(format!(
                "Conflicting generation, datum or location for {name}."
            )));
        }
        let mut matches = candidates
            .iter()
            .enumerate()
            .filter(|(_, c)| c.download_url == location);
        let Some((index, c)) = matches.next() else {
            return Ok(blocked(format!(
                "Current S1M generation for {name} is missing from The National Map."
            )));
        };
        if matches.next().is_some()
            || c.title != format!("S1M {name} {}", date.replace('-', ""))
            || c.format != "GeoTIFF"
            || c.size_bytes.is_none_or(|v| v == 0)
            || !carto_catalog::valid_project_id(&c.source_id)
            || !source_ids.insert(c.source_id.as_str())
        {
            return Ok(blocked(format!("Unverified S1M listing for {name}.")));
        }
        // The search transport only permits bytes=0-0 here. A 200 or weak
        // validator cannot authorize a later range read or a resume.
        let probe = fetch(&location, 1)?;
        let length = probe
            .header("content-range")
            .and_then(|s| s.strip_prefix("bytes 0-0/"))
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|v| *v > 0);
        let etag = probe.header("etag").filter(|s| {
            s.len() <= 256
                && s.len() > 2
                && s.starts_with('"')
                && s.ends_with('"')
                && s[1..s.len() - 1]
                    .bytes()
                    .all(|c| c.is_ascii_graphic() && c != b'"')
        });
        let (Some(length), Some(etag)) = (length, etag) else {
            return Ok(blocked(format!(
                "No verified object length and strong ETag for {name}."
            )));
        };
        if probe.status != 206
            || probe.bytes.len() != 1
            || (probe.headers.contains_key("content-length")
                && probe.header("content-length") != Some("1"))
            || (probe.headers.contains_key("content-encoding")
                && probe.header("content-encoding") != Some("identity"))
        {
            return Ok(blocked(format!(
                "The server did not honor the one-byte S1M range for {name}."
            )));
        }
        let gpkg = format!("{}.gpkg", location.trim_end_matches(".tif"));
        let (digest, records) = if entry.spatial_metadata_link.as_ref() == Some(&gpkg) {
            footprints(&gpkg, rect, fetch)?
        } else {
            (None, Vec::new())
        };
        let tile = S1mTile {
            grid,
            window: rect,
            production_date: date.clone(),
            tile_version: entry.tile_version,
            spec: entry.spec,
            listed_bytes: c.size_bytes.unwrap(),
            verified_bytes: length,
            footprint_sha256: digest,
            footprints: records,
        };
        notes.push(format!(
            "{name} v{} ({date}), {} listed / {length} verified bytes. {}",
            tile.tile_version,
            tile.listed_bytes,
            if tile.footprints.is_empty() {
                "Source quality unknown."
            } else {
                "Source footprints available."
            }
        ));
        files.push(ResolvedAsset {
            location,
            bytes: Some(length),
            sha256: None,
            etag: Some(etag.to_string()),
            last_modified: probe.header("last-modified").map(str::to_string),
            bbox: Some(c.bounds),
            pinned: None,
            item: Some(AssetItem {
                id: c.source_id.clone(),
                title: Some(c.title.clone()),
                published: c.publication_date.clone(),
                updated: c.last_updated.clone(),
                metadata_url: c.metadata_url.clone(),
                survey: None,
                seamless: Some(tile),
            }),
            published_checksum: None,
        });
        chosen.push(index);
    }
    carto_catalog::selected_s1m(&p.prefix, &files)
        .map_err(|e| invalid("/selection", "conflict", e))?;
    for i in chosen {
        candidates[i].selected = true;
    }
    Ok(Found {
        files,
        note: notes.join(" "),
        blocker: None,
    })
}
