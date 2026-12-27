//! Linked elevation profiles. Preview contains no caller-controlled path
//! geometry. Re-evaluate a typed review, or publish a retained native draft.
mod artwork;
#[cfg(test)]
pub(crate) mod tests;
use crate::{
    Session, SessionError,
    raster_prepare::{Input, stamp},
    terrain_assets::same_file_state,
};
use carto_core::{
    DocumentId, LayerKind, Project, VectorSource,
    art::{ArtId, ArtNode, PageId, route_profile::*},
    command::{AddArt, Command, UpdateRouteProfile},
};
use carto_data::{Database, derived_vector::extract::profile::RouteInput};
use carto_terrain::TerrainReadControl;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::Metadata,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

fn invalid(message: impl ToString) -> SessionError {
    SessionError::Other(message.to_string())
}
fn check(stop: &AtomicBool) -> Result<(), SessionError> {
    if stop.load(Ordering::Acquire) {
        Err(SessionError::Cancelled)
    } else {
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileRequest {
    pub page: PageId,
    /// New profiles need a top-left location in page points. Refresh keeps
    /// the previous transform in its current group, including manual moves.
    pub at_pt: Option<[f64; 2]>,
    pub target: Option<ArtId>,
    pub source: ProfileSource,
    pub chart: ProfileChart,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfileReport {
    pub request: ProfileRequest,
    pub document_id: DocumentId,
    pub revision: u64,
    pub lineage: ProfileLineage,
    pub metrics: ProfileMetrics,
    pub previous: Option<ProfileMetrics>,
    pub source_changed: bool,
    pub warnings: Vec<String>,
    pub review: String,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ProfileStatus {
    pub group: ArtId,
    pub revision: u64,
    pub request: ProfileRequest,
    pub metrics: ProfileMetrics,
    pub lineage: ProfileLineage,
    pub manual_edits: bool,
}

#[derive(JsonSchema)]
#[allow(dead_code)]
struct ProfileSchemas {
    request: ProfileRequest,
    report: ProfileReport,
    saved: ProfileStatus,
}

pub(crate) fn schema_file_contents() -> String {
    let schema = schemars::generate::SchemaSettings::draft2020_12()
        .into_generator()
        .into_root_schema_for::<ProfileSchemas>();
    let mut text = serde_json::to_string_pretty(&schema).expect("schema serializes");
    text.push('\n');
    text
}

struct Basis {
    incarnation: String,
    data_revision: u64,
    database_id: u64,
}

pub struct ProfileCapture {
    request: ProfileRequest,
    basis: Basis,
    project: Project,
    db: Database,
    route: RouteInput,
    dem: Input,
}

pub struct PreparedProfile {
    basis: Basis,
    file: Metadata,
    report: ProfileReport,
    group: ArtNode,
    stop: Arc<AtomicBool>,
}

impl PreparedProfile {
    /// Include the sample trace in the native preview, keeping the typed
    /// review small and free of user-supplied coordinates on Apply.
    pub fn preview_positions(&self) -> &[ProfilePosition] {
        self.group
            .route_profile
            .as_ref()
            .expect("prepared profile has a link")
            .positions
            .as_slice()
    }

    pub fn report(&self) -> &ProfileReport {
        &self.report
    }
}

fn command(
    project: &Project,
    request: &ProfileRequest,
    group: ArtNode,
) -> Result<Box<dyn Command>, SessionError> {
    if let Some(id) = request.target {
        let before = project
            .art(id)
            .ok_or_else(|| invalid("Profile no longer exists"))?;
        Ok(Box::new(UpdateRouteProfile {
            before: Box::new(before.clone()),
            after: Box::new(group),
        }))
    } else {
        Ok(Box::new(AddArt {
            page: request.page,
            node: group,
            index: None,
        }))
    }
}

impl ProfileCapture {
    pub fn prepare(mut self, stop: Arc<AtomicBool>) -> Result<PreparedProfile, SessionError> {
        check(&stop)?;
        let (raster, file) = self.dem.identify(&stop)?;
        let control = TerrainReadControl::with_cancellation(96 << 20, stop.clone())?;
        let read = self.route.analyze(
            &self.db,
            &self.dem.path,
            raster,
            self.project.revision,
            &control,
        );
        check(&stop)?;
        let read = read?;
        if !same_file_state(&file, &stamp(&self.dem.path)?) {
            return Err(invalid("DEM changed while sampling"));
        }
        let metrics = metrics(&read.positions, self.request.chart.show_totals).map_err(invalid)?;
        let before = self.request.target.and_then(|id| self.project.art(id));
        let saved = before.and_then(|n| n.route_profile.as_deref());
        let source_changed = saved.is_some_and(|p| {
            p.lineage.route_sha256 != read.lineage.route_sha256
                || p.lineage.raster_sha256 != read.lineage.raster_sha256
                || p.source != self.request.source
        });
        let mut warnings=vec![
            "Raw DEM samples, no smoothing. WGS84 geodesic distance follows the stored part order. Each part keeps its endpoints and starts a new interval.".into(),
            "Heights use the band scale and offset. Vertical datum unknown. Source Z and time do not supply elevations.".into(),
        ];
        if read.lineage.band_unit.trim().is_empty() {
            warnings.push(
                "The band has no unit. The chosen height unit is an explicit assumption.".into(),
            );
        }
        if metrics.missing > 0 || metrics.segments > 1 {
            warnings.push("Parts and missing values break the line and totals. Isolated valid samples have no connecting stroke.".into());
        }
        if self.request.chart.show_totals {
            warnings.push("Ascent and descent sum raw differences between adjacent valid samples. Interval and interpolation affect the totals.".into());
        }
        if source_changed {
            warnings.push("Inputs or sampling changed. Compare the previous and new totals before replacing the chart.".into());
        }
        let mut report = ProfileReport {
            document_id: self.project.document_id,
            revision: self.project.revision,
            lineage: read.lineage.clone(),
            metrics: metrics.clone(),
            previous: saved.map(|p| p.metrics.clone()),
            source_changed,
            warnings,
            review: String::new(),
            request: self.request.clone(),
        };
        let digest =
            Sha256::digest(serde_json::to_vec(&(&report, &read.positions)).map_err(invalid)?);
        report.review = format!("{digest:x}");
        let link = RouteProfile {
            source: self.request.source.clone(),
            chart: self.request.chart.clone(),
            lineage: read.lineage,
            positions: read.positions,
            metrics,
            content_sha256: String::new(),
        };
        let group = artwork::group(link, self.request.at_pt.unwrap_or_default(), before)?;
        command(&self.project, &self.request, group.clone())?.apply(&mut self.project)?;
        if !crate::package_io::fits_after_import(self.project)? {
            return Err(invalid(
                "Profile exceeds the project metadata limit. Use a larger interval.",
            ));
        }
        check(&stop)?;
        Ok(PreparedProfile {
            basis: self.basis,
            file,
            group,
            report,
            stop,
        })
    }
}

impl Session {
    pub fn profile_describe(&self, id: ArtId) -> Result<ProfileStatus, SessionError> {
        let location = self
            .project
            .art_location(id)
            .ok_or_else(|| invalid("Choose a profile group"))?;
        let node = self
            .project
            .art(id)
            .ok_or_else(|| invalid("Missing profile group"))?;
        let p = node
            .route_profile
            .as_deref()
            .ok_or_else(|| invalid("Choose a linked route profile group"))?;
        Ok(ProfileStatus {
            group: id,
            revision: self.revision(),
            request: ProfileRequest {
                page: location.page,
                target: Some(id),
                at_pt: None,
                source: p.source.clone(),
                chart: p.chart.clone(),
            },
            lineage: p.lineage.clone(),
            metrics: p.metrics.clone(),
            manual_edits: artwork::changed(node, p)?,
        })
    }

    pub fn capture_profile(&self, request: ProfileRequest) -> Result<ProfileCapture, SessionError> {
        request.source.validate().map_err(invalid)?;
        request.chart.validate().map_err(invalid)?;
        if self.project.page(request.page).is_none() {
            return Err(invalid("Choose an existing profile page"));
        }
        if let Some(id) = request.target {
            let status = self.profile_describe(id)?;
            if status.request.page != request.page || request.at_pt.is_some() {
                return Err(invalid(
                    "Refresh keeps the original page and position. Omit at_pt.",
                ));
            }
            self.check_art_unlocked(id)?;
            if status.manual_edits {
                return Err(invalid(
                    "Profile geometry or text changed. Detach it or undo the manual edits before refreshing.",
                ));
            }
        } else if request
            .at_pt
            .is_none_or(|p| p.iter().any(|v| !v.is_finite()))
        {
            return Err(invalid("Choose the profile position in page points"));
        }
        let source = &request.source;
        self.check_unlocked(source.route)?;
        self.check_unlocked(source.dem)?;
        let layer = self
            .project
            .layer(source.route)
            .ok_or_else(|| invalid("Choose an existing route layer"))?;
        let LayerKind::Vector {
            source:
                VectorSource::Table {
                    table,
                    geometry_column,
                    crs,
                    ..
                },
            ..
        } = &layer.kind
        else {
            return Err(invalid("The route must be a vector table"));
        };
        let db = self
            .database()
            .ok_or(SessionError::NoDatabase)?
            .try_clone()?;
        let route = RouteInput {
            table: table.clone(),
            geometry: geometry_column.clone(),
            crs: crs.to_auth_string(),
            source: source.clone(),
        };
        let dem = self.preparation_input(source.dem)?;
        Ok(ProfileCapture {
            request,
            route,
            dem,
            project: self.project.clone(),
            basis: Basis {
                incarnation: self.agent_document_control().incarnation_id().to_string(),
                data_revision: self.data_revision,
                database_id: db.id(),
            },
            db,
        })
    }

    pub fn profile_preview(&self, request: ProfileRequest) -> Result<ProfileReport, SessionError> {
        let stop = Arc::default();
        let _lease = self
            .active_agent_run()
            .map(|run| run.track_read_cancellation(&stop))
            .transpose()?;
        self.capture_profile(request)?
            .prepare(stop)
            .map(|p| p.report)
    }

    pub fn profile_apply(&mut self, report: ProfileReport) -> Result<ArtId, SessionError> {
        let stop = Arc::default();
        let _lease = self
            .active_agent_run()
            .map(|run| run.track_read_cancellation(&stop))
            .transpose()?;
        let prepared = self
            .capture_profile(report.request.clone())?
            .prepare(stop)?;
        if prepared.report != report {
            return Err(invalid("The profile changed. Review it again."));
        }
        self.insert_profile(prepared)
    }

    pub fn insert_profile(&mut self, prepared: PreparedProfile) -> Result<ArtId, SessionError> {
        let PreparedProfile {
            basis,
            file,
            group,
            report,
            stop,
        } = prepared;
        check(&stop)?;
        self.check_page_snapshot(&basis.incarnation, report.revision)?;
        self.check_unlocked(report.request.source.route)?;
        self.check_unlocked(report.request.source.dem)?;
        let current = self.preparation_input(report.request.source.dem)?;
        if self.project.document_id != report.document_id
            || self.data_revision != basis.data_revision
            || self.database().map(Database::id) != Some(basis.database_id)
            || !same_file_state(&file, &stamp(&current.path)?)
        {
            return Err(invalid(
                "Route or DEM changed. Review the updated profile first.",
            ));
        }
        let id = group.id;
        let command = command(&self.project, &report.request, group)?;
        check(&stop)?;
        self.execute_art_command(command)?;
        Ok(id)
    }

    pub fn detach_profile(&mut self, id: ArtId, revision: u64) -> Result<bool, SessionError> {
        if self.revision() != revision {
            return Err(invalid(
                "The document changed. Review the profile before detaching.",
            ));
        }
        self.check_art_unlocked(id)?;
        let before = self
            .project
            .art(id)
            .ok_or_else(|| invalid("Select a linked route profile"))?
            .clone();
        let mut after = before.clone();
        if after.route_profile.take().is_none() {
            return Err(invalid("The selected artwork is not a linked profile"));
        }
        self.execute_art_command(Box::new(UpdateRouteProfile {
            before: Box::new(before),
            after: Box::new(after),
        }))?;
        Ok(true)
    }
}
