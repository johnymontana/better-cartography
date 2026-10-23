//! MVT layers use the same database/style path as imported vector data.
use crate::{ColumnInfo, Database, LayerSchema, LayerSummary, Session, SessionError};
use carto_core::{
    Layer, LayerKind, RasterSource, TileUrl, VectorSource, command::AddLayer, library,
};

#[derive(Debug, Clone, PartialEq)]
pub struct VectorTileSpec {
    pub name: String,
    pub url: TileUrl,
    pub source_layer: String,
    pub min_zoom: u8,
    pub max_zoom: u8,
    pub attribution: Option<String>,
}

impl Session {
    /// [`add_vector_tile_layer`](Self::add_vector_tile_layer) as an inline
    /// import job (#505) of `tile.mvt.add`, its result `{"layer_id": …}`:
    /// a retried idempotency key returns the recorded job and adds no
    /// second layer. The plain call records no job.
    pub fn add_vector_tile_layer_job(
        &mut self,
        spec: VectorTileSpec,
        request: crate::jobs::JobRequest,
    ) -> Result<crate::jobs::Started<LayerSummary>, SessionError> {
        let label = crate::tile_layers::tile_label(&spec.name, &spec.source_layer);
        self.run_inline_import(
            "tile.mvt.add",
            label,
            request,
            |s| s.add_vector_tile_layer(spec),
            |layer| layer.id.clone(),
        )
    }

    /// Add one named MVT source layer above raster basemaps, without
    /// contacting an XYZ source or changing the view; one undo transaction.
    pub fn add_vector_tile_layer(
        &mut self,
        spec: VectorTileSpec,
    ) -> Result<LayerSummary, SessionError> {
        if let TileUrl::Pmtiles(path) = &spec.url {
            let prepared = crate::prepare_pmtiles(path)?;
            return self.add_prepared_pmtiles(
                prepared,
                crate::PmtilesSpec {
                    name: spec.name,
                    source_layer: Some(spec.source_layer),
                    all_layers: false,
                    min_zoom: Some(spec.min_zoom),
                    max_zoom: Some(spec.max_zoom),
                    attribution: spec.attribution,
                },
            );
        }
        let layer = self.vector_tile_layer(spec)?;
        self.insert_tile_layer(layer, false)
    }

    pub(crate) fn vector_tile_layer(
        &mut self,
        spec: VectorTileSpec,
    ) -> Result<Layer, SessionError> {
        spec.url.validate().map_err(SessionError::Other)?;
        if spec.min_zoom > spec.max_zoom || spec.max_zoom > 30 {
            return Err(SessionError::Other(
                "tile zooms must satisfy 0 ≤ min zoom ≤ max zoom ≤ 30".into(),
            ));
        }
        if spec.source_layer.trim().is_empty() || spec.source_layer.contains('\0') {
            return Err(SessionError::Other(
                "vector tiles need a source layer name".into(),
            ));
        }
        if self.db.is_none() {
            self.db = Some(Database::open_in_memory()?);
        }
        let table = spec.url.table_name();
        self.db
            .as_ref()
            .expect("database created")
            .tile_table(&table)?;
        let name = if spec.name.trim().is_empty() {
            spec.source_layer.clone()
        } else {
            spec.name
        };
        let geometry = match spec.source_layer.to_ascii_lowercase().as_str() {
            "water" | "landuse" | "landcover" | "land" | "earth" | "building" | "buildings" => {
                "POLYGON"
            }
            "place" | "places" | "poi" | "pois" => "POINT",
            _ => "LINESTRING",
        };
        let preset_name = match spec.source_layer.as_str() {
            "transportation" => "roads",
            "place" => "places",
            other => other,
        };
        let style = library::fit_preset(library::preset_for(preset_name, Some(geometry)), &[]);
        let layer = Layer::vector(
            name,
            VectorSource::Tiles {
                url: spec.url,
                source_layer: spec.source_layer,
                min_zoom: spec.min_zoom,
                max_zoom: spec.max_zoom,
                attribution: spec.attribution,
                table,
            },
            style,
        );
        Ok(layer)
    }

    pub(crate) fn insert_tile_layer(
        &mut self,
        layer: Layer,
        raster: bool,
    ) -> Result<LayerSummary, SessionError> {
        if self.db.is_none() {
            self.db = Some(Database::open_in_memory()?);
        }
        let (id, label) = (layer.id, format!("Add “{}”", layer.name));
        let index = if raster {
            0
        } else {
            self.project
                .layers
                .iter()
                .position(|layer| {
                    !matches!(
                        &layer.kind,
                        LayerKind::Raster {
                            source: RasterSource::Xyz { .. }
                                | RasterSource::Pmtiles { .. }
                                | RasterSource::OgcService { .. },
                            ..
                        }
                    )
                })
                .unwrap_or(self.project.layers.len())
        };
        self.history.transaction(&mut self.project, label, |h, p| {
            h.execute(
                p,
                Box::new(AddLayer {
                    layer,
                    index: Some(index),
                }),
            )?;
            Ok::<_, SessionError>(())
        })?;
        self.layer_summary(id)
    }

