//! A node's appearance stack (#866): read its fill and stroke slots, add
//! one, edit one, remove one and put them in a new order. Each edit is one
//! undo step through `carto_core::command::SetArtAppearance`, labelled
//! `Edit appearance of “<name>”`; the CLI (`carto art appearance`), the FFI
//! (`Engine.art_appearance_*`) and the `art.appearance.*` rows call these.
//!
//! Slots are bottom first. A refused value of the slot being added or
//! edited is reported at the argument that holds it (`/width_pt`,
//! `/opacity`, `/dash`, `/paint`, …); one of another slot at
//! `/slots/<i>/<field>`. Closed paths accept inside and outside alignment.
//! Text takes one plain fill (#845).

use carto_core::Appearance;
use carto_core::art::{
    AppearanceSlot, ArtError, ArtField, ArtId, Paint, SlotId, SlotKind, StrokeAlign,
};
use carto_core::color::PaintRef;
use carto_core::command::{DEFAULT_STROKE_WIDTH_PT, SetArtAppearance};
use carto_core::display_list::{BlendMode, LineCap, LineJoin};
use serde::{Deserialize, Deserializer, Serialize};

use super::{invalid, refused};
use crate::{Session, SessionError, ValidationProblem};

/// What a new slot paints: the area or a line along the outline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SlotKindName {
    Fill,
    Stroke,
}

/// Where the stroke sits relative to a closed outline. Open paths use center.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StrokeAlignRequest {
    Center,
    Inside,
    Outside,
}

/// A new appearance slot: its kind and paint, a stroke's width, caps,
/// joins, dash and alignment, and optionally its opacity, blend mode,
/// whether it is enabled and its position in the stack.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SlotSpec {
    pub kind: SlotKindName,
    /// A colour (a hex, or a CMYK or spot object) or a document swatch
    /// (#854).
    pub paint: PaintRef,
    /// A stroke's width in points; 1 when absent. A fill has none.
    #[serde(default)]
    pub width_pt: Option<f64>,
    /// A stroke's caps; butt when absent.
    #[serde(default)]
    pub cap: Option<LineCap>,
    /// A stroke's joins; miter when absent.
    #[serde(default)]
    pub join: Option<LineJoin>,
    /// A stroke's dash and gap lengths in points, an even number of them;
    /// solid when absent.
    #[serde(default)]
    pub dash: Option<Vec<f64>>,
    /// A stroke's alignment; center when absent.
    #[serde(default)]
    pub align: Option<StrokeAlignRequest>,
    #[serde(default)]
    pub width_profile: Option<Vec<[f64; 2]>>,
    #[serde(default)]
    pub markers: Option<carto_core::art::stroke_detail::StrokeMarkers>,
    /// 0 to 1; 1 when absent.
    #[serde(default)]
    pub opacity: Option<f64>,
    /// Normal when absent.
    #[serde(default)]
    pub blend: Option<BlendMode>,
    /// True when absent.
    #[serde(default)]
    pub enabled: Option<bool>,
    /// Overprint the inks under the slot in print (#868): a CMYK or spot
    /// paint's `op`/`OP` in PDF. False when absent.
    #[serde(default)]
    pub overprint: Option<bool>,
    /// Zero-based position in the stack, bottom first, clamped to the top;
    /// on top when absent.
    #[serde(default)]
    pub index: Option<usize>,
}

impl SlotSpec {
    /// A slot of `kind` painted with `paint`, every option absent.
    pub fn new(kind: SlotKindName, paint: PaintRef) -> SlotSpec {
        SlotSpec {
            kind,
            paint,
            width_pt: None,
            cap: None,
            join: None,
            dash: None,
            align: None,
            width_profile: None,
            markers: None,
            opacity: None,
            blend: None,
            enabled: None,
            overprint: None,
            index: None,
        }
    }
}

/// `Some(None)` for an explicit JSON `null`, `None` for an absent field.
fn double_option<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// A change to one slot; absent fields are left as they are. The stroke
/// fields (`width_pt`, `cap`, `join`, `dash`, `align`) are refused for a
/// fill slot.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct SlotPatch {
    /// Replace this slot’s paint with an editable artwork gradient or package pattern.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surface: Option<carto_core::art::surface_paint::SurfacePaint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paint: Option<PaintRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width_pt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cap: Option<LineCap>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub join: Option<LineJoin>,
    /// Dash and gap lengths, or `null` for a solid line.
    #[serde(
        deserialize_with = "double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub dash: Option<Option<Vec<f64>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub align: Option<StrokeAlignRequest>,
    #[serde(default)]
    pub width_profile: Option<Vec<[f64; 2]>>,
    #[serde(default)]
    pub markers: Option<carto_core::art::stroke_detail::StrokeMarkers>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blend: Option<BlendMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Overprint the inks under the slot in print (#868).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overprint: Option<bool>,
}

/// A stack edit bound to a specific artwork and the revision it was inspected at.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum AppearanceEdit {
    MoveHandle {
        slot_id: String,
        handle: GradientHandle,
        page_pt: [f64; 2],
    },
    Add {
        spec: SlotSpec,
    },
    Set {
        slot_id: String,
        patch: SlotPatch,
    },
    Duplicate {
        slot_id: String,
    },
    Remove {
        slot_id: String,
    },
    Reorder {
        slot_ids: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum GradientHandle {
    Start,
    End,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct GradientHandles {
    pub slot_id: SlotId,
    pub start_pt: [f64; 2],
    pub end_pt: [f64; 2],
}

/// A node's appearance as `art.appearance.get` reports it: whose it is and
/// its slots, bottom first (always this shape, whatever form the project
/// file holds it in).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct AppearanceRecord {
    pub art_id: ArtId,
    pub name: String,
    pub slots: Vec<AppearanceSlot>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gradient_handles: Vec<GradientHandles>,
}

fn problem(path: &str, code: &str, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: code.into(),
        message: message.into(),
    }])
}

