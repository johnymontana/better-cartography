//! Private local file selection and bounded PBF conversion. Paths are
//! ephemeral host state, never inputs to Assistant or a saved plan.
use super::*;
use carto_catalog::{
    Coverage, DescriptorBundle, ResolvedAsset,
    osm::{LOCAL, OsmPreset},
};
use std::path::PathBuf;

pub(crate) struct LocalSelection {
    catalog: Catalog,
    paths: Vec<PathBuf>,
}

/// Host-only preparation. Private fields prevent a caller from supplying a
/// plan's metadata as evidence in place of verifying the selected files.
pub struct PreparedOsmFiles {
    descriptor: DatasetDescriptor,
    selection: LocalSelection,
}

impl Session {
    /// Cached regional hierarchy and evidence only. Never accesses a path.
    pub fn catalog_osm(
        &self,
        request: carto_catalog::osm::OsmRequest,
    ) -> Result<carto_catalog::osm::OsmReview, SessionError> {
        carto_catalog::osm::review(request).map_err(|e| SessionError::Other(e.to_string()))
    }

    /// Select snapshots explicitly from the host picker/CLI. Hashing is
    /// bounded. No URL, path, filename or embedded service is published.
    pub fn select_osm_files(
        &mut self,
        paths: Vec<PathBuf>,
        preset: OsmPreset,
        confirm_odbl: bool,
    ) -> Result<DatasetDescriptor, SessionError> {
        let prepared = Self::prepare_osm_files(paths, preset, confirm_odbl)?;
        Ok(self.install_osm_files(prepared))
    }

    /// The host rechecks the document before installing a verified selection.
    pub fn install_osm_files(&mut self, prepared: PreparedOsmFiles) -> DatasetDescriptor {
        self.osm_selection = Some(prepared.selection);
        prepared.descriptor
    }

    /// File IO and the streaming digest run outside the engine lock.
    pub fn prepare_osm_files(
        paths: Vec<PathBuf>,
        preset: OsmPreset,
        confirm_odbl: bool,
    ) -> Result<PreparedOsmFiles, SessionError> {
        if !confirm_odbl {
            return Err(SessionError::Other(
                "Confirm these are OpenStreetMap snapshots under ODbL 1.0 before importing.".into(),
            ));
        }
        let facts = carto_data::osm::inspect(&paths).map_err(|s| SessionError::Other(s.into()))?;
        let mut descriptor = Catalog::bundled()
            .describe(&format!("osm.liechtenstein-{}", preset.name()))
            .expect("checked OSM preset")
            .clone();
        let mut assets = Vec::new();
        let mut total = 0;
        let mut bounds: Option<GeographicBounds> = None;
        for file in &facts {
            let bbox = file
                .header
                .bounds
                .map(|[west, south, east, north]| GeographicBounds {
                    west,
                    south,
                    east,
                    north,
                });
            if let Some(b) = bbox {
                bounds = Some(match bounds {
                    None => b,
                    Some(a) => GeographicBounds {
                        west: b.west.min(a.west),
                        south: b.south.min(a.south),
                        east: b.east.max(a.east),
                        north: b.north.max(a.north),
                    },
                });
            }
            total += file.bytes;
            assets.push(ResolvedAsset {
                location: format!("urn:sha256:{}", file.sha256),
                bytes: Some(file.bytes),
                sha256: Some(file.sha256.clone()),
                bbox,
                last_modified: file.header.date.clone(),
                etag: None,
                pinned: None,
                published_checksum: None,
                item: None,
            });
        }
        let digest = crate::catalog_service::sha256_hex(&serde_json::to_vec(&assets)?);
        let edition = facts
            .iter()
            .map(|f| f.header.date.as_deref().unwrap_or("unknown date"))
            .collect::<Vec<_>>()
            .join(", ");
        descriptor.provider_id = LOCAL.into();
        descriptor.provider_name = "OpenStreetMap · Local PBF".into();
        descriptor.product = preset.name().into();
        descriptor.id = format!("{LOCAL}.{}", preset.name());
        descriptor.title = format!("Local OSM · {}", preset.name());
        descriptor.summary = format!(
            "{} selected OSM snapshots, {total} bytes. Gap counts and version conflicts are measured during Add. Only complete member lines are drawn.",
            paths.len()
        );
        descriptor.coverage = match bounds {
            Some(b) if facts.iter().all(|f| f.header.bounds.is_some()) => Coverage::Bounds(b),
            _ => Coverage::Described(
                "One or more extracts have no bounds. Coverage is unknown.".into(),
            ),
        };
        descriptor.release.id = format!("pbf-{digest}");
        descriptor.release.verified_on = None;
        descriptor.release.date = facts[0]
            .header
            .date
            .as_ref()
            .filter(|_| facts.iter().all(|f| f.header.date == facts[0].header.date))
            .map(|date| date[..10].into());
        descriptor.release.note = Some(format!(
            "Local OSM v0.6 · {total} bytes · {edition}. ODbL confirmed by the user. Overlaps keep the newest object version. Missing members leave gaps."
        ));
        descriptor.source_location = format!("urn:sha256:{digest}");
        descriptor.network.destination_host = "Local files".into();
        descriptor.network.sends =
            "Nothing leaves this computer. The selected snapshots are reverified during Add."
                .into();
        descriptor.network.can_reveal_area = false;
        descriptor
            .keywords
            .retain(|word| word != "Liechtenstein" && word != "Geofabrik");
        descriptor.estimate_basis =
            "Selected files only. No network requests. Up to 256 MiB of scratch space.".into();
        descriptor.pinned_assets = assets;
        let catalog = Catalog::from_bundle(DescriptorBundle {
            include_census: false,
            include_hydrosheds: false,
            schema_version: carto_catalog::BUNDLE_SCHEMA_VERSION,
            cached_on: utc_today(),
            descriptors: vec![descriptor.clone()],
        })
        .map_err(|e| SessionError::Other(e.to_string()))?;
        Ok(PreparedOsmFiles {
            descriptor,
            selection: LocalSelection { catalog, paths },
        })
    }

