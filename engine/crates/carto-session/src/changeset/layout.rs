//! Proposal-only layout rows. Each row edits one independently restorable
//! value through its normal direct command, never an arbitrary JSON pointer.
use super::{
    Arguments, PreparedStep, Preparer, Session, SessionError, StepRecord, StepTarget, Value, json,
    prepared,
};
use crate::{ArtPatch, ConstraintKind, PagePatch, TextPatch};
use carto_core::{
    art::{ArtId, ArtKind, PageId},
    color::PaintRef,
};

pub(super) const PREPARERS: &[(&str, Preparer)] = &[
    ("page.setup.set", page_setup),
    ("art.node.set", art_node),
    ("art.text.set", art_text),
];

pub(crate) fn supports(id: &str) -> bool {
    PREPARERS.iter().any(|(row, _)| *row == id)
}

fn invalid(message: &str) -> SessionError {
    SessionError::Other(message.into())
}

pub(crate) fn check_pins(s: &Session, id: ArtId) -> Result<(), SessionError> {
    s.check_art_unlocked(id)?;
    let chain = s
        .project
        .art_chain(id)
        .ok_or_else(|| SessionError::ArtNotFound(id.to_string()))?;
    for record in s
        .constraints()
        .iter()
        .filter(|r| r.is_live(s.revision()) && r.kind == ConstraintKind::PinArtwork)
    {
        let ids = record
            .value
            .as_ref()
            .and_then(Value::as_array)
            .ok_or_else(|| invalid("Malformed artwork pin"))?;
        for pin in ids {
            let pinned = pin
                .as_str()
                .and_then(|id| id.parse::<ArtId>().ok())
                .ok_or_else(|| invalid("Malformed artwork pin"))?;
            if chain.iter().any(|node| node.id == pinned) {
                return Err(invalid(
                    "A pinned object or its children cannot be changed by a proposal",
                ));
            }
        }
    }
    Ok(())
}

/// All alternatives share a single reviewed page. Check pins on both before
/// staging either. Do not let an alternative smuggle in data or file work.
pub(crate) fn target(s: &Session, step: &crate::ChangeStep) -> Result<PageId, SessionError> {
    if !supports(&step.operation) {
        return Err(invalid(
            "Layout proposals must contain only supported layout rows",
        ));
    }
    if step.operation == "page.setup.set" {
        return s.existing_page(step.arguments["page_id"].as_str().unwrap_or_default());
    }
    let id = s.existing_art(step.arguments["art_id"].as_str().unwrap_or_default())?;
    check_pins(s, id)?;
    s.project
        .locate_art(id)
        .map(|(page, _)| page)
        .ok_or_else(|| SessionError::ArtNotFound(id.to_string()))
}

fn page_setup(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    let id = s.existing_page(&a.str("page_id")?)?;
    let patch: PagePatch = a.get("patch")?;
    let fields = serde_json::to_value(&patch)?;
    let field = one_field(&fields)?;
    let command = s.prepare_set_page(&id.to_string(), patch)?;
    prepared(
        s,
        StepTarget::Layout,
        format!("/pages/setup/{id}/{field}"),
        command.map(|c| Box::new(c) as _),
    )
}

fn one_field(value: &Value) -> Result<&str, SessionError> {
    value
        .as_object()
        .filter(|v| v.len() == 1)
        .and_then(|v| v.keys().next())
        .map(String::as_str)
        .ok_or_else(|| {
            invalid("Use one property per proposal step so it can be reverted independently")
        })
}