fn missing_slot(slot_id: &str) -> SessionError {
    problem(
        "/slot_id",
        "missing_target",
        format!("the appearance has no slot with the id {slot_id}"),
    )
}

impl From<StrokeAlignRequest> for StrokeAlign {
    fn from(value: StrokeAlignRequest) -> Self {
        match value {
            StrokeAlignRequest::Center => Self::Center,
            StrokeAlignRequest::Inside => Self::Inside,
            StrokeAlignRequest::Outside => Self::Outside,
        }
    }
}

/// Refuse the stroke fields given for a fill slot, at the first one.
fn no_stroke_fields<const N: usize>(given: [(bool, &str); N]) -> Result<(), SessionError> {
    match given.into_iter().find(|(given, _)| *given) {
        Some((_, field)) => Err(invalid(
            &format!("/{field}"),
            format!("a fill slot has no {field}; it is for a stroke slot"),
        )),
        None => Ok(()),
    }
}

/// A refused appearance value: at `/<field>` when it is in the slot at
/// `edited` (the one being added or edited) or in no slot, at
/// `/slots/<i>/<field>` in another slot. Text refusing a stroke is the
/// slot's `kind`.
fn slot_refusal(e: ArtError, edited: Option<usize>) -> SessionError {
    let field = match e.field {
        ArtField::Stroke => ArtField::SlotKind,
        field => field,
    };
    let slot = e.slot.filter(|i| Some(*i) != edited);
    refused("", ArtError { field, slot, ..e })
}

impl Session {
    /// Apply one edit against the artwork and revision the caller inspected.
    pub fn art_appearance_edit(
        &mut self,
        art_id: &str,
        revision: u64,
        edit: AppearanceEdit,
    ) -> Result<bool, SessionError> {
        self.terrain_writable()?;
        self.check_revision(Some(revision))?;
        match edit {
            AppearanceEdit::MoveHandle {
                slot_id,
                handle,
                page_pt,
            } => {
                let id = self.existing_art(art_id)?;
                self.check_art_unlocked(id)?;
                let node = self.project.art(id).expect("checked artwork");
                let index = slot_index(&node.appearance, &slot_id)?;
                let mut gradient = node.appearance.slots()[index]
                    .paint
                    .gradient()
                    .cloned()
                    .ok_or_else(|| invalid("/slot_id", "this slot has no gradient handles"))?;
                let inverse = carto_core::art::transform::invert(
                    &self.gradient_to_page(node, gradient.units),
                )
                .ok_or_else(|| invalid("/page_pt", "this gradient has no invertible area"))?;
                let point = carto_core::art::apply_transform(&inverse, page_pt);
                match handle {
                    GradientHandle::Start => gradient.start = point,
                    GradientHandle::End => gradient.end = point,
                }
                self.art_appearance_set(
                    art_id,
                    &slot_id,
                    SlotPatch {
                        surface: Some(carto_core::art::surface_paint::SurfacePaint::Gradient(
                            gradient,
                        )),
                        ..Default::default()
                    },
                )
            }
            AppearanceEdit::Add { spec } => self.art_appearance_add(art_id, spec).map(|_| true),
            AppearanceEdit::Set { slot_id, patch } => {
                self.art_appearance_set(art_id, &slot_id, patch)
            }
            AppearanceEdit::Remove { slot_id } => self.art_appearance_remove(art_id, &slot_id),
            AppearanceEdit::Reorder { slot_ids } => self.art_appearance_reorder(
                art_id,
                &slot_ids.iter().map(String::as_str).collect::<Vec<_>>(),
            ),
            AppearanceEdit::Duplicate { slot_id } => {
                let id = self.existing_art(art_id)?;
                self.check_art_unlocked(id)?;
                let before = self.appearance_of(id);
                let index = slot_index(&before, &slot_id)? + 1;
                let mut slots = before.slots().to_vec();
                let mut copy = slots[index - 1].clone();
                copy.id = SlotId::new();
                slots.insert(index, copy);
                let after = before.clone().with_slots(slots);
                self.commit_appearance(id, before, after, Some(index))
            }
        }
    }

    fn gradient_to_page(
        &self,
        node: &carto_core::art::ArtNode,
        units: carto_core::art::surface_paint::GradientSpace,
    ) -> [f64; 6] {
        use carto_core::art::{IDENTITY, transform::compose};
        if units == carto_core::art::surface_paint::GradientSpace::Page {
            return IDENTITY;
        }
        let parent = self.project.parent_transform(node.id).unwrap_or(IDENTITY);
        compose(
            &compose(&parent, &node.transform),
            &node.object_paint_to_local(),
        )
    }

