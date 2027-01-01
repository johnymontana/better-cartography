//! Offline readiness (#359, CAT-06, ADR 0014): which layers of the open
//! document render with the network denied, what area each covers, and
//! whether a catalog layer's acquired source files are pinned in the
//! package. A pure inspection: no request is sent and nothing is committed.
//!
//! Every acquired layer's working copy is already in the project (a table
//! in `data.duckdb` or a managed terrain file), so a catalog layer is
//! offline once it is saved. Prepare Offline (`catalog.offline.run`,
//! [`crate::acquisition`]'s `offline` job) adds ADR 0014's retained source:
//! the exact files `SourceSnapshot.resolved_assets` lists, pinned under
//! `assets/sources/`. What it cannot pin is a gap, with a reason.
//!
//! Remote links added outside the catalog are reported as needing the
//! network, with the issue that owns their offline preparation: remote
//! terrain (`TerrainLocation::Https`, `TerrainTiles`) is #318; XYZ and
//! remote PMTiles tiles are #272/#273. Visited tiles in the cache are never
//! offline coverage.

use carto_catalog::{Area, GeographicBounds, SourceSnapshot};
use carto_core::terrain::{ManagedTerrainFile, TerrainDocument, TerrainLocation};
use carto_core::{Layer, LayerKind, LayerSource, RasterSource, TileUrl, VectorSource};
use serde::{Deserialize, Serialize};

use crate::{Session, SessionError};

/// The issue that prepares remote terrain offline.
pub(crate) const TERRAIN_OWNER: &str = "#318";
/// The issues that materialize XYZ and PMTiles tiles.
pub(crate) const TILES_OWNER: &str = "#272/#273";

/// The readiness of the listed layers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OfflineReadinessReport {
    /// Every listed layer is offline.
    pub ready: bool,
    /// Depth first, in drawing order; groups are not listed, their layers
    /// are.
    pub layers: Vec<LayerOfflineReadiness>,
}

/// One layer's readiness.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerOfflineReadiness {
    pub layer_id: String,
    pub layer_name: String,
    /// `vector`, `raster` or `terrain`.
    pub kind: String,
    pub state: OfflineState,
    /// The area the layer's own data covers, in lon/lat (EPSG:4326): a
    /// catalog layer's delivered area, a managed terrain layer's processing
    /// grid; `null` otherwise. Never a cache's visited tiles.
    pub covered_area: Option<GeographicBounds>,
    /// A catalog layer's frozen requested area, exactly as recorded.
    pub requested_area: Option<Area>,
    /// Local files outside the package the layer reads: offline on this
    /// Mac, not portable.
    pub linked_files: Vec<String>,
    pub source_pinning: SourcePinning,
    /// Availability and the completeness of an acquired map are independent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub map_delivery: Option<String>,
    /// The display source kind. Never include a service URL or archive path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tile_source: Option<String>,
}

/// Whether a layer renders with the network denied.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum OfflineState {
    Offline,
    NeedsNetwork {
        reason: String,
        /// The issue that adds its offline preparation, when one does.
        owner: Option<String>,
        bytes_estimate: BytesEstimate,
    },
    Unknown {
        reason: String,
    },
}

/// A size that may be unknown, with why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BytesEstimate {
    pub value: Option<u64>,
    pub reason: Option<String>,
}

/// Whether a catalog layer's acquired source files are in the package.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SourcePinning {
    /// Not a catalog layer.
    NotApplicable,
    /// Every resolved asset is pinned and present.
    Pinned { files: u32, bytes: u64 },
    /// Some are pinned; `gaps` names the rest.
    Partial {
        files: u32,
        bytes: u64,
        gaps: Vec<OfflineGap>,
    },
    /// None is pinned: `pinnable` could be, the `gaps` cannot.
    NotPinned {
        pinnable: u32,
        bytes_estimate: BytesEstimate,
        gaps: Vec<OfflineGap>,
    },
}

/// A source file that is not (or cannot be) pinned, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfflineGap {
    /// The asset's location, without a query; `None` when the gap is not
    /// one file's.
    pub location: Option<String>,
    pub code: OfflineGapCode,
    pub reason: String,
}

