//! Direct editing of one source-linked representation in map or page coordinates.
use super::*;
use carto_core::feature_override::SourcePath;
use schemars::JsonSchema;
mod coordinates;
mod scale;
use scale::ScaleContext;
mod path;
use coordinates::SurfaceCoordinates;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AnchorSurface {
    Map { width: u32, height: u32 },
    Frame { page_id: String, frame_id: String },
}
impl AnchorSurface {
    pub(super) fn frame(&self) -> Option<&str> {
        match self {
            Self::Map { .. } => None,
            Self::Frame { frame_id, .. } => Some(frame_id),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AnchorSelector {
    Hit {
        point: [f64; 2],
        tolerance: f64,
        layer_id: Option<String>,
    },
    Feature {
        layer_id: String,
        key: String,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnchorQuery {
    pub surface: AnchorSurface,
    pub selector: AnchorSelector,
}
#[derive(Debug, Serialize, JsonSchema)]
pub struct AnchorSelection {
    pub selection: Option<AnchorInspection>,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct AnchorInspection {
    pub scale_denominator: f64,
    pub drawing: Option<ScaleDrawing>,
    pub ranges: Vec<AnchorRange>,
    pub geometry: FeatureGeometryInspection,
    pub source_display: SourcePath,
    pub drawn_display: SourcePath,
    pub display_offset: [f64; 2],
    pub clip_display: Option<[[f64; 2]; 4]>,
    pub ancestor_clips: Vec<AnchorClip>,
    pub deviation_m: Option<f64>,
    pub deviation_note: String,
    pub edit_blocked: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum AnchorAction {
    Move {
        vertex: u32,
        point: [f64; 2],
        snap_radius: f64,
    },
    Reset,
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnchorEdit {
    /// Echo the named generation and key returned by anchor inspection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawing_token: Option<String>,
    pub surface: AnchorSurface,
    pub layer_id: String,
    pub key: String,
    pub document_id: String,
    pub revision: u64,
    pub base_hash: String,
    pub action: AnchorAction,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct AnchorClip {
    pub even_odd: bool,
    pub commands: Vec<AnchorClipCommand>,
}
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnchorClipCommand {
    Move([f64; 2]),
    Line([f64; 2]),
    Quad([[f64; 2]; 2]),
    Cubic([[f64; 2]; 3]),
    Close,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct AnchorRange {
    pub name: String,
    pub target_scale: f64,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ScaleDrawing {
    pub name: String,
    pub min_scale: f64,
    pub max_scale: f64,
    pub key_column: String,
    pub key: String,
    pub token: String,
    pub edited: bool,
}

const PARKED: &str = "A representation is parked for source refresh. Use Edit Representation… in the attribute table to review and resolve it before editing anchors.";

fn check_probe(point: [f64; 2], radius: f64) -> Result<(), SessionError> {
    if !point.iter().all(|x| x.is_finite() && x.abs() <= 1e10) || !(0.0..=4096.).contains(&radius) {
        return Err(problem(
            "/point",
            "provide finite display coordinates and a tolerance of 0–4096 display units",
        ));
    }
    Ok(())
}
impl Session {
    pub fn feature_anchor_inspect(
        &self,
        query: AnchorQuery,
    ) -> Result<Option<AnchorInspection>, SessionError> {
        let surface = SurfaceCoordinates::new(self, &query.surface)?;
        let frame = query.surface.frame();
        let geometry = match query.selector {
            AnchorSelector::Feature { layer_id, key } => {
                let target = self.feature_target(&layer_id, frame)?;
                let row = self.one_rowid(&target, &key)?;
                if !surface.contains(self, &query.surface, target.layer, row)? {
                    return Ok(None);
                }
                self.feature_geometry_get(&layer_id, &key, frame)?
            }
            AnchorSelector::Hit {
                point,
                tolerance,
                layer_id,
            } => {
                check_probe(point, tolerance)?;
                let layer = layer_id
                    .as_deref()
                    .map(|s| self.existing_layer(s))
                    .transpose()?;
                let Some(hit) = surface.pick(self, &query.surface, layer, point, tolerance)? else {
                    return Ok(None);
                };
                self.feature_geometry_inspect_row(&hit.layer.to_string(), hit.feature_id, frame)?
            }
        };
        let target = self.feature_target(&geometry.layer_id, frame)?;
        let offset = self.anchor_offset(&target, &geometry.key);
        let scale_denominator = surface.scale(self);
        let context = ScaleContext::resolve(self, &target, &geometry, scale_denominator)?;
        let drawn = geometry.representation.as_ref().map_or_else(
            || context.path.as_ref().unwrap_or(&geometry.source_path),
            |g| &g.path,
        );
        let crs = geometry.crs.to_auth_string();
        let source_display = surface.project(&geometry.source_path, &crs, [0., 0.])?;
        let drawn_display = surface.project(drawn, &crs, offset)?;
        let (deviation_m, deviation_note) =
            path::deviation(&geometry.source_path, drawn, &crs, &surface.crs);
        let edit_blocked = self
            .terrain_writable()
            .and_then(|_| self.check_unlocked(target.layer))
            .and_then(|_| self.check_scope_unlocked(target.scope))
            .err()
            .map(|e| e.to_string())
            .or_else(|| geometry.held.is_some().then(|| PARKED.to_string()))
            .or(context.blocked);
        let ranges = self
            .project
            .layer(target.layer)
            .into_iter()
            .flat_map(|layer| layer.coverage.iter())
            .map(|variant| {
                let settings = &variant.settings;
                AnchorRange {
                    name: settings.name.clone(),
                    target_scale: settings.target_scale,
                    enabled: settings.enabled,
                }
            })
            .collect();
        Ok(Some(AnchorInspection {
            ranges,
            scale_denominator,
            drawing: context.drawing,
            geometry,
            source_display,
            drawn_display,
            display_offset: surface.display_offset(offset),
            clip_display: surface.clip_display(),
            ancestor_clips: surface.ancestor_clips,
            deviation_m,
            deviation_note,
            edit_blocked,
        }))
    }

    fn anchor_offset(&self, target: &Target, key: &str) -> [f64; 2] {
        let overrides = &self
            .project
            .layer(target.layer)
            .expect("resolved target")
            .feature_overrides;
        overrides
            .get(target.scope, key)
            .and_then(|o| o.offset_pt)
            .or_else(|| overrides.layer.get(key).and_then(|o| o.offset_pt))
            .unwrap_or_default()
    }

    pub fn feature_anchor_edit(
        &mut self,
        edit: AnchorEdit,
    ) -> Result<FeatureOverrideEdit, SessionError> {
        self.feature_anchor_edit_for(edit, EditIntent::Manual)
    }

    pub(crate) fn feature_anchor_edit_for(
        &mut self,
        edit: AnchorEdit,
        intent: EditIntent,
    ) -> Result<FeatureOverrideEdit, SessionError> {
        if self.project.document_id.to_string() != edit.document_id {
            return Err(problem("/document_id", "the anchor document was replaced"));
        }
        self.check_revision(Some(edit.revision))?;
        let frame = edit.surface.frame();
        let surface = SurfaceCoordinates::new(self, &edit.surface)?;
        let target = self.feature_target(&edit.layer_id, frame)?;
        let geometry = self.feature_geometry_get(&edit.layer_id, &edit.key, frame)?;
        if geometry.held.is_some() {
            return Err(problem("/key", PARKED));
        }
        if !surface.contains(
            self,
            &edit.surface,
            target.layer,
            self.one_rowid(&target, &edit.key)?,
        )? {
            return Err(problem(
                "/surface",
                "This feature is no longer drawn in the selected view.",
            ));
        }
        if edit.base_hash != geometry.base_hash {
            return Err(problem(
                "/base_hash",
                "the selected source geometry changed; select the feature again",
            ));
        }
        let context = ScaleContext::resolve(self, &target, &geometry, surface.scale(self))?;
        if let Some(reason) = &context.blocked {
            return Err(problem("/surface", reason.clone()));
        }
        if context.drawing.as_ref().map(|d| &d.token) != edit.drawing_token.as_ref() {
            return Err(problem(
                "/drawing_token",
                "The scale or drawing changed. Inspect the feature again.",
            ));
        }
        let path = match edit.action {
            AnchorAction::Reset => {
                // A frame with an inherited displacement needs an explicit source
                // path to show the source without removing the layer-wide edit.
                let inherited = if frame.is_some() {
                    self.feature_geometry_get(&edit.layer_id, &edit.key, None)?
                        .representation
                } else {
                    None
                };
                let inherited = inherited
                    .as_ref()
                    .map(|g| &g.path)
                    .or(context.path.as_ref());
                (frame.is_some() && inherited.is_some_and(|p| *p != geometry.source_path))
                    .then(|| geometry.source_path.clone())
            }
            AnchorAction::Move {
                vertex,
                point,
                snap_radius,
            } => {
                check_probe(point, snap_radius)?;
                if !surface.on_surface(point) {
                    return Err(problem(
                        "/point",
                        "Release the anchor inside the visible map or frame clip.",
                    ));
                }
                let crs = geometry.crs.to_auth_string();
                let offset = self.anchor_offset(&target, &edit.key);
                let displayed = geometry.representation.as_ref().map_or_else(
                    || context.path.as_ref().unwrap_or(&geometry.source_path),
                    |g| &g.path,
                );
                let from = SourcePath::Point(path::vertex(displayed, vertex)?);
                let SourcePath::Point(start) = surface.project(&from, &crs, offset)? else {
                    unreachable!()
                };
                if !surface.on_surface(start) {
                    return Err(problem(
                        "/vertex",
                        "Select an anchor inside the visible map or frame clip.",
                    ));
                }
                let snapped = if snap_radius > 0. {
                    let shown = surface.project(&geometry.source_path, &crs, [0., 0.])?;
                    path::snap(&shown, &geometry.source_path, point, snap_radius, |p| {
                        surface.on_surface(p)
                    })
                } else {
                    None
                };
                let xy = match snapped {
                    Some((_, source)) if offset == [0., 0.] => source,
                    Some((shown, _)) => surface.unproject(shown, &crs, offset)?,
                    None => surface.unproject(point, &crs, offset)?,
                };
                let mut path = displayed.clone();
                path::move_vertex(&mut path, vertex, xy)?;
                if &path == displayed && context.drawing.is_none() {
                    // A click or snap back to the identical position must not
                    // install an override or promote an inherited frame path.
                    self.project
                        .layer(target.layer)
                        .expect("resolved target")
                        .feature_overrides
                        .get(target.scope, &edit.key)
                        .and_then(|o| o.geometry.as_ref())
                        .map(|g| g.path.clone())
                } else {
                    Some(path)
                }
            }
        };
        if context.drawing.is_some() {
            return context.commit(self, &target, &geometry, path, intent);
        }
        self.feature_geometry_edit_for(
            &edit.layer_id,
            &edit.key,
            frame,
            FeatureGeometryEdit {
                document_id: edit.document_id,
                revision: edit.revision,
                base_hash: edit.base_hash,
                path,
            },
            intent,
        )
    }
}
