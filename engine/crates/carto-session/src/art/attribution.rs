//! The attribution block (#884): a text item on a page that lists the
//! credits of the sources the page's map frames show, regenerated on
//! request, with a manual prefix and suffix. Each edit is one undo step
//! through `AddArt` or `SetArt`; the CLI (`carto page attribution
//! add|get|set|apply`), the FFI (`Engine.page_attribution_*`) and the
//! `page.attribution.*` rows call these.
//!
//! # Which credits
//!
//! [`AttributionScope::Page`] credits the layers of every visible map
//! frame on the block's page, [`AttributionScope::Frame`] one frame's while
//! it is shown: a hidden frame, or one in a hidden group, draws nothing on
//! the printed page, so a frame scope naming it lists no credits and says
//! so (`frame_hidden`) until the frame is shown again. In a
//! frame, a layer counts when it and every group it is in are visible and
//! [`Layer::shows_at_scale`] holds at the frame's scale, resolved as the
//! frame's scene is built (a fixed scale's or a fit extent's, in the
//! frame's own CRS when it has one, #850): what the frame draws
//! (`carto_render::scene`). For each layer counted, in drawing order
//! (frames bottom first, layers first drawn first), its credits are:
//!
//! - its catalog source record's [`SourceSnapshot::attribution_text`], the
//!   text `carto catalog sources` and Copy Attribution show (#57);
//! - a terrain layer's sources' `provenance.attribution`;
//! - a terrain-derived vector's (contours, classes) input sources'
//!   `provenance.attribution`, held in its own lineage, so it is credited
//!   while the terrain layer it came from is hidden;
//! - a raster or vector tile source's own attribution.
//!
//! An exact repeat is listed once (as [`project_credits`](crate::project_credits)
//! does); two different texts keep both. Nothing rewrites a credit: Overture
//! Places' "© Overture Maps Foundation" and Overture Transportation's
//! "© OpenStreetMap contributors, Overture Maps Foundation" are two
//! obligations and two lines.
//!
//! Visible frozen artwork (#905) contributes the credit captured on its layer
//! group, including after hiding, deleting or refreshing the live source.
//!
//! # Diagnostics
//!
//! What the credits cannot settle is reported, never dropped
//! ([`AttributionDiagnostic`], consumed by #893's preflight): a licence not
//! known (`licence_check`, `licence_varies`), terms with restrictions
//! (`restricted`, Overture's ODbL share-alike), a source record this build
//! cannot read (`unreadable_source`), a source that must be credited but
//! has no text (`missing_credit`), a frame scope whose frame is gone
//! (`frame_missing`), one whose frame is hidden (`frame_hidden`) and a
//! credit text holding a control character a block cannot draw, which is
//! not listed (`unusable_credit`).

use std::borrow::Cow;

use carto_catalog::{LicenceStatus, SourceSnapshot};
use carto_core::art::group::{all_nodes, visible_nodes};
use carto_core::art::{
    ArtField, ArtKind, ArtNode, AttributionScope, AttributionTextStyle, FontSpec, IDENTITY, Page,
    Paint, TextAlign,
};
use carto_core::color::PaintRef;
use carto_core::command::{AddArt, ArtPatch, FontPatch, SetArt};
use carto_core::{Appearance, Layer, LayerKind, Project, VectorSource};
use carto_render::page::frame::{frame_project, frame_viewport};
use serde::{Deserialize, Serialize};

use super::text::{DEFAULT_TEXT_FILL, TextLayout};
use super::{ArtRecord, check_shaped_reach, refused};
use crate::layer_source::parse_snapshot;
use crate::{Session, SessionError, ValidationProblem};