/// Why a source file is not pinned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OfflineGapCode {
    /// No SHA-256 was recorded when it was acquired (Overture's re-encoded
    /// subset), so a copy cannot be verified as the same file.
    NoDigest,
    /// Recorded as pinned (or pinnable) but not in the package.
    MissingInPackage,
    /// Its host is not the catalog dataset's declared destination: never
    /// requested.
    HostNotAllowed,
    NotFound,
    Changed,
    OverCap,
    Transport,
    /// A WFS or OGC API Features answer (#349): a live service's response
    /// to one request on one date, not a file it can serve again byte for
    /// byte; never requested. The layer's working copy is in the project.
    LiveService,
    /// A STAC band asset (#347): only the area's window of it was read, so
    /// the full file is not the source copy; never requested. The layer's
    /// composite is in the package.
    AoiWindow,
}

impl OfflineGap {
    pub(crate) fn new(location: Option<&str>, code: OfflineGapCode, reason: String) -> Self {
        OfflineGap {
            location: location.map(str::to_owned),
            code,
            reason,
        }
    }
}

/// What to do with one resolved asset, decided without the network.
pub(crate) enum AssetPlan {
    /// Pinned, and the package holds it.
    Pinned(ManagedTerrainFile),
    /// Can be fetched from the declared host and verified against its
    /// recorded SHA-256 and size.
    Pinnable {
        location: String,
        sha256: String,
        bytes: Option<u64>,
        /// A pinned copy is recorded but missing.
        repin: bool,
    },
    Gap(OfflineGap),
}

/// The package file a pinned copy of `asset` lives in.
pub(crate) fn pinned_file(copy: &carto_catalog::PinnedCopy) -> ManagedTerrainFile {
    ManagedTerrainFile {
        path: copy.path.clone(),
        sha256: copy.sha256.clone(),
        bytes: copy.bytes,
    }
}

/// `assets/sources/<sha256>.<ext>`: the extension from the location's last
/// segment, reduced to `[a-z0-9]`; `bin` when there is none.
pub(crate) fn pinned_path(location: &str, sha256: &str) -> String {
    let path = location.split(['?', '#']).next().unwrap_or(location);
    let last = path.rsplit('/').next().unwrap_or("");
    let ext: String = last
        .rsplit_once('.')
        .map(|(_, ext)| ext)
        .unwrap_or("")
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .take(16)
        .collect();
    let ext = if ext.is_empty() { "bin".into() } else { ext };
    format!("assets/sources/{}.{ext}", sha256.to_ascii_lowercase())
}

impl Session {
    /// The offline readiness of layer `layer_id` (a group: its layers), or
    /// of every layer when `None`; see the module documentation. Sends
    /// nothing and commits nothing.
    pub fn offline_readiness(
        &self,
        layer_id: Option<&str>,
    ) -> Result<OfflineReadinessReport, SessionError> {
        let mut layers = Vec::new();
        match layer_id {
            Some(id) => {
                let id = self.existing_layer(id)?;
                let layer = self
                    .project
                    .layer(id)
                    .ok_or_else(|| SessionError::LayerNotFound(id.to_string()))?;
                self.collect_readiness(std::slice::from_ref(layer), &mut layers);
            }
            None => self.collect_readiness(&self.project.layers, &mut layers),
        }
        Ok(OfflineReadinessReport {
            ready: layers.iter().all(|l| l.state == OfflineState::Offline),
            layers,
        })
    }

    fn collect_readiness(&self, layers: &[Layer], out: &mut Vec<LayerOfflineReadiness>) {
        for layer in layers {
            match &layer.kind {
                LayerKind::Group { children } => self.collect_readiness(children, out),
                _ => out.push(self.layer_readiness(layer)),
            }
        }
    }