    pub(crate) fn catalog_for_dataset(&self, dataset_id: &str) -> &Catalog {
        if dataset_id.starts_with("osm-local.")
            && let Some(selection) = &self.osm_selection
        {
            return &selection.catalog;
        }
        self.catalog()
    }

    pub(super) fn osm_paths(
        &self,
        d: &DatasetDescriptor,
    ) -> Result<Option<Vec<PathBuf>>, SessionError> {
        if d.provider_id != LOCAL {
            return Ok(None);
        }
        let mounted = self
            .osm_selection
            .as_ref()
            .filter(|m| m.catalog.describe(&d.id) == Some(d))
            .ok_or_else(|| SessionError::Other("Choose the local PBF files again.".into()))?;
        Ok(Some(mounted.paths.clone()))
    }
}

pub(super) fn local(
    d: &DatasetDescriptor,
    paths: Vec<PathBuf>,
    cx: &mut StageContext<'_>,
) -> Result<runner::Delivered, SessionError> {
    cx.enter(Stage::ResolveRelease)?;
    cx.enter(Stage::Download)?;
    cx.bytes(0, Some(0))?;
    cx.enter(Stage::Verify)?;
    prepare(d, paths, d.pinned_assets.clone(), cx)
}

pub(super) fn prepare(
    d: &DatasetDescriptor,
    paths: Vec<PathBuf>,
    assets: Vec<ResolvedAsset>,
    cx: &mut StageContext<'_>,
) -> Result<runner::Delivered, SessionError> {
    let file = cx.staging().join("openstreetmap.geojson");
    let files: Vec<_> = paths
        .into_iter()
        .zip(&assets)
        .map(|(p, a)| (p, a.sha256.clone().unwrap_or_default()))
        .collect();
    let preset = d
        .product
        .strip_prefix("liechtenstein-")
        .unwrap_or(&d.product);
    let stats =
        carto_data::osm::extract(&files, preset, &file, carto_data::osm::MAX_SCRATCH, &|| {
            cx.cancelled()
        })
        .map_err(|reason| {
            if cx.cancelled() {
                SessionError::Cancelled
            } else {
                SessionError::from(AcquisitionFailure::Verify {
                    reason: reason.into(),
                })
            }
        })?;
    cx.bytes(stats.features, Some(stats.features))?;
    Ok(runner::Delivered {
        firms: None,
        file,
        assets,
        lookout: None,
        duplicate_ids: Vec::new(),
        delivered_count: Some(stats.features),
        delivered_detail: Some(format!(
            "OSM {preset} · {} incomplete relations · {} missing or unsupported members · {} invalid ways · {} dropped features · {} version conflicts",
            stats.incomplete_relations,
            stats.missing_members,
            stats.invalid_ways,
            stats.dropped,
            stats.version_conflicts
        )),
        transformations: vec![
            format!(
                "PBF v0.6 {preset} before area selection · {} matching lines · {} identical objects deduplicated · {} IDs with conflicting versions, newest retained",
                stats.features, stats.duplicates, stats.version_conflicts
            ),
            format!(
                "{} invalid ways · {} incomplete relations · {} missing or unsupported members · {} features dropped. Complete member lines only. No replication.",
                stats.invalid_ways,
                stats.incomplete_relations,
                stats.missing_members,
                stats.dropped
            ),
        ],
        // The verified file is complete. Member topology is independently
        // qualified per feature and in delivered_detail.
        completeness: Completeness::Complete,
    })
}