    pub fn art_appearance_get(&self, art_id: &str) -> Result<AppearanceRecord, SessionError> {
        let id = self.existing_art(art_id)?;
        let node = self.project.art(id).expect("checked above");
        Ok(AppearanceRecord {
            art_id: id,
            name: node.name.clone(),
            slots: node.appearance.slots().to_vec(),
            gradient_handles: node
                .appearance
                .slots()
                .iter()
                .filter_map(|slot| {
                    let gradient = slot.paint.gradient()?;
                    let basis = self.gradient_to_page(node, gradient.units);
                    Some(GradientHandles {
                        slot_id: slot.id,
                        start_pt: carto_core::art::apply_transform(&basis, gradient.start),
                        end_pt: carto_core::art::apply_transform(&basis, gradient.end),
                    })
                })
                .collect(),
        })
    }

    /// Add a slot to artwork `art_id`'s appearance as one undo step, and
    /// return it with its new id. Refused for a locked node.
    pub fn art_appearance_add(
        &mut self,
        art_id: &str,
        spec: SlotSpec,
    ) -> Result<AppearanceSlot, SessionError> {
        let id = self.existing_art(art_id)?;
        self.check_art_unlocked(id)?;
        let kind = match spec.kind {
            SlotKindName::Fill => {
                no_stroke_fields([
                    (spec.width_pt.is_some(), "width_pt"),
                    (spec.cap.is_some(), "cap"),
                    (spec.join.is_some(), "join"),
                    (spec.dash.is_some(), "dash"),
                    (spec.align.is_some(), "align"),
                    (spec.width_profile.is_some(), "width_profile"),
                    (spec.markers.is_some(), "markers"),
                ])?;
                SlotKind::Fill
            }
            SlotKindName::Stroke => SlotKind::Stroke {
                width_pt: spec.width_pt.unwrap_or(DEFAULT_STROKE_WIDTH_PT),
                cap: spec.cap.unwrap_or(LineCap::Butt),
                join: spec.join.unwrap_or(LineJoin::Miter),
                dash: spec.dash,
                align: spec.align.map(StrokeAlign::from).unwrap_or_default(),
                width_profile: spec.width_profile.unwrap_or_default(),
                markers: spec.markers.unwrap_or_default(),
            },
        };
        let slot = AppearanceSlot {
            id: SlotId::new(),
            kind,
            paint: self.slot_paint(&spec.paint)?,
            opacity: spec.opacity.unwrap_or(1.0),
            blend: spec.blend.unwrap_or_default(),
            enabled: spec.enabled.unwrap_or(true),
            overprint: spec.overprint.unwrap_or(false),
        };
        slot.validate().map_err(|e| refused("", e))?;
        let before = self.appearance_of(id);
        let mut slots = before.slots().to_vec();
        let index = spec.index.map_or(slots.len(), |i| i.min(slots.len()));
        slots.insert(index, slot.clone());
        let after = before.clone().with_slots(slots);
        self.commit_appearance(id, before, after, Some(index))?;
        Ok(slot)
    }

    /// Edit slot `slot_id` of artwork `art_id`'s appearance as one undo
    /// step; `false`, and no step, when the patch changes nothing. Refused
    /// for a locked node.
    pub fn art_appearance_set(
        &mut self,
        art_id: &str,
        slot_id: &str,
        patch: SlotPatch,
    ) -> Result<bool, SessionError> {
        let id = self.existing_art(art_id)?;
        self.check_art_unlocked(id)?;
        let before = self.appearance_of(id);
        let index = slot_index(&before, slot_id)?;
        let mut slot = before.slots()[index].clone();
        match &mut slot.kind {
            SlotKind::Fill => no_stroke_fields([
                (patch.width_pt.is_some(), "width_pt"),
                (patch.cap.is_some(), "cap"),
                (patch.join.is_some(), "join"),
                (patch.dash.is_some(), "dash"),
                (patch.align.is_some(), "align"),
                (patch.width_profile.is_some(), "width_profile"),
                (patch.markers.is_some(), "markers"),
            ])?,
            SlotKind::Stroke {
                width_pt,
                cap,
                join,
                dash,
                align,
                width_profile,
                markers,
            } => {
                if let Some(v) = patch.width_profile {
                    *width_profile = v;
                }
                if let Some(v) = patch.markers {
                    *markers = v;
                }
                if let Some(v) = patch.width_pt {
                    *width_pt = v;
                }
                if let Some(v) = patch.cap {
                    *cap = v;
                }
                if let Some(v) = patch.join {
                    *join = v;
                }
                if let Some(v) = &patch.dash {
                    dash.clone_from(v);
                }
                if let Some(v) = patch.align {
                    *align = v.into();
                }
            }
        }
        if let Some(surface) = &patch.surface {
            if patch.paint.is_some() {
                return Err(invalid(
                    "/surface",
                    "choose one solid, gradient or pattern paint",
                ));
            }
            surface.validate().map_err(|e| refused("", e))?;
            if let carto_core::art::surface_paint::SurfacePaint::Pattern(p) = surface {
                let asset = self.assets.get(&p.asset).ok_or_else(|| {
                    invalid(
                        "/surface/asset",
                        "the selected asset is missing from the package",
                    )
                })?;
                carto_render::validate_pattern_tile(&p.asset, asset, p.scale)
                    .map_err(|error| invalid("/surface/asset", error))?;
            }
            slot.paint = Paint::from_surface(surface.clone());
        } else if let Some(paint) = &patch.paint {
            slot.paint = self.slot_paint(paint)?;
        }
        if let Some(v) = patch.opacity {
            slot.opacity = v;
        }
        if let Some(v) = patch.blend {
            slot.blend = v;
        }
        if let Some(v) = patch.enabled {
            slot.enabled = v;
        }
        if let Some(v) = patch.overprint {
            slot.overprint = v;
        }
        slot.validate().map_err(|e| refused("", e))?;
        let mut slots = before.slots().to_vec();
        slots[index] = slot;
        let after = before.clone().with_slots(slots);
        self.commit_appearance(id, before, after, Some(index))
    }