    pub(crate) fn layer_readiness(&self, layer: &Layer) -> LayerOfflineReadiness {
        let (kind, mut state, mut covered_area, linked_files) = data_readiness(layer);
        let mut requested_area = None;
        let mut map_delivery = None;
        let source_pinning = match &layer.source {
            None
            | Some(
                LayerSource::TerrainSurfaceV1 { .. }
                | LayerSource::RasterPreparationV1 { .. }
                | LayerSource::LocalFileV1 { .. },
            ) => SourcePinning::NotApplicable,
            Some(LayerSource::Catalog { snapshot }) => {
                match SourceSnapshot::from_stored(snapshot) {
                    Ok(snapshot) => {
                        covered_area = snapshot.delivered_area;
                        requested_area = Some(snapshot.requested_area.clone());
                        if let Some(delivery) = &snapshot.ogc_imagery {
                            let stale = self
                                .catalog()
                                .describe(&snapshot.dataset_id)
                                .is_some_and(|d| d.release.id != snapshot.release.id);
                            let summary = if delivery.plan.storage.mode
                                == carto_catalog::OgcImageryStorageMode::Live
                            {
                                "Live display · no stored coverage".to_owned()
                            } else if !delivery.missing_tiles.is_empty()
                                || !matches!(
                                    snapshot.completeness,
                                    carto_catalog::Completeness::Complete
                                )
                            {
                                covered_area = None;
                                format!(
                                    "Partial display image · {} missing tiles or chunks",
                                    delivery.missing_tiles.len()
                                )
                            } else {
                                "Complete display image".into()
                            };
                            map_delivery = Some(if stale {
                                format!("{summary} · stale service description, inspect again")
                            } else {
                                summary
                            });
                        }
                        // A live WMS/WMTS link (#348) names why it is not
                        // stored: the storage basis of its plan.
                        if let (
                            OfflineState::NeedsNetwork { reason, .. },
                            LayerKind::Raster {
                                source: RasterSource::OgcService { ogc_service, .. },
                                ..
                            },
                            Some(imagery),
                        ) = (&mut state, &layer.kind, snapshot.ogc_imagery.as_ref())
                        {
                            covered_area = None;
                            *reason = format!(
                                "a live {} link: {}; the map reads the service as it is viewed",
                                ogc_service.kind.to_uppercase(),
                                imagery.plan.storage.basis
                            );
                        }
                        self.source_pinning(&snapshot)
                    }
                    Err(e) => {
                        state = OfflineState::Unknown {
                            reason: format!("its source record is not readable by this build: {e}"),
                        };
                        SourcePinning::NotApplicable
                    }
                }
            }
        };
        let tile_source = match &layer.kind {
            LayerKind::Raster {
                source: RasterSource::Xyz { .. },
                ..
            }
            | LayerKind::Vector {
                source:
                    VectorSource::Tiles {
                        url: TileUrl::Xyz(_),
                        ..
                    },
                ..
            } => Some("XYZ"),
            LayerKind::Raster {
                source: RasterSource::Pmtiles { .. },
                ..
            }
            | LayerKind::Vector {
                source:
                    VectorSource::Tiles {
                        url: TileUrl::Pmtiles(_),
                        ..
                    },
                ..
            } => Some("PMTiles"),
            _ => None,
        };
        LayerOfflineReadiness {
            tile_source: tile_source.map(str::to_owned),
            layer_id: layer.id.to_string(),
            layer_name: layer.name.clone(),
            kind: kind.into(),
            state,
            covered_area,
            requested_area,
            linked_files,
            source_pinning,
            map_delivery,
        }
    }

