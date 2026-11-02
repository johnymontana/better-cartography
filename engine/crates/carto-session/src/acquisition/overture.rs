//! The runner of `resolve_release → read_footers → download → verify →
//! clip_write → add_layer`: Overture's partitioned GeoParquet on S3 (#340).
//!
//! One network mechanism per stage:
//!
//! - `resolve_release`: the descriptor's pinned parts whose GeoParquet bbox
//!   meets the plan's area (none: [`AcquisitionFailure::NoFeatures`] before
//!   any request), one HEAD each through [`carto_data::http`] (progress:
//!   parts probed of parts). A size or strong ETag other than the pinned one
//!   is [`AcquisitionFailure::Changed`]; a 404/410 means the release was
//!   retired: plan again.
//! - `read_footers`: per part, its 8-byte trailer through
//!   [`carto_data::http`] (`If-Match` the pinned ETag), then the footer
//!   through DuckDB's `parquet_metadata()` in an isolated
//!   [`ProviderConnection`] with the bundled `httpfs` (progress: footer
//!   bytes). The row groups whose bbox statistics meet the area are chosen;
//!   their declared bytes above [`AcquisitionLimits::max_download_bytes`]
//!   fail [`AcquisitionFailure::SizeCap`] before anything is downloaded.
//! - `download`: per part, DuckDB reads the chosen row groups' columns
//!   (`read_parquet(…, can_have_nan = false) WHERE bbox …`, which prunes the
//!   others by the same statistics) into a staging table, then exports it as
//!   GeoParquet. Progress is the footer-declared bytes of the chosen row
//!   groups of finished parts: declared, not a measured transfer.
//! - `verify`: the staged file has exactly the product's columns, a
//!   GEOMETRY column, and the rows inserted. No digest is recorded: the
//!   staged file is DuckDB's re-encoding, not a published object.
//!
//! `clip_write` then keeps the features whose geometry meets the area, as for
//! every vector provider. The working copy keeps Overture's `id` (GERS) as
//! its feature key and `names.primary` and friends as flat columns.

use std::sync::Arc;

use carto_catalog::{
    AcquisitionPlan, Completeness, DatasetDescriptor, GeographicBounds, ResolvedAsset, Stage,
};
use carto_data::http::HttpRequest;
use carto_data::provider_connection::{ParquetFooter, ProviderConnection, bbox_predicate};

use super::AcquisitionFailure;
use super::pinned_files::{Client, strong};
use super::runner::{AcquisitionRunner, Delivered, StageContext, without_query};
use crate::SessionError;

pub(crate) struct OvertureRunner;

/// The leading clause of what an Overture add delivers: the plan states it
/// before the add (#779), the snapshot appends the bytes read.
pub(crate) const OVERTURE_DELIVERED_CLAUSE: &str = "source features as published, not generalized";

/// The staging table the provider connection collects rows in.
const STAGED: &str = "staged";

/// The columns the working copy keeps per product, as the provider
/// connection selects them: flat names for nested fields, geometry last.
/// Each list is the descriptor's `columns` (a test checks it).
pub(crate) fn columns_sql(product: &str) -> Option<&'static str> {
    Some(match product {
        "places" => {
            "id, names.primary AS \"names.primary\", taxonomy.primary AS \"taxonomy.primary\", \
             confidence, geometry"
        }
        "buildings" => {
            "id, names.primary AS \"names.primary\", class, height, num_floors, geometry"
        }
        "transportation" => "id, names.primary AS \"names.primary\", subtype, class, geometry",
        _ => return None,
    })
}

/// The output column names of [`columns_sql`].
pub(crate) fn column_names(product: &str) -> Option<Vec<&'static str>> {
    Some(match product {
        "places" => vec![
            "id",
            "names.primary",
            "taxonomy.primary",
            "confidence",
            "geometry",
        ],
        "buildings" => vec![
            "id",
            "names.primary",
            "class",
            "height",
            "num_floors",
            "geometry",
        ],
        "transportation" => vec!["id", "names.primary", "subtype", "class", "geometry"],
        _ => return None,
    })
}

