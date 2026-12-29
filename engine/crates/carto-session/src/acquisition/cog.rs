//! One metered, conditional COG reader for STAC imagery and 3DEP surveys.
//! Only the scoped native reader sees the VSI path. Every request, including
//! a range requested by a GDAL worker, returns to the job's own context.
use carto_catalog::ResolvedAsset;
use carto_core::Bbox;
use carto_data::terrain::RemoteCog;
use carto_terrain::TerrainReadError;
use std::path::Path;

use super::AcquisitionFailure;
use super::pinned_files::Client;
use super::runner::{StageContext, without_query};
use super::transfer::failure;
use crate::SessionError;
use crate::terrain::TerrainReadControl;

fn verify(reason: impl Into<String>) -> SessionError {
    AcquisitionFailure::Verify {
        reason: reason.into(),
    }
    .into()
}

/// The exact envelope of `rect` (in `from`) mapped into `to`: 33 points on
/// each edge, unpadded. `None` when a point does not map.
pub(crate) fn envelope(rect: Bbox, from: &str, to: &str) -> Option<Bbox> {
    const N: usize = 32;
    let mut points = Vec::with_capacity(4 * (N + 1));
    for i in 0..=N {
        let t = i as f64 / N as f64;
        let x = rect.min_x + t * (rect.max_x - rect.min_x);
        let y = rect.min_y + t * (rect.max_y - rect.min_y);
        points.extend([
            [x, rect.min_y],
            [x, rect.max_y],
            [rect.min_x, y],
            [rect.max_x, y],
        ]);
    }
    let mapped = carto_data::transform_points(&points, from, to);
    let mut out = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for p in mapped {
        let [x, y] = p?;
        out = [out[0].min(x), out[1].min(y), out[2].max(x), out[3].max(y)];
    }
    let bbox = Bbox::new(out[0], out[1], out[2], out[3]);
    bbox.is_valid().then_some(bbox)
}

/// A single conditional range, including the one-byte length probe when
/// HEAD omitted Content-Length. Never retry as an unbounded GET.
fn fetch_range(
    cx: &StageContext<'_>,
    client: &Client<'_>,
    url: &str,
    etag: &str,
    start: u64,
    len: usize,
    total: Option<u64>,
) -> Result<(Vec<u8>, u64), SessionError> {
    let end = start
        .checked_add(len as u64)
        .and_then(|n| n.checked_sub(1))
        .filter(|&end| end >= start && total.is_none_or(|n| end < n))
        .ok_or_else(|| verify("invalid COG interval"))?;
    let request = carto_data::http::HttpRequest {
        range: Some((start, end)),
        if_match: Some(etag),
        ..client.request(cx, url, len)
    };
    let response = client.send_same_origin(cx, request)?;
    let changed = || AcquisitionFailure::Changed {
        location: without_query(url),
    };
    match response.status {
        404 | 410 | 412 | 416 => return Err(changed().into()),
        206 if response.header("etag") == Some(etag) => (),
        206 => return Err(changed().into()),
        _ => return Err(Client::failed(url, &response).into()),
    }
    let prefix = format!("bytes {start}-{end}/");
    let length = response
        .header("content-range")
        .and_then(|value| value.strip_prefix(&prefix))
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|&n| n > end)
        .ok_or_else(|| verify("the COG response did not match the requested interval"))?;
    if total.is_some_and(|n| length != n) {
        return Err(changed().into());
    }
    if response.bytes.len() != len
        || (response.headers.contains_key("content-length")
            && response
                .header("content-length")
                .and_then(|v| v.parse::<usize>().ok())
                != Some(len))
        || (response.headers.contains_key("content-encoding")
            && !response
                .header("content-encoding")
                .is_some_and(|v| v.eq_ignore_ascii_case("identity")))
    {
        return Err(verify("the COG range has an invalid size or encoding"));
    }
    Ok((response.bytes, length))
}

pub(super) fn read<T: Send>(
    cx: &mut StageContext<'_>,
    client: &Client<'_>,
    url: &str,
    control: &TerrainReadControl,
    read_bytes: &mut u64,
    expected_length: Option<u64>,
    read: impl FnOnce(&Path) -> Result<T, SessionError> + Send,
) -> Result<(T, ResolvedAsset, u64), SessionError> {
    let location = without_query(url);
    let probe = client.probe_capped(cx, url, None)?;
    let etag = super::pinned_files::strong(probe.etag.as_deref()).ok_or_else(|| {
        if cx
            .checkpoint
            .is_some_and(|cache| cache.borrow().recorded(url))
        {
            AcquisitionFailure::Changed {
                location: location.clone(),
            }
            .into()
        } else {
            verify(format!(
                "{location} has no strong ETag, so a window of it cannot be read consistently"
            ))
        }
    })?;
    let length = match probe.length {
        Some(n) => n,
        None => fetch_range(cx, client, url, etag, 0, 1, None)?.1,
    };
    if expected_length.is_some_and(|expected| length != expected) {
        return Err(AcquisitionFailure::Changed { location }.into());
    }
    let checkpoint = cx
        .checkpoint
        .map(|cache| {
            let key = cache.borrow_mut().bind(url, etag, length)?;
            Ok::<_, std::io::Error>((cache, key))
        })
        .transpose()
        .map_err(failure)?;
    let before = *read_bytes;
    let mut sha256 = None;
    let window = RemoteCog::with_range_reader(
        etag,
        length,
        control,
        |start, len| {
            let done = read_bytes.saturating_add(len as u64);
            if done > cx.limits().max_download_bytes {
                return Err(AcquisitionFailure::SizeCap {
                    bytes: done,
                    cap: cx.limits().max_download_bytes,
                }
                .into());
            }
            let reused = match &checkpoint {
                Some((cache, key)) => cache
                    .borrow_mut()
                    .reuse(key, start, len as u64)
                    .map_err(failure)?,
                None => None,
            };
            let bytes = if let Some(bytes) = reused {
                bytes
            } else {
                let (bytes, _) = fetch_range(cx, client, url, etag, start, len, Some(length))?;
                if let Some((cache, key)) = &checkpoint {
                    cache
                        .borrow_mut()
                        .store(key, start, &bytes)
                        .map_err(failure)?;
                }
                bytes
            };
            // A tiny GeoTIFF may fit in the first interval. Hash only bytes
            // already in hand. Revisiting evicted blocks never proves coverage.
            if start == 0 && len as u64 == length {
                sha256 = Some(crate::catalog_service::sha256_hex(&bytes));
            }
            *read_bytes = done;
            cx.bytes(done, None)?;
            Ok(bytes)
        },
        |cog| read(Path::new(&cog.vsi_path)),
    );
    let value = window.map_err(|error| match error {
        SessionError::Terrain(TerrainReadError::Cancelled) => SessionError::Cancelled,
        SessionError::Terrain(TerrainReadError::BudgetExceeded { requested, .. }) => {
            AcquisitionFailure::SizeCap {
                bytes: requested,
                cap: cx.limits().max_download_bytes,
            }
            .into()
        }
        SessionError::Terrain(e) => verify(format!("{location}: {e}")),
        other => other,
    })?;
    let asset = ResolvedAsset {
        location,
        bytes: Some(*read_bytes - before),
        sha256,
        etag: probe.etag,
        last_modified: probe.last_modified,
        bbox: None,
        pinned: None,
        item: None,
        published_checksum: None,
    };

    Ok((value, asset, length))
}
