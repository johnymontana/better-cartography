//! The data catalog (#51, ADR 0014): search, describe and plan over the
//! bundled descriptors of `carto-catalog`.
//!
//! All three are inspections. They read the descriptors embedded in the
//! build and the document's view, contact no network (CAT-01) and commit
//! nothing: no document transaction spans network work, and a plan is not
//! an acquisition. #336 runs a plan as a job; its one Undo step per add is
//! that issue's contract.
//!
//! An area is frozen here: the map extent ([`Session::view_extent`]) or the
//! caller's current-view snapshot, in the map CRS, mapped to lon/lat with
//! `carto_data::window::layer_window` and stamped with the map CRS, the
//! rectangle read and the document revision (CAT-02A).

use carto_catalog::{Area, AreaKind, Catalog, CatalogError, GeographicBounds, SearchRequest};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    AcquisitionPlan, CatalogSearchPage, DatasetDescriptor, PlanRequest, Session, SessionError,
    ValidationProblem,
};

fn default_limit() -> u32 {
    carto_catalog::DEFAULT_SEARCH_LIMIT
}

/// A catalog search, as `Session::catalog_search`, `Engine.catalog_search`
/// and `catalog.dataset.query` take it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CatalogSearchRequest {
    /// Words; empty lists every descriptor.
    #[serde(default)]
    pub text: String,
    /// The area estimates are for; none gives estimates unknown with the
    /// reason "no area".
    #[serde(default)]
    pub area: Option<AreaKind>,
    /// 1 to 50; default 20.
    #[serde(default = "default_limit")]
    pub limit: u32,
    #[serde(default)]
    pub offset: u32,
}

fn invalid(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

impl Session {
    /// Search the bundled catalog: hits that explain why they matched, with
    /// estimates for `request.area` when one is given. Offline; commits
    /// nothing.
    pub fn catalog_search(
        &self,
        request: CatalogSearchRequest,
    ) -> Result<CatalogSearchPage, SessionError> {
        let max = carto_catalog::MAX_SEARCH_LIMIT;
        if !(1..=max).contains(&request.limit) {
            return Err(invalid(
                "/limit",
                "range",
                format!("limit must be between 1 and {max}"),
            ));
        }
        let area = request
            .area
            .map(|kind| self.frozen_area(kind))
            .transpose()?;
        Ok(Catalog::bundled().search(
            &SearchRequest {
                text: request.text,
                area: request.area,
                limit: request.limit,
                offset: request.offset,
            },
            area.as_ref(),
        ))
    }

    /// One bundled descriptor; `no catalog dataset <id>` for an unknown id.
    pub fn catalog_describe(&self, dataset_id: &str) -> Result<DatasetDescriptor, SessionError> {
        Catalog::bundled()
            .describe(dataset_id)
            .cloned()
            .ok_or_else(|| SessionError::Other(format!("no catalog dataset {dataset_id}")))
    }

    /// The acquisition plan for `request`, its area frozen now. Licence,
    /// credential and coverage problems are blockers on the plan
    /// (`acquirable: false`), not errors; an unknown dataset, an empty layer
    /// name or an area outside the map projection's valid region is
    /// refused. Offline; commits nothing.
    pub fn catalog_plan(&self, request: PlanRequest) -> Result<AcquisitionPlan, SessionError> {
        if request
            .layer_name
            .as_deref()
            .is_some_and(|n| n.trim().is_empty())
        {
            return Err(invalid(
                "/layer_name",
                "range",
                "the layer name must not be empty",
            ));
        }
        let area = self.frozen_area(request.area)?;
        Catalog::bundled()
            .plan(&request, area)
            .map_err(|e| match e {
                CatalogError::UnknownDataset(id) => {
                    SessionError::Other(format!("no catalog dataset {id}"))
                }
                CatalogError::InvalidRequest(message) => SessionError::Other(message),
            })
    }

    /// `kind` read in the map CRS now and mapped to lon/lat. An area that
    /// reaches beyond the map projection's valid region (where PROJ answers
    /// with wrong coordinates) is refused at `/view_extent` for a view
    /// snapshot, at `/area` for the map extent.
    fn frozen_area(&self, kind: AreaKind) -> Result<Area, SessionError> {
        let (extent, path) = match kind {
            AreaKind::MapExtent => (self.view_extent(), "/area"),
            AreaKind::CurrentView { extent } => (extent, "/view_extent"),
        };
        let crs = self.crs();
        let outside = || {
            invalid(
                path,
                "range",
                "area is outside the map projection's valid region",
            )
        };
        let lonlat = carto_data::window::layer_window(extent, carto_catalog::AREA_CRS, &crs)
            .ok_or_else(outside)?;
        Area::freeze(
            kind,
            GeographicBounds::from_bbox(lonlat),
            &crs,
            extent,
            self.revision(),
        )
        .ok_or_else(outside)
    }
}
