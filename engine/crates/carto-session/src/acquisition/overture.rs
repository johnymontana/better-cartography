//! The runner of `resolve_release → read_footers → download → verify →
//! clip_write → add_layer`: Overture's partitioned GeoParquet on S3 (#340).
//!
//! - `resolve_release`: intersect the pinned part index with the area,
//!   preflight logical file sizes, then revalidate every part with HEAD.
//! - `read_footers`: use the host HTTP client to stage each header,
//!   trailer and footer. Select row groups using local DuckDB statistics.
//!   Check aggregate metadata and body limits before reading any group.
//! - `download`: fill only selected spans in private sparse files. Each
//!   bounded block must match its approved range, object size and strong
//!   ETag. Explicit Resume repeats the probes and verifies saved blocks.
//!   DuckDB has no network access and reads from these paths only.
//! - `verify`: the staged file has exactly the product's columns, a
//!   GEOMETRY column, and the rows inserted. No digest is recorded: the
//!   staged file is DuckDB's re-encoding, not a published object.
//!
//! `clip_write` then keeps the features whose geometry meets the area, as for
//! every vector provider. The working copy keeps Overture's `id` (GERS) as
//! its feature key and `names.primary` and friends as flat columns.

use std::fs::File;
use std::io::{Seek, SeekFrom, Write};
use std::ops::Range;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::Arc;

use carto_catalog::{
    AcquisitionPlan, Completeness, DatasetDescriptor, GeographicBounds, ResolvedAsset, Stage,
};
use carto_data::http::HttpRequest;
use carto_data::provider_connection::{ParquetFooter, ProviderConnection, bbox_predicate};

use super::AcquisitionFailure;
use super::checkpoint::require_space;
use super::pinned_files::{Client, strong};
use super::runner::{AcquisitionRunner, Delivered, StageContext, without_query};
use super::transfer::failure;
use crate::SessionError;

pub(crate) struct OvertureRunner;

/// The leading clause of what an Overture add delivers: the plan states it
/// before the add (#779), the snapshot appends the bytes read.
pub(crate) const OVERTURE_DELIVERED_CLAUSE: &str = "source features as published, not generalized";

/// The staging table the provider connection collects rows in.
const STAGED: &str = "staged";