/// The source leaf columns [`columns_sql`] reads, checked in each footer
/// so a schema change fails Verify before any row group is downloaded.
fn source_leaves(product: &str) -> &'static [&'static str] {
    match product {
        "places" => &[
            "id",
            "names.primary",
            "taxonomy.primary",
            "confidence",
            "geometry",
        ],
        "buildings" => &[
            "id",
            "names.primary",
            "class",
            "height",
            "num_floors",
            "geometry",
        ],
        "transportation" => &["id", "names.primary", "subtype", "class", "geometry"],
        _ => &[],
    }
}

/// One part the area meets, as resolve_release and read_footers saw it.
struct Part {
    url: String,
    bytes: u64,
    etag: Option<String>,
    last_modified: Option<String>,
    bbox: Option<GeographicBounds>,
    footer_bytes: u64,
    /// Declared bytes and rows of the chosen row groups.
    selected_bytes: u64,
    selected_groups: usize,
    groups: usize,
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
        let (Some(select), Some(expected)) = (
            columns_sql(&descriptor.product),
            column_names(&descriptor.product),
        ) else {
            return Err(AcquisitionFailure::ProviderUnavailable {
                owner: "#58".into(),
            }
            .into());
        };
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
        if candidates.is_empty() {
            return Err(AcquisitionFailure::NoFeatures.into());
        }
        let mut parts = Vec::with_capacity(candidates.len());
        cx.bytes(0, Some(candidates.len() as u64))?;
        for (done, pinned) in candidates.iter().enumerate() {
            parts.push(resolve(&client, cx, plan, pinned)?);
            cx.bytes(done as u64 + 1, Some(candidates.len() as u64))?;
        }

        // read_footers: the trailer by HTTP, the footer by DuckDB.
        cx.enter(Stage::ReadFooters)?;
        let provider = ProviderConnection::open(Arc::clone(cx.cancel), cx.limits().request_timeout)
            .map_err(|e| provider_error(cx, e))?;
        let mut read = 0u64;
        for part in &mut parts {
            part.footer_bytes = trailer(&client, cx, part)?;
            read += part.footer_bytes + 8;
            let footer = provider
                .parquet_footer(&part.url)
                .map_err(|e| provider_error(cx, e))?;
            check_geo(&part.url, &footer)?;
            let missing: Vec<&str> = source_leaves(&descriptor.product)
                .iter()
                .copied()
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
            for group in &footer.row_groups {
                // A row group without bbox statistics cannot be ruled out.
                if group.bbox.is_none_or(|b| b.intersects(area)) {
                    part.selected_groups += 1;
                    part.selected_bytes += group.bytes;
                }
            }
            cx.bytes(read, None)?;
        }
        cx.bytes(read, Some(read))?;
        let selected: u64 = parts.iter().map(|p| p.selected_bytes).sum();
        let cap = cx.limits().max_download_bytes;
        if selected > cap {
            return Err(AcquisitionFailure::SizeCap {
                bytes: selected,
                cap,
            }
            .into());
        }

        // download: the chosen row groups' columns, part by part.
        cx.enter(Stage::Download)?;
        let predicate = bbox_predicate(area).map_err(|e| provider_error(cx, e))?;
        let mut rows = 0u64;
        let mut done = 0u64;
        cx.bytes(0, Some(selected))?;
        for part in parts.iter().filter(|p| p.selected_groups > 0) {
            rows += provider
                .copy_rows_into(&part.url, select, &predicate, STAGED)
                .map_err(|e| provider_error(cx, e))?;
            done += part.selected_bytes;
            cx.bytes(done, Some(selected))?;
        }
        if rows == 0 {
            return Err(AcquisitionFailure::NoFeatures.into());
        }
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
        if written != rows {
            return Err(AcquisitionFailure::Verify {
                reason: format!("{rows} rows were read but {written} were staged"),
            }
            .into());
        }
        cx.bytes(written, Some(written))?;