fn art_node(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    art(s, a, false)
}
fn art_text(s: &Session, a: &mut Arguments) -> Result<PreparedStep, SessionError> {
    art(s, a, true)
}
fn art(s: &Session, a: &mut Arguments, text: bool) -> Result<PreparedStep, SessionError> {
    let id = s.existing_art(&a.str("art_id")?)?;
    check_pins(s, id)?;
    let node = s.project.art(id).expect("checked artwork");
    let mut fields = a.values().clone();
    fields.remove("art_id");
    let fields = Value::Object(fields);
    let field = one_field(&fields)?;
    match node.kind {
        ArtKind::Text { .. } | ArtKind::Rect { .. } | ArtKind::Path { .. } => {}
        ArtKind::Frame { .. } | ArtKind::Legend { .. } if !text && field == "transform" => {
            // Existing live objects can move, but their linear transform,
            // scale, overrides, links and contents must survive the comparison.
            let transform: [f64; 6] = serde_json::from_value(fields[field].clone())?;
            if transform[..4] != node.transform[..4] {
                return Err(invalid("A frame or legend can only be translated"));
            }
            // SetArt follows a moved frame with its bound siblings. That
            // would change more than the reviewed row, including hidden pins.
            let items = s.page_items_of(id);
            if !items.iter().any(|item| item.id == id)
                || items.iter().any(|item| {
                    item.provenance
                        .as_ref()
                        .is_some_and(|p| p.bound && p.frame == id)
                })
            {
                return Err(invalid("Move grouped or bound artwork in Layout"));
            }
        }
        _ => {
            return Err(invalid(
                "Unsupported artwork or property on the reviewed page",
            ));
        }
    }
    let allowed = if text {
        matches!(field, "font" | "align" | "tracking_pt")
    } else {
        matches!(field, "name" | "visible" | "transform" | "fill")
    };
    if !allowed || field == "transform" && matches!(node.kind, ArtKind::Path { .. }) {
        return Err(invalid(
            "Choose a reversible property: name, visibility, text/rectangle transform, fill, font, alignment or tracking",
        ));
    }
    let path = format!("/pages/art/{id}/{field}");
    let command = if text {
        let patch: TextPatch = serde_json::from_value(fields.clone())?;
        s.prepare_set_text(&id.to_string(), patch)?
    } else {
        let patch: ArtPatch = serde_json::from_value(fields.clone())?;
        s.prepare_set_art(&id.to_string(), patch)?
    };
    if let Some(c) = &command {
        let next = c
            .patch
            .apply_to(node, &s.project.swatches)
            .map_err(|e| SessionError::Other(e.to_string()))?;
        if field == "fill" {
            for r in s
                .constraints()
                .iter()
                .filter(|r| r.is_live(s.revision()) && r.kind == ConstraintKind::MaintainPalette)
            {
                let permitted = next.appearance.fill_paint().is_some_and(|paint| {
                    r.value
                        .as_ref()
                        .and_then(Value::as_array)
                        .is_some_and(|palette| {
                            palette
                                .iter()
                                .filter_map(|v| carto_core::Color::from_hex(v.as_str()?).ok())
                                .any(|color| color == paint.color())
                        })
                });
                if !permitted {
                    return Err(invalid(
                        "This fill is outside the user's maintained palette",
                    ));
                }
            }
        }
        let restore: ArtPatch = serde_json::from_value(json!({(field):value(s,&path)?}))?;
        if restore.apply_to(&next, &s.project.swatches).as_ref().ok() != Some(node) {
            return Err(invalid(
                "This change would lose a linked style, text run or appearance detail on revert",
            ));
        }
    }
    prepared(
        s,
        StepTarget::Layout,
        path,
        command.map(|c| Box::new(c) as _),
    )
}

pub(super) fn value(s: &Session, path: &str) -> Result<Value, SessionError> {
    let bad = || invalid("Unsupported layout property");
    let mut parts = path.strip_prefix("/pages/").ok_or_else(bad)?.split('/');
    let kind = parts.next().ok_or_else(bad)?;
    let id = parts.next().ok_or_else(bad)?;
    let field = parts.next().ok_or_else(bad)?;
    if kind == "setup" {
        let page = s.project.page(s.existing_page(id)?).ok_or_else(bad)?;
        return match field {
            "name" => json(&page.name),
            "size_pt" => json(&page.size_pt),
            "margins_pt" => json(&page.margins_pt),
            "bleed_pt" => json(&page.bleed_pt),
            _ => Err(bad()),
        };
    }
    if kind != "art" {
        return Err(bad());
    }
    let node = s.project.art(s.existing_art(id)?).ok_or_else(bad)?;
    match field {
        "name" => json(&node.name),
        "visible" => json(&node.visible),
        "transform" => json(&node.transform),
        "fill" => match node.appearance.fill_paint() {
            None => Ok(Value::Null),
            Some(p) if p.is_surface() => {
                Err(invalid("Use a solid fill for a reversible layout proposal"))
            }
            Some(p) => json(&p.swatch().map_or_else(
                || PaintRef::Value(p.value().clone()),
                |swatch| PaintRef::Swatch { swatch },
            )),
        },
        _ => {
            if let ArtKind::Text {
                font,
                align,
                tracking_pt,
                ..
            } = &node.kind
            {
                match field {
                    "font" => json(font),
                    "align" => json(align),
                    "tracking_pt" => json(tracking_pt),
                    _ => Err(bad()),
                }
            } else {
                Err(bad())
            }
        }
    }
}

pub(super) fn inverse(step: &StepRecord) -> Result<Value, SessionError> {
    let field = step
        .path
        .rsplit('/')
        .next()
        .ok_or_else(|| invalid("Missing layout field"))?;
    Ok(if step.operation == "page.setup.set" {
        json!({"page_id":step.arguments["page_id"],"patch":{(field):step.before}})
    } else {
        json!({"art_id":step.arguments["art_id"],(field):step.before})
    })
}