    /// Remove slot `slot_id` from artwork `art_id`'s appearance as one undo
    /// step. Refused for a locked node.
    pub fn art_appearance_remove(
        &mut self,
        art_id: &str,
        slot_id: &str,
    ) -> Result<bool, SessionError> {
        let id = self.existing_art(art_id)?;
        self.check_art_unlocked(id)?;
        let before = self.appearance_of(id);
        let index = slot_index(&before, slot_id)?;
        let mut slots = before.slots().to_vec();
        slots.remove(index);
        let after = before.clone().with_slots(slots);
        self.commit_appearance(id, before, after, None)
    }

    /// Put artwork `art_id`'s slots in the order `slot_ids` gives, bottom
    /// first, as one undo step: every slot id exactly once, or it is
    /// refused at `/slot_ids`. `false`, and no step, when the order is
    /// unchanged. Refused for a locked node.
    pub fn art_appearance_reorder(
        &mut self,
        art_id: &str,
        slot_ids: &[&str],
    ) -> Result<bool, SessionError> {
        let id = self.existing_art(art_id)?;
        self.check_art_unlocked(id)?;
        let before = self.appearance_of(id);
        let not_a_permutation = || {
            invalid(
                "/slot_ids",
                format!(
                    "give each of the appearance's {} slot ids exactly once, in the new order",
                    before.slots().len()
                ),
            )
        };
        if slot_ids.len() != before.slots().len() {
            return Err(not_a_permutation());
        }
        let mut slots = Vec::with_capacity(slot_ids.len());
        for text in slot_ids {
            let slot = text
                .trim()
                .parse::<SlotId>()
                .ok()
                .and_then(|slot| before.slot(slot))
                .ok_or_else(not_a_permutation)?;
            if slots.iter().any(|s: &AppearanceSlot| s.id == slot.id) {
                return Err(not_a_permutation());
            }
            slots.push(slot.clone());
        }
        let after = before.clone().with_slots(slots);
        self.commit_appearance(id, before, after, None)
    }

    pub(super) fn appearance_of(&self, id: ArtId) -> Appearance {
        self.project
            .art(id)
            .map(|n| n.appearance.clone())
            .unwrap_or_default()
    }

    /// The paint `r` gives with the document's swatches, refused at
    /// `/paint`.
    fn slot_paint(&self, r: &PaintRef) -> Result<Paint, SessionError> {
        Paint::resolve(r, &self.project.swatches).map_err(|e| {
            refused(
                "",
                ArtError::new(ArtField::SlotPaint, format!("paint: {e}")),
            )
        })
    }

    /// Check `after` (the slot at `edited` reported at its own fields) and
    /// that the node's kind takes it, then replace `before` with it as one
    /// undo step; `false`, and no step, when it is `before`.
    pub(super) fn commit_appearance(
        &mut self,
        id: ArtId,
        before: Appearance,
        after: Appearance,
        edited: Option<usize>,
    ) -> Result<bool, SessionError> {
        self.terrain_writable()?;
        let node = self
            .project
            .art(id)
            .ok_or_else(|| SessionError::ArtNotFound(id.to_string()))?;
        after.validate().map_err(|e| slot_refusal(e, edited))?;
        node.kind
            .check_appearance(&after)
            .map_err(|e| slot_refusal(e, edited))?;
        if after == before {
            return Ok(false);
        }
        self.execute_art_command(Box::new(SetArtAppearance::new(id, before, after)))?;
        Ok(true)
    }
}

/// The index of slot `slot_id` in `appearance`, or `missing_target` at
/// `/slot_id`.
fn slot_index(appearance: &Appearance, slot_id: &str) -> Result<usize, SessionError> {
    let slot = slot_id
        .trim()
        .parse::<SlotId>()
        .map_err(|_| missing_slot(slot_id))?;
    appearance
        .slots()
        .iter()
        .position(|s| s.id == slot)
        .ok_or_else(|| missing_slot(slot_id))
}

#[cfg(test)]
mod tests {
    use carto_core::art::{PT_PER_MM, PageSize};
    use carto_core::color::ColorValue;
    use carto_core::display_list::Item;

    use super::*;
    use crate::{
        Color, JobRequest, PageExportFormat, PageExportOptions, PageSpec, RectSpec, TextSpec,
    };

    fn session() -> (Session, String) {
        let mut s = Session::new("Appearance");
        let page = s
            .add_page(PageSpec {
                name: None,
                size_pt: PageSize::A4.size_pt(false),
                margins_pt: None,
                bleed_pt: None,
                index: None,
            })
            .unwrap();
        (s, page.id.to_string())
    }

    /// A 50 × 30 mm rectangle at (20 mm, 20 mm) filled `fill`.
    fn rect(s: &mut Session, page: &str, fill: Color) -> String {
        s.add_rect(
            page,
            RectSpec {
                name: Some("Box".into()),
                at_pt: [20.0 * PT_PER_MM, 20.0 * PT_PER_MM],
                size_pt: [50.0 * PT_PER_MM, 30.0 * PT_PER_MM],
                corner_pt: None,
                fill: Some(fill.into()),
                stroke: None,
                stroke_width_pt: None,
                index: None,
            },
        )
        .unwrap()
        .node
        .id
        .to_string()
    }

