//! Verify the same national archive for every selected area. Expose a
//! Shapefile only in the job's private staging directory. Keep the original
//! ZIP and the digest of the downloaded bytes as the source receipt.

use super::runner::{Delivered, StageContext};
use crate::{AcquisitionFailure, PreparedVectorImport, Session, SessionError};
use carto_catalog::{Completeness, DatasetDescriptor, ResolvedAsset, census};
use carto_data::census::CensusZip;
use std::path::Path;

impl Session {
    /// Fixture transport only. Preserve the measured archive and edition.
    pub fn set_catalog_census_base_url(&mut self, base: Option<&str>) -> Result<(), SessionError> {
        let Some(base) = base else {
            self.acquisition_catalog = None;
            return Ok(());
        };
        let provider = census::rebased(base).map_err(|e| SessionError::Other(e.to_string()))?;
        self.replace_catalog_provider(Box::new(provider))
    }
}

fn invalid(reason: &str) -> SessionError {
    AcquisitionFailure::Verify {
        reason: reason.into(),
    }
    .into()
}

fn edition(d: &DatasetDescriptor) -> Result<&'static census::Archive, SessionError> {
    census::archive(&d.id)
        .filter(|a| d.release.id == format!("{}-{}", a.stem(), a.directory_sha256))
        .ok_or_else(|| {
            invalid("This Census edition is unavailable. Review a listed year and product.")
        })
}

pub(super) fn check_size(d: &DatasetDescriptor, length: Option<u64>) -> Result<(), SessionError> {
    if d.provider_id == "census" && length.is_some() && length != Some(edition(d)?.bytes) {
        return Err(invalid(
            "The national Census ZIP size changed. Review the edition again.",
        ));
    }
    Ok(())
}

pub(super) fn prepare(
    file: &Path,
    d: &DatasetDescriptor,
    asset: ResolvedAsset,
    cx: &mut StageContext<'_>,
) -> Result<Delivered, SessionError> {
    let a = edition(d)?;
    let stem = a.stem();
    let zip = CensusZip {
        stem: &stem,
        bytes: a.bytes,
        directory_bytes: a.directory_bytes,
        directory_sha256: &a.directory_sha256,
    };
    let file = zip
        .unpack(
            file,
            &cx.staging().join("census"),
            || cx.cancelled(),
            |total| {
                super::checkpoint::require_space(cx.staging(), total)?;
                if let Some(cache) = cx.checkpoint {
                    cache.borrow_mut().staged(total)?;
                }
                Ok(())
            },
        )
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::Interrupted => SessionError::Cancelled,
            std::io::ErrorKind::InvalidData => invalid(
                "Census ZIP directory, member CRC, size or UTF-8 encoding differs from the reviewed edition.",
            ),
            _ => invalid(
                "Cannot stage the Census Shapefile. Check the scratch budget and available disk space.",
            ),
        })?;
    cx.bytes(a.bytes, Some(a.bytes))?;
    Ok(Delivered {
        firms: None,
        file,
        assets: vec![asset],
        delivered_count: Some(a.features),
        delivered_detail: d.detail.clone(),
        completeness: Completeness::Complete,
        duplicate_ids: Vec::new(),
        lookout: None,
        transformations: vec![
            format!(
                "Read {} national features in NAD83 (EPSG:4269) from {stem}.zip after checking the directory and component checksums.",
                a.features
            ),
            "Retain text GEOID, original attributes and whole-geography ALAND and AWATER in m² even when geometry is clipped.".into(),
        ],
    })
}

pub(super) fn validate(
    d: &DatasetDescriptor,
    prepared: &PreparedVectorImport,
) -> Result<(), SessionError> {
    let a = edition(d)?;
    let Some((table, geometry)) = prepared.table() else {
        return Err(invalid("Missing Census polygon table."));
    };
    let diagnostics = prepared.import_diagnostics();
    if diagnostics.source_crs.as_deref() != Some("EPSG:4269")
        || !diagnostics.warnings.is_empty()
        || !diagnostics.geometry.as_ref().is_some_and(|g| {
            g.retained_rows == a.features
                && g.invalid_geometries == 0
                && g.null_geometries == 0
                && g.empty_geometries == 0
        })
    {
        return Err(invalid(
            "Expected the complete Census edition with valid NAD83 polygons.",
        ));
    }
    let db = prepared.candidate();
    let columns = db.describe(table)?;
    if !columns
        .iter()
        .filter(|c| c.name != geometry)
        .map(|c| (&c.name, &c.data_type))
        .eq(d.columns.iter().map(|c| (&c.name, &c.data_type)))
    {
        return Err(invalid(
            "Census attributes differ from the reviewed schema. GEOID must retain leading zeros.",
        ));
    }
    if !db.census_keys_valid(table, geometry, a.level == "county")? {
        return Err(invalid(
            "Invalid Census polygon, GEOID, FIPS, name, ALAND or AWATER.",
        ));
    }
    if !db.extent(table, geometry)?.is_some_and(|b| {
        [b.min_x, b.min_y, b.max_x, b.max_y]
            .into_iter()
            .zip(a.bounds)
            .all(|(actual, pinned)| (actual - pinned).abs() <= 1e-8)
    }) {
        return Err(invalid(
            "The Census polygon bounds differ from the reviewed edition.",
        ));
    }
    Ok(())
}
