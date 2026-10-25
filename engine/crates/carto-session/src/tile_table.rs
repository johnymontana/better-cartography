//! Read-only attributes of a vector tile layer (#273): its cached rows,
//! scoped to one source layer, one fetched zoom and one tile range as
//! cached at one moment, and a selection reconciled against that moment.
//!
//! A tile cache table is shared by every layer of a tile set and holds
//! every source layer and zoom fetched, so a browse is never "the layer's
//! table": [`Session::tile_table_scope`] captures a *snapshot* (the layer's
//! table and source layer, a zoom, a rectangle of tiles and `as_of`, the
//! newest `fetched_at` of the cached tiles in it) and every later read is of
//! that snapshot only. Counts are rows in K cached tiles at zoom Z, never a
//! whole-source count: the cache is whatever the views drawn so far fetched.
//!
//! Snapshot ids are stateless and verifiable, so the CLI, a reopened
//! package and the agent need no registry: `tts1:{z}:{x0}-{x1}:{y0}-{y1}:
//! {as_of_us}:{digest}` (opaque to clients), the digest a fixed FNV-1a 64
//! over the table name, the source layer and each tile of the range with
//! `fetched_at <= as_of` as `(z, x, y, status, fetched_at_us)`. Tiles that
//! arrive later are left out of every read, so they never reorder a page;
//! a tile evicted or fetched again since changes the digest, and a page of
//! the snapshot is then refused as `stale` at `/snapshot_id`, never served
//! from other rows. A style or name edit changes nothing of it.
//!
//! Selection identity is the cache `fid` (`carto_data::tiles::feature_id`),
//! the page's `feature_id`. A fid is *current* for a snapshot only when its
//! tile is in the snapshot's range and still cached with `fetched_at <=
//! as_of`: a refetch keeps the fid but may change the feature, so it makes
//! the fid stale. `fetched_at` is local wall time, which can go back, so the
//! cache stores every tile later than every tile already cached
//! (`insert_tile_locked`): a refetch is never at or before an earlier
//! snapshot's `as_of`. [`Session::resolve_tile_features`] says so per
//! feature, with the reason, even for this layer's stale snapshot, so that
//! a Refresh keeps the selection that is unchanged and drops (and counts)
//! the rest; another layer's snapshot is refused at `/snapshot_id`. The
//! session takes any number of fids (a thousand per statement); one agent
//! call or `carto tiles select` takes at most [`TILE_SELECTION_MAX_IDS`].
//!
//! Everything here reads the cache: it contacts no server, takes no tile
//! write lock, runs no DDL and never calls `Database::tile_table` (which
//! may migrate the schema), so an old package browses as it is, offline.
//! The only mutation is [`Session::zoom_to_tile_features`], one Undo step
//! through `set_view_extent`. Shared cache tables stay read-only: the
//! imported-table commands keep refusing tile layers
//! (`require_imported_attributes`), and there is no materialize action.

use std::collections::BTreeSet;

use carto_core::{Bbox, LayerId, LayerKind, TileUrl, VectorSource};
use carto_data::Database;
use carto_data::tile_table::{
    FeatureTile, ScopeTile, TileRange, TileRowQuery, TileScope, tile_range_for_window,
};
use carto_data::tiles::TileCoord;
use carto_render::TileCoverage;
use serde::{Deserialize, Serialize};

use crate::{
    NO_CANVAS_VIEW, Session, SessionError, SortSpec, TileSourceSummary, ValidationProblem,
};

pub use carto_data::tile_table::TilePropertyColumn;

/// The most cached tiles one snapshot may hold.
pub const TILE_SNAPSHOT_MAX_TILES: usize = 256;
/// The most property keys a snapshot's columns list.
pub const TILE_PROPERTY_COLUMNS_MAX: usize = carto_data::tile_table::TILE_PROPERTY_KEYS_MAX;
/// The most feature ids one agent call (`tile.selection.*`) or one `carto
/// tiles select` takes. The session itself resolves any number, a thousand
/// per statement, so the table's Refresh and Zoom to Selection work on a
/// selection of every row of a snapshot.
pub const TILE_SELECTION_MAX_IDS: usize = 1000;
/// The most rows one page holds.
pub const TILE_PAGE_MAX_ROWS: u32 = carto_data::tile_table::TILE_PAGE_ROWS_MAX;

/// Why shared cache rows cannot be edited.
pub const TILE_READ_ONLY_REASON: &str = "Cached vector tiles are a shared, disposable copy of the \
     tile source: their rows cannot be edited, calculated or joined. Style SQL reads the same \
     properties.";

/// Why there is no materialize action.
pub const TILE_MATERIALIZE_UNAVAILABLE: &str = "Copying cached tile features into an editable \
     layer is not available in this version; the attribute table browses them read-only.";

/// What [`Session::tile_table_scope`] browses: the tiles the newest canvas
/// frame asked for, or one zoom (optionally inside a rectangle of the map,
/// in the map CRS).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TileScopeRequest {
    View,
    Zoom {
        zoom: u8,
        #[serde(default)]
        bbox: Option<Bbox>,
    },
}