/// A new attribution block: where its anchor goes on the page, its font,
/// and optionally its name, scope, alignment, tracking, separator, prefix,
/// suffix, fill and position among the page's items. Its credits are
/// generated as it is added.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttributionSpec {
    /// "Attribution <n>" when absent.
    #[serde(default)]
    pub name: Option<String>,
    /// `[x, y]` on the page of the anchor (the first line's baseline at the
    /// aligned end), in points.
    pub at_pt: [f64; 2],
    /// The page when absent.
    #[serde(default)]
    pub scope: Option<AttributionScope>,
    pub font: FontSpec,
    /// `left` when absent.
    #[serde(default)]
    pub align: Option<TextAlign>,
    /// 0 when absent.
    #[serde(default)]
    pub tracking_pt: Option<f64>,
    /// A line break when absent.
    #[serde(default)]
    pub separator: Option<String>,
    /// Empty when absent.
    #[serde(default)]
    pub prefix: Option<String>,
    /// Empty when absent.
    #[serde(default)]
    pub suffix: Option<String>,
    /// The glyphs' colour, by value or swatch (#854); black when absent.
    #[serde(default)]
    pub fill: Option<PaintRef>,
    /// Zero-based position among the page's items (bottom first); on top
    /// when absent.
    #[serde(default)]
    pub index: Option<usize>,
}

/// A change to a block's scope, typography, separator, prefix or suffix;
/// absent fields are unchanged. A new scope regenerates the credits in the
/// same step. Name, visibility, position and fill are `art.node.set`'s.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttributionPatch {
    #[serde(default)]
    pub scope: Option<AttributionScope>,
    #[serde(default)]
    pub font: Option<FontPatch>,
    #[serde(default)]
    pub align: Option<TextAlign>,
    #[serde(default)]
    pub tracking_pt: Option<f64>,
    #[serde(default)]
    pub separator: Option<String>,
    #[serde(default)]
    pub prefix: Option<String>,
    #[serde(default)]
    pub suffix: Option<String>,
}

/// What an [`AttributionDiagnostic`] reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AttributionCode {
    /// The source's licence has not been reviewed (`check`).
    LicenceCheck,
    /// The source's licence differs per item or area (`varies`).
    LicenceVaries,
    /// The source's terms carry restrictions (share-alike, non-commercial).
    Restricted,
    /// The layer's source record is not readable by this build.
    UnreadableSource,
    /// The source must be credited (or may need to be) and has no credit
    /// text.
    MissingCredit,
    /// The block's frame scope names a frame that is not on its page.
    FrameMissing,
    /// The block's frame scope names a frame that is hidden, or in a hidden
    /// group, so it draws nothing and is not credited.
    FrameHidden,
    /// The source's credit text holds a control character a block cannot
    /// draw (tab, line feed and carriage return aside), so it is not
    /// listed.
    UnusableCredit,
}

/// Something about the credits a person has to look at: for preflight
/// (#893) and the CLI, never dropped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AttributionDiagnostic {
    pub code: AttributionCode,
    /// The layer it is about; `None` for `frame_missing` and
    /// `frame_hidden`.
    pub layer_id: Option<String>,
    pub layer_name: Option<String>,
    /// The catalog dataset, when the layer has a readable source record.
    pub dataset_id: Option<String>,
    pub message: String,
}

/// Where a credit came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CreditOrigin {
    /// The layer's catalog source record (#57).
    Catalog,
    /// A terrain layer's source provenance.
    Terrain,
    /// A terrain-derived vector's input source provenance.
    DerivedTerrain,
    /// A raster or vector tile source's own attribution.
    TileSource,
    /// The saved credit of frozen artwork.
    Frozen,
}

/// One layer's credit that the block's scope counts, before deduplication.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AttributionSource {
    pub layer_id: String,
    pub layer_name: String,
    /// The catalog dataset, when the credit is a catalog source record's.
    pub dataset_id: Option<String>,
    pub origin: CreditOrigin,
    pub credit: String,
}

/// An attribution block as `page.attribution.get` reports it: its record,
/// its layout by the label shaper, the credits its scope gives now, the
/// sources they come from and the diagnostics.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct AttributionRecord {
    #[serde(flatten)]
    pub record: ArtRecord,
    /// The composed text's layout by the label shaper; `None` while the
    /// block has nothing to say (no credits, prefix or suffix).
    pub layout: Option<TextLayout>,
    /// What regenerating now would store.
    pub current: Vec<String>,
    /// Whether the stored credits differ from `current`: the page's sources
    /// changed since the block was regenerated.
    pub stale: bool,
    /// Every credit the scope counts, in drawing order, repeats included.
    pub sources: Vec<AttributionSource>,
    pub diagnostics: Vec<AttributionDiagnostic>,
}

