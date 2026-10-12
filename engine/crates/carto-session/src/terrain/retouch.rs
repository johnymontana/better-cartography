//! Short command publication around immutable, cancellable brush preparation.
//! A gesture's latest sequence replaces its earlier prefix; it never appends
//! one durable stroke per pointer event. Source bytes are never modified.
use super::*;
use carto_data::terrain::retouch::{PreparedRetouchResources, write_stroke};
use carto_terrain::retouch::PreparedStroke;
use std::io::Write;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerrainStrokeToken {
    edit: TerrainEditToken,
    edits: TerrainRetouchId,
}
pub(super) struct StrokePreview {
    edits: TerrainRetouchId,
    sequence: u64,
    control: Option<TerrainReadControl>,
    assets: Option<TerrainAssetStore>,
    ready: bool,
    map_crs: Crs,
    metadata: Option<TerrainMemoryReservation>,
    job: Option<TerrainReadLease>,
}
impl Drop for StrokePreview {
    fn drop(&mut self) {
        if let Some(control) = &self.control {
            control.cancel();
        }
    }
}
/// Pointer samples in the captured display CRS. Conversion to the fixed edit
/// lattice uses the existing pinned display transform on the worker; Swift
/// never supplies projection math or zoom-dependent stamp spacing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainBrushPath {
    pub mode: TerrainBrushMode,
    pub brush: TerrainBrushV1,
    pub points: Vec<[f64; 2]>,
}
enum StrokeGeometry {
    Fixed(TerrainStrokeV1),
    Map { path: TerrainBrushPath, crs: Crs },
}
pub struct TerrainStrokeCapture {
    token: TerrainStrokeToken,
    sequence: u64,
    expected: TerrainDocument,
    geometry: Option<StrokeGeometry>,
    store: TerrainAssetStore,
    lifecycle: Arc<Lifecycle>,
    control: TerrainReadControl,
    metadata: TerrainMemoryReservation,
}
pub struct PreparedTerrainStroke {
    token: TerrainStrokeToken,
    sequence: u64,
    replacement: TerrainDocument,
    store: TerrainAssetStore,
    lifecycle: Arc<Lifecycle>,
    control: TerrainReadControl,
    _metadata: TerrainMemoryReservation,
    _job: TerrainReadLease,
}
impl PreparedTerrainStroke {
    pub fn document(&self) -> &TerrainDocument {
        &self.replacement
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
}
struct MetadataCount(u64);
impl Write for MetadataCount {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0 = self
            .0
            .checked_add(b.len() as u64)
            .filter(|n| *n <= 16 << 20)
            .ok_or_else(|| std::io::Error::other("terrain authoring metadata exceeds 16 MiB"))?;
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
fn rebuild_inventory(document: &mut TerrainDocument) -> Result<(), SessionError> {
    let mut files: BTreeMap<String, ManagedTerrainFile> = BTreeMap::new();
    for file in document.source_managed_files.iter().chain(
        document
            .retouch
            .iter()
            .flat_map(|layer| layer.resources.iter()),
    ) {
        if let Some(prior) = files.insert(file.path.to_ascii_lowercase(), file.clone())
            && prior != *file
        {
            return Err(error("conflicting immutable terrain resources"));
        }
    }
    document.managed_files = files.into_values().collect();
    Ok(())
}
impl Session {
    fn check_brush_view(&self) -> Result<(), SessionError> {
        if self.project.view.rotation_deg != 0. {
            return Err(error(
                "M2 terrain painting requires zero view rotation; cancel the stroke and reset rotation before painting",
            ));
        }
        Ok(())
    }
    /// Creates an empty artwork layer and its typed graph node in one command.
    /// Shade insertion rewires consumers of the selected shade; painted masks
    /// are available as an explicit mask input without changing color output.
    pub fn add_terrain_retouch(
        &mut self,
        id: &str,
        kind: TerrainRetouchKind,
        shade: Option<TerrainInput>,
    ) -> Result<TerrainRetouchId, SessionError> {
        let edits = TerrainRetouchId::new();
        self.edit_terrain(id, |document| {
            let grid = document
                .processing
                .as_ref()
                .ok_or_else(|| error("retouch requires a prepared metric processing grid"))?
                .grid
                .clone();
            if document.retouch.len() >= 64 {
                return Err(error("terrain already retains 64 retouch layers"));
            }
            let node_id = TerrainNodeId::new();
            let operation = match kind {
                TerrainRetouchKind::Shade => {
                    let shade = shade.ok_or_else(|| error("select the scalar shade to retouch"))?;
                    let TerrainInput::Node { id: source } = shade else {
                        return Err(error("retouch cannot modify source elevation"));
                    };
                    let source_node = document
                        .pipeline
                        .nodes
                        .iter()
                        .find(|n| n.id == source)
                        .ok_or_else(|| error("retouch shade node is missing"))?;
                    if source_node.operation.output_type() != TerrainValueType::ScalarShade {
                        return Err(error("retouch input must be scalar shade"));
                    }
                    let remap = BTreeMap::from([(source, node_id)]);
                    // This map changes only the selected reference. Existing
                    // remap_operation expects every Node ID; include identities.
                    let mut remap: BTreeMap<_, _> = document
                        .pipeline
                        .nodes
                        .iter()
                        .map(|n| (n.id, n.id))
                        .chain(remap)
                        .collect();
                    remap.insert(source, node_id);
                    for node in &mut document.pipeline.nodes {
                        remap_operation(&mut node.operation, &remap);
                        if let Some(input) = &mut node.bypass {
                            remap_input(input, &remap);
                        }
                    }
                    remap_input(&mut document.pipeline.output, &remap);
                    TerrainOperation::RetouchShadeV1 { shade, edits }
                }
                TerrainRetouchKind::Mask => {
                    if shade.is_some() {
                        return Err(error(
                            "painted masks do not accept an elevation or shade input",
                        ));
                    }
                    TerrainOperation::PaintedMaskV1 { edits }
                }
            };
            document.retouch.push(TerrainRetouchLayer {
                id: edits,
                kind,
                grid,
                enabled: true,
                manifest: None,
                resources: vec![],
            });
            document.pipeline.nodes.push(TerrainNode {
                id: node_id,
                enabled: true,
                bypass: None,
                operation,
            });
            editor::validate_editor(document)
        })?;
        Ok(edits)
    }
    pub fn set_terrain_retouch_enabled(
        &mut self,
        id: &str,
        edits: TerrainRetouchId,
        enabled: bool,
    ) -> Result<bool, SessionError> {
        self.edit_terrain(id, |document| {
            document
                .retouch
                .iter_mut()
                .find(|l| l.id == edits)
                .ok_or_else(|| error("retouch layer not found"))?
                .enabled = enabled;
            Ok(())
        })
    }
    pub fn reset_terrain_retouch(
        &mut self,
        id: &str,
        edits: TerrainRetouchId,
    ) -> Result<bool, SessionError> {
        self.edit_terrain(id, |document| {
            let layer = document
                .retouch
                .iter_mut()
                .find(|l| l.id == edits)
                .ok_or_else(|| error("retouch layer not found"))?;
            layer.manifest = None;
            layer.resources.clear();
            rebuild_inventory(document)
        })
    }
    /// Temporary artwork bypass, retaining its complete inventory. This is
    /// deliberately separate from destructive Reset and ordinary node bypass.
    pub fn set_terrain_compare_without_retouch(
        &mut self,
        id: &str,
        enabled: bool,
    ) -> Result<bool, SessionError> {
        self.terrain_writable()?;
        let layer = self.existing_layer(id)?;
        self.check_unlocked(layer)?;
        if self
            .terrain_authoring
            .previews
            .values()
            .any(|p| p.layer == layer)
        {
            return Err(error(
                "finish or cancel the current terrain gesture before comparison",
            ));
        }
        let changed = if enabled {
            let mut document = self.terrain_document(id)?;
            for edits in &mut document.retouch {
                edits.enabled = false;
            }
            let baseline = TerrainEditorBaseline {
                instance: self.terrain_instance(),
                layer,
                document,
            };
            let changed = self
                .terrain_authoring
                .comparisons
                .get(&layer)
                .is_none_or(|old| old.document != baseline.document);
            self.terrain_authoring.comparisons.insert(layer, baseline);
            changed
        } else {
            self.terrain_authoring.comparisons.remove(&layer).is_some()
        };
        if changed {
            self.terrain_model_changed();
        }
        Ok(changed)
    }
    pub fn begin_terrain_stroke(
        &mut self,
        id: &str,
        edits: TerrainRetouchId,
    ) -> Result<TerrainStrokeToken, SessionError> {
        self.check_brush_view()?;
        self.terrain_writable()?;
        let layer = self.existing_layer(id)?;
        self.check_unlocked(layer)?;
        if self
            .terrain_authoring
            .previews
            .values()
            .any(|p| p.layer == layer)
        {
            return Err(error(
                "finish or cancel the terrain settings draft before painting",
            ));
        }
        let document = self.terrain_document(id)?;
        let artwork = document
            .retouch
            .iter()
            .find(|l| l.id == edits)
            .ok_or_else(|| error("retouch layer not found"))?;
        if !artwork.enabled
            || document
                .processing
                .as_ref()
                .is_none_or(|p| p.grid != artwork.grid)
        {
            return Err(error(
                "enable artwork on its unchanged fixed edit grid before painting",
            ));
        }
        self.terrain_authoring.comparisons.remove(&layer);
        let edit = self.begin_terrain_edit(id)?;
        self.terrain_authoring
            .previews
            .get_mut(&edit.id)
            .expect("new preview")
            .stroke = Some(StrokePreview {
            edits,
            sequence: 0,
            control: None,
            assets: None,
            ready: false,
            map_crs: self.project.crs.clone(),
            metadata: None,
            job: None,
        });
        Ok(TerrainStrokeToken { edit, edits })
    }
    /// Capture the complete current pointer path. Admission precedes clones;
    /// preparation owns only immutable data and never holds a Session reference.
    pub fn capture_terrain_stroke(
        &mut self,
        token: TerrainStrokeToken,
        stroke: &TerrainStrokeV1,
        control: &TerrainReadControl,
    ) -> Result<TerrainStrokeCapture, SessionError> {
        stroke.validate().map_err(error)?;
        let mut capture =
            self.capture_stroke_metadata(token, stroke.mode, stroke.points.len(), control)?;
        capture.geometry = Some(StrokeGeometry::Fixed(stroke.clone()));
        Ok(capture)
    }
    pub fn capture_terrain_brush_path(
        &mut self,
        token: TerrainStrokeToken,
        path: &TerrainBrushPath,
        control: &TerrainReadControl,
    ) -> Result<TerrainStrokeCapture, SessionError> {
        path.brush.validate().map_err(error)?;
        if path.points.is_empty()
            || path.points.len() > RETOUCH_MAX_POINTS_PER_STROKE
            || path.points.iter().flatten().any(|v| !v.is_finite())
        {
            return Err(error(
                "brush path needs 1–8192 finite display-coordinate points",
            ));
        }
        let mut capture =
            self.capture_stroke_metadata(token, path.mode, path.points.len(), control)?;
        capture.geometry = Some(StrokeGeometry::Map {
            path: path.clone(),
            crs: self.project.crs.clone(),
        });
        Ok(capture)
    }
    fn capture_stroke_metadata(
        &mut self,
        token: TerrainStrokeToken,
        mode: TerrainBrushMode,
        count: usize,
        control: &TerrainReadControl,
    ) -> Result<TerrainStrokeCapture, SessionError> {
        self.check_brush_view()?;
        control.check_cancelled()?;
        let preview = self.check_token(token.edit)?;
        let state = preview
            .stroke
            .as_ref()
            .filter(|s| s.edits == token.edits)
            .ok_or_else(|| error("brush request belongs to another gesture"))?;
        let artwork = preview
            .expected
            .retouch
            .iter()
            .find(|l| l.id == token.edits)
            .ok_or_else(|| error("retouch layer disappeared"))?;
        if state.map_crs != self.project.crs {
            return Err(error(
                "display projection changed during the stroke; cancel and start again",
            ));
        }
        if mode.kind() != artwork.kind {
            return Err(error("brush mode does not match artwork kind"));
        }
        if state
            .control
            .as_ref()
            .is_some_and(|previous| previous.same_job(control))
        {
            return Err(error(
                "each brush preparation needs a separately cancellable request control",
            ));
        }
        let sequence = state
            .sequence
            .checked_add(1)
            .ok_or_else(|| error("brush request sequence exhausted"))?;
        let mut size = MetadataCount(0);
        serde_json::to_writer(&mut size, &preview.expected).map_err(|e| error(e.to_string()))?;
        let metadata = control.reserve_bytes(
            size.0
                .checked_mul(8)
                .and_then(|n| n.checked_add(count as u64 * 64 + 262144))
                .ok_or_else(|| error("brush metadata size overflow"))?,
        )?;
        let store = TerrainAssetStore::new();
        store.adopt(&self.terrain_assets, &preview.expected.managed_files)?;
        let capture = TerrainStrokeCapture {
            token,
            sequence,
            expected: preview.expected.clone(),
            geometry: None,
            store,
            lifecycle: self.terrain_authoring.lifecycle.clone(),
            control: control.clone(),
            metadata,
        };
        let state = self
            .terrain_authoring
            .previews
            .get_mut(&token.edit.id)
            .and_then(|p| p.stroke.as_mut())
            .ok_or_else(|| error("brush gesture ended"))?;
        if let Some(previous) = state.control.replace(control.clone()) {
            previous.cancel();
        }
        state.sequence = sequence;
        state.ready = false;
        Ok(capture)
    }
    pub fn preview_terrain_stroke(
        &mut self,
        prepared: PreparedTerrainStroke,
    ) -> Result<(), SessionError> {
        self.check_brush_view()?;
        prepared.lifecycle.check()?;
        prepared.control.check_cancelled()?;
        let preview = self.check_token(prepared.token.edit)?;
        let state = preview
            .stroke
            .as_ref()
            .ok_or_else(|| error("brush gesture ended"))?;
        if state.map_crs != self.project.crs
            || state.edits != prepared.token.edits
            || state.sequence != prepared.sequence
            || state
                .control
                .as_ref()
                .is_none_or(|c| !c.same_job(&prepared.control))
        {
            return Err(error("a newer brush request superseded this preview"));
        }
        prepared
            .replacement
            .validate_storage()
            .map_err(diagnostics)?;
        prepared
            .store
            .require(&prepared.replacement.managed_files)?;
        let preview = self
            .terrain_authoring
            .previews
            .get_mut(&prepared.token.edit.id)
            .expect("checked preview");
        preview.replacement = prepared.replacement;
        let state = preview.stroke.as_mut().expect("checked brush");
        state.assets = Some(prepared.store);
        state.metadata = Some(prepared._metadata);
        state.job = Some(prepared._job);
        state.ready = true;
        self.terrain_authoring.generation = self.terrain_authoring.generation.wrapping_add(1);
        self.terrain_model_changed();
        Ok(())
    }
    /// Pure validation for the document's all-drafts preflight. It neither
    /// adopts assets nor consumes the ready gesture.
    pub fn validate_terrain_stroke(&self, token: TerrainStrokeToken) -> Result<(), SessionError> {
        self.ready_stroke(token).map(|_| ())
    }
    fn ready_stroke(&self, token: TerrainStrokeToken) -> Result<&Preview, SessionError> {
        self.check_brush_view()?;
        let preview = self.check_token(token.edit)?;
        let state = preview
            .stroke
            .as_ref()
            .filter(|s| s.edits == token.edits)
            .ok_or_else(|| error("brush gesture ended"))?;
        if state.map_crs != self.project.crs {
            return Err(error("display projection changed during the stroke"));
        }
        if !state.ready {
            return Err(error(
                "the current brush stroke is still preparing; finish or cancel it before saving",
            ));
        }
        state
            .control
            .as_ref()
            .ok_or_else(|| error("brush request is missing"))?
            .check_cancelled()?;
        preview
            .replacement
            .validate_storage()
            .map_err(diagnostics)?;
        let store = state
            .assets
            .as_ref()
            .ok_or_else(|| error("prepared brush assets are missing"))?;
        store.require(&preview.replacement.managed_files)?;
        Ok(preview)
    }
    pub fn commit_terrain_stroke(
        &mut self,
        token: TerrainStrokeToken,
    ) -> Result<bool, SessionError> {
        let preview = self.ready_stroke(token)?;
        let store = preview
            .stroke
            .as_ref()
            .and_then(|s| s.assets.as_ref())
            .expect("ready gesture has immutable assets");
        // All command/stale/lock validation has completed under this same
        // session lock. Adoption only clones immutable registry leases.
        self.terrain_assets
            .adopt(store, &preview.replacement.managed_files)?;
        let preview = self
            .terrain_authoring
            .previews
            .remove(&token.edit.id)
            .expect("checked preview");
        let changed = self.apply_terrain_edit(TerrainEdit {
            layer: preview.layer,
            expected: preview.expected,
            replacement: preview.replacement,
        })?;
        if !changed {
            self.terrain_model_changed();
        }
        Ok(changed)
    }
    pub fn cancel_terrain_stroke(&mut self, token: TerrainStrokeToken) {
        self.cancel_terrain_edit(token.edit);
    }
    pub(crate) fn terrain_render_assets(
        &self,
        layer: LayerId,
        durable: &TerrainDocument,
    ) -> TerrainAssetStore {
        self.active_terrain_preview(layer, durable)
            .and_then(|p| p.stroke.as_ref())
            .and_then(|s| s.assets.clone())
            .unwrap_or_else(|| self.terrain_assets.clone())
    }
}
impl TerrainStrokeCapture {
    pub fn prepare(self) -> Result<PreparedTerrainStroke, SessionError> {
        self.lifecycle.check()?;
        self.control.check_cancelled()?;
        let job = TerrainReadGuard(self.lifecycle.clone()).register(&self.control)?;
        let mut replacement = self.expected;
        let grid = replacement
            .processing
            .as_ref()
            .ok_or_else(|| error("missing edit grid"))?
            .grid
            .clone();
        let index = replacement
            .retouch
            .iter()
            .position(|l| l.id == self.token.edits)
            .ok_or_else(|| error("retouch layer disappeared"))?;
        let stroke = match self
            .geometry
            .ok_or_else(|| error("missing stroke geometry"))?
        {
            StrokeGeometry::Fixed(stroke) => stroke,
            StrokeGeometry::Map { path, crs } => {
                let transform = carto_data::terrain::TerrainDisplayTransform::prepare(
                    &grid,
                    &crs,
                    &self.control,
                )?;
                let mut points = Vec::new();
                points
                    .try_reserve_exact(path.points.len())
                    .map_err(|e| error(e.to_string()))?;
                for point in path.points {
                    self.control.check_cancelled()?;
                    let pixel = transform.map_to_pixel(point)?.ok_or_else(|| {
                        error("brush path leaves the supported projection domain")
                    })?;
                    points.push(TerrainEditPoint::from_pixel_corner(pixel).map_err(error)?);
                }
                TerrainStrokeV1 {
                    version: RETOUCH_VERSION,
                    mode: path.mode,
                    brush: path.brush,
                    points,
                }
            }
        };
        let prepared = PreparedStroke::new(&stroke, &grid, &self.control)?;
        if prepared.stroke().brush.strength > 0. {
            let layer = &replacement.retouch[index];
            let resources = PreparedRetouchResources::prepare(
                &grid,
                std::slice::from_ref(layer),
                |file| {
                    self.store
                        .require(std::slice::from_ref(file))
                        .map_err(|e| TerrainReadError::InvalidSource(e.to_string()))
                        .map(|leases| leases[0].path().to_path_buf())
                },
                &self.control,
            )?;
            let old = resources
                .references(layer.id)
                .ok_or_else(|| error("missing retouch manifest"))?;
            let count = old.count();
            let reference_bytes = resources
                .references(layer.id)
                .expect("prepared layer")
                .try_fold(4096u64, |bytes, reference| {
                    bytes.checked_add(1024 + reference.file.path.len() as u64 * 4)
                })
                .ok_or_else(|| error("retouch manifest scratch overflow"))?;
            let _reference_memory = self.control.reserve_bytes(reference_bytes)?;
            let mut references = Vec::new();
            references
                .try_reserve_exact(count + 1)
                .map_err(|e| error(e.to_string()))?;
            references.extend(
                resources
                    .references(layer.id)
                    .expect("prepared layer")
                    .cloned(),
            );
            if references.len() >= RETOUCH_MAX_STROKES
                || references.iter().map(|r| u64::from(r.points)).sum::<u64>()
                    + prepared.stroke().points.len() as u64
                    > RETOUCH_MAX_POINTS as u64
            {
                return Err(error(
                    "retouch stroke/point limit reached; reset artwork or start a new layer",
                ));
            }
            let mut file = tempfile::NamedTempFile::new().map_err(|e| error(e.to_string()))?;
            write_stroke(&prepared, &mut file, &self.control)?;
            file.flush().map_err(|e| error(e.to_string()))?;
            let stroke_file = self
                .store
                .import_file(file.path(), None, &self.control)?
                .descriptor()
                .clone();
            references.push(TerrainStrokeReference {
                file: stroke_file,
                points: prepared.stroke().points.len() as u32,
                bounds: prepared.bounds(),
            });
            let manifest = TerrainRetouchManifest {
                version: RETOUCH_VERSION,
                grid: layer.grid.clone(),
                kind: layer.kind,
                strokes: references,
            };
            let mut file = tempfile::NamedTempFile::new().map_err(|e| error(e.to_string()))?;
            self.control.check_cancelled()?;
            serde_json::to_writer(&mut file, &manifest).map_err(|e| error(e.to_string()))?;
            file.flush().map_err(|e| error(e.to_string()))?;
            let manifest_file = self
                .store
                .import_file(file.path(), None, &self.control)?
                .descriptor()
                .clone();
            let layer = &mut replacement.retouch[index];
            let mut files: BTreeMap<_, _> = manifest
                .strokes
                .into_iter()
                .map(|s| (s.file.path.clone(), s.file))
                .collect();
            files.insert(manifest_file.path.clone(), manifest_file.clone());
            layer.manifest = Some(manifest_file);
            layer.resources = files.into_values().collect();
            rebuild_inventory(&mut replacement)?;
        }
        editor::validate_editor(&replacement)?;
        self.lifecycle.check()?;
        job.check()?;
        Ok(PreparedTerrainStroke {
            token: self.token,
            sequence: self.sequence,
            replacement,
            store: self.store,
            lifecycle: self.lifecycle,
            control: self.control,
            _metadata: self.metadata,
            _job: job,
        })
    }
}

/// File leases are independent of a document-alive guard. An immutable export
/// may keep using this exact artwork after its source document closes.
pub(crate) struct PreparedTerrainArtwork {
    pub(crate) resources: PreparedRetouchResources,
    _files: Vec<crate::ManagedAssetLease>,
    _metadata: TerrainMemoryReservation,
}
pub(crate) fn prepare_artwork(
    document: &TerrainDocument,
    store: &TerrainAssetStore,
    control: &TerrainReadControl,
) -> Result<PreparedTerrainArtwork, SessionError> {
    let grid = &document
        .processing
        .as_ref()
        .ok_or_else(|| error("missing retouch processing grid"))?
        .grid;
    let count = document
        .retouch
        .iter()
        .map(|l| l.resources.len())
        .sum::<usize>();
    let lease_bytes = document
        .retouch
        .iter()
        .flat_map(|l| &l.resources)
        .try_fold(4096u64, |bytes, file| {
            bytes.checked_add(4096 + file.path.len() as u64 * 4)
        })
        .ok_or_else(|| error("retouch retained file metadata overflow"))?;
    let metadata = control.reserve_bytes(lease_bytes)?;
    let mut files = Vec::new();
    files
        .try_reserve_exact(count)
        .map_err(|e| error(e.to_string()))?;
    for layer in &document.retouch {
        files.extend(store.require(&layer.resources)?);
    }
    let resources = PreparedRetouchResources::prepare(
        grid,
        &document.retouch,
        |file| {
            files
                .iter()
                .find(|lease| lease.descriptor() == file)
                .map(|lease| lease.path().to_path_buf())
                .ok_or_else(|| {
                    TerrainReadError::InvalidSource("retouch asset is unavailable".into())
                })
        },
        control,
    )?;
    Ok(PreparedTerrainArtwork {
        resources,
        _files: files,
        _metadata: metadata,
    })
}
