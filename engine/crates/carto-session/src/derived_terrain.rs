//! Shared derived-terrain authoring: immutable input capture, worker preparation, then
//! one short publication Command. Style/view edits remain current throughout.
mod surface;
pub use surface::{PreparedTerrainSurface, TerrainSurfaceSnapshot};

mod lineage;
pub use lineage::MAX_TERRAIN_LINEAGE_BYTES;

use std::collections::BTreeSet;
use std::fmt;

use carto_core::command::{ChangeFacet, ChangeSet, Command, CommandError};
pub use carto_core::derived_terrain::{
    ClassKind, ClassSettings, ClassSimplification, ContourSettings, ContourSimplification,
    ContourUnit, DerivedTerrainInput, DerivedTerrainProduct, DerivedTerrainVector,
};
pub use carto_core::terrain::GridWindow;
use carto_core::{Layer, LayerId, LayerKind, Project, VectorSource, VectorStyle};
use carto_data::terrain::{
    NativeElevationProvider, TerrainResolver, TerrainUrlResolver, reopen_elevation_sources,
};
use carto_data::{
    Database,
    derived_vector::{self, ClassLimits, ContourLimits, PreparedDerivedVector},
};
use carto_terrain::TerrainReadControl;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

mod publication;
use publication::PreparedGenerationPublication;