/// What `page.attribution.apply` did: the credits before and after, and
/// the diagnostics of the sources it read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AttributionRegeneration {
    pub before: Vec<String>,
    pub after: Vec<String>,
    /// `false`, and no undo step, when the credits were already current.
    pub changed: bool,
    pub diagnostics: Vec<AttributionDiagnostic>,
}

/// The credits a scope gives, with their sources and diagnostics.
#[derive(Debug, Default)]
pub(crate) struct Collected {
    pub(crate) credits: Vec<String>,
    pub(crate) sources: Vec<AttributionSource>,
    pub(crate) diagnostics: Vec<AttributionDiagnostic>,
}

impl Collected {
    fn credit(
        &mut self,
        layer: &Layer,
        dataset_id: Option<&str>,
        origin: CreditOrigin,
        text: &str,
    ) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        // A source's text (a TileJSON's or a connection's attribution, a
        // provenance) is not checked where it is read; one the block could
        // not store would refuse the whole block, so it is skipped and
        // named instead.
        if let Some(c) = carto_core::art::attribution::disallowed_char(text) {
            self.about_layer(
                layer,
                dataset_id,
                AttributionCode::UnusableCredit,
                format!(
                    "layer “{}”: its credit holds the control character U+{:04X}, which a \
                     block cannot draw; the credit is not listed",
                    layer.name,
                    u32::from(c)
                ),
            );
            return;
        }
        self.sources.push(AttributionSource {
            layer_id: layer.id.to_string(),
            layer_name: layer.name.clone(),
            dataset_id: dataset_id.map(str::to_owned),
            origin,
            credit: text.to_owned(),
        });
        if !self.credits.iter().any(|c| c == text) {
            self.credits.push(text.to_owned());
        }
    }

    fn diagnose(&mut self, diagnostic: AttributionDiagnostic) {
        if !self.diagnostics.contains(&diagnostic) {
            self.diagnostics.push(diagnostic);
        }
    }

    fn about_layer(
        &mut self,
        layer: &Layer,
        dataset_id: Option<&str>,
        code: AttributionCode,
        message: String,
    ) {
        self.diagnose(AttributionDiagnostic {
            code,
            layer_id: Some(layer.id.to_string()),
            layer_name: Some(layer.name.clone()),
            dataset_id: dataset_id.map(str::to_owned),
            message,
        });
    }
}

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

/// Why a frame scope counts no frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScopeGap {
    /// Its frame is not on the page.
    Missing,
    /// Its frame is hidden, or in a hidden group.
    Hidden,
}

