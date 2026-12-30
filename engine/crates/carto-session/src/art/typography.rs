//! The inspector and CLI share grapheme selection and effective named-style values.
use crate::fonts::RequestedFont;
use carto_core::art::text_style::{CharBase, check_range, grapheme_boundaries};
use carto_core::art::{ArtKind, CharProps, MAX_ART_EXTENT_PT, TextFrame, TextProp, TextStyleId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

use super::text::problem;
use super::{TextRecord, TextStyleProps, TextStyleSpec, TextStyleUpdate};
use crate::{Session, SessionError};

/// Typed, revision-bound inspector edits. Each variant delegates one operation
/// to the same session method used by the corresponding public CLI capability.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum TypographyEdit {
    SetRange {
        art_id: String,
        range: Option<[usize; 2]>,
        props: TextStyleProps,
    },
    Apply {
        art_id: String,
        range: Option<[usize; 2]>,
        style_id: String,
    },
    Reset {
        art_id: String,
        range: Option<[usize; 2]>,
        property: TextProp,
    },
    AddStyle {
        spec: TextStyleSpec,
    },
    Redefine {
        style_id: String,
        update: TextStyleUpdate,
    },
    Remove {
        style_id: String,
        replacement: Option<String>,
    },
    SetFrame {
        art_id: String,
        frame: TextFrame,
    },
}

/// A requested face in the selected characters that the shaper replaced.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct TypographyFontSubstitution {
    pub requested: RequestedFont,
    pub resolved_family: Option<String>,
}

/// Character values common to the inspected UTF-8 range. Every mixed property
/// is named explicitly. `range` is also the range a subsequent edit will use.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct TypographySelection {
    pub range: [usize; 2],
    pub caret: bool,
    pub common: CharProps,
    pub mixed: Vec<TextProp>,
    pub char_style: Option<TextStyleId>,
    pub mixed_style: bool,
    pub overrides: Vec<TextProp>,
    pub substitutions: Vec<TypographyFontSubstitution>,
    /// Area box with the exact height required by the shared line shaper.
    pub expanded_frame: Option<TextFrame>,
}

fn invalid_range(message: impl Into<String>) -> SessionError {
    problem("/range", "range", message)
}

fn selected_range(
    content: &str,
    input: Option<[usize; 2]>,
) -> Result<([usize; 2], bool), SessionError> {
    let Some([start, end]) = input else {
        return Ok(([0, content.len()], false));
    };
    if start != end {
        check_range(content, [start, end]).map_err(|e| invalid_range(e.message))?;
        return Ok(([start, end], false));
    }
    let boundaries = grapheme_boundaries(content);
    let at = boundaries
        .binary_search(&start)
        .map_err(|_| invalid_range("Place the caret on a grapheme boundary within this text."))?;
    let range = if let Some(&next) = boundaries.get(at + 1) {
        [start, next]
    } else {
        [boundaries[at.saturating_sub(1)], end]
    };
    Ok((range, true))
}

fn props(effective: CharBase) -> CharProps {
    CharProps {
        font: Some(effective.font),
        size_pt: Some(effective.size_pt),
        weight: Some(effective.weight),
        italic: Some(effective.italic),
        tracking_pt: Some(effective.tracking_pt),
        fill: effective.fill,
    }
}

impl Session {
    /// Apply the inspector request under the revision that supplied its range, shape and styles.
    pub fn edit_typography(
        &mut self,
        revision: u64,
        edit: TypographyEdit,
    ) -> Result<bool, SessionError> {
        self.check_revision(Some(revision))?;
        self.terrain_writable()?;
        match edit {
            TypographyEdit::SetRange {
                art_id,
                range,
                props,
            } => self.text_set_range(&art_id, range, props),
            TypographyEdit::Apply {
                art_id,
                range,
                style_id,
            } => self.text_apply_style_with_overrides(&art_id, Some(&style_id), range, true),
            TypographyEdit::Reset {
                art_id,
                range,
                property,
            } => self.text_reset_override(&art_id, property, range),
            TypographyEdit::AddStyle { spec } => self.text_style_add(spec).map(|_| true),
            TypographyEdit::Redefine { style_id, update } => self.text_style_set(&style_id, update),
            TypographyEdit::Remove {
                style_id,
                replacement,
            } => {
                self.text_style_delete(&style_id, replacement.as_deref())?;
                Ok(true)
            }
            TypographyEdit::SetFrame { art_id, frame } => self.set_text_frame(&art_id, frame),
        }
    }

