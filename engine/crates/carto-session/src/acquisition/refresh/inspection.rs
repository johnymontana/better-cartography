//! The Assistant can inspect a staged diff, never initiate its transfer.
//! Keep the local review bounded. Do not include raw values, credential
//! handles, asset URLs, style SQL, label text or working table paths.
use super::*;
use carto_catalog::GeographicBounds;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshInspection {
    pub layer_id: String,
    pub revision: u64,
    pub dataset_id: String,
    pub saved_release: String,
    pub catalog_release: Option<String>,
    pub destination: Option<NetworkDisclosure>,
    pub terms_changed: Option<bool>,
    pub saved_terms: Option<String>,
    pub catalog_terms: Option<String>,
    pub saved_area: Option<GeographicBounds>,
    pub catalog_coverage: Option<GeographicBounds>,
    pub raster: bool,
    pub grid: Option<RefreshGrid>,
    pub versions: Vec<RefreshVersion>,
    pub has_baseline: bool,
    pub can_compare: bool,
    pub advice: String,
    pub staged: Option<RefreshDiff>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshDiff {
    pub review_id: String,
    pub fields: Vec<RefreshFieldDelta>,
    pub counts: RefreshCounts,
    pub conflicts: u64,
    pub warnings: Vec<String>,
    pub split_count_listed: usize,
    pub affected_references: Vec<String>,
    pub blockers: Vec<String>,
    pub requires_review: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshVersion {
    pub layer_id: String,
    pub release: String,
    pub footprint: Option<GeographicBounds>,
    pub grid: Option<RefreshGrid>,
    pub footprint_changed: Option<bool>,
    pub grid_changed: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RefreshGrid {
    pub crs: String,
    pub width: u64,
    pub height: u64,
    pub pixel_size: [f64; 2],
    pub origin: [f64; 2],
}

fn grid(s: &SourceSnapshot) -> Option<RefreshGrid> {
    if let Some(i) = s.imagery.as_ref() {
        let g = &i.grid;
        return Some(RefreshGrid {
            crs: g.crs.clone(),
            width: g.width,
            height: g.height,
            pixel_size: [g.resolution_m; 2],
            origin: g.origin,
        });
    }
    let o = s.ogc_imagery.as_ref()?;
    Some(RefreshGrid {
        crs: o.plan.crs.code.clone(),
        width: o.width.into(),
        height: o.height.into(),
        pixel_size: o.delivered_pixel_size,
        origin: [o.plan.extent[0], o.plan.extent[3]],
    })
}

fn footprint(s: &SourceSnapshot) -> Option<GeographicBounds> {
    s.imagery
        .as_ref()
        .map(|i| i.grid.lonlat)
        .or(s.delivered_area)
}

impl Session {
    /// Planning is entirely local. Differing raster extents are meaningful
    /// only for actual deliveries, not inferred from a global index.
    pub fn refresh_review(&self, layer_id: &str) -> Result<RefreshInspection, SessionError> {
        let s = self
            .layer_source(layer_id)?
            .ok_or_else(|| {
                problem(
                    "/layer_id",
                    "no_source",
                    "This layer has no catalog source. A derived layer must be rerun separately.",
                )
            })?
            .snapshot;
        let d = self.catalog().describe(&s.dataset_id);
        let layer = self
            .project
            .layer(self.existing_layer(layer_id)?)
            .ok_or_else(|| SessionError::LayerNotFound(layer_id.into()))?;
        let raster = matches!(
            layer.kind,
            LayerKind::Raster { .. } | LayerKind::Terrain { .. }
        );
        let saved_area = footprint(&s);
        let saved_grid = grid(&s);
        let mut versions = Vec::new();
        if raster {
            for entry in self
                .list_layer_sources()
                .sources
                .into_iter()
                .filter(|e| e.layer_id != layer_id && e.source.dataset_id == s.dataset_id)
                .take(LISTED)
            {
                let Some(other) = self.layer_source(&entry.layer_id)? else {
                    continue;
                };
                let g = grid(&other.snapshot);
                let area = footprint(&other.snapshot);
                versions.push(RefreshVersion {
                    layer_id: entry.layer_id,
                    release: other.snapshot.release.id,
                    footprint_changed: saved_area.zip(area).map(|(a, b)| a != b),
                    footprint: area,
                    grid_changed: saved_grid.as_ref().zip(g.as_ref()).map(|(a, b)| a != b),
                    grid: g,
                });
            }
        }
        let live = if raster {
            None
        } else {
            self.refresh_live(layer_id).ok()
        };
        let has_baseline = if let Some(l) = &live {
            baseline::present(
                self.db.as_ref().ok_or(SessionError::NoDatabase)?,
                &baseline::base(&l.table, &s),
            )?
        } else {
            false
        };
        let identity_matches = d.is_some_and(|d| Self::refresh_identity_matches(&s, d));
        let can_compare = live.is_some()
            && identity_matches
            && d.is_some_and(|d| {
                d.unavailable.is_none() && d.licence.status == carto_catalog::LicenceStatus::Known
            });
        let staged = self
            .staged_refresh
            .as_deref()
            .filter(|p| p.preview.layer_id == layer_id && self.refresh_basis_holds(p))
            .map(|p| {
                let v = &p.preview;
                RefreshDiff {
                    review_id: v.analysis.review_id.clone(),
                    fields: v.analysis.fields.clone(),
                    counts: v.counts.clone(),
                    conflicts: v.analysis.conflict_count,
                    warnings: v.analysis.warnings.clone(),
                    split_count_listed: v.analysis.split_keys.len(),
                    affected_references: v.references.iter().map(|r| r.column.clone()).collect(),
                    blockers: v.blockers.iter().map(|b| b.code.clone()).collect(),
                    requires_review: v.analysis.requires_review(),
                }
            });
        let advice = if s.firms.is_some() {
            "FIRMS snapshots cannot be refreshed in place. Check the observation and expiry times, then review a new Add in Catalog. Thermal points cannot establish route safety."
        } else if raster {
            "Compare saved raster footprints and grids before changing versions. Add a new version separately to retain the original. Automatic replacement is disabled."
        } else if live.is_none() {
            "A reliable feature key and a local table are required. Keep the versions separate."
        } else if d.is_none() {
            "The source is missing from this catalog. Reconnect the verified source to compare versions."
        } else if !identity_matches {
            "The provider or feature key scope changed. Review the new source separately."
        } else if !can_compare {
            "This edition is unavailable or its terms need review. Check the source in Catalog before comparing versions."
        } else if staged.is_some() {
            "Review the staged comparison in Preview Refresh. Resolve each conflict and confirm Apply there."
        } else if !has_baseline {
            "Edit history is uncertain. The original provider rows are unavailable. Review changed rows before replacing them."
        } else {
            "Compare Versions downloads a private candidate. Your current layer remains in place until you review and apply it."
        };
        Ok(RefreshInspection {
            layer_id: layer_id.into(),
            revision: self.revision(),
            dataset_id: s.dataset_id,
            saved_release: s.release.id,
            catalog_release: d.map(|d| d.release.id.clone()),
            destination: d.map(|d| d.network.clone()),
            terms_changed: d.map(|d| d.licence != s.licence),
            saved_terms: s.licence.name,
            catalog_terms: d.and_then(|d| d.licence.name.clone()),
            saved_area,
            catalog_coverage: d.and_then(|d| match d.coverage {
                carto_catalog::Coverage::Bounds(b) => Some(b),
                _ => None,
            }),
            raster,
            grid: saved_grid,
            versions,
            has_baseline,
            can_compare,
            advice: advice.into(),
            staged,
        })
    }
}
