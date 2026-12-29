//! Strongly validated, checkpointed GDAL windows shared by STAC imagery and
//! elevation posts. Never infer a source-file digest from a native window.
use carto_catalog::ResolvedAsset;
use carto_data::http::HttpResponse;
use carto_data::terrain::RemoteCog;
use carto_terrain::TerrainReadError;

use super::AcquisitionFailure;
use super::pinned_files::{Client, Probe};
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

/// Servers may reject HEAD even when GET is authorized. Resolve the
/// validator and size via the same strict, bounded reader as the window.
pub(super) fn probe_window(
    cx: &StageContext<'_>,
    client: &Client<'_>,
    url: &str,
) -> Result<Probe, SessionError> {
    let (response, length) = fetch_range(cx, client, url, None, 0, 1, None)?;
    Ok(Probe {
        length: Some(length),
        etag: response.header("etag").map(str::to_owned),
        last_modified: response.header("last-modified").map(str::to_owned),
    })
}

/// A single interval. Only the initial size and validator probe may
/// omit If-Match. Never retry as an unbounded GET.
fn fetch_range(
    cx: &StageContext<'_>,
    client: &Client<'_>,
    url: &str,
    etag: Option<&str>,
    start: u64,
    len: usize,
    total: Option<u64>,
) -> Result<(HttpResponse, u64), SessionError> {
    let end = start
        .checked_add(len as u64)
        .and_then(|n| n.checked_sub(1))
        .filter(|&end| end >= start && total.is_none_or(|n| end < n))
        .ok_or_else(|| verify("invalid COG interval"))?;
    let request = carto_data::http::HttpRequest {
        range: Some((start, end)),
        if_match: etag,
        ..client.request(cx, url, len)
    };
    let response = client.send_partial(cx, request)?;
    let changed = || AcquisitionFailure::Changed {
        location: without_query(url),
    };
    match response.status {
        404 | 410 | 412 | 416 => return Err(changed().into()),
        206 if etag.is_none() || response.header("etag") == etag => (),
        206 => return Err(changed().into()),
        200 => {
            let full = response
                .header("content-length")
                .and_then(|v| v.parse::<u64>().ok())
                .or(total);
            let size = full.map_or_else(|| "an unknown number of".into(), |v| v.to_string());
            return Err(verify(format!(
                "HTTP 200: the provider ignored a {len}-byte range. The full file would require {size} bytes (transfer limit {} bytes). Stopped before accepting the body. Review the source and budget before trying again.",
                cx.limits().max_download_bytes
            )));
        }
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
    Ok((response, length))
}

/// Resolve an omitted HEAD length with a single conditional range.
pub(super) fn window_length(
    cx: &StageContext<'_>,
    client: &Client<'_>,
    url: &str,
    etag: &str,
    length: Option<u64>,
) -> Result<u64, SessionError> {
    match length {
        Some(n) => Ok(n),
        None => Ok(fetch_range(cx, client, url, Some(etag), 0, 1, None)?.1),
    }
}

/// The caller owns the HEAD, native-grid checks and window operation.
pub(super) fn read_window<T: Send>(
    cx: &mut StageContext<'_>,
    client: &Client<'_>,
    url: &str,
    probe: Probe,
    control: &TerrainReadControl,
    read_bytes: &mut u64,
    read: impl FnOnce(&RemoteCog) -> Result<T, SessionError> + Send,
) -> Result<(T, ResolvedAsset, u64), SessionError> {
    let location = without_query(url);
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
    let length = window_length(cx, client, url, etag, probe.length)?;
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
                let (response, _) =
                    fetch_range(cx, client, url, Some(etag), start, len, Some(length))?;
                let bytes = response.bytes;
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
        read,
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