    /// Each resolved asset of `snapshot`, classified: pinned, pinnable from
    /// the current catalog descriptor's host, or a gap.
    pub(crate) fn asset_plans(&self, snapshot: &SourceSnapshot) -> Vec<AssetPlan> {
        let host = self
            .catalog()
            .describe(&snapshot.dataset_id)
            .map(|d| d.network.destination_host.clone());
        snapshot
            .resolved_assets
            .iter()
            .map(|asset| {
                let location = asset.location.as_str();
                if snapshot.provider_id == "gebco"
                    || carto_catalog::gebco::Product::for_id(&snapshot.dataset_id).is_some()
                {
                    return AssetPlan::Gap(OfflineGap::new(
                        Some(location),
                        OfflineGapCode::AoiWindow,
                        "The native GEBCO window is stored in the project. The global NetCDF is never requested as an offline copy.".into(),
                    ));
                }
                let mut repin = false;
                if let Some(copy) = &asset.pinned {
                    let file = pinned_file(copy);
                    if self
                        .terrain_assets
                        .require(std::slice::from_ref(&file))
                        .is_ok()
                    {
                        return AssetPlan::Pinned(file);
                    }
                    repin = true;
                }
                // Only a composite's band assets were read by window; its
                // search pages and item documents were read whole and fall
                // through to the live-service gap below.
                let band = snapshot.imagery.as_ref().is_some_and(|imagery| {
                    imagery
                        .scenes
                        .iter()
                        .flat_map(|scene| &scene.assets)
                        .any(|a| a.href == location)
                });
                if band {
                    return AssetPlan::Gap(OfflineGap::new(
                        Some(location),
                        OfflineGapCode::AoiWindow,
                        "only the area's window of this asset was read; the full file is not a \
                         source copy, so nothing is requested, and the layer's composite is in \
                         the package"
                            .into(),
                    ));
                }
                if snapshot.ogc_imagery.as_ref().is_some_and(|d| d.plan.storage.mode ==
                    carto_catalog::OgcImageryStorageMode::Live) {
                    return AssetPlan::Gap(OfflineGap::new(Some(location), OfflineGapCode::LiveService,
                        "Live reference only. There is no stored image to verify and no tiles will be fetched.".into()));
                }
                if carto_catalog::ServiceKind::of_provider(&snapshot.provider_id).is_some() {
                    return AssetPlan::Gap(OfflineGap::new(
                        Some(location),
                        OfflineGapCode::LiveService,
                        "a live service's answer to the request on the retrieval date, not a \
                         file it serves again byte for byte; nothing is requested, and the \
                         layer's working copy is in the project"
                            .into(),
                    ));
                }
                let Some(sha256) = asset.sha256.clone() else {
                    return AssetPlan::Gap(OfflineGap::new(
                        Some(location),
                        OfflineGapCode::NoDigest,
                        "no SHA-256 was recorded for this file when it was acquired, so a copy \
                         cannot be verified as the same file; the layer's working copy is in \
                         the project"
                            .into(),
                    ));
                };
                let Some(host) = &host else {
                    return AssetPlan::Gap(OfflineGap::new(
                        Some(location),
                        OfflineGapCode::HostNotAllowed,
                        format!(
                            "{} is not in this build's catalog, so no host is declared for its \
                             files; nothing is requested",
                            snapshot.dataset_id
                        ),
                    ));
                };
                if !crate::acquisition::authority_matches(location, host) {
                    return AssetPlan::Gap(OfflineGap::new(
                        Some(location),
                        OfflineGapCode::HostNotAllowed,
                        format!(
                            "the file is not on {host}, the dataset's declared host; nothing is \
                             requested"
                        ),
                    ));
                }
                AssetPlan::Pinnable {
                    location: location.into(),
                    sha256,
                    bytes: asset.bytes,
                    repin,
                }
            })
            .collect()
    }

    fn source_pinning(&self, snapshot: &SourceSnapshot) -> SourcePinning {
        let (mut files, mut bytes, mut pinnable) = (0u32, 0u64, 0u32);
        let mut estimate = Some(0u64);
        let mut gaps = Vec::new();
        // Files not pinned yet: gaps only once something else is pinned.
        let mut unpinned = Vec::new();
        for plan in self.asset_plans(snapshot) {
            match plan {
                AssetPlan::Pinned(file) => {
                    files += 1;
                    bytes = bytes.saturating_add(file.bytes);
                }
                AssetPlan::Pinnable {
                    location,
                    bytes: size,
                    repin,
                    ..
                } => {
                    pinnable += 1;
                    estimate = estimate.zip(size).map(|(a, b)| a.saturating_add(b));
                    if repin {
                        gaps.push(OfflineGap::new(
                            Some(&location),
                            OfflineGapCode::MissingInPackage,
                            "its pinned copy is not in the package; Prepare Offline pins it again"
                                .into(),
                        ));
                    } else {
                        unpinned.push(OfflineGap::new(
                            Some(&location),
                            OfflineGapCode::MissingInPackage,
                            "not pinned yet; Prepare Offline pins it".into(),
                        ));
                    }
                }
                AssetPlan::Gap(gap) => gaps.push(gap),
            }
        }
        if files == 0 {
            return SourcePinning::NotPinned {
                pinnable,
                bytes_estimate: BytesEstimate {
                    value: estimate.filter(|_| pinnable > 0),
                    reason: match (pinnable, estimate) {
                        (0, _) => Some("no file can be pinned".into()),
                        (_, None) => Some("a file's size was not recorded".into()),
                        _ => None,
                    },
                },
                gaps,
            };
        }
        gaps.extend(unpinned);
        if gaps.is_empty() {
            SourcePinning::Pinned { files, bytes }
        } else {
            SourcePinning::Partial { files, bytes, gaps }
        }
    }
}

