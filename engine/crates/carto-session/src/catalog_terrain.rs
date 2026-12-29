//! Offline coverage and byte-budget inspection for the global DEMs (#1155).
//! Every choice inherits the ordinary acquisition plan's blockers.

use crate::catalog::{Frozen, invalid};
use crate::{AcquisitionPlan, AreaKind, CredentialRef, PlanRequest, Session, SessionError};
use carto_catalog::{
    CopernicusProduct, DEFAULT_TRANSFER_CAP, Estimate, GLOBAL_DEMS, MAX_XYZ_TILES,
    MERCATOR_MAX_LATITUDE, Surface, TerrainChoice, TerrainOptions, TerrainOptionsRequest,
    XYZ_TILE_BYTE_LIMIT, split_degree_bounds, window_allowance, xyz_range,
};

fn valid_limit(n: u64) -> Result<u64, SessionError> {
    if (1..=DEFAULT_TRANSFER_CAP).contains(&n) {
        Ok(n)
    } else {
        Err(invalid(
            "/max_download_bytes",
            "range",
            "use a download budget of 1 byte to 256 MiB",
        ))
    }
}

/// Reapplied from reviewed input before comparing the whole transfer contract.
pub(crate) fn limit_terrain(plan: &mut AcquisitionPlan, limit: u64) -> Result<(), SessionError> {
    valid_limit(limit)?;
    if !GLOBAL_DEMS.contains(&plan.dataset_id.as_str()) {
        return Err(invalid(
            "/max_download_bytes",
            "conflict",
            "a terrain budget applies to Copernicus or Terrarium",
        ));
    }
    let transfer = plan.transfer.as_mut().ok_or_else(|| {
        invalid(
            "/transfer",
            "required",
            "this terrain plan has no transfer contract",
        )
    })?;
    transfer.max_download_bytes = Some(limit);
    if let Some(budget) = &mut transfer.checkpoint_budget {
        budget.body_bytes = limit;
        budget.buffer_bytes = budget.buffer_bytes.min(limit);
        budget.scratch_bytes = limit * 2;
    }
    plan.plan_id = plan.expected_id();
    Ok(())
}

impl Session {
    /// A hard ceiling on HTTP response bodies, independent of per-run
    /// resource limits. A different ceiling produces a different plan ID.
    pub fn catalog_plan_with_limit(
        &self,
        request: PlanRequest,
        max_download_bytes: Option<u64>,
    ) -> Result<AcquisitionPlan, SessionError> {
        let mut plan = self.catalog_plan(request)?;
        if let Some(limit) = max_download_bytes {
            limit_terrain(&mut plan, limit)?;
        }
        Ok(plan)
    }