/// Only catalog declarations supply SQL identifiers. Read nested leaves
/// without their siblings. Flat aliases preserve the public field names.
pub(super) fn projection<'a>(
    descriptor: &'a DatasetDescriptor,
    options: Option<&carto_catalog::OvertureOptions>,
) -> Result<(String, Vec<&'a str>), SessionError> {
    if !matches!(
        descriptor.product.as_str(),
        "places"
            | "buildings"
            | "transportation"
            | "water"
            | "land_use"
            | "divisions"
            | "building_parts"
            | "connectors"
            | "addresses"
    ) {
        return Err(AcquisitionFailure::ProviderUnavailable {
            owner: "#58".into(),
        }
        .into());
    }
    let names: Vec<_> = descriptor
        .columns
        .iter()
        .filter(|c| options.is_none_or(|o| o.fields.contains(&c.name)))
        .map(|c| c.name.as_str())
        .collect();
    if names.first() != Some(&"id") || names.last() != Some(&"geometry") {
        return Err(AcquisitionFailure::Verify {
            reason: "Overture needs both the feature key and geometry.".into(),
        }
        .into());
    }
    let select = names
        .iter()
        .map(|name| {
            let flat = carto_data::quote_ident(name);
            if let Some((root, leaf)) = name.split_once('.') {
                format!(
                    "{}.{} AS {flat}",
                    carto_data::quote_ident(root),
                    carto_data::quote_ident(leaf)
                )
            } else {
                flat
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    Ok((select, names))
}

/// Combine adjacent selected leaves but never fetch the gaps, nested
/// siblings, provenance lists or unselected attributes between them.
fn project_group(columns: &[String], chunks: &[Range<u64>], expected: &[&str]) -> Vec<Range<u64>> {
    let mut spans: Vec<Range<u64>> = Vec::new();
    for (name, range) in columns.iter().zip(chunks) {
        if !matches!(
            name.as_str(),
            "bbox.xmin" | "bbox.xmax" | "bbox.ymin" | "bbox.ymax"
        ) && !expected.contains(&name.as_str())
        {
            continue;
        }
        if let Some(last) = spans.last_mut()
            && last.end == range.start
        {
            last.end = range.end;
        } else {
            spans.push(range.clone());
        }
    }
    spans
}

/// Stable across part order, row ids, file encodings and save/reopen.
/// Hash the column sequence, then fixed-width per-row digests ordered by
/// feature key. The NULL marker is not a valid hexadecimal digest.
pub(super) fn subset_checksum(
    db: &carto_data::Database,
    table: &str,
    geometry: &str,
    fields: &[String],
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<String, SessionError> {
    use carto_data::quote_ident;
    use sha2::{Digest, Sha256};
    let invalid = || -> SessionError {
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            SessionError::Cancelled
        } else {
            AcquisitionFailure::Verify {
                reason: "Could not verify the portable Overture subset and its selected fields."
                    .into(),
            }
            .into()
        }
    };
    if !(2..=32).contains(&fields.len())
        || fields.first().is_none_or(|n| n != "id")
        || fields.last().is_none_or(|n| n != "geometry")
        || fields.iter().any(|n| {
            n.len() > 64
                || !n
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._".contains(&b))
        })
    {
        return Err(invalid());
    }
    let columns = fields
        .iter()
        .map(|name| {
            let value = if name == "geometry" {
                format!("system.main.ST_AsWKB({})", quote_ident(geometry))
            } else {
                format!("system.main.encode(CAST({} AS VARCHAR))", quote_ident(name))
            };
            format!("coalesce(system.main.sha256({value}), system.main.repeat('-',64))")
        })
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT system.main.sha256(system.main.concat({columns}))         FROM {} ORDER BY id",
        quote_ident(table)
    );
    let mut digest = Sha256::new();
    digest.update(serde_json::to_vec(fields)?);
    let mut query = db.conn().prepare(&sql).map_err(|_| invalid())?;
    let mut rows = query.query([]).map_err(|_| invalid())?;
    while let Some(row) = rows.next().map_err(|_| invalid())? {
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return Err(SessionError::Cancelled);
        }
        digest.update(row.get::<_, String>(0).map_err(|_| invalid())?.as_bytes());
    }
    Ok(format!("{:x}", digest.finalize()))
}

/// Bound sparse offsets independently of the transfer budget. The reviewed
/// indexes contain parts below 2 GiB, including the mixed Water theme.
const MAX_PART: u64 = 2 * 1024 * 1024 * 1024;
const MAX_LOGICAL: u64 = 16 * 1024 * 1024 * 1024;
const HEADER: u64 = 4;
const TRAILER: u64 = 8;

struct Part {
    url: String,
    path: PathBuf,
    bytes: u64,
    etag: String,
    asset: Option<String>,
    last_modified: Option<String>,
    bbox: Option<GeographicBounds>,
    selected: Vec<Range<u64>>,
    rows: Vec<Range<u64>>,
    groups: usize,
}

struct Download {
    done: u64,
    total: u64,
}

fn within(bytes: u64, cap: u64) -> Result<(), SessionError> {
    if bytes > cap {
        return Err(AcquisitionFailure::SizeCap { bytes, cap }.into());
    }
    Ok(())
}

fn preflight(candidates: &[&ResolvedAsset]) -> Result<(), SessionError> {
    if candidates.len() > carto_catalog::MAX_CHECKPOINT_ASSETS {
        return Err(AcquisitionFailure::Verify {
            reason: "Too many Overture parts for one transfer. Choose a smaller area.".into(),
        }
        .into());
    }
    let mut logical = 0;
    for pinned in candidates {
        let bytes = pinned.bytes.unwrap_or_default();
        if bytes <= HEADER + TRAILER || strong(pinned.etag.as_deref()).is_none() {
            return Err(AcquisitionFailure::Verify {
                reason: "Overture needs a reviewed part size and strong ETag.".into(),
            }
            .into());
        }
        within(bytes, MAX_PART)?;
        logical += bytes;
    }
    within(logical, MAX_LOGICAL)
}

/// On a volume without sparse files, seeking to the footer could allocate
/// every skipped byte. Test one small hole on the actual staging volume
/// before the first HTTP request. No large seek is attempted on failure.
fn check_sparse_staging(cx: &StageContext<'_>) -> Result<(), SessionError> {
    const PROBE: u64 = 1024 * 1024;
    require_space(cx.staging(), PROBE).map_err(failure)?;
    let probe = tempfile::tempfile_in(cx.staging()).map_err(failure)?;
    probe.set_len(PROBE).map_err(failure)?;
    if probe.metadata().map_err(failure)?.blocks() >= PROBE / 512 {
        return Err(AcquisitionFailure::Verify {
            reason: "Overture needs a staging volume with sparse file support.".into(),
        }
        .into());
    }
    Ok(())
}

impl AcquisitionRunner for OvertureRunner {
    fn stages(&self) -> &'static [Stage] {
        &[
            Stage::ResolveRelease,
            Stage::ReadFooters,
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
    ) -> Result<Delivered, SessionError> {
        let (select, expected) = projection(descriptor, plan.overture_options())?;
        let split = plan.overture_options().is_some_and(|o| o.split);
        let bounds = plan.area.bounds;
        let area = [bounds.west, bounds.south, bounds.east, bounds.north];
        let client = Client {
            credential: &plan.credential,
        };

        // resolve_release: the pinned parts that can hold the area.
        cx.enter(Stage::ResolveRelease)?;
        let candidates: Vec<&ResolvedAsset> = descriptor
            .part_index
            .iter()
            .filter(|a| a.bbox.is_none_or(|b| b.meets(&bounds)))
            .collect();
        let total_parts = descriptor.part_index.len();
        if total_parts == 0 {
            return Err(AcquisitionFailure::Verify {
                reason: "No reviewed part index for this edition. Check for a catalog update."
                    .into(),
            }
            .into());
        }
        if candidates.is_empty() {
            return Err(AcquisitionFailure::NoFeatures.into());
        }
        preflight(&candidates)?;
        check_sparse_staging(cx)?;
        let mut parts = Vec::with_capacity(candidates.len());
        cx.bytes(0, Some(candidates.len() as u64))?;
        for (done, pinned) in candidates.iter().enumerate() {
            parts.push(resolve(&client, cx, plan, pinned, done)?);
            cx.bytes(done as u64 + 1, Some(candidates.len() as u64))?;
        }

        // No DuckDB query receives an object URL.
        cx.enter(Stage::ReadFooters)?;
        let provider = ProviderConnection::open(Arc::clone(cx.cancel), cx.staging())
            .map_err(|e| provider_error(cx, e))?;
        let limits = cx.limits();
        let cap = limits.max_download_bytes;
        let metadata_cap =
            carto_catalog::TransferBudget::for_limits(cap, limits.chunk_bytes as u64)
                .metadata_bytes
                .min(cap);
        let mut metadata = 0;
        let mut read = 0;
        let mut selected = 0;
        for part in &mut parts {
            let footer_bytes = part.stage_metadata(&client, cx, metadata, metadata_cap)?;
            read += footer_bytes + TRAILER;
            metadata += footer_bytes + TRAILER + HEADER;
            let footer = provider
                .parquet_footer(&part.path)
                .map_err(|e| provider_error(cx, e))?;
            check_geo(&part.url, &footer, descriptor, part.bbox)?;
            let missing: Vec<&str> = descriptor
                .columns
                .iter()
                .map(|c| c.name.as_str())
                .filter(|c| !footer.columns.iter().any(|f| f == c))
                .collect();
            if !missing.is_empty() {
                return Err(AcquisitionFailure::Verify {
                    reason: format!(
                        "{}: release {} has no {} column; the descriptor is out of date",
                        without_query(&part.url),
                        plan.release.id,
                        missing.join(", ")
                    ),
                }
                .into());
            }
            part.groups = footer.row_groups.len();
            let mut previous = HEADER;
            let mut first_row = 0;
            for group in &footer.row_groups {
                let end = group.offset.saturating_add(group.bytes);
                if group.offset < previous
                    || group.bytes == 0
                    || end > part.bytes - TRAILER - footer_bytes
                {
                    return Err(AcquisitionFailure::Verify {
                        reason: "Invalid or overlapping Overture row group spans.".into(),
                    }
                    .into());
                }
                previous = end;
                // A row group without bbox statistics cannot be ruled out.
                if group.bbox.is_none_or(|b| b.intersects(area)) {
                    for span in project_group(&footer.columns, &group.chunks, &expected) {
                        selected += span.end - span.start;
                        part.selected.push(span);
                    }
                    part.rows.push(first_row..first_row + group.rows);
                }
                first_row += group.rows;
            }
            cx.bytes(read, None)?;
        }
        cx.bytes(read, Some(read))?;
        within(metadata + selected, cap)?;
        // Reserve local spill separately from metered range payloads.
        // Both are bounded and disappear with the private staging tree.
        let spill = selected.min(128 * 1024 * 1024);
        require_space(cx.staging(), selected + spill).map_err(failure)?;
        if spill > 0 {
            provider
                .allow_spill(spill)
                .map_err(|e| provider_error(cx, e))?;
        }

        cx.enter(Stage::Download)?;
        let predicate = bbox_predicate(area).map_err(|e| provider_error(cx, e))?;
        let mut rows = 0u64;
        let mut download = Download {
            done: 0,
            total: selected,
        };
        cx.bytes(0, Some(selected))?;
        for part in parts.iter().filter(|p| !p.selected.is_empty()) {
            let mut file = File::options()
                .write(true)
                .open(&part.path)
                .map_err(failure)?;
            for span in &part.selected {
                file.seek(SeekFrom::Start(span.start)).map_err(failure)?;
                part.read(&client, cx, span.clone(), &mut file, Some(&mut download))?;
            }
            drop(file);
            if split {
                for group in &part.rows {
                    let mut first = group.start;
                    while first < group.end {
                        let last = first.saturating_add(32_768).min(group.end);
                        let copied = provider
                            .copy_partition_into(
                                &part.path,
                                &select,
                                &predicate,
                                STAGED,
                                first..last,
                            )
                            .map_err(|e| provider_error(cx, e))?;
                        rows = rows.saturating_add(copied);
                        first = last;
                    }
                }
            } else {
                let count = provider
                    .copy_rows_into(&part.path, &select, &predicate, STAGED)
                    .map_err(|e| provider_error(cx, e))?;
                rows = rows.saturating_add(count);
            }
            std::fs::remove_file(&part.path).map_err(failure)?;
        }
        if rows == 0 {
            return Err(AcquisitionFailure::NoFeatures.into());
        }
        let unique = provider
            .deduplicate_seams(STAGED)
            .map_err(|e| provider_error(cx, e))?;
        let file = cx.staging().join(format!("{}.parquet", descriptor.product));
        provider
            .export_parquet(STAGED, &file)
            .map_err(|e| provider_error(cx, e))?;

        // verify: the columns, the geometry type and the row count.
        cx.enter(Stage::Verify)?;
        let (columns, written) = provider
            .describe_file(&file)
            .map_err(|e| provider_error(cx, e))?;
        drop(provider);
        let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
        if names != expected {
            return Err(AcquisitionFailure::Verify {
                reason: format!(
                    "the staged {} columns are {names:?}, not {expected:?}",
                    descriptor.product
                ),
            }
            .into());
        }
        if !columns
            .last()
            .is_some_and(|c| c.data_type.to_ascii_uppercase().starts_with("GEOMETRY"))
        {
            return Err(AcquisitionFailure::Verify {
                reason: "the staged geometry column is not typed GEOMETRY".into(),
            }
            .into());
        }
        for (column, declared) in columns.iter().zip(
            descriptor
                .columns
                .iter()
                .filter(|c| expected.contains(&c.name.as_str())),
        ) {
            if column.name != "geometry"
                && !column.data_type.eq_ignore_ascii_case(&declared.data_type)
            {
                return Err(AcquisitionFailure::Verify {
                    reason: format!("{}: unexpected type for {}", descriptor.id, declared.name),
                }
                .into());
            }
        }
        if written != unique {
            return Err(AcquisitionFailure::Verify {
                reason: format!("{unique} unique rows were read but {written} were staged"),
            }
            .into());
        }
        cx.bytes(written, Some(written))?;

        let read_parts = parts.len();
        let selected_groups: usize = parts.iter().map(|p| p.rows.len()).sum();
        let groups: usize = parts.iter().map(|p| p.groups).sum();
        // What was read is a detail of the delivery; each asset records the
        // object's size as resolve_release checked it, which with the ETag
        // identifies the part (as a pinned asset does), so a refresh or
        // relink compares like with like.
        let read_bytes = metadata + download.done;
        let delivered_detail = format!(
            "{OVERTURE_DELIVERED_CLAUSE}; {read_bytes} verified bytes including metadata \
             and selected row groups"
        );
        let assets = parts
            .into_iter()
            .map(|p| ResolvedAsset {
                location: without_query(&p.url),
                bytes: Some(p.bytes),
                sha256: None,
                etag: Some(p.etag),
                last_modified: p.last_modified,
                bbox: p.bbox,
                pinned: None,
                published_checksum: None,
                item: None,
            })
            .collect();
        Ok(Delivered {
            lookout: None,
            file,
            assets,
            delivered_detail: Some(delivered_detail),
            delivered_count: Some(written),
            duplicate_ids: Vec::new(),
            transformations: vec![
                format!(
                    "kept row groups whose bbox statistics intersect the area: \
                     {selected_groups} of {groups} row groups in {read_parts} of {total_parts} parts"
                ),
                "kept rows whose bbox intersects the area".into(),
            ],
            completeness: Completeness::Complete,
        })
    }
}

/// `resolve_release` for one part: a HEAD; the pinned size and strong ETag
/// must still hold.
fn resolve(
    client: &Client<'_>,
    cx: &StageContext<'_>,
    plan: &AcquisitionPlan,
    pinned: &ResolvedAsset,
    index: usize,
) -> Result<Part, SessionError> {
    let url = pinned.location.as_str();
    let response = client.send(cx, client.request(cx, url, 0), true)?;
    match response.status {
        200..=299 => {}
        404 | 410 => {
            return Err(AcquisitionFailure::Transport {
                status: Some(response.status),
                message: format!(
                    "A part of Overture {} is missing. The edition may have retired. \
                     Keep any local copy and review available editions in Catalog.",
                    plan.release.id
                ),
            }
            .into());
        }
        500..=599 => {
            return Err(AcquisitionFailure::Transport {
                status: Some(response.status),
                message: "Overture is temporarily unavailable. Retry the same plan later.".into(),
            }
            .into());
        }
        _ => return Err(Client::failed(url, &response).into()),
    }
    let length = response
        .header("content-length")
        .and_then(|v| v.parse::<u64>().ok());
    let changed = || AcquisitionFailure::Changed {
        location: without_query(url),
    };
    let etag = strong(response.header("etag")).ok_or_else(changed)?;
    let bytes = length.ok_or_else(changed)?;
    if pinned.bytes != Some(bytes) || strong(pinned.etag.as_deref()) != Some(etag) {
        return Err(changed().into());
    }
    let asset = cx
        .checkpoint
        .map(|cache| cache.borrow_mut().bind(url, etag, bytes))
        .transpose()
        .map_err(failure)?;
    Ok(Part {
        url: url.to_string(),
        path: cx.staging().join(format!("part-{index}.parquet")),
        bytes,
        etag: etag.to_owned(),
        asset,
        last_modified: response
            .header("last-modified")
            .map(str::to_owned)
            .or_else(|| pinned.last_modified.clone()),
        bbox: pinned.bbox,
        selected: Vec::new(),
        rows: Vec::new(),
        groups: 0,
    })
}

impl Part {
    /// Metadata and data share the same range, validator and checkpoint
    /// rules. The header is verified and charged, but footer progress
    /// continues to count only the footer and its length trailer.
    fn stage_metadata(
        &self,
        client: &Client<'_>,
        cx: &mut StageContext<'_>,
        prior: u64,
        cap: u64,
    ) -> Result<u64, SessionError> {
        within(prior + HEADER + TRAILER, cap)?;
        let mut tail = Vec::new();
        let end = self.bytes - TRAILER;
        self.read(client, cx, end..self.bytes, &mut tail, None)?;
        let length = u64::from(u32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]));
        if &tail[4..] != b"PAR1" || length == 0 || length + HEADER > end {
            return Err(AcquisitionFailure::Verify {
                reason: "Invalid Parquet trailer or footer length.".into(),
            }
            .into());
        }
        within(prior + HEADER + TRAILER + length, cap)?;
        let mut magic = Vec::new();
        self.read(client, cx, 0..HEADER, &mut magic, None)?;
        if magic != b"PAR1" {
            return Err(AcquisitionFailure::Verify {
                reason: "Invalid Parquet signature.".into(),
            }
            .into());
        }
        require_space(cx.staging(), length + HEADER + TRAILER).map_err(failure)?;
        let mut file = File::create_new(&self.path).map_err(failure)?;
        file.write_all(&magic).map_err(failure)?;
        file.seek(SeekFrom::Start(end - length)).map_err(failure)?;
        self.read(client, cx, end - length..end, &mut file, None)?;
        file.write_all(&tail).map_err(failure)?;
        Ok(length)
    }

    fn read(
        &self,
        client: &Client<'_>,
        cx: &mut StageContext<'_>,
        span: Range<u64>,
        writer: &mut impl Write,
        mut download: Option<&mut Download>,
    ) -> Result<(), SessionError> {
        let chunk = (cx.limits().chunk_bytes as u64).clamp(1, carto_catalog::DOWNLOAD_CHUNK_BYTES);
        let mut at = span.start;
        while at < span.end {
            if cx.cancelled() {
                return Err(SessionError::Cancelled);
            }
            let len = chunk.min(span.end - at);
            require_space(cx.staging(), len).map_err(failure)?;
            let block = self.block(client, cx, at, len, download.is_none())?;
            writer.write_all(&block).map_err(failure)?;
            at += len;
            if let Some(progress) = download.as_mut() {
                progress.done += len;
                cx.bytes(progress.done, Some(progress.total))?;
            }
        }
        Ok(())
    }

    fn block(
        &self,
        client: &Client<'_>,
        cx: &StageContext<'_>,
        at: u64,
        len: u64,
        metadata: bool,
    ) -> Result<Vec<u8>, SessionError> {
        let checkpoint = cx.checkpoint.zip(self.asset.as_deref());
        if let Some((cache, key)) = checkpoint
            && let Some(saved) = cache.borrow_mut().reuse(key, at, len).map_err(failure)?
        {
            return Ok(saved);
        }
        let last = at + len - 1;
        let request = HttpRequest {
            range: Some((at, last)),
            if_match: Some(&self.etag),
            ..client.request(cx, &self.url, len as usize)
        };
        let response = client.send_same_origin(cx, request)?;
        if metadata && let Some((cache, _)) = checkpoint {
            cache
                .borrow_mut()
                .metadata_payload(response.bytes.len() as u64)
                .map_err(failure)?;
        }
        if response.status == 412
            || (response.status == 206 && strong(response.header("etag")) != Some(&self.etag))
        {
            return Err(AcquisitionFailure::Changed {
                location: without_query(&self.url),
            }
            .into());
        }
        if response.status != 206 {
            return Err(Client::failed(&self.url, &response).into());
        }
        let expected = format!("bytes {at}-{last}/{}", self.bytes);
        if response.header("content-range") != Some(expected.as_str())
            || response.bytes.len() as u64 != len
            || (response.headers.contains_key("content-length")
                && response
                    .header("content-length")
                    .and_then(|v| v.parse::<u64>().ok())
                    != Some(len))
            || (response.headers.contains_key("content-encoding")
                && !response
                    .header("content-encoding")
                    .is_some_and(|s| s.eq_ignore_ascii_case("identity")))
        {
            return Err(AcquisitionFailure::Verify {
                reason: "Invalid Overture byte range or encoding.".into(),
            }
            .into());
        }
        if let Some((cache, key)) = checkpoint {
            cache
                .borrow_mut()
                .store(key, at, &response.bytes)
                .map_err(failure)?;
        }
        Ok(response.bytes)
    }
}

