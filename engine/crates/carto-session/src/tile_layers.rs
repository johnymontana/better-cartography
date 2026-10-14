//! Tile basemaps: source validation and one undoable layer insertion.
use crate::{Database, Layer, LayerSummary, RasterSource, RasterStyle, Session, SessionError};
use carto_core::command::AddLayer;

#[derive(Debug, Clone, PartialEq)]
pub struct TileLayerSpec {
    pub name: String,
    pub url: String,
    pub min_zoom: u8,
    pub max_zoom: u8,
    pub tile_size: u32,
    pub subdomains: Vec<String>,
    pub attribution: Option<String>,
}

/// The label of a tile source's job: `Add <name>`, `fallback` unnamed.
pub(crate) fn tile_label(name: &str, fallback: &str) -> String {
    let name = name.trim();
    format!("Add {}", if name.is_empty() { fallback } else { name })
}

impl Session {
    /// [`add_tile_layer`](Self::add_tile_layer) as an inline import job
    /// (#505) of `tile.xyz.add`, its result `{"layer_id": …}`: a retried
    /// idempotency key returns the recorded job and adds no second
    /// basemap. It contacts no server, as the plain call does not; the
    /// plain call records no job.
    pub fn add_tile_layer_job(
        &mut self,
        spec: TileLayerSpec,
        request: crate::jobs::JobRequest,
    ) -> Result<crate::jobs::Started<LayerSummary>, SessionError> {
        let label = tile_label(&spec.name, "tile basemap");
        self.run_inline_import(
            "tile.xyz.add",
            label,
            request,
            |s| s.add_tile_layer(spec),
            |layer| layer.id.clone(),
        )
    }

    /// Add an XYZ/TMS basemap at the bottom, without changing the map view
    /// or contacting the server. Its tiles are fetched for the view drawn.
    pub fn add_tile_layer(&mut self, spec: TileLayerSpec) -> Result<LayerSummary, SessionError> {
        let source = RasterSource::Xyz {
            url: spec.url,
            min_zoom: spec.min_zoom,
            max_zoom: spec.max_zoom,
            tile_size: spec.tile_size,
            subdomains: spec.subdomains,
            attribution: spec.attribution,
        };
        source.validate().map_err(SessionError::Other)?;
        if self.db.is_none() {
            self.db = Some(Database::open_in_memory()?);
        }
        let name = if spec.name.trim().is_empty() {
            "Tile basemap".into()
        } else {
            spec.name
        };
        let layer = Layer::raster(name, source, RasterStyle::default_for(4, Some(4)));
        let (id, label) = (layer.id, format!("Add “{}”", layer.name));
        self.history.transaction(&mut self.project, label, |h, p| {
            h.execute(
                p,
                Box::new(AddLayer {
                    layer,
                    index: Some(0),
                }),
            )?;
            Ok::<_, SessionError>(())
        })?;
        self.layer_summary(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::LayerKind;
    fn spec() -> TileLayerSpec {
        TileLayerSpec {
            name: "Basemap".into(),
            url: "https://tiles.example/{z}/{x}/{y}.png".into(),
            min_zoom: 0,
            max_zoom: 19,
            tile_size: 256,
            subdomains: vec![],
            attribution: Some("© Fixture".into()),
        }
    }
    #[test]
    fn document_cache_root_does_not_redirect_the_database_or_enter_project_json() {
        let mut session = Session::new("working copy");
        let before = session.project_json().unwrap();
        let cache = tempfile::tempdir().unwrap();
        session.set_tile_cache_directory(Some(cache.path().into()));
        assert_eq!(session.package_dir(), None);
        assert_eq!(session.raster_package_dir(), Some(cache.path()));
        assert_eq!(session.project_json().unwrap(), before);
        let layer = session.add_tile_layer(spec()).unwrap();
        assert_eq!(
            session
                .raster_source_snapshot(&layer.id)
                .unwrap()
                .package_dir
                .as_deref(),
            Some(cache.path())
        );
        assert!(!cache.path().join("data.duckdb").exists());
        assert_eq!(
            session.export_scene_options().package_dir.as_deref(),
            Some(cache.path())
        );
        session.set_tile_cache_directory(None);
        assert_eq!(session.raster_package_dir(), None);
    }

    #[test]
    fn basemap_inserts_below_data_undoes_and_reopens_without_changing_extent() {
        let mut s = Session::new("map");
        let dir = tempfile::tempdir().unwrap();
        let raster = dir.path().join("rgb.tif");
        carto_data::raster::test_rasters::write_rgb(&raster);
        let data = s.import_raster(&raster, None).unwrap();
        let before = s.project.view.clone();
        let extent = s.data_extent().unwrap();
        let tile = s.add_tile_layer(spec()).unwrap();
        assert_eq!(s.project.layers[0].id.to_string(), tile.id);
        assert_eq!(s.project.layers[1].id.to_string(), data.id);
        assert_eq!(s.project.view, before);
        assert_eq!(s.data_extent().unwrap(), extent);
        assert_eq!(tile.attribution.as_deref(), Some("© Fixture"));
        assert_eq!(s.undo_label(), Some("Add “Basemap”"));
        s.undo().unwrap();
        assert_eq!(s.project.layers.len(), 1);
        s.redo().unwrap();
        assert_eq!(s.project.layers.len(), 2);
        let package = dir.path().join("map.bcarto");
        s.save_package(&package).unwrap();
        let opened = Session::open_package(&package).unwrap();
        assert_eq!(opened.project, s.project);
        assert!(matches!(
            &opened.project.layers[0].kind,
            LayerKind::Raster {
                source: RasterSource::Xyz { .. },
                ..
            }
        ));
        let mut bad = spec();
        bad.url = "file:///tmp/tiles".into();
        assert!(s.add_tile_layer(bad).is_err());
        assert_eq!(s.project.layers.len(), 2);
    }
}
