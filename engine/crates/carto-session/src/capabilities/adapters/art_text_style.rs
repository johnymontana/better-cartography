//! `art.text_style.*`, `art.text.apply_style`, `art.text.set_range` and
//! `art.text.remove_override` (#867): each handler adapts its arguments to
//! one `Session` text style method.

use carto_core::art::{TextAlign, TextProp, TextStyleKind};
use carto_core::color::PaintRef;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError, TextStyleProps, TextStyleSpec, TextStyleUpdate};

/// The property arguments every style row and `set_range` take.
fn props(a: &mut Arguments) -> Result<TextStyleProps, SessionError> {
    Ok(TextStyleProps {
        font: a.opt_str("font")?,
        size_pt: a.opt_f64("size_pt")?,
        weight: a.opt::<u16>("weight")?,
        italic: a.opt_bool("italic")?,
        tracking_pt: a.opt_f64("tracking_pt")?,
        fill: a.opt::<PaintRef>("fill")?,
        leading_pt: a.opt_f64("leading_pt")?,
        align: a.opt::<TextAlign>("align")?,
        space_before_pt: a.opt_f64("space_before_pt")?,
        space_after_pt: a.opt_f64("space_after_pt")?,
        indent_pt: a.opt_f64("indent_pt")?,
    })
}

fn list(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let styles = s.text_style_list();
    let summary = format!("{} text style(s)", styles.len());
    Ok(Reply::value(result_json(&styles)?, summary))
}

fn add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let name = a.str("name")?;
    let kind = a.opt::<TextStyleKind>("kind")?;
    let based_on = a.opt_str("based_on")?;
    let p = props(a)?;
    let spec = TextStyleSpec {
        name,
        kind,
        based_on,
        font: p.font,
        size_pt: p.size_pt,
        weight: p.weight,
        italic: p.italic,
        tracking_pt: p.tracking_pt,
        fill: p.fill,
        leading_pt: p.leading_pt,
        align: p.align,
        space_before_pt: p.space_before_pt,
        space_after_pt: p.space_after_pt,
        indent_pt: p.indent_pt,
    };
    let record = s.text_style_add(spec)?;
    let summary = format!("Added text style “{}”", record.style.name);
    Ok(Reply::value(result_json(&record)?, summary))
}

fn set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("style_id")?;
    let name = a.opt_str("name")?;
    let based_on = a.opt_str("based_on")?;
    let p = props(a)?;
    let unset = a.opt::<Vec<String>>("unset")?.unwrap_or_default();
    let cleared = |field: &str| unset.iter().any(|u| u == field);
    // A value given, or `null` when it is unset.
    fn pick<T>(given: Option<T>, unset: bool) -> Option<Option<T>> {
        match (given, unset) {
            (Some(v), _) => Some(Some(v)),
            (None, true) => Some(None),
            (None, false) => None,
        }
    }
    let update = TextStyleUpdate {
        name,
        based_on: pick(based_on, cleared("based_on")),
        font: pick(p.font, cleared(TextProp::Font.name())),
        size_pt: pick(p.size_pt, cleared(TextProp::SizePt.name())),
        weight: pick(p.weight, cleared(TextProp::Weight.name())),
        italic: pick(p.italic, cleared(TextProp::Italic.name())),
        tracking_pt: pick(p.tracking_pt, cleared(TextProp::TrackingPt.name())),
        fill: pick(p.fill, cleared(TextProp::Fill.name())),
        leading_pt: pick(p.leading_pt, cleared(TextProp::LeadingPt.name())),
        align: pick(p.align, cleared(TextProp::Align.name())),
        space_before_pt: pick(p.space_before_pt, cleared(TextProp::SpaceBeforePt.name())),
        space_after_pt: pick(p.space_after_pt, cleared(TextProp::SpaceAfterPt.name())),
        indent_pt: pick(p.indent_pt, cleared(TextProp::IndentPt.name())),
    };
    Ok(Reply::value(
        s.text_style_set(&id, update)?,
        "Text style edited",
    ))
}

fn remove(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("style_id")?;
    let replacement = a.opt_str("replacement")?;
    let only_unused = a.opt_bool("only_if_unused")?.unwrap_or(false);
    if only_unused || replacement.is_some() {
        s.text_style_delete(&id, replacement.as_deref())?;
    } else {
        s.text_style_remove(&id)?;
    }
    Ok(Reply::value(true, "Text style removed"))
}

fn apply_style(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let style = a.opt_str("style_id")?;
    let range = a.opt::<[usize; 2]>("range")?;
    let keep = a.opt::<bool>("keep_overrides")?.unwrap_or(false);
    let summary = match &style {
        Some(style) => format!("Text style {style} applied"),
        None => "Text style unlinked".to_string(),
    };
    Ok(Reply::value(
        s.text_apply_style_with_overrides(&id, style.as_deref(), range, keep)?,
        summary,
    ))
}

fn set_range(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let range = a.opt::<[usize; 2]>("range")?;
    let p = props(a)?;
    Ok(Reply::value(
        s.text_set_range(&id, range, p)?,
        "Text values set",
    ))
}

fn reset_override(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let prop = a.get::<TextProp>("property")?;
    let range = a.opt::<[usize; 2]>("range")?;
    let summary = format!("Override of {prop} reset");
    Ok(Reply::value(
        s.text_reset_override(&id, prop, range)?,
        summary,
    ))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.text_style.list", list),
    ("art.text_style.add", add),
    ("art.text_style.set", set),
    ("art.text_style.remove", remove),
    ("art.text.apply_style", apply_style),
    ("art.text.set_range", set_range),
    ("art.text.remove_override", reset_override),
];
