//! `style.*` and `layer.style.*` (#327): whole and partial style edits,
//! the style library and raster styles, each one `Session` call.
//!
//! Edits run the row's `prepare_<name>` (the checks and the command a
//! change-set step records too, ADR 0012 #44), then record the command as
//! one undo step; nothing is mutated when a check refuses. A style the
//! engine refuses is a `validation_error` under `/style` (`invoke`'s
//! `outcome_of_error`), never `failed`.

use serde_json::Value;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::changeset::simple_style_arguments;
use crate::style_patch::StylePatchOp;
use crate::{RasterStyle, Session, SessionError, StyleSqlKind, SymbolLayerKind};

fn changed(changed: bool, yes: &str, no: &str) -> Reply {
    Reply::value(changed, if changed { yes } else { no })
}

fn simple_get(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let simple = s.simple_style(&id)?;
    let summary = if simple.is_some() {
        "The first rule's fill, stroke and width"
    } else {
        "The first rule's fill, stroke or width is SQL (or there is no rule)"
    };
    Ok(Reply::value(result_json(&simple)?, summary))
}

fn simple_set(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let simple = simple_style_arguments(args)?;
    let command = s.prepare_simple_style(&id, &simple)?;
    Ok(changed(
        s.execute_command(command)?,
        "Style changed",
        "Style unchanged",
    ))
}

fn sql_check(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let kind = match args.str("kind")?.as_str() {
        "filter" => StyleSqlKind::Filter,
        "color" => StyleSqlKind::Color,
        "number" => StyleSqlKind::Number,
        // The schema's enum leaves only text.
        _ => StyleSqlKind::Text,
    };
    let sql = args.str("sql")?;
    let objection = s.check_style_sql(&id, kind, &sql)?;
    let summary = if objection.is_some() {
        "DuckDB refuses the SQL"
    } else {
        "DuckDB accepts the SQL"
    };
    Ok(Reply::value(result_json(&objection)?, summary))
}

fn sql_helpers(_: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let names = crate::style_sql_helpers();
    let summary = format!("{} helper name(s)", names.len());
    Ok(Reply::value(result_json(&names)?, summary))
}

fn presets(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let presets = s.list_style_presets();
    let summary = format!("{} style preset(s)", presets.len());
    Ok(Reply::value(result_json(&presets)?, summary))
}

fn preset_apply(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let preset_id = args.str("preset_id")?;
    let command = s.prepare_style_preset(&id, &preset_id)?;
    Ok(changed(
        s.execute_command(command)?,
        "Preset applied",
        "The layer already has the preset's style",
    ))
}

fn ramps(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let ramps = s.color_ramps();
    let summary = format!("{} colour ramp(s)", ramps.len());
    Ok(Reply::value(result_json(&ramps)?, summary))
}

fn swatches(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let swatches = s.swatches();
    let summary = format!("{} swatch(es)", swatches.len());
    Ok(Reply::value(result_json(&swatches)?, summary))
}

fn symbol_default(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let kind = match args.str("kind")?.as_str() {
        "fill" => SymbolLayerKind::Fill,
        "hatch" => SymbolLayerKind::Hatch,
        "pattern" => SymbolLayerKind::Pattern,
        "knockout" => SymbolLayerKind::Knockout,
        "stroke" => SymbolLayerKind::Stroke,
        "marker" => SymbolLayerKind::Marker,
        // The schema's enum leaves only label.
        _ => SymbolLayerKind::Label,
    };
    let layer = s.new_symbol_layer(&id, kind)?;
    Ok(Reply::value(
        result_json(&layer)?,
        "A new symbol layer with the defaults",
    ))
}

fn raster_get(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let style = s.raster_style(&id)?;
    Ok(Reply::value(result_json(&style)?, "The raster style"))
}

/// Reads the raster's metadata (file or network I/O) to validate the style
/// against its bands, under the engine lock, as `Session::set_raster_style`
/// does.
fn raster_set(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let style: RasterStyle = args.get("style")?;
    let command = s.prepare_raster_style(&id, style)?;
    Ok(changed(
        s.execute_command(command)?,
        "Raster style changed",
        "Raster style unchanged",
    ))
}

/// The style JSON exactly as `Session::style_json` shows it: a vector
/// style, or a raster layer's raster style.
fn style_get(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let style: Value = serde_json::from_str(&s.style_json(&id)?)?;
    Ok(Reply::value(style, "The layer's style"))
}

fn style_set(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let style = args
        .json("style")
        .ok_or_else(|| SessionError::Other("argument style: required but not given".into()))?;
    // The shared vector-only preparer closes the schema too. A raster
    // layer's style belongs to style.raster.set, directly and as a step.
    let command = s.prepare_vector_style_document(&id, &style)?;
    Ok(changed(
        s.execute_command(command)?,
        "Style replaced",
        "Style unchanged",
    ))
}

fn style_patch(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let ops: Vec<StylePatchOp> = args.get("patch")?;
    let command = s.prepare_style_patch(&id, &ops)?;
    let summary = format!("Style patched ({} operation(s))", ops.len());
    Ok(changed(
        s.execute_command(command)?,
        &summary,
        "Style unchanged",
    ))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("layer.style.get", style_get),
    ("layer.style.set", style_set),
    ("layer.style.set_patch", style_patch),
    ("style.preset.apply", preset_apply),
    ("style.preset.list", presets),
    ("style.ramp.list", ramps),
    ("style.raster.get", raster_get),
    ("style.raster.set", raster_set),
    ("style.simple.get", simple_get),
    ("style.simple.set", simple_set),
    ("style.sql.check", sql_check),
    ("style.sql_helper.list", sql_helpers),
    ("style.swatch.list", swatches),
    ("style.symbol_default.get", symbol_default),
];

#[cfg(test)]
pub(in crate::capabilities) mod tests;

#[cfg(test)]
mod full_validation_tests;
