//! `art.*` (#837): each handler adapts its arguments to one `Session`
//! artwork method.

use carto_core::art::FillRule;
use carto_core::color::PaintRef;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{ArtPatch, RectSpec, Session, SessionError};

fn list(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let page = a.opt_str("page_id")?;
    let records = s.art_list(page.as_deref())?;
    let summary = format!("{} artwork item(s)", records.len());
    Ok(Reply::value(result_json(&records)?, summary))
}

fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let record = s.art_get(&id)?;
    let summary = format!("“{}”", record.node.name);
    Ok(Reply::value(result_json(&record)?, summary))
}

fn fire_finder(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let page = a.str("page_id")?;
    let placement = crate::FireFinderPlacement {
        at_pt: a.opt("at_pt")?,
        width_pt: a.opt_f64("width_pt")?,
    };
    let record = s.add_fire_finder(&page, placement)?;
    Ok(Reply::value(
        result_json(&record)?,
        "Added editable Osborne Fire Finder",
    ))
}

fn shape(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let page = a.str("page_id")?;
    let spec = crate::ShapeSpec {
        kind: a.get("kind")?,
        at_pt: a.get("at_pt")?,
        size_pt: a.get("size_pt")?,
        corner_pt: a.opt_f64("corner_pt")?,
        sides: a.opt("sides")?,
        points: a.opt("points")?,
        inner: a.opt_f64("inner")?,
    };
    let record = s.add_shape(&page, spec)?;
    Ok(Reply::value(
        result_json(&record)?,
        format!("Added {}", record.node.name),
    ))
}
fn expand(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let record = s.expand_shape(&a.str("art_id")?)?;
    Ok(Reply::value(
        result_json(&record)?,
        "Expanded shape to path",
    ))
}

fn rect(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let page = a.str("page_id")?;
    let spec = RectSpec {
        at_pt: a.get("at_pt")?,
        size_pt: a.get("size_pt")?,
        corner_pt: a.opt_f64("corner_pt")?,
        name: a.opt_str("name")?,
        fill: a.opt::<PaintRef>("fill")?,
        stroke: a.opt::<PaintRef>("stroke")?,
        stroke_width_pt: a.opt_f64("stroke_width_pt")?,
        index: a.opt::<usize>("index")?,
    };
    let record = s.add_rect(&page, spec)?;
    let summary = format!("Added rectangle “{}”", record.node.name);
    Ok(Reply::value(result_json(&record)?, summary))
}

fn set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let patch = ArtPatch {
        name: a.opt_str("name")?,
        visible: a.opt_bool("visible")?,
        transform: a.opt::<[f64; 6]>("transform")?,
        // Absent: unchanged; null: removed.
        fill: a.opt::<Option<PaintRef>>("fill")?,
        stroke: a.opt::<Option<PaintRef>>("stroke")?,
        stroke_width_pt: a.opt_f64("stroke_width_pt")?,
        size_pt: a.opt::<[f64; 2]>("size_pt")?,
        corner_pt: a.opt_f64("corner_pt")?,
        sides: a.opt("sides")?,
        points: a.opt("points")?,
        inner: a.opt_f64("inner")?,
        // A path's nodes are art.path.set_nodes's (#842).
        subpaths: None,
        fill_rule: a.opt::<FillRule>("fill_rule")?,
        // A text's own fields are art.text.set's (#845).
        content: None,
        font: None,
        align: None,
        tracking_pt: None,
        // A map frame's view and clip are art.frame.set's (#844).
        center: None,
        scale_denominator: None,
        rotation_deg: None,
        extent_indicators: a.opt("extent_indicators")?,
        clip: None,
        // A frame's CRS and fit extent too (#850).
        crs: None,
        fit_extent: None,
        // A text's frame is art.text.set_frame's (#851).
        frame: None,
        // An attribution block's own fields are page.attribution.set's
        // (#884).
        scope: None,
        separator: None,
        prefix: None,
        suffix: None,
        credits: None,
        // An image's crop is art.image.set's (#874).
        crop_px: None,
        // A scale bar's own fields are page.scale_bar.set's (#853).
        linked_frame: None,
        units: None,
        segments: None,
        length_hint_pt: None,
        bar_style: None,
        label_font: None,
        show_note: None,
        // A text's styles and paragraph values are art.text.apply_style's,
        // set_range's and remove_override's (#867).
        paragraph_style: None,
        overrides: None,
        runs: None,
        leading_pt: None,
        space_before_pt: None,
        space_after_pt: None,
        indent_pt: None,
        // A north arrow's own fields are page.north_arrow.set's (#865).
        north_mode: None,
        north_reference: None,
        arrow_style: None,
        arrow_size_pt: None,
        // A legend's own fields are page.legend.set's (#856).
        legend: None,
    };
    Ok(Reply::value(s.set_art(&id, patch)?, "Artwork edited"))
}

/// A protection change (#322): staged for the user's decision.
fn lock(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("art_id")?;
    let locked = a.bool("locked")?;
    let changed = s.set_art_locked(&id, locked)?;
    let summary = if locked {
        "Artwork locked"
    } else {
        "Artwork unlocked"
    };
    Ok(Reply::value(changed, summary))
}

fn remove(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let ids: Vec<String> = a.get("art_ids")?;
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    // #853: what to do with scale bars linked to a removed frame.
    let linked = a.opt::<crate::LinkedArt>("linked")?;
    let removed = s.remove_art_with(&ids, linked)?;
    Ok(Reply::value(
        removed,
        format!("Removed {removed} artwork item(s)"),
    ))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.tree.list", list),
    ("art.node.get", get),
    ("art.fire_finder.add", fire_finder),
    ("art.rect.add", rect),
    ("art.shape.add", shape),
    ("art.shape.expand", expand),
    ("art.node.set", set),
    ("art.lock.set", lock),
    ("art.tree.remove", remove),
];
