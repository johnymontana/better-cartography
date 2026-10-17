//! Actual pinned terrain-input verification for proposal row eligibility.
//! No controller invalidation, History transaction or publication permit is
//! held during hashing, native opening, identity checks or owner destruction.
use super::*;
use crate::terrain_assets::{PreparedTerrainSources, TerrainSourceCheck};
use carto_core::LayerKind;
use carto_data::terrain::NativeElevationProvider;

struct AcquiredProposalSource {
    // Native workers close before their prepared staging/root owners retire.
    provider: NativeElevationProvider,
    _prepared: PreparedTerrainSources,
}
pub(super) struct PreparedProposalSources {
    sources: Vec<AcquiredProposalSource>,
    owner: AgentDocumentControl,
    read: crate::terrain::TerrainReadLease,
    _cancel: crate::agent_control::AgentReadCancellationLease,
    control: MapExportControl,
    reader: AgentRunControl,
}
impl PreparedProposalSources {
    pub(super) fn check(&self, session: &Session) -> Result<(), ProposalError> {
        // Close/Stop takes precedence over source errors. The private reader
        // never becomes a History control or supplies mutation authority.
        if self.owner.is_closed() || !self.owner.same_document(&session.agent_document_control()) {
            return Err(denied("host.document_closed_or_replaced"));
        }
        session
            .check_agent_control(&self.reader, "agent.proposal.check")
            .map_err(ProposalError::Outcome)?;
        self.read.check()?;
        self.control.terrain().check_cancelled()?;
        for source in &self.sources {
            source.provider.check_sources()?;
        }
        Ok(())
    }
}
impl Session {
    pub(super) fn prepare_proposal_sources(
        &self,
        dependencies: &ProposalDependencies,
    ) -> Result<Option<PreparedProposalSources>, ProposalError> {
        let layers: Vec<_> = dependencies.terrain_layers(self).collect();
        if layers.is_empty() {
            return Ok(None);
        }
        let control = MapExportControl::preview()?; // Existing process-wide budget, unchanged.
        let owner = self.agent_document_control();
        // Controlled status checks retain their real run's Stop token. Native
        // compensation/CLI otherwise gets a private empty dispatch scope solely
        // so Close cancels its source reads without acquiring Engine.session.
        let reader = match self.active_agent_run() {
            Some(reader) => reader,
            None => self.begin_agent_run_scoped(
                &self.document_id().to_string(),
                Some(Vec::new()),
                false,
            )?,
        };
        let cancel = reader.track_read_cancellation(control.terrain().cancellation_token())?;
        let read = self.terrain_read_guard()?.register(control.terrain())?;
        let mut result = PreparedProposalSources {
            sources: Vec::new(),
            owner,
            read,
            _cancel: cancel,
            control,
            reader,
        };
        for id in layers {
            result.check(self)?;
            let opened = (|| -> Result<AcquiredProposalSource, ProposalError> {
                let document = self.terrain_document(&id.to_string())?;
                let prepared = TerrainSourceCheck::new(document, self.terrain_assets.clone())
                    .with_url_resolver(crate::terrain::local_only_url_resolver())
                    .prepare(result.control.terrain())?;
                let provider =
                    NativeElevationProvider::open(&prepared.sources, result.control.terrain())?;
                provider.check_sources()?;
                Ok(AcquiredProposalSource {
                    provider,
                    _prepared: prepared,
                })
            })();
            // An entered Close/Stop must not be masked by simultaneous I/O or
            // integrity failure. No final controller invalidation is published.
            result.check(self)?;
            result.sources.push(opened?);
        }
        result.check(self)?;
        Ok(Some(result))
    }
}
impl ProposalDependencies {
    fn terrain_layers<'a>(
        &'a self,
        session: &'a Session,
    ) -> impl Iterator<Item = carto_core::LayerId> + 'a {
        self.source_layers().filter(|id| {
            matches!(
                session.project.layer(*id).map(|layer| &layer.kind),
                Some(LayerKind::Terrain { .. })
            )
        })
    }
}
pub(super) fn source_integrity_failure(error: &ProposalError) -> bool {
    matches!(
        error,
        ProposalError::Session(SessionError::Terrain(
            carto_terrain::TerrainReadError::SourceChanged(_)
                | carto_terrain::TerrainReadError::InvalidSource(_)
        ))
    )
}
pub(super) const SOURCE_CONFLICT: &str = "Keep current: recorded terrain inputs failed integrity verification. Restore the exact recorded files or import the replacement DEM before compensating this change.";