/// A layer's data, ignoring its source record: its kind, offline state,
/// covered area and linked local files.
fn data_readiness(
    layer: &Layer,
) -> (
    &'static str,
    OfflineState,
    Option<GeographicBounds>,
    Vec<String>,
) {
    let unknown_bytes = |reason: &str| BytesEstimate {
        value: None,
        reason: Some(reason.into()),
    };
    let tiles = |what: &str| OfflineState::NeedsNetwork {
        reason: format!(
            "{what} are fetched as the map is viewed; the tile cache holds only visited tiles, \
             which are not offline coverage"
        ),
        owner: Some(TILES_OWNER.into()),
        bytes_estimate: unknown_bytes("the size of an area's tiles is not known in advance"),
    };
    let local_archive = |kind: &'static str, path: &str| {
        let files = vec![path.to_owned()];
        match carto_data::pmtiles::PmtilesReader::local_subset(path) {
            Ok(info)
                if (info.tile_type == carto_data::pmtiles::TileType::Mvt) == (kind == "vector") =>
            {
                let b = info.bounds;
                (
                    kind,
                    OfflineState::Offline,
                    Some(GeographicBounds {
                        west: b.min_x,
                        south: b.min_y,
                        east: b.max_x,
                        north: b.max_y,
                    }),
                    files,
                )
            }
            _ => (
                kind,
                OfflineState::Unknown {
                    reason:
                        "Local PMTiles archive unavailable, empty or invalid. Reconnect the subset."
                            .into(),
                },
                None,
                files,
            ),
        }
    };
    let remote = |path: &str| path.starts_with("http://") || path.starts_with("https://");
    match &layer.kind {
        LayerKind::Vector { source, .. } => match source {
            VectorSource::Table { .. } => ("vector", OfflineState::Offline, None, Vec::new()),
            VectorSource::Tiles {
                url: TileUrl::Xyz(_),
                ..
            } => ("vector", tiles("XYZ vector tiles"), None, Vec::new()),
            VectorSource::Tiles {
                url: TileUrl::Pmtiles(path),
                ..
            } if remote(path) => ("vector", tiles("Remote PMTiles tiles"), None, Vec::new()),
            VectorSource::Tiles {
                url: TileUrl::Pmtiles(path),
                ..
            } => local_archive("vector", path),
            VectorSource::File { path, .. } => (
                "vector",
                OfflineState::Offline,
                None,
                vec![path.display().to_string()],
            ),
        },
        LayerKind::Raster { source, .. } => match source {
            RasterSource::Xyz { .. } => ("raster", tiles("XYZ raster tiles"), None, Vec::new()),
            RasterSource::Pmtiles { path_or_url, .. } if remote(path_or_url) => {
                ("raster", tiles("Remote PMTiles tiles"), None, Vec::new())
            }
            RasterSource::Pmtiles { path_or_url, .. } => local_archive("raster", path_or_url),
            // A managed copy (#347/#348) is in the package, not linked.
            RasterSource::File {
                managed: Some(_), ..
            } => ("raster", OfflineState::Offline, None, Vec::new()),
            RasterSource::File { path, .. } => (
                "raster",
                OfflineState::Offline,
                None,
                vec![path.display().to_string()],
            ),
            // A live WMS/WMTS link (#348): the storage basis is on its
            // source record; the generic reason is refined there.
            RasterSource::OgcService { ogc_service, .. } => (
                "raster",
                OfflineState::NeedsNetwork {
                    reason: format!(
                        "a live {} link: the map reads the service as it is viewed",
                        ogc_service.kind.to_uppercase()
                    ),
                    owner: None,
                    bytes_estimate: unknown_bytes(
                        "a live service's images are not stored; their size depends on the \
                         views drawn and the service's compression",
                    ),
                },
                None,
                Vec::new(),
            ),
        },
        LayerKind::Terrain { document } => {
            let (state, linked) = terrain_readiness(document);
            let covered = (state == OfflineState::Offline)
                .then(|| terrain_extent(document))
                .flatten();
            ("terrain", state, covered, linked)
        }
        // Not listed: `collect_readiness` recurses into a group.
        LayerKind::Group { .. } => ("vector", OfflineState::Offline, None, Vec::new()),
    }
}

