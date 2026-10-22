//! A prepared terrain import as one child of a layer group added in one
//! Undo step (#361's basemap recipe): the checks
//! [`Session::commit_terrain_import_as`] makes, with the layer returned
//! instead of committed. The caller adds the group with one `AddLayer` and
//! publishes [`TerrainGroupChild::assets`] in the same History publication.

use std::sync::Arc;

use carto_core::{Layer, LayerKind, LayerSource};

use super::{PreparedTerrainImport, diagnostics, error};
use crate::{Session, SessionError, TerrainAssetStore};

/// A terrain layer ready to be a group's child: the layer, the asset store
/// to swap in when the group is published, and what keeps the prepared
/// files alive until then.
pub(crate) struct TerrainGroupChild {
    pub(crate) layer: Layer,
    /// The session's terrain assets with this layer's managed files
    /// adopted (`TerrainAssetStore::prepare_adoption`).
    pub(crate) assets: TerrainAssetStore,
    /// The prepared sources and stores, dropped after publication.
    pub(crate) keep_alive: Box<dyn std::any::Any + Send>,
}

impl PreparedTerrainImport {
    /// The layer named `name` carrying `source`, after the checks of
    /// `commit_terrain_import_unrecorded` with destination `[]` (a top-level
    /// import, placed in the group by the caller's `AddLayer`). Commits
    /// nothing.
    pub(crate) fn into_group_child(
        self,
        s: &Session,
        name: &str,
        source: Option<LayerSource>,
    ) -> Result<TerrainGroupChild, SessionError> {
        s.terrain_writable()?;
        self.lifecycle.check()?;
        self.control.check_cancelled()?;
        if s.terrain_authoring.instance != self.instance
            || !Arc::ptr_eq(&s.terrain_authoring.lifecycle, &self.lifecycle)
        {
            return Err(error("prepared terrain belongs to a different document"));
        }
        if self.parent.is_some() || !self.destination.is_empty() {
            return Err(error(
                "a group's terrain child is prepared at the top level",
            ));
        }
        if name.trim().is_empty() || name.chars().any(char::is_control) {
            return Err(error("terrain layer needs a nonempty printable name"));
        }
        self.document.validate_storage().map_err(diagnostics)?;
        let assets = s
            .terrain_assets
            .prepare_adoption(&self._store, &self.document.managed_files)?;
        let PreparedTerrainImport {
            document,
            _sources,
            _store,
            _source_store,
            control,
            job,
            ..
        } = self;
        let mut layer = Layer::new(name, LayerKind::Terrain { document });
        layer.source = source;
        Ok(TerrainGroupChild {
            layer,
            assets,
            keep_alive: Box::new((_sources, _store, _source_store, control, job)),
        })
    }
}