/// The project and map scale of each frame `scope` counts on `page`, in
/// page order, and why a frame scope counts none. Each is what
/// the frame's scene is built from (`carto_render::page::frame`): the
/// project in the frame's own CRS (#850) with the frame's layer overrides
/// applied (#859), so a layer hidden in the frame is not credited and one
/// shown only there is, at its resolved scale (a fixed scale's or a fit
/// extent's), so a layer's scale range is judged as the frame draws it. A
/// page scope counts the visible frames, those in visible groups included
/// (#855); a frame scope its frame while it is shown, as the page draws it.
pub(crate) fn framed_projects<'a>(
    project: &'a Project,
    page: &Page,
    scope: AttributionScope,
) -> (Vec<(Cow<'a, Project>, f64)>, Option<ScopeGap>) {
    let framed = |node: &ArtNode| match &node.kind {
        ArtKind::Frame { w, h, view, .. } => {
            let (framed, _) = frame_project(project, view);
            let degrees = carto_data::geographic_degrees_per_unit(&framed.crs.to_auth_string());
            let viewport = frame_viewport(view, *w, *h, degrees);
            let scale = carto_render::map_scale_denominator(&framed, &viewport);
            Some((framed, scale))
        }
        _ => None,
    };
    match scope {
        AttributionScope::Page => (
            visible_nodes(&page.items)
                .into_iter()
                .filter_map(framed)
                .collect(),
            None,
        ),
        AttributionScope::Frame { id } => {
            let is_frame = |n: &&ArtNode| n.id == id && matches!(n.kind, ArtKind::Frame { .. });
            if let Some(f) = visible_nodes(&page.items)
                .into_iter()
                .find(is_frame)
                .and_then(framed)
            {
                (vec![f], None)
            } else if all_nodes(&page.items).iter().any(is_frame) {
                (Vec::new(), Some(ScopeGap::Hidden))
            } else {
                (Vec::new(), Some(ScopeGap::Missing))
            }
        }
    }
}

/// Refuse an `art.node.set` patch (`Session::set_art`) that gives an
/// attribution block's own fields: its scope, separator, prefix and suffix
/// are `page.attribution.set`'s, which checks the scope and regenerates the
/// credits, and its credits are only ever regenerated
/// (`page.attribution.apply`), never typed in.
pub(super) fn refuse_block_fields(patch: &ArtPatch) -> Result<(), SessionError> {
    let given = [
        (patch.scope.is_some(), "scope"),
        (patch.separator.is_some(), "separator"),
        (patch.prefix.is_some(), "prefix"),
        (patch.suffix.is_some(), "suffix"),
        (patch.credits.is_some(), "credits"),
    ]
    .into_iter()
    .find_map(|(given, field)| given.then_some(field));
    match given {
        None => Ok(()),
        Some("credits") => Err(problem(
            "/credits",
            "range",
            "an attribution block's credits are regenerated from its sources by \
             page.attribution.apply, never set",
        )),
        Some(field) => Err(problem(
            &format!("/{field}"),
            "range",
            format!("an attribution block's {field} is changed by page.attribution.set"),
        )),
    }
}

impl Session {
    /// The credits `scope` gives on `page`: every frame's drawn layers'
    /// credits, deduplicated in drawing order, with their sources and
    /// diagnostics.
    pub(crate) fn collect_credits(&self, page: &Page, scope: AttributionScope) -> Collected {
        let mut out = Collected::default();
        let (frames, gap) = framed_projects(&self.project, page, scope);
        if let (Some(gap), AttributionScope::Frame { id }) = (gap, scope) {
            let (code, message) = match gap {
                ScopeGap::Missing => (
                    AttributionCode::FrameMissing,
                    format!(
                        "the block credits map frame {id}, which is not on page “{}”; it \
                         lists no credits until its scope names a frame on the page",
                        page.name
                    ),
                ),
                ScopeGap::Hidden => (
                    AttributionCode::FrameHidden,
                    format!(
                        "the block credits map frame {id}, which is hidden on page “{}” and \
                         draws nothing; it lists no credits until the frame is shown",
                        page.name
                    ),
                ),
            };
            out.diagnose(AttributionDiagnostic {
                code,
                layer_id: None,
                layer_name: None,
                dataset_id: None,
                message,
            });
        }
        for (project, scale) in &frames {
            self.collect_layers(&project.layers, *scale, &mut out);
        }
        for node in carto_core::art::group::visible_nodes(&page.items) {
            let Some(source) = &node.provenance else {
                continue;
            };
            if matches!(scope, AttributionScope::Frame { id } if id != source.frame) {
                continue;
            }
            for credit in &source.credits {
                if !out.credits.contains(credit) {
                    out.credits.push(credit.clone());
                }
                out.sources.push(AttributionSource {
                    layer_id: source.layer.to_string(),
                    layer_name: node.name.clone(),
                    dataset_id: None,
                    origin: CreditOrigin::Frozen,
                    credit: credit.clone(),
                });
            }
        }
        out
    }

    /// The credits of `layers` a frame at 1 : `scale` draws, depth first in
    /// drawing order; a hidden layer or group, or one out of its scale
    /// range, is skipped with everything in it.
    fn collect_layers(&self, layers: &[Layer], scale: f64, out: &mut Collected) {
        for layer in layers {
            if !layer.visible || !layer.shows_at_scale(scale) {
                continue;
            }
            self.collect_layer(layer, out);
            if let Some(children) = layer.children() {
                self.collect_layers(children, scale, out);
            }
        }
    }

    /// One drawn layer's credits and diagnostics.
    pub(crate) fn collect_layer(&self, layer: &Layer, out: &mut Collected) {
        // Extracts retain the source's credit without acquiring its live
        // refresh controls. This also works after removing the original.
        let credit = match layer
            .derived_result
            .as_ref()
            .and_then(|d| d.catalog_snapshot.as_ref())
        {
            Some(saved) => SourceSnapshot::from_stored(saved).map(Some),
            None => parse_snapshot(layer),
        };
        if let Some(carto_core::derived::DerivedRecipe::ProcessV1 {
            other_catalog_snapshot: Some(saved),
            ..
        }) = layer.derived_result.as_ref().map(|d| &d.recipe)
        {
            match SourceSnapshot::from_stored(saved) {
                Ok(snapshot) => self.collect_snapshot(layer, &snapshot, out),
                Err(error) => out.about_layer(
                    layer,
                    None,
                    AttributionCode::UnreadableSource,
                    format!("Secondary source credit is unreadable ({error})"),
                ),
            }
        }
        match credit {
            Ok(None) => {}
            Ok(Some(snapshot)) => self.collect_snapshot(layer, &snapshot, out),
            Err(e) => out.about_layer(
                layer,
                None,
                AttributionCode::UnreadableSource,
                format!(
                    "layer “{}”: its source record is not readable by this build ({e}); its \
                     credit is not listed",
                    layer.name
                ),
            ),
        }
        match &layer.kind {
            LayerKind::Terrain { document } => {
                for source in &document.sources {
                    out.credit(
                        layer,
                        None,
                        CreditOrigin::Terrain,
                        &source.provenance.attribution,
                    );
                }
            }
            LayerKind::Vector { source, .. } => match source {
                VectorSource::Table {
                    derived: Some(derived),
                    ..
                } => {
                    for source in &derived.input.sources {
                        out.credit(
                            layer,
                            None,
                            CreditOrigin::DerivedTerrain,
                            &source.provenance.attribution,
                        );
                    }
                }
                VectorSource::Tiles {
                    attribution: Some(text),
                    ..
                } => out.credit(layer, None, CreditOrigin::TileSource, text),
                _ => {}
            },
            LayerKind::Raster { source, .. } => {
                if let Some(text) = source.attribution() {
                    out.credit(layer, None, CreditOrigin::TileSource, text);
                }
            }
            LayerKind::Group { .. } => {}
        }
    }

    /// A catalog source record's credit, and what its licence leaves open.
    fn collect_snapshot(&self, layer: &Layer, snapshot: &SourceSnapshot, out: &mut Collected) {
        let dataset = Some(snapshot.dataset_id.as_str());
        let named =
            |what: &str| format!("layer “{}” ({}): {what}", layer.name, snapshot.dataset_id);
        match snapshot.attribution_text() {
            Some(text) => out.credit(layer, dataset, CreditOrigin::Catalog, &text),
            None => {
                let required = self
                    .catalog()
                    .describe(&snapshot.dataset_id)
                    .map(|d| d.attribution_required);
                if required != Some(false) {
                    let why = match required {
                        Some(_) => {
                            "its licence requires a credit and the source record has no credit text"
                        }
                        None => {
                            "the source record has no credit text, and this build does not \
                             describe the dataset to say whether one is required"
                        }
                    };
                    out.about_layer(layer, dataset, AttributionCode::MissingCredit, named(why));
                }
            }
        }
        let licence = &snapshot.licence;
        match licence.status {
            LicenceStatus::Known => {}
            LicenceStatus::Check => out.about_layer(
                layer,
                dataset,
                AttributionCode::LicenceCheck,
                named("its licence has not been reviewed; check the terms before publishing"),
            ),
            LicenceStatus::Varies => out.about_layer(
                layer,
                dataset,
                AttributionCode::LicenceVaries,
                named("its licence differs per item or area; check each item's terms"),
            ),
        }
        // Service licences store the user's range/cache permission alongside
        // restrictions. That positive grant alone never restricts printing.
        let restrictions: Vec<_> = licence
            .restrictions
            .iter()
            .map(String::as_str)
            .filter(|term| *term != carto_catalog::STORAGE_PERMITTED_BY_USER)
            .collect();
        if !restrictions.is_empty() {
            let name = licence.name.as_deref().unwrap_or("its licence");
            out.about_layer(
                layer,
                dataset,
                AttributionCode::Restricted,
                named(&format!(
                    "{name} restricts use: {}",
                    restrictions.join("; ")
                )),
            );
        }
    }

    /// The block `art_id`, its page and its fields; a node of another kind
    /// is refused at `/art_id`.
    fn attribution_node(&self, art_id: &str) -> Result<(ArtRecord, &Page), SessionError> {
        let record = self.art_get(art_id)?;
        if !matches!(record.node.kind, ArtKind::Attribution { .. }) {
            return Err(problem(
                "/art_id",
                "type",
                format!(
                    "artwork “{}” is a {}, not an attribution block",
                    record.node.name,
                    record.node.kind.noun()
                ),
            ));
        }
        let page = &self.project.pages[record.page_index];
        Ok((record, page))
    }

    /// Refuse a frame scope that does not name a map frame on `page`.
    fn check_scope(page: &Page, scope: AttributionScope) -> Result<(), SessionError> {
        let AttributionScope::Frame { id } = scope else {
            return Ok(());
        };
        match all_nodes(&page.items).into_iter().find(|n| n.id == id) {
            Some(node) if matches!(node.kind, ArtKind::Frame { .. }) => Ok(()),
            Some(node) => Err(problem(
                "/scope",
                "type",
                format!(
                    "artwork “{}” is a {}, not a map frame",
                    node.name,
                    node.kind.noun()
                ),
            )),
            None => Err(problem(
                "/scope",
                "missing_target",
                format!("page “{}” has no map frame {id}", page.name),
            )),
        }
    }

    /// Put an attribution block on a page as one undo step, its credits
    /// generated from its scope, and return its record.
    pub fn add_attribution(
        &mut self,
        page_id: &str,
        spec: AttributionSpec,
    ) -> Result<ArtRecord, SessionError> {
        let command = self.prepare_add_attribution(page_id, spec)?;
        let id = command.node.id;
        self.execute_art_command(Box::new(command))?;
        self.art_record(id)
    }

    /// [`add_attribution`](Self::add_attribution)'s checks and command.
    fn prepare_add_attribution(
        &self,
        page_id: &str,
        spec: AttributionSpec,
    ) -> Result<AddArt, SessionError> {
        let page_id = self.existing_page(page_id)?;
        let page = self.project.page(page_id).expect("checked above");
        let scope = spec.scope.unwrap_or_default();
        Self::check_scope(page, scope)?;
        let name = match spec.name.as_deref().map(str::trim) {
            Some(name) => name.to_string(),
            None => {
                let blocks = self
                    .project
                    .pages
                    .iter()
                    .flat_map(|p| &p.items)
                    .filter(|n| matches!(n.kind, ArtKind::Attribution { .. }))
                    .count();
                format!("Attribution {}", blocks + 1)
            }
        };
        let credits = self.collect_credits(page, scope).credits;
        let mut node = ArtNode::new(
            name,
            ArtKind::Attribution {
                scope,
                text_style: AttributionTextStyle {
                    font: spec.font,
                    align: spec.align.unwrap_or_default(),
                    tracking_pt: spec.tracking_pt.unwrap_or(0.0),
                },
                anchor: [0.0, 0.0],
                separator: spec
                    .separator
                    .unwrap_or_else(|| carto_core::art::attribution::DEFAULT_SEPARATOR.into()),
                prefix: spec.prefix.unwrap_or_default(),
                suffix: spec.suffix.unwrap_or_default(),
                credits,
            },
        );
        let [x, y] = spec.at_pt;
        let mut transform = IDENTITY;
        (transform[4], transform[5]) = (x, y);
        node.transform = transform;
        node.appearance = Appearance::fill(
            self.resolve_paint(spec.fill.as_ref(), ArtField::Fill)?
                .unwrap_or_else(|| Paint::solid(DEFAULT_TEXT_FILL)),
        );
        node.validate().map_err(|e| refused("/attribution", e))?;
        check_shaped_reach(&node, &page.items, "/at_pt")?;
        Ok(AddArt {
            page: page_id,
            node,
            index: spec.index,
        })
    }

    /// One attribution block: its record and layout, the credits its scope
    /// gives now, whether the stored ones are stale, their sources and the
    /// diagnostics. A node of another kind is refused at `/art_id`.
    pub fn attribution_get(&self, art_id: &str) -> Result<AttributionRecord, SessionError> {
        let (record, page) = self.attribution_node(art_id)?;
        let ArtKind::Attribution { scope, credits, .. } = &record.node.kind else {
            unreachable!("checked by attribution_node")
        };
        let collected = self.collect_credits(page, *scope);
        // At its page placement, its groups' transforms composed (#855), as
        // its record's bounds are.
        let layout = carto_render::art_text::layout(
            &self.at_page(record.node.id, &record.node),
            &page.items,
        );
        Ok(AttributionRecord {
            stale: *credits != collected.credits,
            current: collected.credits,
            sources: collected.sources,
            diagnostics: collected.diagnostics,
            layout,
            record,
        })
    }

    /// Change a block's scope, font, alignment, tracking, separator, prefix
    /// or suffix as one undo step; a new scope regenerates the credits in
    /// the same step. `false`, and no step, when nothing changes. Refused
    /// for a locked node and a node of another kind; invalid values change
    /// nothing.
    pub fn set_attribution(
        &mut self,
        art_id: &str,
        patch: AttributionPatch,
    ) -> Result<bool, SessionError> {
        let (record, page) = self.attribution_node(art_id)?;
        let id = record.node.id;
        self.check_art_unlocked(id)?;
        let ArtKind::Attribution { scope, .. } = &record.node.kind else {
            unreachable!("checked by attribution_node")
        };
        let credits = match patch.scope {
            Some(new) if new != *scope => {
                Self::check_scope(page, new)?;
                Some(self.collect_credits(page, new).credits)
            }
            _ => None,
        };
        let patch = ArtPatch {
            scope: patch.scope,
            font: patch.font.filter(|f| !f.is_empty()),
            align: patch.align,
            tracking_pt: patch.tracking_pt,
            separator: patch.separator,
            prefix: patch.prefix,
            suffix: patch.suffix,
            credits,
            ..ArtPatch::default()
        };
        let node = &record.node;
        let next = patch
            .apply_to(node, &self.project.swatches)
            .map_err(|e| refused("", e))?;
        if next == *node {
            return Ok(false);
        }
        check_shaped_reach(&self.at_page(id, &next), &page.items, "/font/size_pt")?;
        self.execute_art_command(Box::new(SetArt::new(id, patch)))?;
        Ok(true)
    }

    /// Replace a block's credits with what its scope gives now, as one
    /// undo step, keeping its font, anchor, transform, prefix and suffix.
    /// Unchanged, and no step, when they are current. Refused for a locked
    /// node and a node of another kind.
    pub fn regenerate_attribution(
        &mut self,
        art_id: &str,
    ) -> Result<AttributionRegeneration, SessionError> {
        let (record, page) = self.attribution_node(art_id)?;
        let id = record.node.id;
        self.check_art_unlocked(id)?;
        let ArtKind::Attribution { scope, credits, .. } = &record.node.kind else {
            unreachable!("checked by attribution_node")
        };
        let collected = self.collect_credits(page, *scope);
        let before = credits.clone();
        let after = collected.credits;
        let changed = before != after;
        if changed {
            let patch = ArtPatch {
                credits: Some(after.clone()),
                ..ArtPatch::default()
            };
            let next = patch
                .apply_to(&record.node, &self.project.swatches)
                .map_err(|e| refused("", e))?;
            check_shaped_reach(&self.at_page(id, &next), &page.items, "/art_id")?;
            self.execute_art_command(Box::new(SetArt::new(id, patch)))?;
        }
        Ok(AttributionRegeneration {
            before,
            after,
            changed,
            diagnostics: collected.diagnostics,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests;