    pub fn catalog_terrain_options(
        &self,
        request: TerrainOptionsRequest,
    ) -> Result<TerrainOptions, SessionError> {
        let limit = valid_limit(request.max_download_bytes.unwrap_or(DEFAULT_TRANSFER_CAP))?;
        if request.zoom.is_some_and(|z| z > 15) {
            return Err(invalid(
                "/zoom",
                "range",
                "choose a Terrarium zoom from 0 to 15",
            ));
        }
        let areas = match request.area {
            AreaKind::TypedBounds { bounds } => split_degree_bounds(bounds)
                .map_err(|e| invalid("/bounds", "range", e))?
                .into_iter()
                .map(|bounds| AreaKind::TypedBounds { bounds })
                .collect(),
            area => vec![area],
        };
        let mut parts = Vec::new();
        for area in &areas {
            match self.freeze_area(area.clone())? {
                Frozen::Area(a) => parts.push(a.bounds),
                Frozen::Unsupported { reason, .. } => {
                    return Err(invalid("/area", "range", reason));
                }
            }
        }
        let mut choices = Vec::new();
        for id in GLOBAL_DEMS {
            let d = self.catalog_describe(id)?;
            let elevation = d.elevation.ok_or_else(|| {
                invalid("/dataset_id", "missing_target", "missing elevation facts")
            })?;
            let mut reasons = Vec::new();
            if request.bare_earth && elevation.surface != Surface::Dtm {
                reasons
                    .push("Bare earth was requested. No verified ground model here.".to_string());
            }
            if request.require_known_datum && elevation.vertical_reference != "EGM2008" {
                reasons.push("No common verified vertical reference.".to_string());
            }
            let mut missing = 0;
            let (tiles, spacing, zoom, download_bytes) = if let Some(product) =
                CopernicusProduct::from_id(id)
            {
                let index = self
                    .catalog()
                    .provider("copernicus")
                    .and_then(|p| p.tile_index(id))
                    .ok_or_else(|| {
                        invalid("/dataset_id", "missing_target", "missing terrain index")
                    })?;
                let mut cells = Vec::new();
                let mut bytes = 0;
                for bounds in &parts {
                    let (present, absent) = index.tiles_for(bounds);
                    missing += absent.len() as u64;
                    bytes += present
                        .iter()
                        .map(|&c| window_allowance(product, c, *bounds))
                        .sum::<u64>();
                    cells.extend(present);
                }
                if missing > 0 {
                    reasons.push(format!(
                        "{missing} unlisted cells (ocean or unpublished). No fill or substitution."
                    ));
                }
                let spacing = if cells.is_empty() {
                    "no listed posts".into()
                } else {
                    product.spacing(&cells)
                };
                (
                    cells.len() as u64,
                    spacing,
                    None,
                    Estimate::known_with(
                        bytes,
                        "Native Float32 blocks plus range alignment and headers. Actual compressed bytes are unknown.",
                    ),
                )
            } else {
                let xyz = d
                    .xyz
                    .ok_or_else(|| invalid("/zoom", "missing_target", "missing Terrarium grid"))?;
                let count = |z| parts.iter().map(|b| xyz_range(b, z).count()).sum::<u64>();
                let zoom = request.zoom.unwrap_or_else(|| {
                    (xyz.min_zoom..=xyz.max_zoom)
                        .rev()
                        .find(|&z| {
                            count(z) <= MAX_XYZ_TILES && count(z) * XYZ_TILE_BYTE_LIMIT <= limit
                        })
                        .unwrap_or(xyz.min_zoom)
                });
                let n = count(zoom);
                let b = parts[0];
                if b.south < -MERCATOR_MAX_LATITUDE || b.north > MERCATOR_MAX_LATITUDE {
                    reasons.push("Outside Web Mercator coverage.".into());
                }
                (
                    n,
                    xyz.detail_at(zoom, (b.south + b.north) / 2.),
                    Some(zoom),
                    Estimate::known_with(
                        n * XYZ_TILE_BYTE_LIMIT,
                        "Maximum at 256 KiB per PNG tile.",
                    ),
                )
            };
            for area in &areas {
                let plan = self.catalog_plan(PlanRequest {
                    dataset_id: id.into(),
                    area: area.clone(),
                    zoom,
                    clip: true,
                    area_rule: Default::default(),
                    layer_name: None,
                    credential: CredentialRef::None,
                    service_options: None,
                    ogc_imagery: None,
                })?;
                for blocker in &plan.blockers {
                    let message = blocker.reason();
                    if !reasons.contains(&message) {
                        reasons.push(message);
                    }
                }
            }
            if download_bytes.value.is_none_or(|n| n > limit) {
                reasons.push("The planning estimate exceeds this budget.".into());
            }
            choices.push(TerrainChoice {
                dataset_id: id.into(),
                title: d.title,
                surface: elevation.surface,
                vertical_reference: elevation.vertical_reference,
                spacing,
                zoom,
                tiles,
                missing_cells: missing,
                download_bytes,
                eligible: reasons.is_empty(),
                reasons,
            });
        }
        let recommended_dataset_id = choices
            .iter()
            .find(|c| c.eligible)
            .map(|c| c.dataset_id.clone());
        let notice = if parts.len() > 1 {
            "Review and add each side of 180° separately. Split the budget between the two plans."
        } else {
            "Prefer the finest eligible known native spacing. Terrarium has mixed sources and datums. Review and start Add in Catalog."
        };
        Ok(TerrainOptions {
            frozen_at_revision: self.revision(),
            max_download_bytes: limit,
            parts,
            choices,
            recommended_dataset_id,
            notice: notice.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_catalog::GeographicBounds;

    #[test]
    fn catalog_terrain_budget_gaps_and_two_reviews_match_the_mac() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let session = Session::new("Offline terrain");
        let request = |west, south, east, north| TerrainOptionsRequest {
            area: AreaKind::TypedBounds {
                bounds: GeographicBounds {
                    west,
                    south,
                    east,
                    north,
                },
            },
            max_download_bytes: Some(32 * 1024 * 1024),
            zoom: Some(11),
            bare_earth: false,
            require_known_datum: false,
        };

        let alps = request(7.52, 46.10, 7.62, 46.22);
        let options = session.catalog_terrain_options(alps.clone()).unwrap();
        assert_eq!(
            options.recommended_dataset_id.as_deref(),
            Some(GLOBAL_DEMS[0])
        );
        assert!(options.choices.iter().all(|c| c.eligible), "{options:?}");
        assert_eq!(options.choices[2].zoom, Some(11));
        let tight = session
            .catalog_terrain_options(TerrainOptionsRequest {
                max_download_bytes: Some(1024 * 1024),
                zoom: None,
                ..alps
            })
            .unwrap();
        assert_eq!(
            tight.recommended_dataset_id.as_deref(),
            Some(GLOBAL_DEMS[2])
        );
        assert!(tight.choices[2].download_bytes.value.unwrap() <= tight.max_download_bytes);

        // GLO-30 lacks these inland cells, which GLO-90 lists.
        let gap = session
            .catalog_terrain_options(request(47.1, 40.4, 47.2, 40.5))
            .unwrap();
        assert_eq!(gap.choices[0].missing_cells, 1);
        assert!(!gap.choices[0].eligible);
        assert_eq!(gap.recommended_dataset_id.as_deref(), Some(GLOBAL_DEMS[1]));

        let split = session
            .catalog_terrain_options(request(179.98, 65.02, -179.98, 65.03))
            .unwrap();
        assert_eq!(split.parts.len(), 2);
        assert!(split.choices[0].eligible);
        let mut ids = Vec::new();
        for bounds in split.parts {
            let plan = session
                .catalog_plan_with_limit(
                    PlanRequest {
                        dataset_id: GLOBAL_DEMS[0].into(),
                        area: AreaKind::TypedBounds { bounds },
                        zoom: None,
                        clip: true,
                        area_rule: Default::default(),
                        layer_name: None,
                        credential: CredentialRef::None,
                        service_options: None,
                        ogc_imagery: None,
                    },
                    Some(split.max_download_bytes),
                )
                .unwrap();
            assert!(plan.acquirable, "{plan:?}");
            assert_eq!(plan.area.bounds, bounds);
            assert_eq!(plan.estimates.tiles.unwrap().value, Some(1));
            ids.push(plan.plan_id);
        }
        assert_ne!(ids[0], ids[1]);
        assert!(session.job_list().is_empty());
    }
}