    fn slots(s: &Session, art: &str) -> Vec<AppearanceSlot> {
        s.art_appearance_get(art).unwrap().slots
    }

    #[test]
    fn surface_paint_edit_on_cubic_uses_its_tight_extrema_for_both_handles() {
        let (mut s, page) = session();
        let spec = serde_json::from_value(serde_json::json!({
            "svg_d":"M0 0 C0 100 100 100 100 0 Z",
            "at_pt":[20,10],"fill":"#ffffff"
        }))
        .unwrap();
        let art = s.add_path(&page, spec).unwrap().node.id.to_string();
        let slot = s.art_appearance_get(&art).unwrap().slots[0].id;
        let edit = serde_json::from_value(serde_json::json!({
            "action":"set","slot_id":slot,"patch":{"surface":{
                "type":"gradient","shape":"linear","units":"object","start":[0.5,0.],"end":[0.5,1.],
                "stops":[{"offset":0,"color":"#ffffff"},{"offset":1,"color":"#000000"}]
            }}
        }))
        .unwrap();
        assert!(s.art_appearance_edit(&art, s.revision(), edit).unwrap());
        let handles = &s.art_appearance_get(&art).unwrap().gradient_handles[0];
        assert_eq!(handles.start_pt, [70., 10.]);
        assert_eq!(handles.end_pt, [70., 85.]);
    }

    #[test]
    fn surface_paint_edit_round_trip_and_guards() {
        use serde_json::json;
        let (mut s, page) = session();
        let art = rect(&mut s, &page, Color::BLACK);
        let slot = slots(&s, &art)[0].id.to_string();
        let edit = |s: &mut Session, json: serde_json::Value| {
            s.art_appearance_edit(&art, s.revision(), serde_json::from_value(json).unwrap())
        };
        let stops = json!([{"offset":0, "color":"#112233"},{"offset":1, "color":"#f1f2f3"}]);
        let gradient = json!({"type":"gradient","shape":"linear","units":"object","start":[0.0,0.5],"end":[1.0,0.5],"stops":stops});
        let set = json!({"action":"set","slot_id":slot,"patch":{"surface":gradient}});
        let before = s.revision();
        let outcome = s.invoke(crate::invoke::InvokeRequest::new(
            "art.appearance.apply",
            json!({"art_id": art, "expected_revision": before, "edit": set}),
        ));
        let crate::invoke::Outcome::Success {
            revision, result, ..
        } = outcome
        else {
            panic!("public appearance edit failed: {outcome:?}");
        };
        assert_eq!(revision, before + 1);
        assert_eq!(result, json!(true));
        assert_eq!(s.project().schema_version, 13);
        assert!(!edit(&mut s, set.clone()).unwrap());
        assert!(
            s.art_appearance_edit(&art, before, serde_json::from_value(set.clone()).unwrap())
                .is_err()
        );
        let first = s.art_appearance_get(&art).unwrap();
        assert_eq!(first.gradient_handles.len(), 1);
        let start = first.gradient_handles[0].start_pt;
        let end = first.gradient_handles[0].end_pt;
        let middle = [(start[0] + end[0]) / 2., start[1]];
        let move_end =
            json!({"action":"move_handle","slot_id":slot,"handle":"end","page_pt":middle});
        assert!(edit(&mut s, move_end).unwrap());
        let moved = s.art_appearance_get(&art).unwrap();
        for (actual, expected) in moved.gradient_handles[0].end_pt.into_iter().zip(middle) {
            assert!(
                (actual - expected).abs() < 1e-10,
                "page-space endpoint differs by more than rounding"
            );
        }
        assert!((moved.slots[0].paint.gradient().unwrap().end[0] - 0.5).abs() < 1e-12);
        s.undo().unwrap();
        assert_eq!(s.art_appearance_get(&art).unwrap(), first);
        s.undo().unwrap();
        assert_eq!(s.project().schema_version, 6);
        s.redo().unwrap();
        assert_eq!(s.art_appearance_get(&art).unwrap(), first);
        // The original art-node setter can replace the final gradient.
        assert!(
            s.set_art(
                &art,
                crate::ArtPatch {
                    fill: Some(Some(Color::BLACK.into())),
                    ..Default::default()
                }
            )
            .unwrap()
        );
        assert_eq!(s.project().schema_version, 6);
        s.undo().unwrap();
        assert_eq!(s.project().schema_version, 13);
        assert_eq!(s.art_appearance_get(&art).unwrap(), first);
        assert!(edit(&mut s, json!({"action":"duplicate","slot_id":slot})).unwrap());
        let copy = slots(&s, &art);
        assert_eq!(copy.len(), 2);
        assert_ne!(copy[0].id, copy[1].id);
        assert_eq!(copy[0].paint, copy[1].paint);
        let rev = s.revision();
        let bad = json!({"action":"set", "slot_id":slot, "patch":{"surface":{"type":"pattern","asset":"missing.png", "origin_pt":[0,0],"rotation_deg":30,"scale":1}}});
        assert!(edit(&mut s, bad).is_err());
        assert_eq!(rev, s.revision());
        let project: serde_json::Value = serde_json::from_str(&s.project_json().unwrap()).unwrap();
        let validator =
            jsonschema::validator_for(&carto_core::schema::project().to_value()).unwrap();
        assert!(validator.is_valid(&project));
        let mut spoof = project.clone();
        spoof["schema_version"] = 8.into();
        assert!(!validator.is_valid(&spoof));
        assert!(carto_core::Project::from_json(&spoof.to_string()).is_err());
        assert!(carto_core::Project::from_json(&project.to_string()).is_ok());
        s.set_measurement_policy(s.revision(), Default::default())
            .unwrap();
        let mixed: serde_json::Value = serde_json::from_str(&s.project_json().unwrap()).unwrap();
        assert_eq!(mixed["schema_version"], 13);
        assert!(validator.is_valid(&mixed));
        assert!(carto_core::Project::from_json(&mixed.to_string()).is_ok());
        for slot in copy {
            edit(&mut s, json!({"action":"remove","slot_id":slot.id})).unwrap();
        }
        assert_eq!(s.project().schema_version, 9);
        s.undo().unwrap();
        assert_eq!(s.project().schema_version, 13);
    }