/// Where one cached feature is: its tile, its source layer and its fid.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileFeatureKey {
    pub z: u8,
    pub x: u32,
    pub y: u32,
    pub source_layer: String,
    pub fid: i64,
}

/// Which page of a snapshot [`Session::query_tile_table`] reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TileTableQuery {
    pub snapshot_id: String,
    pub offset: u64,
    /// 1 to 1000.
    pub limit: u32,
    /// A property key of the snapshot's columns; `(z, x, y, fid)` order
    /// when `None`.
    pub sort: Option<SortSpec>,
    /// A SQL condition on `fid`, `z`, `x`, `y`, `source_id` and
    /// `properties` (`properties->>'class' = 'ocean'`).
    pub filter: Option<String>,
}

/// The tile range of a snapshot, inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileRangeSummary {
    pub x0: u32,
    pub x1: u32,
    pub y0: u32,
    pub y1: u32,
}

/// How many tiles a snapshot's range has and what of them is cached.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TileScopeCounts {
    /// Tiles of the scope: the view's, or the range's.
    pub in_scope: u64,
    /// Of them cached (empty ones included).
    pub cached: u64,
    /// Of the cached, the 404/204 negative cache.
    pub empty: u64,
    /// Of the cached, pinned (eviction keeps them).
    pub pinned: u64,
    /// Not cached: never fetched, pending, failed or evicted.
    pub missing: u64,
}

/// Whether a materialize action exists: never, in this version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterializeStatus {
    pub available: bool,
    pub reason: String,
}

/// A zoom the cache table has tiles of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedZoom {
    pub zoom: u8,
    pub tiles: u64,
}

/// A snapshot of a vector tile layer's cached attributes
/// ([`Session::tile_table_scope`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TileTableScope {
    /// Opaque: pass it back to read pages and resolve selections.
    pub snapshot_id: String,
    pub layer_id: String,
    pub layer_name: String,
    pub source: TileSourceSummary,
    /// `view` or `zoom`.
    pub scope: String,
    pub zoom: u8,
    pub tile_range: TileRangeSummary,
    /// The newest `fetched_at` of the snapshot's tiles (RFC 3339, UTC);
    /// `None` when none is cached.
    pub as_of: Option<String>,
    pub tiles: TileScopeCounts,
    /// Rows of the source layer in the snapshot's cached tiles.
    pub rows: i64,
    /// `recorded`, `partial` or `not_recorded`: whether the snapshot's
    /// tiles were stored with their MVT feature ids (#273); a package
    /// cached before has none.
    pub source_ids: String,
    /// Distinct source ids among the rows; `None` when none was recorded.
    pub distinct_source_ids: Option<i64>,
    /// The newest canvas frame's coverage of the layer, as
    /// `tile.status.describe` reports it.
    pub view: Option<TileCoverage>,
    pub view_reason: Option<String>,
    /// Every tile of the scope is cached (and, for the view, none pending
    /// or failed).
    pub complete: bool,
    pub coverage_note: String,
    pub lifetime_note: String,
    pub columns: Vec<TilePropertyColumn>,
    pub columns_truncated: bool,
    pub read_only: bool,
    pub read_only_reason: String,
    pub materialize: MaterializeStatus,
    pub available_zooms: Vec<CachedZoom>,
}

/// One row of a [`TileTablePage`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TileTableRow {
    /// The cache fid: what selections and zooms take.
    pub feature_id: i64,
    pub key: TileFeatureKey,
    /// The MVT feature id as a decimal string (a `u64`), when recorded.
    pub source_id: Option<String>,
    /// The original properties.
    pub properties: serde_json::Value,
}

/// One page of a snapshot ([`Session::query_tile_table`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TileTablePage {
    pub snapshot_id: String,
    pub columns: Vec<TilePropertyColumn>,
    pub rows: Vec<TileTableRow>,
    /// Rows the filter keeps, over all pages.
    pub total: i64,
    /// Rows of the snapshot.
    pub scope_rows: i64,
    /// The snapshot's zoom.
    pub zoom: u8,
    /// Cached tiles in the snapshot (empty ones included): what
    /// `scope_rows` are rows of. Tiles cached after it are not counted.
    pub snapshot_tiles: u64,
    /// Tiles of the range cached after the snapshot: a Refresh shows them.
    pub newer_tiles: u32,
}

/// One feature of a [`TileSelectionResolution`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TileFeatureStatus {
    pub feature_id: i64,
    /// `current` or `stale`.
    pub status: String,
    /// Where it is now; `None` when it is not cached any more.
    pub key: Option<TileFeatureKey>,
    /// Why it is stale.
    pub reason: Option<String>,
}

/// A selection of fids reconciled with a snapshot
/// ([`Session::resolve_tile_features`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TileSelectionResolution {
    pub snapshot_id: String,
    pub features: Vec<TileFeatureStatus>,
    pub current: Vec<i64>,
    pub stale: Vec<i64>,
    /// The current features' extent in the map CRS.
    pub extent: Option<Bbox>,
    /// What to do about the stale ones.
    pub action: Option<String>,
    /// [`Session::zoom_to_tile_features`] framed the current features.
    pub zoomed: bool,
}