    /// Imported table commands identify rows by DuckDB rowid. A tile cache
    /// contains several zooms and source layers and uses a stable fid, so
    /// exposing those commands would target the wrong features or corrupt
    /// source/cache columns. Tile-aware paging is a separate follow-up.
    pub(crate) fn require_imported_attributes(&self, id: &str) -> Result<(), SessionError> {
        if matches!(
            self.project
                .layer(Self::parse_id(id)?)
                .map(|layer| &layer.kind),
            Some(LayerKind::Vector {
                source: VectorSource::Tiles { .. },
                ..
            })
        ) {
            return Err(SessionError::Other("Tile attributes are available through style SQL; the attribute table and field calculator require imported vector data.".into()));
        }
        Ok(())
    }

    pub(crate) fn vector_tile_schema(&self, id: &str) -> Result<Option<LayerSchema>, SessionError> {
        let Some(layer) = self.project.layer(Self::parse_id(id)?) else {
            return Ok(None);
        };
        let LayerKind::Vector {
            source:
                VectorSource::Tiles {
                    table,
                    source_layer,
                    ..
                },
            ..
        } = &layer.kind
        else {
            return Ok(None);
        };
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        db.tile_table(table)?;
        let (row_count, geometry_type, json_properties) = db.tile_schema(table, source_layer)?;
        Ok(Some(LayerSchema {
            table: table.clone(),
            geometry_column: "geom".into(),
            geometry_type,
            crs: "EPSG:3857".into(),
            row_count,
            columns: db.describe(table)?,
            json_properties: json_properties
                .into_iter()
                .map(|name| ColumnInfo {
                    name,
                    data_type: "JSON".into(),
                })
                .collect(),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_data::tiles::{TileCoord, test_tiles};
    use carto_testkit::tiles::TileServer;

    fn spec(url: String) -> VectorTileSpec {
        VectorTileSpec {
            name: "Water".into(),
            url: TileUrl::Xyz(url),
            source_layer: "water".into(),
            min_zoom: 0,
            max_zoom: 14,
            attribution: Some("© Test tiles".into()),
        }
    }

    #[test]
    fn vector_tiles_add_render_cache_describe_undo_and_reopen() {
        let server = TileServer::start(|_| Some(("application/x-protobuf", test_tiles::mvt())));
        let mut session = Session::new("map");
        let extent = TileCoord::new(0, 0, 0).unwrap().bounds();
        session.set_view_extent(extent).unwrap();
        let before = session.project.clone();
        let layer = session
            .add_vector_tile_layer(spec(server.url("/{z}/{x}/{y}.pbf")))
            .unwrap();
        assert_eq!(session.project.view, before.view);
        assert_eq!(session.data_extent().unwrap(), None);
        assert_eq!(layer.attribution.as_deref(), Some("© Test tiles"));
        assert!(server.requests().is_empty());
        assert!(session.add_column(&layer.id, "extra", None, "1").is_err());
        assert!(session.set_column(&layer.id, "fid", "0").is_err());
        assert!(
            session
                .query_table(&layer.id, &crate::TableQuery::default())
                .is_err()
        );
        session.undo().unwrap();
        assert_eq!(
            crate::revision::content(&session.project),
            crate::revision::content(&before)
        );
        session.redo().unwrap();
        let style = r##"{"rules":[{"name":"ocean","filter":"properties->>'class'='ocean'","symbol":{"layers":[{"type":"fill","color":"#cfe3f3"}]}}]}"##;
        session
            .set_style(
                &layer.id,
                carto_core::VectorStyle::from_json(style).unwrap(),
            )
            .unwrap();
        assert_eq!(
            session
                .check_style_sql(
                    &layer.id,
                    crate::StyleSqlKind::Filter,
                    "properties->>'class'='ocean'"
                )
                .unwrap(),
            None
        );
        let first = session.render_png(512, 512).unwrap();
        let requests = server.requests();
        assert!(!requests.is_empty());
        assert_eq!(session.render_png(512, 512).unwrap(), first);
        assert_eq!(server.requests(), requests);
        let schema = session.describe_layer(&layer.id).unwrap();
        assert_eq!(schema.row_count, 1);
        assert!(
            schema
                .json_properties
                .iter()
                .any(|column| column.name == "class" && column.data_type == "JSON")
        );
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("tiles.bcarto");
        session.save_package(&package).unwrap();
        drop(server);
        let reopened = Session::open_package(&package).unwrap();
        assert_eq!(
            reopened.render_png(512, 512).unwrap(),
            first,
            "visited tiles reopen offline"
        );
        assert_eq!(reopened.describe_layer(&layer.id).unwrap(), schema);
    }
}