    fn stroke(width_pt: f64, color: Color) -> SlotSpec {
        SlotSpec {
            width_pt: Some(width_pt),
            ..SlotSpec::new(SlotKindName::Stroke, color.into())
        }
    }

    fn refused_at(error: SessionError) -> (String, String) {
        match error {
            SessionError::Validation(problems) => {
                (problems[0].path.clone(), problems[0].code.clone())
            }
            other => panic!("not a validation error: {other:?}"),
        }
    }

    /// Five slots: the rectangle's fill, a dashed half-opaque stroke, a
    /// multiplied fill, a disabled stroke and a CMYK stroke on top.
    fn five(s: &mut Session, art: &str) {
        s.art_appearance_add(
            art,
            SlotSpec {
                cap: Some(LineCap::Round),
                join: Some(LineJoin::Bevel),
                dash: Some(vec![6.0, 2.0]),
                opacity: Some(0.5),
                ..stroke(4.0, Color::WHITE)
            },
        )
        .unwrap();
        s.art_appearance_add(
            art,
            SlotSpec {
                blend: Some(BlendMode::Multiply),
                ..SlotSpec::new(SlotKindName::Fill, Color::rgb(0x44, 0xaa, 0x77).into())
            },
        )
        .unwrap();
        s.art_appearance_add(
            art,
            SlotSpec {
                enabled: Some(false),
                ..stroke(8.0, Color::BLACK)
            },
        )
        .unwrap();
        s.art_appearance_add(
            art,
            SlotSpec {
                width_pt: Some(2.0),
                ..SlotSpec::new(
                    SlotKindName::Stroke,
                    ColorValue::cmyk(100.0, 72.0, 0.0, 6.0).into(),
                )
            },
        )
        .unwrap();
    }

