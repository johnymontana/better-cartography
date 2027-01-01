//! Header-driven PMTiles imports share vector styling and raster rendering.
use std::path::Path;

use crate::jobs::{JobRequest, Started};
use crate::{
    Layer, LayerSummary, RasterSource, RasterStyle, Session, SessionError, TileUrl, VectorTileSpec,
};
use carto_data::pmtiles::{PmtilesInfo, PmtilesReader, TileType};

#[derive(Debug, Clone, Default)]
pub struct PmtilesSpec {
    pub name: String,
    pub source_layer: Option<String>,
    pub all_layers: bool,
    pub min_zoom: Option<u8>,
    pub max_zoom: Option<u8>,
    pub attribution: Option<String>,
}

pub struct PreparedPmtiles {
    path_or_url: String,
    info: PmtilesInfo,
}

/// Metadata I/O happens before the caller locks a session for insertion.
pub fn prepare_pmtiles(path_or_url: &str) -> Result<PreparedPmtiles, SessionError> {
    TileUrl::Pmtiles(path_or_url.to_owned())
        .validate()
        .map_err(SessionError::Other)?;
    let path_or_url = if path_or_url.starts_with("http://") || path_or_url.starts_with("https://") {
        path_or_url.to_owned()
    } else {
        std::fs::canonicalize(path_or_url)
            .map_err(|e| SessionError::Other(format!("{path_or_url}: {e}")))?
            .to_string_lossy()
            .into_owned()
    };
    let info = tiles_info(&path_or_url)?;
    Ok(PreparedPmtiles { path_or_url, info })
}

pub fn tiles_info(path_or_url: &str) -> Result<PmtilesInfo, SessionError> {
    Ok(PmtilesReader::open(path_or_url)?.info().clone())
}

impl Session {
    pub fn add_pmtiles(
        &mut self,
        path_or_url: &str,
        spec: PmtilesSpec,
    ) -> Result<LayerSummary, SessionError> {
        self.add_prepared_pmtiles(prepare_pmtiles(path_or_url)?, spec)
    }

    /// A whole archive group is inserted as one command, so undo removes it
    /// together and failed validation cannot leave a partially added group.
    pub fn add_prepared_pmtiles(
        &mut self,
        prepared: PreparedPmtiles,
        spec: PmtilesSpec,
    ) -> Result<LayerSummary, SessionError> {
        self.add_prepared_pmtiles_job(prepared, spec, JobRequest::default())?
            .into_new()
    }

    /// [`add_prepared_pmtiles`](Self::add_prepared_pmtiles) as an inline
    /// import job (#497, #505) of `tile.pmtiles.import`, its result
    /// `{"layer_id": …}` (the group's id for `all_layers`). A retried
    /// idempotency key returns the recorded job and adds nothing. The
    /// `tile.pmtiles.import` row runs it; the plain call delegates with
    /// `JobRequest::default()`.
    pub fn add_prepared_pmtiles_job(
        &mut self,
        prepared: PreparedPmtiles,
        spec: PmtilesSpec,
        request: JobRequest,
    ) -> Result<Started<LayerSummary>, SessionError> {
        let name = (!spec.name.trim().is_empty()).then(|| spec.name.clone());
        let label = crate::import_label(Path::new(&prepared.path_or_url), name.as_deref());
        self.run_inline_import(
            "tile.pmtiles.import",
            label,
            request,
            |s| s.insert_prepared_pmtiles(prepared, spec),
            |layer| layer.id.clone(),
        )
    }