use crate::terrain::TerrainJobLease;
use crate::{
    DataVersion, JobHandle, JobId, JobRequest, JobSpec, JobTicket, LayerSummary, Session,
    SessionError, Started, TerrainAssetStore,
};
fn error(s: impl Into<String>) -> SessionError {
    SessionError::Other(s.into())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContourSpec {
    pub source: LayerId,
    /// None means the complete processing grid, never the canvas viewport.
    pub aoi: Option<GridWindow>,
    pub settings: ContourSettings,
    pub parent: Option<LayerId>,
    /// Refresh an existing generated layer, retaining its current style/name.
    pub replace: Option<LayerId>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClassSpec {
    pub source: LayerId,
    /// None means all processing-grid samples, including their complete cell footprints.
    pub aoi: Option<GridWindow>,
    pub settings: ClassSettings,
    pub parent: Option<LayerId>,
    pub replace: Option<LayerId>,
}
struct GenerationSpec {
    source: LayerId,
    aoi: Option<GridWindow>,
    product: DerivedTerrainProduct,
    parent: Option<LayerId>,
    replace: Option<LayerId>,
}
pub struct ContourSnapshot(DerivedSnapshot);
pub struct ClassSnapshot(DerivedSnapshot);
pub struct PreparedContours(PreparedVectors);
pub struct PreparedClasses(PreparedVectors);
struct DerivedSnapshot {
    job: TerrainJobLease,
    spec: GenerationSpec,
    input: DerivedTerrainInput,
    aoi: GridWindow,
    destination: Vec<LayerId>,
    old_source: Option<VectorSource>,
    database: Option<Database>,
    version: Option<DataVersion>,
    assets: TerrainAssetStore,
    url_resolver: Option<Arc<TerrainUrlResolver>>,
    /// The generation's job (#497/#328) when started through a `*_job`
    /// entry point: started by `prepare`, ended by the commit.
    record: Option<JobHandle>,
}
struct PreparedVectors {
    snapshot: DerivedSnapshot,
    generation: PreparedDerivedVector,
    database_for_session: Option<Database>,
    surface: Option<(Layer, carto_core::TerrainSurfaceRecipe)>,
}
impl PreparedContours {
    pub fn descriptor(&self) -> &DerivedTerrainVector {
        self.0.generation.descriptor()
    }
}
impl PreparedClasses {
    pub fn descriptor(&self) -> &DerivedTerrainVector {
        self.0.generation.descriptor()
    }
}
impl ContourSnapshot {
    /// Ephemeral source authority, retained through all nested descriptor reads.
    pub fn with_url_resolver(mut self, resolver: Arc<TerrainUrlResolver>) -> Self {
        self.0.url_resolver = Some(resolver);
        self
    }
    /// The generation's job, when started by `snapshot_contours_job`.
    pub fn job_id(&self) -> Option<&JobId> {
        self.0.record.as_ref().map(JobHandle::id)
    }
    pub fn prepare(self) -> Result<PreparedContours, SessionError> {
        self.prepare_with_limits(ContourLimits::default())
    }
    pub fn prepare_with_limits(
        self,
        limits: ContourLimits,
    ) -> Result<PreparedContours, SessionError> {
        self.0
            .prepare(WorkLimits::Contours(limits))
            .map(PreparedContours)
    }
}
impl ClassSnapshot {
    /// Ephemeral source authority, retained through all nested descriptor reads.
    pub fn with_url_resolver(mut self, resolver: Arc<TerrainUrlResolver>) -> Self {
        self.0.url_resolver = Some(resolver);
        self
    }
    /// The generation's job, when started by `snapshot_classes_job`.
    pub fn job_id(&self) -> Option<&JobId> {
        self.0.record.as_ref().map(JobHandle::id)
    }
    pub fn prepare(self) -> Result<PreparedClasses, SessionError> {
        self.prepare_with_limits(ClassLimits::default())
    }
    pub fn prepare_with_limits(self, limits: ClassLimits) -> Result<PreparedClasses, SessionError> {
        self.0
            .prepare(WorkLimits::Classes(limits))
            .map(PreparedClasses)
    }
}
enum WorkLimits {
    Contours(ContourLimits),
    Classes(ClassLimits),
}
/// A cancellation of `control` reported as one, whatever error the lower
/// layer turned it into, so the job records `cancelled`, not `failed`.
fn cancellation_or(control: &TerrainReadControl, error: SessionError) -> SessionError {
    if control.check_cancelled().is_err() {
        SessionError::Cancelled
    } else {
        error
    }
}
impl DerivedSnapshot {
    /// Starts the job (stage `prepare`) when there is one; a failure ends it.
    fn prepare(mut self, limits: WorkLimits) -> Result<PreparedVectors, SessionError> {
        let record = self.record.take();
        let control = self.job.control.clone();
        if let Some(job) = &record {
            if let Err(error) = job.start_unless_cancelled(&|| control.check_cancelled().is_err()) {
                return Err(cancellation_or(&control, error));
            }
            job.progress("prepare", 0, None);
        }
        match (self.prepare_unrecorded(limits), record) {
            (Ok(mut prepared), record) => {
                prepared.snapshot.record = record;
                Ok(prepared)
            }
            (Err(error), Some(job)) => {
                job.finish(Err(cancellation_or(&control, error)), Vec::new(), None)
            }
            (Err(error), None) => Err(error),
        }
    }
    fn prepare_unrecorded(mut self, limits: WorkLimits) -> Result<PreparedVectors, SessionError> {
        self.job.check()?;
        let materialized = self
            .assets
            .materialize(&self.input.managed_files, &self.job.control)?;
        let root = materialized.root()?;
        let resolver = TerrainResolver {
            package_dir: Some(root.path().to_path_buf()),
            url_resolver: self.url_resolver.clone(),
        };
        let sources = reopen_elevation_sources(
            &self.input.sources,
            &self.input.grid,
            &self.input.preprocessing,
            &resolver,
            &self.job.control,
        )?;
        let mut provider = NativeElevationProvider::open(&sources, &self.job.control)?;
        let database = self
            .database
            .take()
            .map(Ok)
            .unwrap_or_else(Database::open_in_memory)?;
        let table = format!(
            "{}{}",
            derived_vector::GENERATION_TABLE_PREFIX,
            LayerId::new().to_string().replace('-', "")
        );
        let generation = match (&self.spec.product, limits) {
            (DerivedTerrainProduct::Contours(settings), WorkLimits::Contours(limits)) => {
                derived_vector::prepare_contours(
                    database,
                    table,
                    self.input.clone(),
                    self.aoi,
                    settings.clone(),
                    &mut provider,
                    &self.job.control,
                    limits,
                )?
            }
            (DerivedTerrainProduct::ClassPolygons(settings), WorkLimits::Classes(limits)) => {
                derived_vector::prepare_classes(
                    database,
                    table,
                    self.input.clone(),
                    self.aoi,
                    settings.clone(),
                    &mut provider,
                    &self.job.control,
                    limits,
                )?
            }
            _ => return Err(error("derived generation limits do not match the product")),
        };
        let database_for_session = if self.version.is_none() {
            Some(generation.database_clone()?)
        } else {
            None
        };
        self.job.check()?;
        Ok(PreparedVectors {
            snapshot: self,
            generation,
            database_for_session,
            surface: None,
        })
    }
}

fn physical_input(project: &Project, id: LayerId) -> Result<DerivedTerrainInput, SessionError> {
    let layer = project
        .layer(id)
        .ok_or_else(|| error("terrain source layer no longer exists"))?;
    match &layer.kind {
        LayerKind::Terrain { document } => {
            let processing = document
                .processing
                .as_ref()
                .ok_or_else(|| error("terrain processing grid is unresolved"))?;
            let mut preprocessing = document
                .preprocessing
                .clone()
                .ok_or_else(|| error("terrain preprocessing is unresolved"))?;
            // Contours v1 deliberately use original physical support. An artistic
            // pipeline or configured shade/void-fill is never an implicit input.
            preprocessing.void_fill = None;
            Ok(DerivedTerrainInput {
                source_layer: id,
                sources: document.sources.clone(),
                grid: processing.grid.clone(),
                preprocessing,
                managed_files: document.managed_files.clone(),
            })
        }
        LayerKind::Vector {
            source:
                VectorSource::Table {
                    derived: Some(derived),
                    ..
                },
            ..
        } => Ok(derived.input.clone()),
        _ => Err(error(
            "select a prepared terrain or generated terrain-vector layer",
        )),
    }
}
impl Session {
    /// Generation tables are immutable because history and prepared exports can
    /// reference the same generation. Style, filter and label edits remain normal.
    pub(crate) fn require_mutable_vector_data(&self, id: &str) -> Result<(), SessionError> {
        self.require_imported_attributes(id)?;
        let layer = self
            .project
            .layer(Self::parse_id(id)?)
            .ok_or_else(|| error("layer does not exist"))?;
        if self
            .project
            .visibility
            .iter()
            .flat_map(|v| &v.scenarios)
            .filter_map(|s| s.cohort.as_ref())
            .any(|c| c.snapshot.layer_id == layer.id)
        {
            return Err(error(
                "Change this saved membership through Observer Scenarios, where its evidence and counts can be reviewed together.",
            ));
        }
        if let LayerKind::Vector {
            source: VectorSource::Table { table, .. },
            ..
        } = &layer.kind
            && carto_core::geographic_fork::is_features_table(table)
        {
            return Err(error(
                "Use the geographic editor to make an undoable change to the editable copy.",
            ));
        }
        if matches!(
            &layer.kind,
            LayerKind::Vector {
                source: VectorSource::Table {
                    table,
                    derived,
                    ..
                },
                ..
            } if derived.is_some() || derived_vector::is_generation_table(table)
        ) {
            return Err(error(
                "generated terrain data is immutable; regenerate it to change its attributes or geometry",
            ));
        }
        Ok(())
    }
    pub fn snapshot_contours(
        &self,
        spec: ContourSpec,
        control: TerrainReadControl,
    ) -> Result<ContourSnapshot, SessionError> {
        self.snapshot_derived(
            GenerationSpec {
                source: spec.source,
                aoi: spec.aoi,
                product: DerivedTerrainProduct::Contours(spec.settings),
                parent: spec.parent,
                replace: spec.replace,
            },
            control,
        )
        .map(ContourSnapshot)
    }
    pub fn snapshot_classes(
        &self,
        spec: ClassSpec,
        control: TerrainReadControl,
    ) -> Result<ClassSnapshot, SessionError> {
        self.snapshot_derived(
            GenerationSpec {
                source: spec.source,
                aoi: spec.aoi,
                product: DerivedTerrainProduct::ClassPolygons(spec.settings),
                parent: spec.parent,
                replace: spec.replace,
            },
            control,
        )
        .map(ClassSnapshot)
    }
    /// [`snapshot_contours`](Self::snapshot_contours) as a job (#328,
    /// `terrain.contours.run`, label "Generate contours"): registered here,
    /// started by `prepare` (stage `prepare`) and ended by
    /// [`commit_contours`](Self::commit_contours) (stage `commit`, result
    /// `{"layer_id": …}`). Cancelling the job cancels `control`; a retried
    /// idempotency key returns the existing job and captures nothing.
    pub fn snapshot_contours_job(
        &self,
        spec: ContourSpec,
        control: TerrainReadControl,
        request: JobRequest,
    ) -> Result<Started<ContourSnapshot>, SessionError> {
        self.snapshot_contours_registered(spec, control, request, false)
    }
    /// [`snapshot_contours_job`](Self::snapshot_contours_job), marked inline
    /// when the caller runs the whole job inside one session call.
    pub(crate) fn snapshot_contours_registered(
        &self,
        spec: ContourSpec,
        control: TerrainReadControl,
        request: JobRequest,
        inline: bool,
    ) -> Result<Started<ContourSnapshot>, SessionError> {
        let generation = GenerationSpec {
            source: spec.source,
            aoi: spec.aoi,
            product: DerivedTerrainProduct::Contours(spec.settings),
            parent: spec.parent,
            replace: spec.replace,
        };
        Ok(
            match self.snapshot_derived_job(
                ("terrain.contours.run", "Generate contours"),
                generation,
                control,
                request,
                inline,
            )? {
                Started::New(snapshot) => Started::New(ContourSnapshot(snapshot)),
                Started::Existing(record) => Started::Existing(record),
            },
        )
    }
    /// [`snapshot_classes`](Self::snapshot_classes) as a job (#328,
    /// `terrain.classes.run`, label "Generate classes"), as
    /// [`snapshot_contours_job`](Self::snapshot_contours_job).
    pub fn snapshot_classes_job(
        &self,
        spec: ClassSpec,
        control: TerrainReadControl,
        request: JobRequest,
    ) -> Result<Started<ClassSnapshot>, SessionError> {
        self.snapshot_classes_registered(spec, control, request, false)
    }
    pub(crate) fn snapshot_classes_registered(
        &self,
        spec: ClassSpec,
        control: TerrainReadControl,
        request: JobRequest,
        inline: bool,
    ) -> Result<Started<ClassSnapshot>, SessionError> {
        let generation = GenerationSpec {
            source: spec.source,
            aoi: spec.aoi,
            product: DerivedTerrainProduct::ClassPolygons(spec.settings),
            parent: spec.parent,
            replace: spec.replace,
        };
        Ok(
            match self.snapshot_derived_job(
                ("terrain.classes.run", "Generate classes"),
                generation,
                control,
                request,
                inline,
            )? {
                Started::New(snapshot) => Started::New(ClassSnapshot(snapshot)),
                Started::Existing(record) => Started::Existing(record),
            },
        )
    }
    fn snapshot_derived_job(
        &self,
        (operation, label): (&'static str, &'static str),
        spec: GenerationSpec,
        control: TerrainReadControl,
        request: JobRequest,
        inline: bool,
    ) -> Result<Started<DerivedSnapshot>, SessionError> {
        let cancel = control.clone();
        let mut job = JobSpec::import(operation, request)
            .labelled(label)
            .on_cancel(move || cancel.cancel());
        job.kind = crate::JobKind::Terrain;
        if inline {
            job = job.run_inline();
        }
        let handle =
            match self.register_job_with_read_cancellation(job, control.cancellation_token())? {
                JobTicket::New(handle) => handle,
                JobTicket::Existing(record) => return Ok(Started::Existing(record)),
            };
        match self.snapshot_derived(spec, control.clone()) {
            Ok(mut snapshot) => {
                snapshot.record = Some(handle);
                Ok(Started::New(snapshot))
            }
            Err(error) => handle.finish(Err(cancellation_or(&control, error)), Vec::new(), None),
        }
    }
    fn snapshot_derived(
        &self,
        spec: GenerationSpec,
        control: TerrainReadControl,
    ) -> Result<DerivedSnapshot, SessionError> {
        let job = self.terrain_job(control)?;
        self.check_unlocked(spec.source)?;
        let input = physical_input(&self.project, spec.source)?;
        input.validate().map_err(error)?;
        match &spec.product {
            DerivedTerrainProduct::Contours(settings) => settings.validate(),
            DerivedTerrainProduct::ClassPolygons(settings) => settings.validate(),
        }
        .map_err(error)?;
        let aoi = match spec.aoi {
            Some(aoi) => aoi,
            None => GridWindow {
                x: 0,
                y: 0,
                width: u32::try_from(input.grid.width)
                    .map_err(|_| error("choose a derived-vector AOI narrower than 2³² samples"))?,
                height: u32::try_from(input.grid.height)
                    .map_err(|_| error("choose a derived-vector AOI shorter than 2³² samples"))?,
            },
        };
        match &spec.product {
            DerivedTerrainProduct::Contours(_) => {
                carto_core::derived_terrain::validate_aoi(&input.grid, aoi)
            }
            DerivedTerrainProduct::ClassPolygons(_) => {
                carto_core::derived_terrain::validate_class_aoi(&input.grid, aoi)
            }
        }
        .map_err(error)?;
        let destination = self.terrain_destination(spec.parent)?;
        let old_source = if let Some(target) = spec.replace {
            self.check_unlocked(target)?;
            let layer = self
                .project
                .layer(target)
                .ok_or_else(|| error("generated replacement layer does not exist"))?;
            let LayerKind::Vector {
                source:
                    source @ VectorSource::Table {
                        derived: Some(_), ..
                    },
                ..
            } = &layer.kind
            else {
                return Err(error("only generated vectors can be regenerated"));
            };
            let VectorSource::Table {
                derived: Some(previous),
                ..
            } = source
            else {
                unreachable!()
            };
            if std::mem::discriminant(&previous.product) != std::mem::discriminant(&spec.product) {
                return Err(error(
                    "regeneration must preserve the generated product kind",
                ));
            }
            Some(source.clone())
        } else {
            None
        };
        self.terrain_assets.require(&input.managed_files)?;
        let database = self.db.as_ref().map(Database::try_clone).transpose()?;
        let version = database.as_ref().map(|db| DataVersion {
            database_id: db.id(),
            revision: self.data_revision,
        });
        Ok(DerivedSnapshot {
            job,
            spec,
            input,
            aoi,
            destination,
            old_source,
            database,
            version,
            assets: self.terrain_assets.clone(),
            url_resolver: None,
            record: None,
        })
    }
    pub fn commit_contours(
        &mut self,
        prepared: PreparedContours,
        name: &str,
    ) -> Result<LayerSummary, SessionError> {
        self.commit_derived(prepared.0, name, None)
    }
    pub fn commit_classes(
        &mut self,
        prepared: PreparedClasses,
        name: &str,
    ) -> Result<LayerSummary, SessionError> {
        self.commit_derived(prepared.0, name, None)
    }
    fn commit_derived(
        &mut self,
        mut prepared: PreparedVectors,
        name: &str,
        surface_sources: Option<&carto_data::terrain::PreparedElevationSources>,
    ) -> Result<LayerSummary, SessionError> {
        let Some(job) = prepared.snapshot.record.take() else {
            return self.commit_derived_unrecorded(prepared, name, surface_sources);
        };
        job.progress("commit", 0, None);
        let control = prepared.snapshot.job.control.clone();
        let revision = self.revision();
        let result = self.commit_derived_unrecorded(prepared, name, surface_sources);
        let result = result.map_err(|error| {
            // A failed compensation records an integrity revision. Stop does
            // not make that actual partial effect a clean cancellation.
            if self.revision() == revision {
                cancellation_or(&control, error)
            } else {
                error
            }
        });
        let value = result
            .as_ref()
            .ok()
            .map(|layer| serde_json::json!({ "layer_id": layer.id }));
        job.finish(result, Vec::new(), value)
    }
    fn commit_derived_unrecorded(
        &mut self,
        mut prepared: PreparedVectors,
        name: &str,
        surface_sources: Option<&carto_data::terrain::PreparedElevationSources>,
    ) -> Result<LayerSummary, SessionError> {
        let capture = &prepared.snapshot;
        capture.job.check_session(self)?;
        let current = self.db.as_ref().map(|db| DataVersion {
            database_id: db.id(),
            revision: self.data_revision,
        });
        if current != capture.version {
            return Err(error(
                "Map data changed during terrain-vector generation; try again",
            ));
        }
        self.check_unlocked(capture.spec.source)?;
        if physical_input(&self.project, capture.spec.source)? != capture.input {
            return Err(error(
                "Terrain source changed during terrain-vector generation; try again",
            ));
        }
        if self.terrain_destination(capture.spec.parent)? != capture.destination {
            return Err(error("Derived destination changed during generation"));
        }
        self.terrain_assets.require(&capture.input.managed_files)?;
        prepared.generation.descriptor().validate().map_err(error)?;
        let new_source = VectorSource::Table {
            table: prepared.generation.table().into(),
            geometry_column: "geom".into(),
            crs: capture.input.grid.crs.clone(),
            derived: Some(Box::new(prepared.generation.descriptor().clone())),
        };
        let id;
        let new_layer;
        let is_surface = prepared.surface.is_some();
        if let Some(target) = capture.spec.replace {
            self.check_unlocked(target)?;
            let layer = self
                .project
                .layer(target)
                .ok_or_else(|| error("Derived replacement layer disappeared"))?;
            let LayerKind::Vector {
                source,
                label_overrides,
                ..
            } = &layer.kind
            else {
                return Err(error("Derived replacement is no longer a vector"));
            };
            if Some(source) != capture.old_source.as_ref() {
                return Err(error(
                    "Derived generation changed while preparing its replacement",
                ));
            }
            let VectorSource::Table {
                derived: Some(previous),
                ..
            } = source
            else {
                return Err(error("Derived replacement lost its lineage"));
            };
            let next = prepared.generation.descriptor();
            if previous.fingerprint == next.fingerprint
                && previous.content_revision != next.content_revision
            {
                return Err(error(
                    "Identical derived input produced different output; regeneration was not applied",
                ));
            }
            if !label_overrides.is_empty() && previous.fingerprint != next.fingerprint {
                return Err(error(
                    "Derived geometry/settings changed with manual label overrides; review the existing feature keys and geometry signatures before regenerating",
                ));
            }
            id = target;
            new_layer = None;
        } else {
            if name.trim().is_empty() || name.chars().any(char::is_control) {
                return Err(error("generated layer needs a name"));
            }
            let style = match &capture.spec.product {
                DerivedTerrainProduct::Contours(_) => contour_style()?,
                DerivedTerrainProduct::ClassPolygons(settings) => class_style(settings)?,
            };
            let layer = if let Some((relief, recipe)) = prepared.surface.take() {
                // Layer order is bottom first. One inserted root owns the
                // relief and its editable, original-support contour overlay.
                let contours = Layer::vector("Contours", new_source.clone(), style);
                let mut group = Layer::group(name, vec![relief, contours]);
                group.source = Some(carto_core::LayerSource::TerrainSurfaceV1 { recipe });
                group
            } else {
                Layer::vector(name, new_source.clone(), style)
            };
            id = layer.id;
            new_layer = Some(layer);
        }
        // Everything after this preflight is the single Command's model/COMMIT
        // transition. New empty sessions adopt their already-cloned DB only
        // after success; failure leaves the original model/DB/history unchanged.
        let label = match (&capture.spec.product, capture.spec.replace.is_some()) {
            _ if is_surface => "Build Terrain Surface",
            (DerivedTerrainProduct::Contours(_), false) => "Generate contours",
            (DerivedTerrainProduct::Contours(_), true) => "Regenerate contours",
            (DerivedTerrainProduct::ClassPolygons(_), false) => "Generate class polygons",
            (DerivedTerrainProduct::ClassPolygons(_), true) => "Regenerate class polygons",
        };
        let generation_table = prepared.generation.table().to_owned();
        let publication = PreparedGenerationPublication::new(prepared.generation);
        let command = PublishDerived {
            label,
            generation: Some(publication.clone()),
            id,
            parent: capture.spec.parent,
            layer: new_layer,
            old_source: capture.old_source.clone(),
            new_source,
            _assets: capture.assets.clone(),
        };
        let mut database = prepared.database_for_session.take();
        #[cfg(test)]
        let gate = self.terrain_job_before_publication.take();
        let current_database = &mut self.db;
        let result = self.history.transaction_for_with_publication(
            &mut self.project,
            label,
            None,
            |history, project| {
                history.execute(project, Box::new(command))?;
                #[cfg(test)]
                if let Some(gate) = gate {
                    gate.hold();
                }
                // Source files can change independently of this Session while a
                // user reviews the preview, or while the SQL command is applying.
                // Refusal here compensates both the model and private SQL table.
                if let Some(sources) = surface_sources {
                    sources.check_source_revisions(&capture.job.control)?;
                }
                Ok::<_, SessionError>(())
            },
            || {
                publication.retain();
                database
                    .take()
                    .map(|database| current_database.replace(database))
            },
        );
        if result.is_err()
            && referenced_generation_tables(&self.project)
                .contains(&generation_table.to_ascii_lowercase())
        {
            // Integrity failure is factual partial publication, not Cancelled.
            // Keep data still referenced by the actual model for recovery.
            publication.retain();
            if self.db.is_none() {
                self.db = database.take();
            }
        }
        drop(publication);
        self.after_history();
        let ((), displaced_database) = result?;
        drop(displaced_database);
        self.layer_summary(id)
    }
}

fn contour_style() -> Result<VectorStyle, SessionError> {
    VectorStyle::from_json(r##"{"rules":[{"name":"Index contours","filter":"is_index","symbol":{"layers":[{"type":"stroke","color":"#795d45","width":0.8}]}},{"name":"Intermediate contours","filter":"NOT is_index","symbol":{"layers":[{"type":"stroke","color":"#94765c","width":0.35}]}}]}"##).map_err(|e|error(e.to_string()))
}
fn class_style(settings: &ClassSettings) -> Result<VectorStyle, SessionError> {
    const SLOPE: [&str; 5] = ["#e5f5b1", "#a1d76a", "#fdd977", "#ef8a62", "#b3584f"];
    const ASPECT: [&str; 8] = [
        "#e8b6b2", "#ead29d", "#cbd6a0", "#a6cfbc", "#a9cbdc", "#b5bae0", "#ceb4da", "#dfb0c4",
    ];
    let palette: &[&str] = if settings.kind == ClassKind::Slope {
        &SLOPE
    } else {
        &ASPECT
    };
    let count = settings.range_count() + usize::from(settings.flat_code().is_some());
    let mut rules = Vec::with_capacity(count);
    for i in 0..count {
        let definition = settings.definition(i as u16).map_err(error)?;
        let color = if Some(i as u16) == settings.flat_code() {
            "#d4d4d4"
        } else {
            palette[i % palette.len()]
        };
        rules.push(
            serde_json::json!({"name":definition.label,"filter":format!("class_id = {i}"),
            "symbol":{"layers":[{"type":"fill","color":color}]}}),
        );
    }
    VectorStyle::from_json(&serde_json::json!({"rules":rules}).to_string())
        .map_err(|e| error(e.to_string()))
}
struct PublishDerived {
    label: &'static str,
    generation: Option<PreparedGenerationPublication>,
    id: LayerId,
    parent: Option<LayerId>,
    layer: Option<Layer>,
    old_source: Option<VectorSource>,
    new_source: VectorSource,
    _assets: TerrainAssetStore,
}
impl fmt::Debug for PublishDerived {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PublishDerived")
            .field("id", &self.id)
            .finish()
    }
}
impl Command for PublishDerived {
    fn changes(&self) -> ChangeSet {
        let mut set = ChangeSet::layer(self.id, ChangeFacet::Tree);
        set.add_layer(self.id, ChangeFacet::Data);
        if self.old_source.is_none() {
            // A new layer: the group it joins changes too.
            set.add_parents([self.parent]);
        }
        set
    }
    fn label(&self) -> String {
        self.label.into()
    }
    fn touches_data(&self) -> bool {
        true
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        if let Some(expected) = &self.old_source {
            let layer = project
                .layer(self.id)
                .ok_or(CommandError::LayerNotFound(self.id))?;
            if !matches!(&layer.kind,LayerKind::Vector{source,..} if source==expected) {
                return Err(CommandError::Other(
                    "derived source changed before publication".into(),
                ));
            }
        } else if project.layer(self.id).is_some() || project.children_of(self.parent).is_none() {
            return Err(CommandError::Other(
                "derived destination changed before publication".into(),
            ));
        }
        if let Some(prepared) = &mut self.generation {
            prepared
                .commit()
                .map_err(|e| CommandError::Other(e.to_string()))?;
        }
        if self.old_source.is_some() {
            let Some(Layer {
                kind: LayerKind::Vector { source, .. },
                ..
            }) = project.layer_mut(self.id)
            else {
                return Err(CommandError::LayerNotFound(self.id));
            };
            *source = self.new_source.clone();
        } else {
            project
                .attach(
                    self.parent,
                    usize::MAX,
                    self.layer.as_ref().expect("new layer").clone(),
                )
                .map_err(|_| CommandError::Other("derived destination disappeared".into()))?;
        }
        // The outer owner keeps native cleanup armed until History's final
        // publication accepts this model, or compensation has actually settled.
        drop(self.generation.take());
        Ok(())
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        if let Some(previous) = &self.old_source {
            let Some(Layer {
                kind: LayerKind::Vector { source, .. },
                ..
            }) = project.layer_mut(self.id)
            else {
                return Err(CommandError::LayerNotFound(self.id));
            };
            if *source != self.new_source {
                return Err(CommandError::Other(
                    "derived source changed before Undo".into(),
                ));
            }
            *source = previous.clone();
        } else {
            self.layer = Some(
                project
                    .detach(self.id)
                    .ok_or(CommandError::LayerNotFound(self.id))?,
            );
        }
        Ok(())
    }
}

pub(crate) fn referenced_generation_tables(project: &Project) -> BTreeSet<String> {
    fn visit(layers: &[Layer], tables: &mut BTreeSet<String>) {
        for layer in layers {
            match &layer.kind {
                LayerKind::Vector {
                    source: VectorSource::Table { table, .. },
                    ..
                } if derived_vector::is_generation_table(table) => {
                    tables.insert(table.to_ascii_lowercase());
                }
                LayerKind::Group { children } => visit(children, tables),
                _ => {}
            }
        }
    }
    let mut tables = BTreeSet::new();
    visit(&project.layers, &mut tables);
    use carto_core::derived::{DerivedLineage, DerivedStorage};
    if let Some(settings) = &project.visibility {
        for receipt in settings.scenarios.iter().filter_map(|s| s.cohort.as_ref()) {
            tables.insert(receipt.table());
        }
    }
    for fork in project.geographic_forks.values() {
        tables.insert(fork.base_table());
        for binding in fork.lookout_records.values() {
            let mut retain = |generation| {
                tables.insert(carto_core::geographic_fork::table(
                    fork.layer_id,
                    generation,
                    true,
                ));
            };
            retain(binding.original_generation);
            for decision in &binding.reconciliations {
                retain(decision.previous_generation);
                retain(decision.incoming_generation);
            }
        }
        tables.insert(fork.current_table());
        if let Some(pending) = &fork.incoming {
            tables.insert(carto_core::geographic_fork::table(
                fork.layer_id,
                pending.generation,
                true,
            ));
        }
    }
    for r in project.derived_results.values() {
        for store in r.storages() {
            if let DerivedStorage::Table { table } = store {
                tables.insert(table.clone());
            }
        }
        for output in &r.outputs {
            if let DerivedLineage::FeatureEdges { edges_table, .. } = &output.lineage {
                tables.insert(edges_table.clone());
            }
        }
    }
    tables
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContourSourceInfo {
    pub width: u64,
    pub height: u64,
    pub generated: bool,
    pub settings: ContourSettings,
    pub aoi: Option<GridWindow>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClassSourceInfo {
    pub width: u64,
    pub height: u64,
    pub generated: bool,
    pub settings: ClassSettings,
    pub aoi: Option<GridWindow>,
}
impl Session {
    pub fn class_source_info(&self, id: &str) -> Result<ClassSourceInfo, SessionError> {
        let id: LayerId = id.parse().map_err(|_| error("invalid terrain layer ID"))?;
        let input = physical_input(&self.project, id)?;
        let prior = self.project.layer(id).and_then(|layer| match &layer.kind {
            LayerKind::Vector {
                source:
                    VectorSource::Table {
                        derived: Some(derived),
                        ..
                    },
                ..
            } if matches!(derived.product, DerivedTerrainProduct::ClassPolygons(_)) => {
                Some(derived)
            }
            _ => None,
        });
        let settings = match prior.map(|d| &d.product) {
            Some(DerivedTerrainProduct::ClassPolygons(settings)) => settings.clone(),
            _ => ClassSettings::default(),
        };
        Ok(ClassSourceInfo {
            width: input.grid.width,
            height: input.grid.height,
            generated: prior.is_some(),
            settings,
            aoi: prior.map(|d| d.aoi),
        })
    }
    pub fn contour_source_info(&self, id: &str) -> Result<ContourSourceInfo, SessionError> {
        let id: LayerId = id.parse().map_err(|_| error("invalid terrain layer ID"))?;
        let input = physical_input(&self.project, id)?;
        let prior = self.project.layer(id).and_then(|layer| match &layer.kind {
            LayerKind::Vector {
                source:
                    VectorSource::Table {
                        derived: Some(derived),
                        ..
                    },
                ..
            } => Some(derived),
            _ => None,
        });
        let settings = match prior.map(|d| &d.product) {
            Some(DerivedTerrainProduct::Contours(settings)) => settings.clone(),
            Some(DerivedTerrainProduct::ClassPolygons(_)) => {
                return Err(error(
                    "select terrain or a generated contour layer for contour settings",
                ));
            }
            None => ContourSettings::default(),
        };
        Ok(ContourSourceInfo {
            width: input.grid.width,
            height: input.grid.height,
            generated: prior.is_some(),
            settings,
            aoi: prior.map(|d| d.aoi),
        })
    }
}

#[cfg(test)]
mod tests;