/// A parsed snapshot id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SnapshotId {
    range: TileRange,
    as_of_us: i64,
    digest: u64,
}

impl SnapshotId {
    fn text(&self) -> String {
        let r = self.range;
        format!(
            "tts1:{}:{}-{}:{}-{}:{}:{:016x}",
            r.z, r.x0, r.x1, r.y0, r.y1, self.as_of_us, self.digest
        )
    }

    fn parse(text: &str) -> Result<Self, SessionError> {
        let malformed = || {
            invalid(
                "/snapshot_id",
                "format",
                format!(
                    "“{text}” is not a tile table snapshot id; tile.table.describe returns one"
                ),
            )
        };
        let parts: Vec<&str> = text.split(':').collect();
        let [tag, z, xs, ys, as_of, digest] = parts.as_slice() else {
            return Err(malformed());
        };
        if *tag != "tts1" || digest.len() != 16 {
            return Err(malformed());
        }
        let pair = |s: &str| -> Option<(u32, u32)> {
            let (a, b) = s.split_once('-')?;
            Some((a.parse().ok()?, b.parse().ok()?))
        };
        let (Some((x0, x1)), Some((y0, y1))) = (pair(xs), pair(ys)) else {
            return Err(malformed());
        };
        let range = TileRange {
            z: z.parse().map_err(|_| malformed())?,
            x0,
            x1,
            y0,
            y1,
        };
        let as_of_us: i64 = as_of.parse().map_err(|_| malformed())?;
        if !range.is_valid() || as_of_us < 0 {
            return Err(malformed());
        }
        Ok(SnapshotId {
            range,
            as_of_us,
            digest: u64::from_str_radix(digest, 16).map_err(|_| malformed())?,
        })
    }

    fn scope(&self) -> TileScope {
        TileScope {
            range: self.range,
            as_of_us: self.as_of_us,
        }
    }
}

/// What a snapshot's rows are, computed once: its property columns and row
/// count. They are fixed while the snapshot's digest holds (its tiles are
/// the same tiles, fetched at the same time), and a page of a snapshot
/// whose digest changed is refused, so they need no other invalidation.
#[derive(Debug, Clone)]
pub(crate) struct SnapshotFacts {
    /// The cache table, source layer and snapshot id they are of.
    key: (String, String, String),
    columns: Vec<TilePropertyColumn>,
    rows: i64,
}

/// A vector tile layer's cache identity.
struct TileLayer<'a> {
    id: LayerId,
    name: &'a str,
    url: &'a TileUrl,
    table: &'a str,
    source_layer: &'a str,
}

fn invalid(path: &str, code: &str, message: String) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message,
    }])
}

/// FNV-1a 64 over the table, the source layer and the tiles (sorted by
/// `(z, x, y)`), each field length-delimited or fixed-width.
fn digest(table: &str, source_layer: &str, tiles: &[ScopeTile]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut eat = |bytes: &[u8]| {
        for byte in bytes {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3);
        }
    };
    for text in [table, source_layer] {
        eat(&(text.len() as u64).to_le_bytes());
        eat(text.as_bytes());
    }
    let mut sorted: Vec<&ScopeTile> = tiles.iter().collect();
    sorted.sort_by_key(|t| (t.coord.z, t.coord.x, t.coord.y));
    for t in sorted {
        eat(&[t.coord.z]);
        eat(&t.coord.x.to_le_bytes());
        eat(&t.coord.y.to_le_bytes());
        eat(&t.status.to_le_bytes());
        eat(&t.fetched_at_us.to_le_bytes());
    }
    hash
}

fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl Session {
    /// Layer `id`, which must be a vector tile layer: refused as
    /// [`tile_layer_status`](Self::tile_layer_status) refuses another kind.
    fn tile_layer(&self, id: &str) -> Result<TileLayer<'_>, SessionError> {
        let layer_id = self.existing_layer(id)?;
        let layer = self
            .project
            .layer(layer_id)
            .ok_or_else(|| SessionError::LayerNotFound(id.to_string()))?;
        let LayerKind::Vector {
            source:
                VectorSource::Tiles {
                    url,
                    source_layer,
                    table,
                    ..
                },
            ..
        } = &layer.kind
        else {
            return Err(SessionError::Other(format!(
                "“{}” is not a vector tile layer",
                layer.name
            )));
        };
        Ok(TileLayer {
            id: layer_id,
            name: &layer.name,
            url,
            table,
            source_layer,
        })
    }

    /// The document's database, or an empty one's answers: a tile layer
    /// without a database has nothing cached.
    fn tile_db(&self) -> Option<&Database> {
        self.db.as_ref()
    }

    /// A cache time as RFC 3339 in UTC.
    fn cache_time(&self, epoch_us: i64) -> Result<String, SessionError> {
        match self.tile_db() {
            Some(db) => Ok(db.tile_cache_time_text(epoch_us)?),
            None => Ok(epoch_us.to_string()),
        }
    }

    /// The cached tiles of `range` (fetched at or before `as_of_us` when
    /// given).
    fn scope_tiles(
        &self,
        table: &str,
        range: TileRange,
        as_of_us: Option<i64>,
    ) -> Result<Vec<ScopeTile>, SessionError> {
        match self.tile_db() {
            Some(db) => Ok(db.tile_scope_tiles(table, range, as_of_us)?),
            None => Ok(Vec::new()),
        }
    }

    /// The digest `snapshot` has now for `layer`.
    fn snapshot_digest(
        &self,
        table: &str,
        source_layer: &str,
        snapshot: &SnapshotId,
    ) -> Result<u64, SessionError> {
        let tiles = self.scope_tiles(table, snapshot.range, Some(snapshot.as_of_us))?;
        Ok(digest(table, source_layer, &tiles))
    }

    /// Refuse `snapshot` as stale unless its tiles are those it was taken
    /// of, naming what changed. `tiles` are the range's cached tiles as
    /// read now (all of them, newer ones included), or `None` to read the
    /// snapshot's own; returns the snapshot's tiles.
    fn verify_snapshot(
        &self,
        layer: &TileLayer<'_>,
        snapshot: &SnapshotId,
        tiles: Option<&[ScopeTile]>,
    ) -> Result<Vec<ScopeTile>, SessionError> {
        let kept = match tiles {
            Some(all) => all
                .iter()
                .filter(|t| t.fetched_at_us <= snapshot.as_of_us)
                .copied()
                .collect(),
            None => self.scope_tiles(layer.table, snapshot.range, Some(snapshot.as_of_us))?,
        };
        if digest(layer.table, layer.source_layer, &kept) == snapshot.digest {
            return Ok(kept);
        }
        Err(invalid(
            "/snapshot_id",
            "stale",
            self.stale_reason(layer, snapshot)?,
        ))
    }

    /// The memo's key for `snapshot_id` of `layer`.
    fn facts_key(layer: &TileLayer<'_>, snapshot_id: &str) -> (String, String, String) {
        (
            layer.table.to_string(),
            layer.source_layer.to_string(),
            snapshot_id.to_string(),
        )
    }

    /// The property columns and row count of `snapshot` (verified current):
    /// from the memo when it is of this snapshot (`true`), else computed
    /// (`false`) for the caller to remember once the snapshot held across
    /// its read.
    fn snapshot_facts(
        &self,
        db: &Database,
        layer: &TileLayer<'_>,
        snapshot_id: &str,
        scope: &TileScope,
    ) -> Result<(Vec<TilePropertyColumn>, i64, bool), SessionError> {
        if let Some(facts) = self.tile_snapshot_facts.borrow().as_ref()
            && facts.key == Self::facts_key(layer, snapshot_id)
        {
            return Ok((facts.columns.clone(), facts.rows, true));
        }
        let (columns, _) = db.tile_property_columns(layer.table, layer.source_layer, scope)?;
        let (rows, _) = db.tile_scope_counts(layer.table, layer.source_layer, scope)?;
        Ok((columns, rows, false))
    }

    fn remember_snapshot_facts(
        &self,
        key: (String, String, String),
        columns: Vec<TilePropertyColumn>,
        rows: i64,
    ) {
        self.tile_snapshot_facts
            .replace(Some(SnapshotFacts { key, columns, rows }));
    }

    /// Why `snapshot` no longer holds for `layer`: another layer's (or
    /// source layer's) snapshot, or tiles evicted or fetched again.
    fn stale_reason(
        &self,
        layer: &TileLayer<'_>,
        snapshot: &SnapshotId,
    ) -> Result<String, SessionError> {
        let again = "describe the table again (Refresh) to browse the cache as it is now";
        if let Some(other) = self.other_layer_snapshot(layer, snapshot)? {
            return Ok(format!("{other}; {again}"));
        }
        let kept = self
            .scope_tiles(layer.table, snapshot.range, Some(snapshot.as_of_us))?
            .len() as u64;
        let all = self.scope_tiles(layer.table, snapshot.range, None)?.len() as u64;
        let newer = all - kept;
        let at = self.cache_time(snapshot.as_of_us)?;
        Ok(if newer > 0 {
            format!(
                "tiles of this snapshot were evicted or fetched again since {at}: {} unchanged, {} \
                 stored after it (fetched again or new); its rows may have changed, so none is \
                 shown; {again}",
                plural(kept, "tile is", "tiles are"),
                plural(newer, "tile was", "tiles were"),
            )
        } else {
            format!(
                "tiles of this snapshot were evicted from the cache since {at} ({} still \
                 cached); {again}",
                plural(kept, "tile is", "tiles are"),
            )
        })
    }

    /// The other tile layer of this document that `snapshot` was taken of
    /// (its digest holds for that layer's table and source layer), as a
    /// clause for a refusal; `None` when it is of no other layer.
    fn other_layer_snapshot(
        &self,
        layer: &TileLayer<'_>,
        snapshot: &SnapshotId,
    ) -> Result<Option<String>, SessionError> {
        fn flat<'p>(layers: &'p [carto_core::Layer], out: &mut Vec<&'p carto_core::Layer>) {
            for l in layers {
                out.push(l);
                if let Some(children) = l.children() {
                    flat(children, out);
                }
            }
        }
        let mut all = Vec::new();
        flat(&self.project.layers, &mut all);
        let mut others = BTreeSet::new();
        for other in all {
            if let LayerKind::Vector {
                source:
                    VectorSource::Tiles {
                        table,
                        source_layer,
                        ..
                    },
                ..
            } = &other.kind
                && (table.as_str(), source_layer.as_str()) != (layer.table, layer.source_layer)
                && others.insert((table.clone(), source_layer.clone()))
                && self.snapshot_digest(table, source_layer, snapshot)? == snapshot.digest
            {
                return Ok(Some(format!(
                    "this snapshot is of “{}” (source layer “{source_layer}”), not of “{}” \
                     (source layer “{}”)",
                    other.name, layer.name, layer.source_layer
                )));
            }
        }
        Ok(None)
    }

    /// A snapshot of layer `layer_id`'s cached attributes, scoped to the
    /// newest canvas frame's tiles ([`TileScopeRequest::View`]) or to one
    /// zoom, optionally inside `bbox` (map CRS). Reads only; contacts no
    /// server and changes no schema. Refused for a layer that is not a
    /// vector tile layer, a view scope before any canvas frame asked for
    /// the layer, and a scope of more than [`TILE_SNAPSHOT_MAX_TILES`]
    /// cached tiles.
    pub fn tile_table_scope(
        &self,
        layer_id: &str,
        request: &TileScopeRequest,
    ) -> Result<TileTableScope, SessionError> {
        let layer = self.tile_layer(layer_id)?;
        let view = self.scene.tile_coverage(layer.id);
        let (scope_name, range, in_scope) = match request {
            TileScopeRequest::View => {
                let tiles = self
                    .scene
                    .tile_view(layer.id)
                    .filter(|v| v.table == layer.table)
                    .ok_or_else(|| {
                        SessionError::Other(format!(
                            "{NO_CANVAS_VIEW}: pass scope zoom with a zoom level to browse its \
                             cached tiles"
                        ))
                    })?;
                let range = TileRange::of(&tiles.tiles).ok_or_else(|| {
                    SessionError::Other(format!(
                        "the view asks for no tiles of “{}” (its coverage exceeds the tile \
                         budget at the layer's minimum zoom): pass scope zoom with a zoom level",
                        layer.name
                    ))
                })?;
                ("view", range, tiles.tiles.len() as u64)
            }
            TileScopeRequest::Zoom { zoom, bbox } => {
                if *zoom > 30 {
                    return Err(invalid(
                        "/zoom",
                        "range",
                        format!("a tile zoom is 0 to 30, not {zoom}"),
                    ));
                }
                let range = match bbox {
                    None => TileRange::world(*zoom),
                    Some(bbox) => {
                        let finite = [bbox.min_x, bbox.min_y, bbox.max_x, bbox.max_y]
                            .iter()
                            .all(|v| v.is_finite());
                        if !finite || !bbox.is_valid() {
                            return Err(invalid(
                                "/bbox",
                                "range",
                                "bbox must have finite increasing bounds".into(),
                            ));
                        }
                        let map_crs = self.project.crs.to_auth_string();
                        carto_data::layer_window(*bbox, "EPSG:3857", &map_crs)
                            .and_then(|window| tile_range_for_window(window, *zoom))
                            .ok_or_else(|| {
                                invalid(
                                    "/bbox",
                                    "range",
                                    "bbox does not cover any Web Mercator tile".into(),
                                )
                            })?
                    }
                };
                ("zoom", range, range.tiles())
            }
        };
        let tiles = self.scope_tiles(layer.table, range, None)?;
        if tiles.len() > TILE_SNAPSHOT_MAX_TILES {
            let narrowed = matches!(request, TileScopeRequest::Zoom { bbox: Some(_), .. });
            return Err(invalid(
                if narrowed { "/bbox" } else { "/zoom" },
                "range",
                format!(
                    "{} cached tiles at zoom {} in this range, more than {TILE_SNAPSHOT_MAX_TILES} \
                     one table can browse: pass a bbox to browse a smaller area",
                    tiles.len(),
                    range.z
                ),
            ));
        }
        let as_of_us = tiles.iter().map(|t| t.fetched_at_us).max().unwrap_or(0);
        let snapshot = SnapshotId {
            range,
            as_of_us,
            digest: digest(layer.table, layer.source_layer, &tiles),
        };
        let scope = snapshot.scope();
        let (rows, distinct, (columns, columns_truncated), zooms) = match self.tile_db() {
            Some(db) => {
                let (rows, distinct) =
                    db.tile_scope_counts(layer.table, layer.source_layer, &scope)?;
                (
                    rows,
                    distinct,
                    db.tile_property_columns(layer.table, layer.source_layer, &scope)?,
                    db.cached_zooms(layer.table)?,
                )
            }
            None => (0, 0, (Vec::new(), false), Vec::new()),
        };
        // Its pages read these instead of computing them again.
        self.remember_snapshot_facts(
            Self::facts_key(&layer, &snapshot.text()),
            columns.clone(),
            rows,
        );
        let cached = tiles.len() as u64;
        let empty = tiles.iter().filter(|t| t.status == 404).count() as u64;
        let pinned = tiles.iter().filter(|t| t.pinned).count() as u64;
        let recorded = tiles.iter().filter(|t| t.source_ids).count() as u64;
        let source_ids = match recorded {
            0 => "not_recorded",
            n if n == cached => "recorded",
            _ => "partial",
        };
        let missing = in_scope.saturating_sub(cached);
        let view_complete = view.as_ref().is_none_or(TileCoverage::complete);
        let complete = missing == 0 && (scope_name == "zoom" || view_complete);
        let z = range.z;
        let mut coverage_note = if scope_name == "view" {
            format!("{cached} of {in_scope} tiles of the view cached at zoom {z}")
        } else {
            format!("{cached} of {in_scope} tiles of this range cached at zoom {z}")
        };
        if empty > 0 {
            coverage_note.push_str(&format!(
                " ({} empty: the source has no data there)",
                plural(empty, "is", "are")
            ));
        }
        if let (Some(v), "view") = (&view, scope_name) {
            if v.pending > 0 {
                coverage_note.push_str(&format!("; {} pending", v.pending));
            }
            if !v.failed.is_empty() {
                coverage_note.push_str(&format!("; {} failed", v.failed.len()));
            }
        }
        coverage_note.push_str(&format!(
            ". {} {} in these cached tiles only, not the whole source.",
            plural(rows.max(0) as u64, "row", "rows"),
            if rows == 1 { "is" } else { "are" }
        ));
        if missing > 0 && scope_name == "zoom" {
            coverage_note.push_str(" Tiles never drawn at this zoom are not cached.");
        }
        let as_of = match as_of_us {
            0 => None,
            us => Some(self.cache_time(us)?),
        };
        let lifetime_note = format!(
            "Cached tiles are disposable: the cache may evict the oldest (never a pinned tile or \
             one a view draws) and fetches them again when they are drawn, which makes this \
             snapshot stale. {} of its tiles {} pinned. Tiles stored after {} are not in it.",
            pinned,
            if pinned == 1 { "is" } else { "are" },
            match &as_of {
                Some(at) => at.clone(),
                None => "it was taken".to_string(),
            }
        );
        let (kind, location) = match layer.url {
            TileUrl::Xyz(template) => ("xyz", template),
            TileUrl::Pmtiles(path) => ("pmtiles", path),
        };
        Ok(TileTableScope {
            snapshot_id: snapshot.text(),
            layer_id: layer.id.to_string(),
            layer_name: layer.name.to_string(),
            source: TileSourceSummary {
                kind: kind.into(),
                location: carto_data::tiles::redacted_url(location),
                source_layer: layer.source_layer.to_string(),
                table: layer.table.to_string(),
                geometry_version: carto_data::tiles::TILE_GEOMETRY_VERSION,
            },
            scope: scope_name.into(),
            zoom: z,
            tile_range: TileRangeSummary {
                x0: range.x0,
                x1: range.x1,
                y0: range.y0,
                y1: range.y1,
            },
            as_of,
            tiles: TileScopeCounts {
                in_scope,
                cached,
                empty,
                pinned,
                missing,
            },
            rows,
            source_ids: source_ids.into(),
            distinct_source_ids: (recorded > 0).then_some(distinct),
            view_reason: view.is_none().then(|| NO_CANVAS_VIEW.to_string()),
            view,
            complete,
            coverage_note,
            lifetime_note,
            columns,
            columns_truncated,
            read_only: true,
            read_only_reason: TILE_READ_ONLY_REASON.into(),
            materialize: MaterializeStatus {
                available: false,
                reason: TILE_MATERIALIZE_UNAVAILABLE.into(),
            },
            available_zooms: zooms
                .into_iter()
                .map(|(zoom, tiles)| CachedZoom { zoom, tiles })
                .collect(),
        })
    }

    /// One page of a snapshot: the source layer's rows in its tiles, with
    /// their fids, tile keys, source ids and original properties, sorted
    /// and filtered ([`TileTableQuery`]). The snapshot is verified before
    /// and after the read, so a tile evicted meanwhile is `stale` at
    /// `/snapshot_id` and no other rows are served.
    pub fn query_tile_table(
        &self,
        layer_id: &str,
        query: &TileTableQuery,
    ) -> Result<TileTablePage, SessionError> {
        let layer = self.tile_layer(layer_id)?;
        let snapshot = SnapshotId::parse(&query.snapshot_id)?;
        if !(1..=TILE_PAGE_MAX_ROWS).contains(&query.limit) {
            return Err(invalid(
                "/limit",
                "range",
                format!(
                    "a page holds 1 to {TILE_PAGE_MAX_ROWS} rows, not {}",
                    query.limit
                ),
            ));
        }
        self.verify_snapshot(&layer, &snapshot, None)?;
        let snapshot_id = snapshot.text();
        let scope = snapshot.scope();
        let (columns, rows, total, scope_rows, memoized) = match self.tile_db() {
            Some(db) => {
                let (columns, scope_rows, memoized) =
                    self.snapshot_facts(db, &layer, &snapshot_id, &scope)?;
                if let Some(sort) = &query.sort
                    && !columns.iter().any(|c| c.key == sort.column)
                {
                    return Err(invalid(
                        "/sort",
                        "enum",
                        format!(
                            "no property “{}” in this snapshot to sort by; tile.table.describe \
                             lists its columns",
                            sort.column
                        ),
                    ));
                }
                let (rows, total) = db.query_tile_rows(
                    layer.table,
                    layer.source_layer,
                    &scope,
                    &TileRowQuery {
                        offset: query.offset,
                        limit: query.limit,
                        sort: query.sort.clone(),
                        filter: query.filter.clone(),
                    },
                    &columns,
                )?;
                (columns, rows, total, scope_rows, memoized)
            }
            None => (Vec::new(), Vec::new(), 0, 0, true),
        };
        // An eviction between the check and the read: refuse what was read.
        // One read of the range serves this check and the newer tiles.
        let all = self.scope_tiles(layer.table, snapshot.range, None)?;
        let kept = self.verify_snapshot(&layer, &snapshot, Some(&all))?;
        if !memoized {
            // Facts of a snapshot that held across the read only.
            self.remember_snapshot_facts(
                Self::facts_key(&layer, &snapshot_id),
                columns.clone(),
                scope_rows,
            );
        }
        let rows = rows
            .into_iter()
            .map(|row| TileTableRow {
                feature_id: row.fid,
                key: TileFeatureKey {
                    z: row.coord.z,
                    x: row.coord.x,
                    y: row.coord.y,
                    source_layer: layer.source_layer.to_string(),
                    fid: row.fid,
                },
                source_id: row.source_id.map(|id| id.to_string()),
                properties: serde_json::from_str(&row.properties)
                    .unwrap_or(serde_json::Value::Null),
            })
            .collect();
        Ok(TileTablePage {
            snapshot_id,
            columns,
            rows,
            total,
            scope_rows,
            zoom: snapshot.range.z,
            snapshot_tiles: kept.len() as u64,
            newer_tiles: all.len().saturating_sub(kept.len()) as u32,
        })
    }

    /// Check a filter for [`query_tile_table`](Self::query_tile_table)
    /// without running it: `None` when DuckDB accepts it on the snapshot's
    /// rows, else the first line of its objection (a filter that reads the
    /// cache table or anything but the scoped rows included).
    pub fn check_tile_table_filter(
        &self,
        layer_id: &str,
        snapshot_id: &str,
        filter: &str,
    ) -> Result<Option<String>, SessionError> {
        let layer = self.tile_layer(layer_id)?;
        let snapshot = SnapshotId::parse(snapshot_id)?;
        let Some(db) = self.tile_db() else {
            return Ok(None);
        };
        match db.check_tile_filter(layer.table, layer.source_layer, &snapshot.scope(), filter) {
            Ok(()) => Ok(None),
            Err(carto_data::DataError::Db(e)) => Ok(Some(crate::first_line(&e.to_string()))),
            Err(e) => Err(e.into()),
        }
    }

    /// Reconcile `feature_ids` (fids, as a page gives them) with a
    /// snapshot: each is `current` when its tile is in the snapshot's range
    /// and still cached as it was then (`fetched_at <= as_of`), else
    /// `stale` with the reason (evicted, fetched again, outside the
    /// snapshot, or not a feature of this source layer). This layer's stale
    /// snapshot is not refused here: its unchanged features stay current,
    /// so a Refresh keeps them and drops the rest. Another tile layer's
    /// snapshot is refused as `stale` at `/snapshot_id`. Any number of ids
    /// (the agent and CLI cap theirs at [`TILE_SELECTION_MAX_IDS`]).
    /// `extent` is the current features' extent in the map CRS. Reads only.
    pub fn resolve_tile_features(
        &self,
        layer_id: &str,
        snapshot_id: &str,
        feature_ids: &[i64],
    ) -> Result<TileSelectionResolution, SessionError> {
        let layer = self.tile_layer(layer_id)?;
        let snapshot = SnapshotId::parse(snapshot_id)?;
        // A snapshot of another layer is refused, never reconciled with this
        // layer's features: a fid hashes only the tile, the source layer
        // name and the index, so two tile sets' `water` share fids. This
        // layer's own stale snapshot is reconciled per feature below.
        let holds =
            self.snapshot_digest(layer.table, layer.source_layer, &snapshot)? == snapshot.digest;
        if !holds && let Some(other) = self.other_layer_snapshot(&layer, &snapshot)? {
            return Err(invalid(
                "/snapshot_id",
                "stale",
                format!(
                    "{other}; describe this layer's table (tile.table.describe) and select its \
                     features from that snapshot"
                ),
            ));
        }
        let mut ids: Vec<i64> = Vec::with_capacity(feature_ids.len());
        let mut seen = BTreeSet::new();
        for id in feature_ids {
            if seen.insert(*id) {
                ids.push(*id);
            }
        }
        let found = match self.tile_db() {
            Some(db) => db.tile_features_lookup(layer.table, layer.source_layer, &ids)?,
            None => Vec::new(),
        };
        let r = snapshot.range;
        let mut places_of: std::collections::HashMap<i64, Vec<&FeatureTile>> =
            std::collections::HashMap::with_capacity(found.len());
        for f in &found {
            places_of.entry(f.fid).or_default().push(f);
        }
        let mut features = Vec::with_capacity(ids.len());
        let (mut current, mut stale) = (Vec::new(), Vec::new());
        for id in ids {
            let places: &[&FeatureTile] = places_of.get(&id).map_or(&[], Vec::as_slice);
            let key = |c: TileCoord| TileFeatureKey {
                z: c.z,
                x: c.x,
                y: c.y,
                source_layer: layer.source_layer.to_string(),
                fid: id,
            };
            let fits = |c: TileCoord| r.contains(c);
            let unchanged = places
                .iter()
                .find(|f| fits(f.coord) && f.fetched_at_us <= snapshot.as_of_us);
            let (status, key, reason) = match (unchanged, places.first()) {
                (Some(f), _) => ("current", Some(key(f.coord)), None),
                (None, None) => (
                    "stale",
                    None,
                    Some(format!(
                        "not in the cache any more: its tile was evicted, or it is not a feature \
                         of source layer “{}”",
                        layer.source_layer
                    )),
                ),
                (None, Some(_)) => {
                    let f = places
                        .iter()
                        .find(|f| fits(f.coord))
                        .copied()
                        .unwrap_or(places[0]);
                    let c = f.coord;
                    let reason = if fits(c) {
                        format!(
                            "its tile {}/{}/{} was fetched again after the snapshot; the feature \
                             may have changed",
                            c.z, c.x, c.y
                        )
                    } else {
                        format!(
                            "its tile {}/{}/{} is outside this snapshot (zoom {}, x {}–{}, y \
                             {}–{})",
                            c.z, c.x, c.y, r.z, r.x0, r.x1, r.y0, r.y1
                        )
                    };
                    ("stale", Some(key(c)), Some(reason))
                }
            };
            if status == "current" {
                current.push(id);
            } else {
                stale.push(id);
            }
            features.push(TileFeatureStatus {
                feature_id: id,
                status: status.into(),
                key,
                reason,
            });
        }
        let extent = match (self.tile_db(), current.is_empty()) {
            (Some(db), false) => db.tile_features_extent(
                layer.table,
                layer.source_layer,
                &snapshot.scope(),
                &current,
                &self.project.crs.to_auth_string(),
            )?,
            _ => None,
        };
        let action = (!stale.is_empty()).then(|| {
            format!(
                "{} of {} selected features {} stale: describe the table again (Refresh) and \
                 select {} again",
                stale.len(),
                features.len(),
                if stale.len() == 1 { "is" } else { "are" },
                if stale.len() == 1 { "it" } else { "them" }
            )
        });
        Ok(TileSelectionResolution {
            snapshot_id: snapshot.text(),
            features,
            current,
            stale,
            extent,
            action,
            zoomed: false,
        })
    }

    /// Frame the snapshot's current features among `feature_ids`
    /// ([`resolve_tile_features`](Self::resolve_tile_features)), padded by
    /// 5 % as [`zoom_to_features`](Self::zoom_to_features) pads, as one Undo
    /// step. When none is current (or none has a geometry on the map) the
    /// view is left as it is and `zoomed` is `false`.
    pub fn zoom_to_tile_features(
        &mut self,
        layer_id: &str,
        snapshot_id: &str,
        feature_ids: &[i64],
    ) -> Result<TileSelectionResolution, SessionError> {
        let mut resolution = self.resolve_tile_features(layer_id, snapshot_id, feature_ids)?;
        let Some(extent) = resolution.extent else {
            return Ok(resolution);
        };
        let extent = if extent.width() <= 0.0 && extent.height() <= 0.0 {
            let view = self.project.view.extent;
            let (half_w, half_h) = (view.width() / 2.0, view.height() / 2.0);
            Bbox::new(
                extent.min_x - half_w,
                extent.min_y - half_h,
                extent.min_x + half_w,
                extent.min_y + half_h,
            )
        } else {
            extent.padded(0.05)
        };
        if extent.is_valid() {
            self.set_view_extent(extent)?;
            resolution.zoomed = true;
        }
        Ok(resolution)
    }
}

#[cfg(test)]
mod selection_tests;
#[cfg(test)]
mod tests;