/// The footer must declare GeoParquet with a WKB `geometry` primary column
/// and the `bbox` covering columns the row groups are chosen by.
fn check_geo(
    url: &str,
    footer: &ParquetFooter,
    descriptor: &DatasetDescriptor,
    pinned: Option<GeographicBounds>,
) -> Result<(), SessionError> {
    let geo = footer.geo.as_ref();
    let primary = geo.and_then(|g| g["primary_column"].as_str());
    let encoding = geo
        .zip(primary)
        .and_then(|(g, p)| g["columns"][p]["encoding"].as_str());
    let has_bbox = ["bbox.xmin", "bbox.xmax", "bbox.ymin", "bbox.ymax"]
        .iter()
        .all(|c| footer.columns.iter().any(|f| f == c));
    if primary != Some("geometry") || !encoding.is_some_and(|e| e.eq_ignore_ascii_case("WKB")) {
        return Err(AcquisitionFailure::Verify {
            reason: format!(
                "{}: not GeoParquet with a WKB geometry column",
                without_query(url)
            ),
        }
        .into());
    }
    // This bundle uses the GeoParquet default CRS (OGC:CRS84). A null CRS
    // denotes unknown coordinates, not the default. Reject incompatible
    // geometries and changed coverage before requesting any row group.
    let geometry = &geo.expect("primary column checked above")["columns"]["geometry"];
    let kinds_match = geometry["geometry_types"].as_array().is_some_and(|kinds| {
        !kinds.is_empty()
            && kinds.iter().all(|kind| {
                matches!(
                    (descriptor.product.as_str(), kind.as_str()),
                    ("places" | "addresses" | "connectors", Some("Point"))
                        | (
                            "buildings" | "building_parts" | "divisions",
                            Some("Polygon" | "MultiPolygon")
                        )
                        | (
                            "land_use" | "water",
                            Some("LineString" | "Polygon" | "MultiPolygon")
                        )
                        | ("water", Some("Point"))
                        | ("transportation", Some("LineString" | "MultiLineString"))
                )
            })
    });
    let bounds = serde_json::from_value::<[f64; 4]>(geometry["bbox"].clone()).ok();
    let matches_bounds = pinned.is_some_and(|b| bounds == Some([b.west, b.south, b.east, b.north]));
    if !kinds_match || !matches_bounds || geometry.get("crs").is_some() {
        return Err(AcquisitionFailure::Verify {
            reason: format!(
                "{}: geometry, bounds or CRS differs from the reviewed edition",
                descriptor.id
            ),
        }
        .into());
    }
    if !has_bbox || !footer.columns.iter().any(|c| c == "id") {
        return Err(AcquisitionFailure::Verify {
            reason: format!(
                "{}: no id column or bbox covering columns",
                without_query(url)
            ),
        }
        .into());
    }
    Ok(())
}

/// DuckDB errors can contain local paths or provider-supplied metadata.
/// Keep both out of the job record and preserve cancellation explicitly.
fn provider_error(cx: &StageContext<'_>, _error: carto_data::DataError) -> SessionError {
    if cx.cancelled() {
        return SessionError::Cancelled;
    }
    AcquisitionFailure::Verify {
        reason:
            "Could not read the staged GeoParquet. Check the reviewed edition and available space."
                .into(),
    }
    .into()
}

#[test]
fn overture_logical_file_preflight_rejects_unknown_and_unbounded_parts() {
    let mut part = carto_catalog::overture_fixture_parts()[0].clone();
    assert!(preflight(&[&part]).is_ok());
    part.bytes = None;
    assert!(preflight(&[&part]).is_err());
    part.bytes = Some(MAX_PART + 1);
    assert!(preflight(&[&part]).is_err());
    part.bytes = Some(MAX_PART);
    assert!(preflight(&[&part; 9]).is_err());
    part.etag = Some("W/\"part-0-1\"".into());
    assert!(preflight(&[&part]).is_err());
}