        let read_parts = parts.len();
        let selected_groups: usize = parts.iter().map(|p| p.selected_groups).sum();
        let groups: usize = parts.iter().map(|p| p.groups).sum();
        // What was read is a detail of the delivery; each asset records the
        // object's size as resolve_release checked it, which with the ETag
        // identifies the part (as a pinned asset does), so a refresh or
        // relink compares like with like.
        let read_bytes: u64 = parts
            .iter()
            .map(|p| p.footer_bytes + 8 + p.selected_bytes)
            .sum();
        let delivered_detail = format!(
            "{OVERTURE_DELIVERED_CLAUSE}; {read_bytes} bytes declared \
             for the footers and chosen row groups by the parts' footers; not a measured \
             transfer"
        );
        let assets = parts
            .into_iter()
            .map(|p| ResolvedAsset {
                location: without_query(&p.url),
                bytes: Some(p.bytes),
                sha256: None,
                etag: p.etag,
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
) -> Result<Part, SessionError> {
    let url = pinned.location.as_str();
    let response = client.send(cx, client.request(cx, url, 0), true)?;
    match response.status {
        200..=299 => {}
        404 | 410 => {
            return Err(AcquisitionFailure::Transport {
                status: Some(response.status),
                message: format!(
                    "{}: release {} is no longer published on S3; plan again",
                    without_query(url),
                    plan.release.id
                ),
            }
            .into());
        }
        _ => return Err(Client::failed(url, &response).into()),
    }
    let length = response
        .header("content-length")
        .and_then(|v| v.parse::<u64>().ok());
    let etag = response.header("etag").map(str::to_owned);
    let changed = pinned.bytes.is_some_and(|b| length != Some(b))
        || matches!(
            (strong(pinned.etag.as_deref()), strong(etag.as_deref())),
            (Some(a), Some(b)) if a != b
        );
    if changed {
        return Err(AcquisitionFailure::Changed {
            location: without_query(url),
        }
        .into());
    }
    let bytes = length
        .or(pinned.bytes)
        .ok_or_else(|| AcquisitionFailure::Transport {
            status: Some(response.status),
            message: format!("{}: no Content-Length", without_query(url)),
        })?;
    Ok(Part {
        url: url.to_string(),
        bytes,
        etag: etag.or_else(|| pinned.etag.clone()),
        last_modified: response
            .header("last-modified")
            .map(str::to_owned)
            .or_else(|| pinned.last_modified.clone()),
        bbox: pinned.bbox,
        footer_bytes: 0,
        selected_bytes: 0,
        selected_groups: 0,
        groups: 0,
    })
}

/// The footer length from the part's 8-byte trailer (`<u32 LE>PAR1`).
fn trailer(client: &Client<'_>, cx: &StageContext<'_>, part: &Part) -> Result<u64, SessionError> {
    if part.bytes < 12 {
        return Err(AcquisitionFailure::Verify {
            reason: format!("{}: too small to be Parquet", without_query(&part.url)),
        }
        .into());
    }
    let request = HttpRequest {
        range: Some((part.bytes - 8, part.bytes - 1)),
        if_match: strong(part.etag.as_deref()),
        ..client.request(cx, &part.url, 8)
    };
    let response = client.send(cx, request, false)?;
    match response.status {
        206 => {}
        412 => {
            return Err(AcquisitionFailure::Changed {
                location: without_query(&part.url),
            }
            .into());
        }
        _ => return Err(Client::failed(&part.url, &response).into()),
    }
    let tail = &response.bytes;
    if tail.len() != 8 || &tail[4..] != b"PAR1" {
        return Err(AcquisitionFailure::Verify {
            reason: format!(
                "{}: the last 8 bytes are not a Parquet trailer",
                without_query(&part.url)
            ),
        }
        .into());
    }
    let length = u64::from(u32::from_le_bytes([tail[0], tail[1], tail[2], tail[3]]));
    if length + 12 > part.bytes {
        return Err(AcquisitionFailure::Verify {
            reason: format!(
                "{}: a {length}-byte footer in a {}-byte file",
                without_query(&part.url),
                part.bytes
            ),
        }
        .into());
    }
    Ok(length)
}

/// The footer must declare GeoParquet with a WKB `geometry` primary column
/// and the `bbox` covering columns the row groups are chosen by.
fn check_geo(url: &str, footer: &ParquetFooter) -> Result<(), SessionError> {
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

/// A provider-connection failure: Cancel when the job was cancelled (DuckDB
/// was interrupted), else a transport failure naming DuckDB's message.
fn provider_error(cx: &StageContext<'_>, error: carto_data::DataError) -> SessionError {
    if cx.cancelled() {
        return SessionError::Cancelled;
    }
    AcquisitionFailure::Transport {
        status: None,
        message: format!("reading GeoParquet: {error}"),
    }
    .into()
}