    #[test]
    fn five_slots_survive_saving_and_reopening_exactly() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("a.bcarto");
        let (mut s, page) = session();
        let art = rect(&mut s, &page, Color::rgb(0xcc, 0x33, 0x33));
        five(&mut s, &art);
        let before = s.art_appearance_get(&art).unwrap();
        assert_eq!(before.slots.len(), 5);
        assert_eq!(before.slots[0].id, SlotId::LEGACY_FILL);
        s.save_package(&package).unwrap();
        let reopened = Session::open_package(&package).unwrap();
        assert_eq!(reopened.art_appearance_get(&art).unwrap(), before);
        assert_eq!(
            crate::revision::content_json(&reopened.project_json().unwrap()),
            crate::revision::content_json(&s.project_json().unwrap())
        );
    }

    #[test]
    fn add_remove_and_reorder_are_each_one_step_that_undo_restores_exactly() {
        let (mut s, page) = session();
        let art = rect(&mut s, &page, Color::rgb(0xcc, 0x33, 0x33));
        let original = slots(&s, &art);
        let wide = s
            .art_appearance_add(&art, stroke(4.0, Color::WHITE))
            .unwrap();
        let narrow = s
            .art_appearance_add(&art, stroke(2.0, Color::rgb(0x33, 0x33, 0x33)))
            .unwrap();
        let three = slots(&s, &art);
        assert_eq!(three.len(), 3);
        assert_eq!(s.undo_label(), Some("Edit appearance of “Box”"));
        // Reorder: one step, undone exactly.
        let order = [
            narrow.id.to_string(),
            three[0].id.to_string(),
            wide.id.to_string(),
        ];
        let order: Vec<&str> = order.iter().map(String::as_str).collect();
        let revision = s.revision();
        assert!(s.art_appearance_reorder(&art, &order).unwrap());
        assert_eq!(s.revision(), revision + 1);
        assert_eq!(
            slots(&s, &art).iter().map(|s| s.id).collect::<Vec<_>>(),
            [narrow.id, three[0].id, wide.id]
        );
        s.undo().unwrap();
        assert_eq!(slots(&s, &art), three);
        // The same order again records nothing.
        let same: Vec<String> = three.iter().map(|s| s.id.to_string()).collect();
        let same: Vec<&str> = same.iter().map(String::as_str).collect();
        let unchanged = s.revision();
        assert!(!s.art_appearance_reorder(&art, &same).unwrap());
        assert_eq!(s.revision(), unchanged);
        // Remove, and undo.
        assert!(s.art_appearance_remove(&art, &wide.id.to_string()).unwrap());
        assert_eq!(slots(&s, &art).len(), 2);
        s.undo().unwrap();
        assert_eq!(slots(&s, &art), three);
        // Adds undo one at a time, back to the original.
        s.undo().unwrap();
        s.undo().unwrap();
        assert_eq!(slots(&s, &art), original);
        // An add at the bottom, and an index past the top clamps.
        let under = s
            .art_appearance_add(
                &art,
                SlotSpec {
                    index: Some(0),
                    ..stroke(9.0, Color::BLACK)
                },
            )
            .unwrap();
        assert_eq!(slots(&s, &art)[0], under);
        let over = s
            .art_appearance_add(
                &art,
                SlotSpec {
                    index: Some(99),
                    ..stroke(1.0, Color::BLACK)
                },
            )
            .unwrap();
        assert_eq!(slots(&s, &art).last(), Some(&over));
    }

    #[test]
    fn stroke_detail_schema_follows_page_edits_undo_and_reopen() {
        let (mut s, page) = session();
        let art = rect(&mut s, &page, Color::WHITE);
        let slot = s
            .art_appearance_add(
                &art,
                SlotSpec {
                    align: Some(StrokeAlignRequest::Inside),
                    ..stroke(4., Color::BLACK)
                },
            )
            .unwrap();
        s.set_measurement_policy(
            s.revision(),
            carto_core::measurement::MeasurementPolicy::default(),
        )
        .unwrap();
        let value = serde_json::to_value(&s.project).unwrap();
        assert_eq!(value["schema_version"], 15);
        assert_eq!(
            carto_core::Project::from_json(&value.to_string())
                .unwrap()
                .schema_version,
            15
        );
        for version in [6, 7, 8, 9, 14, 16] {
            let mut under = value.clone();
            under["schema_version"] = version.into();
            assert!(
                carto_core::Project::from_json(&under.to_string()).is_err(),
                "accepted {version}"
            );
        }
        assert!(s.art_appearance_remove(&art, &slot.id.to_string()).unwrap());
        assert_eq!(s.project.schema_version, 9);
        s.undo().unwrap();
        assert_eq!(s.project.schema_version, 15);
        s.redo().unwrap();
        assert_eq!(s.project.schema_version, 9);
    }

    #[test]
    fn bad_slots_locks_and_text_are_refused_without_a_change() {
        let (mut s, page) = session();
        let art = rect(&mut s, &page, Color::rgb(0xcc, 0x33, 0x33));
        let fill = slots(&s, &art)[0].id.to_string();
        let revision = s.revision();
        let e = s
            .art_appearance_add(
                &art,
                SlotSpec {
                    width_profile: Some(vec![[0.0, 0.0], [0.5, 6.0]]),
                    ..stroke(1.0, Color::BLACK)
                },
            )
            .unwrap_err();
        assert_eq!(refused_at(e), ("/width_profile".into(), "range".into()));
        let e = s
            .art_appearance_set(
                &art,
                &fill,
                SlotPatch {
                    cap: Some(LineCap::Round),
                    ..SlotPatch::default()
                },
            )
            .unwrap_err();
        assert_eq!(refused_at(e), ("/cap".into(), "range".into()));
        let e = s
            .art_appearance_set(&art, &SlotId::new().to_string(), SlotPatch::default())
            .unwrap_err();
        assert_eq!(refused_at(e), ("/slot_id".into(), "missing_target".into()));
        let e = s.art_appearance_reorder(&art, &[]).unwrap_err();
        assert_eq!(refused_at(e), ("/slot_ids".into(), "range".into()));
        assert!(matches!(
            s.art_appearance_get(&SlotId::new().to_string()),
            Err(SessionError::ArtNotFound(_))
        ));
        assert_eq!(s.revision(), revision, "nothing was committed");
        // Locked: every edit refused, the reading allowed.
        s.set_art_locked(&art, true).unwrap();
        let locked = s.revision();
        assert!(matches!(
            s.art_appearance_remove(&art, &fill),
            Err(SessionError::Locked(_))
        ));
        assert_eq!(s.revision(), locked);
        s.set_art_locked(&art, false).unwrap();
        // Text takes one plain fill and no stroke.
        let text = s
            .add_text(
                &page,
                TextSpec {
                    name: Some("Title".into()),
                    at_pt: [72.0, 72.0],
                    content: "Larkspur".into(),
                    font: carto_core::art::FontSpec::new("Helvetica", 24.0),
                    align: None,
                    tracking_pt: None,
                    fill: None,
                    index: None,
                    frame: None,
                },
            )
            .unwrap()
            .node
            .id
            .to_string();
        let before = s.revision();
        let e = s
            .art_appearance_add(&text, stroke(1.0, Color::WHITE))
            .unwrap_err();
        assert_eq!(refused_at(e), ("/kind".into(), "range".into()));
        let e = s
            .art_appearance_add(
                &text,
                SlotSpec::new(SlotKindName::Fill, Color::WHITE.into()),
            )
            .unwrap_err();
        assert_eq!(refused_at(e), ("/kind".into(), "range".into()));
        let glyphs = slots(&s, &text)[0].id.to_string();
        let e = s
            .art_appearance_set(
                &text,
                &glyphs,
                SlotPatch {
                    opacity: Some(0.5),
                    ..SlotPatch::default()
                },
            )
            .unwrap_err();
        assert_eq!(refused_at(e), ("/opacity".into(), "range".into()));
        assert_eq!(s.revision(), before);
    }

    fn options(format: PageExportFormat) -> PageExportOptions {
        PageExportOptions {
            format,
            dpi: 72.0,
            ..PageExportOptions::default()
        }
    }

    /// The RGB at page point (x, y) of a 72-dpi PNG.
    fn pixel(png_path: &std::path::Path, [x, y]: [f64; 2]) -> [u8; 3] {
        let decoder = png::Decoder::new(std::io::BufReader::new(
            std::fs::File::open(png_path).unwrap(),
        ));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        let channels = info.color_type.samples();
        let at = (y.round() as usize * info.width as usize + x.round() as usize) * channels;
        [buf[at], buf[at + 1], buf[at + 2]]
    }

    /// The fill and stroke colours of every path the canvas draws for
    /// `page`, groups included.
    fn canvas_colors(s: &Session, page: &str) -> Vec<Color> {
        fn walk(items: &[Item], out: &mut Vec<Color>) {
            for item in items {
                match item {
                    Item::Group(g) => walk(&g.items, out),
                    Item::Path(p) => {
                        out.extend(p.fill.iter().map(|f| f.color));
                        out.extend(p.stroke.iter().map(|s| s.paint.color));
                    }
                    Item::Text(_) | Item::Image(_) => {}
                }
            }
        }
        let (_, dl) = s.compile_canvas_page(page).unwrap();
        let mut out = Vec::new();
        walk(&dl.root.items, &mut out);
        out
    }

    #[test]
    fn a_disabled_slot_draws_nothing_and_an_enabled_cmyk_slot_prints_in_cmyk() {
        let (mut s, page) = session();
        let red = Color::rgb(0xcc, 0x33, 0x33);
        let art = rect(&mut s, &page, red);
        let blue = s
            .art_appearance_add(
                &art,
                SlotSpec {
                    enabled: Some(false),
                    ..SlotSpec::new(SlotKindName::Fill, Color::rgb(0, 0, 0xff).into())
                },
            )
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let centre = [45.0 * PT_PER_MM, 35.0 * PT_PER_MM];
        let export = |s: &Session, name: &str, format| {
            let path = dir.path().join(name);
            s.export_page(
                &page,
                &path,
                &options(format),
                JobRequest::default(),
                &mut |_| true,
            )
            .unwrap();
            path
        };
        let off = export(&s, "off.png", PageExportFormat::Png);
        assert_eq!(pixel(&off, centre), [0xcc, 0x33, 0x33]);
        let svg = std::fs::read_to_string(export(&s, "off.svg", PageExportFormat::Svg)).unwrap();
        assert!(!svg.contains("#0000ff"), "{svg}");
        export(&s, "off.pdf", PageExportFormat::Pdf);
        let canvas = canvas_colors(&s, &page);
        assert!(canvas.contains(&red), "{canvas:?}");
        assert!(!canvas.contains(&Color::rgb(0, 0, 0xff)), "{canvas:?}");
        // Enabled, it covers the red fill in every output.
        let enable = SlotPatch {
            enabled: Some(true),
            ..SlotPatch::default()
        };
        assert!(
            s.art_appearance_set(&art, &blue.id.to_string(), enable.clone())
                .unwrap()
        );
        let on = export(&s, "on.png", PageExportFormat::Png);
        assert_eq!(pixel(&on, centre), [0, 0, 0xff]);
        let svg = std::fs::read_to_string(export(&s, "on.svg", PageExportFormat::Svg)).unwrap();
        assert!(svg.contains("#0000ff"), "{svg}");
        assert!(canvas_colors(&s, &page).contains(&Color::rgb(0, 0, 0xff)));
        // An opacity and blend slot is a transparency group the PDF keeps
        // (an ExtGState with /ca and /BM), not a refusal or a drop.
        let translucent = SlotPatch {
            opacity: Some(0.5),
            blend: Some(BlendMode::Multiply),
            ..SlotPatch::default()
        };
        assert!(
            s.art_appearance_set(&art, &blue.id.to_string(), translucent)
                .unwrap()
        );
        let pdf = std::fs::read(export(&s, "blend.pdf", PageExportFormat::Pdf)).unwrap();
        let has = |needle: &[u8]| pdf.windows(needle.len()).any(|w| w == needle);
        assert!(
            has(b"/BM /Multiply") && has(b"/ca 0.5"),
            "the PDF lost the group"
        );
        // A CMYK paint in a disabled third slot draws nothing, so the page
        // blends in RGB; enabled, it is printed in CMYK (#868).
        s.art_appearance_add(&art, stroke(1.0, Color::BLACK))
            .unwrap();
        let cmyk = s
            .art_appearance_add(
                &art,
                SlotSpec {
                    enabled: Some(false),
                    index: Some(2),
                    ..SlotSpec::new(
                        SlotKindName::Stroke,
                        ColorValue::cmyk(100.0, 72.0, 0.0, 6.0).into(),
                    )
                },
            )
            .unwrap();
        assert!(slots(&s, &art)[2].paint.is_tagged());
        let off = std::fs::read(export(&s, "cmyk-off.pdf", PageExportFormat::Pdf)).unwrap();
        let cmyk_group = |bytes: &[u8]| {
            let needle = b"/CS /DeviceCMYK";
            bytes.windows(needle.len()).any(|w| w == needle)
        };
        assert!(!cmyk_group(&off), "nothing drawn is CMYK");
        assert!(
            s.art_appearance_set(&art, &cmyk.id.to_string(), enable)
                .unwrap()
        );
        let on = std::fs::read(export(&s, "cmyk.pdf", PageExportFormat::Pdf)).unwrap();
        assert!(cmyk_group(&on), "the CMYK stroke blends in CMYK");
    }
}