fn terrain_readiness(document: &TerrainDocument) -> (OfflineState, Vec<String>) {
    let mut linked = Vec::new();
    let mut network: Option<&str> = None;
    let mut unknown = None;
    for source in &document.sources {
        match &source.location {
            TerrainLocation::Managed { .. } => {}
            TerrainLocation::LinkedFile { path } => linked.push(path.clone()),
            TerrainLocation::Https { .. } => {
                network = network.or(Some(
                    "a source DEM is read from an HTTPS URL as it is needed",
                ))
            }
            TerrainLocation::TerrainTiles { .. } => {
                network = network.or(Some("its elevation tiles are fetched as the map is viewed"))
            }
            TerrainLocation::LegacyRaster { .. } => {
                unknown = Some(
                    "a legacy raster source must be resolved before it can be computed".to_string(),
                );
            }
        }
    }
    if let Some(reason) = network {
        return (
            OfflineState::NeedsNetwork {
                reason: format!(
                    "{reason}; remote terrain is prepared for offline use by {TERRAIN_OWNER}"
                ),
                owner: Some(TERRAIN_OWNER.into()),
                bytes_estimate: BytesEstimate {
                    value: None,
                    reason: Some("the area's source bytes are not known in advance".into()),
                },
            },
            linked,
        );
    }
    if let Some(reason) = unknown {
        return (OfflineState::Unknown { reason }, linked);
    }
    (OfflineState::Offline, linked)
}

/// The lon/lat envelope of a terrain document's processing grid, its edge
/// sampled so a projected grid's bowed edge is inside it; `None` without a
/// grid or when it does not map to lon/lat.
pub(crate) fn terrain_extent(document: &TerrainDocument) -> Option<GeographicBounds> {
    let grid = &document.processing.as_ref()?.grid;
    let (w, h) = (
        grid.width as f64 * grid.resolution_m,
        grid.height as f64 * grid.resolution_m,
    );
    let (x0, y1) = (grid.origin[0], grid.origin[1]);
    let (x1, y0) = (x0 + w, y1 - h);
    const N: usize = 16;
    let mut edge = Vec::with_capacity(4 * N);
    for i in 0..N {
        let t = i as f64 / N as f64;
        edge.push([x0 + t * w, y0]);
        edge.push([x1, y0 + t * h]);
        edge.push([x1 - t * w, y1]);
        edge.push([x0, y1 - t * h]);
    }
    let crs = grid.crs.to_auth_string();
    let points = carto_data::window::transform_points(&edge, &crs, carto_catalog::AREA_CRS)
        .into_iter()
        .collect::<Option<Vec<[f64; 2]>>>()?;
    let mut b = GeographicBounds {
        west: f64::INFINITY,
        south: f64::INFINITY,
        east: f64::NEG_INFINITY,
        north: f64::NEG_INFINITY,
    };
    for [x, y] in points {
        b.west = b.west.min(x);
        b.east = b.east.max(x);
        b.south = b.south.min(y);
        b.north = b.north.max(y);
    }
    b.is_valid().then_some(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinned_paths_keep_a_safe_extension() {
        let sha = "AB".repeat(32);
        let lower = "ab".repeat(32);
        assert_eq!(
            pinned_path("https://h/x/ne_10m.geojson?sig=1", &sha),
            format!("assets/sources/{lower}.geojson")
        );
        assert_eq!(
            pinned_path("https://h/x/a.T-I_F", &sha),
            format!("assets/sources/{lower}.tif")
        );
        assert_eq!(
            pinned_path("https://h/2/0/1", &sha),
            format!("assets/sources/{lower}.bin")
        );
        assert_eq!(
            pinned_path("https://h/x/file.", &sha),
            format!("assets/sources/{lower}.bin")
        );
    }
}
