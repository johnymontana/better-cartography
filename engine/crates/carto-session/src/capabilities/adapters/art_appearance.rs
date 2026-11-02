//! `art.appearance.*` (#866): each handler adapts its arguments to one
//! `Session` appearance method.

use carto_core::color::PaintRef;
use carto_core::display_list::{BlendMode, LineCap, LineJoin};

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError, SlotKindName, SlotPatch, SlotSpec, StrokeAlignRequest};

fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let record = s.art_appearance_get(&id)?;
    let summary = format!(
        "“{}” has {} appearance slot(s)",
        record.name,
        record.slots.len()
    );
    Ok(Reply::value(result_json(&record)?, summary))
}

fn add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let spec = SlotSpec {
        kind: a.get::<SlotKindName>("kind")?,
        paint: a.get::<PaintRef>("paint")?,
        width_pt: a.opt_f64("width_pt")?,
        cap: a.opt::<LineCap>("cap")?,
        join: a.opt::<LineJoin>("join")?,
        dash: a.opt::<Vec<f64>>("dash")?,
        align: a.opt::<StrokeAlignRequest>("align")?,
        width_profile: a.opt("width_profile")?,
        markers: a.opt("markers")?,
        opacity: a.opt_f64("opacity")?,
        blend: a.opt::<BlendMode>("blend")?,
        enabled: a.opt_bool("enabled")?,
        overprint: a.opt_bool("overprint")?,
        index: a.opt::<usize>("index")?,
    };
    let slot = s.art_appearance_add(&id, spec)?;
    let summary = format!("Added a {} slot", slot.kind.name());
    Ok(Reply::value(result_json(&slot)?, summary))
}

fn set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let slot = a.str("slot_id")?;
    let patch = SlotPatch {
        surface: None,
        paint: a.opt::<PaintRef>("paint")?,
        width_pt: a.opt_f64("width_pt")?,
        cap: a.opt::<LineCap>("cap")?,
        join: a.opt::<LineJoin>("join")?,
        // Given as null, a solid line; absent, unchanged.
        dash: a.opt::<Option<Vec<f64>>>("dash")?,
        align: a.opt::<StrokeAlignRequest>("align")?,
        width_profile: a.opt("width_profile")?,
        markers: a.opt("markers")?,
        opacity: a.opt_f64("opacity")?,
        blend: a.opt::<BlendMode>("blend")?,
        enabled: a.opt_bool("enabled")?,
        overprint: a.opt_bool("overprint")?,
    };
    Ok(Reply::value(
        s.art_appearance_set(&id, &slot, patch)?,
        "Appearance slot edited",
    ))
}

fn remove(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let slot = a.str("slot_id")?;
    Ok(Reply::value(
        s.art_appearance_remove(&id, &slot)?,
        "Appearance slot removed",
    ))
}

fn reorder(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let slots: Vec<String> = a.get("slot_ids")?;
    let slots: Vec<&str> = slots.iter().map(String::as_str).collect();
    Ok(Reply::value(
        s.art_appearance_reorder(&id, &slots)?,
        "Appearance slots reordered",
    ))
}

fn edit(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let revision = a.get("expected_revision")?;
    let edit = a.get("edit")?;
    Ok(Reply::value(
        s.art_appearance_edit(&id, revision, edit)?,
        "Artwork appearance edited",
    ))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.appearance.apply", edit),
    ("art.appearance.get", get),
    ("art.appearance.add", add),
    ("art.appearance.set", set),
    ("art.appearance.remove", remove),
    ("art.appearance.set_order", reorder),
];
