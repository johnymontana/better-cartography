//! Detached inspection owns a read connection and the terrain assets which
//! back the captured project. Keep a stamp for each read until publication.
use super::*;
use crate::{
    DataVersion, JobRegistry,
    terrain::TerrainReadGuard,
    terrain_assets::{PreparedTerrainSources, TerrainAssetStore},
};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub(in crate::preflight) struct Dependencies {
    pub(in crate::preflight) control: Option<TerrainReadControl>,
    data: Option<DataVersion>,
    assets: TerrainAssetStore,
    catalog: Option<Arc<carto_catalog::Catalog>>,
    guard: Option<TerrainReadGuard>,
    jobs: Arc<JobRegistry>,
    observations: Arc<Mutex<Vec<PreparedTerrainSources>>>,
}

fn stale() -> SessionError {
    SessionError::Other("The terrain or feature sources changed. Run preflight again.".into())
}

impl Dependencies {
    pub(in crate::preflight) fn capture(s: &Session) -> Option<Self> {
        let mut any = false;
        for page in &s.project.pages {
            crate::page_terrain::visible(&page.items, &mut |_| any = true);
            if any {
                break;
            }
        }
        any.then(|| Self {
            control: None,
            data: s.mask_version(),
            assets: s.terrain_assets.clone(),
            catalog: s.acquisition_catalog.clone(),
            guard: s.terrain_read_guard().ok(),
            jobs: s.jobs.clone(),
            observations: Default::default(),
        })
    }
    pub(in crate::preflight) fn attach(
        &self,
        s: &mut Session,
        db: Option<&carto_data::Database>,
    ) -> Result<(), SessionError> {
        s.db = db.map(carto_data::Database::try_clone).transpose()?;
        s.data_revision = self.data.map_or(0, |v| v.revision);
        s.terrain_assets = self.assets.clone();
        s.acquisition_catalog = self.catalog.clone();
        Ok(())
    }

    pub(in crate::preflight) fn read_control(
        &self,
        default_bytes: u64,
    ) -> Result<TerrainReadControl, SessionError> {
        match &self.control {
            Some(control) => Ok(control.clone()),
            None => TerrainReadControl::new(default_bytes).map_err(Into::into),
        }
    }

    pub(in crate::preflight) fn verify(&self, s: &Session) -> Result<(), SessionError> {
        if s.mask_version() != self.data
            || !match (&s.acquisition_catalog, &self.catalog) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            }
        {
            return Err(stale());
        }
        self.guard.as_ref().ok_or_else(stale)?.check()?;
        let control = self.read_control(256 << 20)?;
        for read in self.observations.lock().map_err(|_| stale())?.iter() {
            read.sources.check_source_revisions(&control)?;
        }
        Ok(())
    }
}

pub(super) fn with_surface(
    s: &Session,
    id: SceneId,
    dependencies: Option<&Dependencies>,
    control: &TerrainReadControl,
    inspect: impl FnOnce(Option<&SceneSurface>) -> Result<(), SessionError>,
) -> Result<(), SessionError> {
    let _owner = dependencies
        .map(|d| d.guard.as_ref().ok_or_else(stale)?.register(control))
        .transpose()?;
    let prepared = s
        .snapshot_preflight_surface(id, control.clone(), dependencies.map(|d| d.jobs.clone()))
        .and_then(|snapshot| snapshot.prepare());
    let prepared = match prepared {
        Ok(grid) => grid,
        Err(SessionError::Cancelled) => return Err(SessionError::Cancelled),
        Err(_) => {
            control.check_cancelled()?;
            return inspect(None);
        }
    };
    let stamp = s.inspect_preflight_surface(prepared, |grid| inspect(Some(grid)))?;
    if let Some(d) = dependencies {
        d.observations.lock().map_err(|_| stale())?.push(stamp);
    }
    Ok(())
}