    /// Inspect the selected characters, including unstyled gaps. A zero-length
    /// caret selects the grapheme at its position, or the preceding one at EOF.
    pub fn text_get_range(
        &self,
        art_id: &str,
        range: Option<[usize; 2]>,
    ) -> Result<TextRecord, SessionError> {
        let mut record = self.text_get(art_id)?;
        let node = &record.record.node;
        let ArtKind::Text {
            content,
            runs,
            frame,
            ..
        } = &node.kind
        else {
            return Err(problem(
                "/art_id",
                "type",
                "Select editable artwork text to inspect character ranges.",
            ));
        };
        let (range, caret) = selected_range(content, range)?;
        let base = CharBase::of(node).expect("text record");
        let mut segments = Vec::new();
        let mut next = range[0];
        for run in runs
            .iter()
            .filter(|r| r.range[0] < range[1] && range[0] < r.range[1])
        {
            if next < run.range[0] {
                segments.push(None);
            }
            segments.push(Some(run));
            next = run.range[1];
        }
        if segments.is_empty() || next < range[1] {
            segments.push(None);
        }
        let effective = |run: Option<&carto_core::art::TextRun>| {
            run.map_or_else(|| base.clone(), |r| base.with(&r.props))
        };
        let mut common = props(effective(segments[0]));
        let mut selected_fonts = BTreeSet::new();
        let style = segments[0].and_then(|r| r.char_style);
        let mut mixed = Vec::new();
        let mut overrides = Vec::new();
        let mut mixed_style = false;
        for run in segments {
            let character = effective(run);
            selected_fonts.insert(RequestedFont {
                family: character.font.clone(),
                weight: character.weight,
                italic: character.italic,
            });
            let effective = props(character);
            for property in TextProp::CHARACTER {
                let mut current = common.clone();
                current.take(property, &effective);
                if current != common && !mixed.contains(&property) {
                    mixed.push(property);
                    common.take(property, &CharProps::default());
                }
                if run.is_some_and(|r| {
                    r.overrides.contains(&property)
                        || (r.char_style.is_none() && r.props.sets(property))
                }) && !overrides.contains(&property)
                {
                    overrides.push(property);
                }
            }
            mixed_style |= style != run.and_then(|r| r.char_style);
        }
        // The editor can select hidden runs. Resolve the requested faces
        // directly, leaving the output font report restricted to drawn ink.
        let substitutions = selected_fonts
            .into_iter()
            .filter_map(|requested| {
                let probe = carto_core::art::text::text_item(
                    "",
                    &carto_core::art::text::FontSpec {
                        family: requested.family.clone(),
                        weight: requested.weight,
                        italic: requested.italic,
                        size_pt: 12.0,
                    },
                    carto_core::art::TextAlign::Left,
                    0.0,
                    [0.0, 0.0],
                    carto_core::style::Color::BLACK,
                );
                let face = carto_render::font_report::item_fonts(&probe);
                face.substituted.then_some(TypographyFontSubstitution {
                    requested,
                    resolved_family: face.resolved_family,
                })
            })
            .collect();
        let expanded_frame = match (frame, record.layout.required_box_height_pt) {
            (
                TextFrame::Area {
                    w,
                    h,
                    inset,
                    valign,
                },
                Some(required),
            ) if record.layout.overset && required > *h && required <= MAX_ART_EXTENT_PT => {
                Some(TextFrame::Area {
                    w: *w,
                    h: required,
                    inset: *inset,
                    valign: *valign,
                })
            }
            _ => None,
        };
        record.selection = Some(TypographySelection {
            range,
            caret,
            common,
            mixed,
            char_style: if mixed_style { None } else { style },
            mixed_style,
            overrides,
            expanded_frame,
            substitutions,
        });
        Ok(record)
    }
}