    fn insert_prepared_pmtiles(
        &mut self,
        prepared: PreparedPmtiles,
        spec: PmtilesSpec,
    ) -> Result<LayerSummary, SessionError> {
        let PreparedPmtiles { path_or_url, info } = prepared;
        if spec.all_layers && spec.source_layer.is_some() {
            return Err(SessionError::Other(
                "choose either one source layer or all layers".into(),
            ));
        }
        let archive_name = path_or_url
            .split('?')
            .next()
            .unwrap_or(&path_or_url)
            .rsplit('/')
            .next()
            .unwrap_or("PMTiles")
            .trim_end_matches(".pmtiles");
        let name = if spec.name.trim().is_empty() {
            archive_name.to_owned()
        } else {
            spec.name
        };
        let attribution = spec.attribution.or(info.attribution);
        if info.tile_type != TileType::Mvt {
            if spec.source_layer.is_some()
                || spec.all_layers
                || spec.min_zoom.is_some()
                || spec.max_zoom.is_some()
            {
                return Err(SessionError::Other(
                    "raster PMTiles use the archive's zooms and have no named source layers".into(),
                ));
            }
            return self.insert_tile_layer(
                Layer::raster(
                    name,
                    RasterSource::Pmtiles {
                        path_or_url,
                        attribution,
                    },
                    RasterStyle::default_for(4, Some(4)),
                ),
                true,
            );
        }
        let available: Vec<_> = info.vector_layers.iter().map(|l| l.id.as_str()).collect();
        let mut selected = if spec.all_layers {
            if available.is_empty() {
                return Err(SessionError::Other(
                    "PMTiles metadata declares no vector layers".into(),
                ));
            }
            available.clone()
        } else {
            let requested = spec.source_layer.as_deref().ok_or_else(|| {
                SessionError::Other(format!(
                    "vector PMTiles need a source layer or --all-layers; available layers: {}",
                    available.join(", ")
                ))
            })?;
            if !available.contains(&requested) {
                return Err(SessionError::Other(format!(
                    "PMTiles has no source layer “{requested}”; available layers: {}",
                    available.join(", ")
                )));
            }
            vec![requested]
        };
        if spec.all_layers {
            // Metadata lists layers, but defines no painter order. Put the
            // common OpenMapTiles/Protomaps surfaces below lines and places.
            selected.sort_by_key(|name| match *name {
                "earth" | "land" | "landcover" => 0,
                "landuse" => 1,
                "water" => 2,
                "building" | "buildings" => 3,
                "place" | "places" | "poi" | "pois" => 6,
                _ => 4,
            });
        }
        let min_zoom = spec.min_zoom.unwrap_or(info.min_zoom);
        let max_zoom = spec.max_zoom.unwrap_or(info.max_zoom);
        if min_zoom < info.min_zoom || max_zoom > info.max_zoom {
            return Err(SessionError::Other(format!(
                "PMTiles zooms must be inside the archive range {}–{}",
                info.min_zoom, info.max_zoom
            )));
        }
        let mut layers = Vec::with_capacity(selected.len());
        for source_layer in selected {
            layers.push(self.vector_tile_layer(VectorTileSpec {
                name: if spec.all_layers {
                    source_layer.into()
                } else {
                    name.clone()
                },
                url: TileUrl::Pmtiles(path_or_url.clone()),
                source_layer: source_layer.into(),
                min_zoom,
                max_zoom,
                attribution: attribution.clone(),
            })?);
        }
        let layer = if spec.all_layers {
            Layer::group(name, layers)
        } else {
            layers.remove(0)
        };
        self.insert_tile_layer(layer, false)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use carto_core::{LayerKind, VectorSource};
    use carto_data::{
        pmtiles::test_archives,
        tiles::{TileCoord, test_tiles},
    };
    use serde_json::json;

    pub(crate) fn archive(dir: &std::path::Path) -> String {
        let path = dir.join("small-map.pmtiles");
        let tiles: Vec<_> = (0..=3)
            .flat_map(|z| {
                (0..1 << z)
                    .flat_map(move |x| (0..1 << z).map(move |y| (z, x, y, test_tiles::mvt())))
            })
            .collect();
        std::fs::write(&path, test_archives::archive(TileType::Mvt, &tiles, json!({"attribution":"© Test archive","vector_layers":[{"id":"water","fields":{"class":"String"}},{"id":"roads","fields":{}}]}))).unwrap();
        path.to_str().unwrap().into()
    }

    #[test]
    fn pmtiles_metadata_validation_group_undo_render_and_offline_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = archive(dir.path());
        let info = tiles_info(&path).unwrap();
        assert_eq!((info.min_zoom, info.max_zoom), (0, 3));
        let mut session = Session::new("PMTiles");
        let before = session.project.clone();
        for spec in [
            PmtilesSpec::default(),
            PmtilesSpec {
                source_layer: Some("missing".into()),
                ..Default::default()
            },
        ] {
            let error = session.add_pmtiles(&path, spec).unwrap_err().to_string();
            assert!(error.contains("available layers: water, roads"), "{error}");
            assert_eq!(session.project, before);
        }
        let group = session
            .add_pmtiles(
                &path,
                PmtilesSpec {
                    all_layers: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(group.name, "small-map");
        let readiness = session.offline_readiness(None).unwrap();
        assert!(readiness.ready);
        assert_eq!(readiness.layers.len(), 2);
        for layer in &readiness.layers {
            let extent = layer.covered_area.unwrap();
            assert_eq!(extent.west, info.bounds.min_x);
            assert_eq!(extent.east, info.bounds.max_x);
            assert_eq!(extent.south, info.bounds.min_y);
            assert_eq!(extent.north, info.bounds.max_y);
        }
        let children = session.project.layers[0].children().unwrap();
        assert_eq!(children.len(), 2);
        for layer in children {
            let LayerKind::Vector {
                source:
                    VectorSource::Tiles {
                        min_zoom,
                        max_zoom,
                        attribution,
                        ..
                    },
                ..
            } = &layer.kind
            else {
                panic!("vector tile")
            };
            assert_eq!((*min_zoom, *max_zoom), (0, 3));
            assert_eq!(attribution.as_deref(), Some("© Test archive"));
        }
        session.undo().unwrap();
        assert_eq!(
            crate::revision::content(&session.project),
            crate::revision::content(&before)
        );
        session.redo().unwrap();
        for tile in [
            TileCoord::new(0, 0, 0).unwrap(),
            TileCoord::new(3, 4, 2).unwrap(),
        ] {
            session.set_view_extent(tile.bounds()).unwrap();
            assert!(!session.render_png(512, 512).unwrap().is_empty());
            assert!(session.last_render_warnings().is_empty());
        }
        let expected = session.render_png(512, 512).unwrap();
        // Use a never-opened unavailable path so the archive-reader cache
        // cannot conceal a tile-cache miss in this offline check.
        for layer in session.project.layers[0].children_mut().unwrap() {
            if let LayerKind::Vector {
                source: VectorSource::Tiles { url, .. },
                ..
            } = &mut layer.kind
            {
                *url = TileUrl::Pmtiles(
                    dir.path()
                        .join("offline.pmtiles")
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
        let package = dir.path().join("map.bcarto");
        session.save_package(&package).unwrap();
        std::fs::remove_file(path).unwrap();
        let reopened = Session::open_package(&package).unwrap();
        // A cached frame is not proof of complete archive coverage.
        assert!(!reopened.offline_readiness(None).unwrap().ready);
        assert_eq!(reopened.render_png(512, 512).unwrap(), expected);
    }

    #[test]
    fn map_service_pmtiles_subset_draws_on_a_cold_offline_reopen() {
        let _offline = carto_data::http::NetworkDenied::enter();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("subset.pmtiles");
        let mut bytes = test_archives::archive(
            TileType::Png,
            &[(1, 1, 0, carto_testkit::tiles::png(1, 1, 0, 256))],
            json!({"attribution":"Local subset"}),
        );
        // One tile in the north-east quadrant. PMTiles v3 stores geographic
        // bounds in 10^-7 degrees at header offsets 102, 106, 110 and 114.
        bytes[102..110].fill(0);
        std::fs::write(&path, &bytes).unwrap();
        let mut session = Session::new("subset");
        session
            .set_view_extent(TileCoord::new(1, 1, 0).unwrap().bounds())
            .unwrap();
        // The first layer initializes the database. Save without drawing any
        // tiles so that reopening is the first opportunity to read the pixels.
        assert!(session.database().is_none());
        session
            .add_pmtiles(path.to_str().unwrap(), PmtilesSpec::default())
            .unwrap();
        let package = dir.path().join("fresh.bcarto");
        session.save_package(&package).unwrap();
        drop(session);

        let opened = Session::open_package(&package).unwrap();
        let status = opened.offline_readiness(None).unwrap();
        assert!(status.ready);
        let bounds = status.layers[0].covered_area.unwrap();
        assert_eq!((bounds.west, bounds.south, bounds.east), (0., 0., 180.));
        let png = opened.render_png(256, 256).unwrap();
        assert!(opened.last_render_warnings().is_empty());
        // Sample the centres of three checkerboard squares in the fixture.
        let mut reader = png::Decoder::new(std::io::Cursor::new(png))
            .read_info()
            .unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut pixels).unwrap();
        let red = |x: usize| pixels[96 * frame.line_size + x * frame.color_type.samples()];
        assert!(red(96) < red(160) && red(160) > red(224));
        // A truncated archive cannot pass on the strength of a valid header
        // or an in-memory rendering from a preceding frame.
        std::fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
        assert!(!opened.offline_readiness(None).unwrap().ready);
    }

    #[test]
    fn pmtiles_raster_dispatch_and_vector_order_preserve_the_view() {
        let dir = tempfile::tempdir().unwrap();
        let raster = dir.path().join("raster.pmtiles");
        std::fs::write(
            &raster,
            test_archives::archive(
                TileType::Png,
                &[(0, 0, 0, carto_testkit::tiles::png(0, 0, 0, 256))],
                json!({"attribution":"Raster credit"}),
            ),
        )
        .unwrap();
        let path = archive(dir.path());
        let mut session = Session::new("tiles");
        let before = session.project.view.clone();
        let raster = session
            .add_pmtiles(raster.to_str().unwrap(), PmtilesSpec::default())
            .unwrap();
        session
            .set_view_extent(TileCoord::new(0, 0, 0).unwrap().bounds())
            .unwrap();
        assert!(!session.render_png(128, 128).unwrap().is_empty());
        assert!(session.last_render_warnings().is_empty());
        session.set_view_extent(before.extent).unwrap();
        let water = session
            .add_pmtiles(
                &path,
                PmtilesSpec {
                    source_layer: Some("water".into()),
                    attribution: Some("Override".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(session.project.layers[0].id.to_string(), raster.id);
        assert_eq!(session.project.layers[1].id.to_string(), water.id);
        assert_eq!(water.attribution.as_deref(), Some("Override"));
        assert_eq!(session.project.view, before);
        assert_eq!(session.data_extent().unwrap(), None);
        assert!(matches!(
            &session.project.layers[0].kind,
            LayerKind::Raster {
                source: RasterSource::Pmtiles { .. },
                ..
            }
        ));
    }
}
