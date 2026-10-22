//! Shared view and projection adapters (#628), with bounded inspection.
use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Bbox, Session, SessionError};
use base64::Engine as _;
use serde_json::Value;

fn dimensions(args: &mut Arguments, max: u32) -> Result<(u32, u32), SessionError> {
    let width: u32 = args.get("width")?;
    let height: u32 = args.get("height")?;
    for (name, value) in [("width", width), ("height", height)] {
        if value == 0 || value > max {
            return Err(args.refuse(name, "range", format!("{name} must be between 1 and {max}")));
        }
    }
    Ok((width, height))
}
fn finite_extent(extent: Bbox) -> bool {
    extent.is_valid() && extent.width().is_finite() && extent.height().is_finite()
}
fn extent(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.view_extent())?,
        "View extent in map CRS units",
    ))
}
fn set_extent(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let extent: Bbox = args.get("extent")?;
    if !finite_extent(extent) {
        return Err(args.refuse(
            "extent",
            "range",
            "extent must have finite increasing bounds and finite dimensions".into(),
        ));
    }
    s.set_view_extent(extent)?;
    Ok(Reply::value(Value::Null, "View extent updated"))
}
fn data(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.data_extent()?)?,
        "Data extent in map CRS units",
    ))
}
fn fit_data(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(s.zoom_to_all()?, "View fitted to data"))
}
fn feature(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let ids: Vec<i64> = args.get("feature_ids")?;
    Ok(Reply::value(
        result_json(&s.features_extent(&id, &ids)?)?,
        "Feature extent in map CRS units",
    ))
}
fn fit_feature(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let ids: Vec<i64> = args.get("feature_ids")?;
    Ok(Reply::value(
        s.zoom_to_features(&id, &ids)?,
        "View fitted to features",
    ))
}
fn scale(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let (width, height) = dimensions(args, 100_000)?;
    Ok(Reply::value(
        result_json(&s.view_scale_denominator(width, height))?,
        "Map scale denominator",
    ))
}
fn hidden(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let (width, height) = dimensions(args, 100_000)?;
    Ok(Reply::value(
        result_json(&s.layers_hidden_by_scale(width, height))?,
        "Layers hidden by map scale",
    ))
}
fn fitted(_: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let extent: Bbox = args.get("extent")?;
    if !finite_extent(extent) {
        return Err(args.refuse(
            "extent",
            "range",
            "extent must have finite increasing bounds and finite dimensions".into(),
        ));
    }
    let width = args.f64("width")?;
    let height = args.f64("height")?;
    for (name, value) in [("width", width), ("height", height)] {
        if value <= 0.0 || value > 100_000.0 {
            return Err(args.refuse(
                name,
                "range",
                format!("{name} must be positive and at most 100000"),
            ));
        }
    }
    let fitted = crate::fit_extent(extent, width, height);
    if !finite_extent(fitted) {
        return Err(args.refuse(
            "width",
            "range",
            "aspect ratio produces non-finite extent bounds".into(),
        ));
    }
    Ok(Reply::value(
        result_json(&fitted)?,
        "Extent fitted to aspect ratio",
    ))
}
fn lonlat(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let bounds: carto_catalog::GeographicBounds = args.get("bounds")?;
    if !bounds.is_valid() {
        return Err(args.refuse(
            "bounds",
            "range",
            "bounds must be finite lon/lat degrees with west < east and south < north".into(),
        ));
    }
    Ok(Reply::value(
        result_json(&s.map_extent_of_lonlat(bounds)?)?,
        "Map extent of the lon/lat bounds",
    ))
}
fn crs(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(s.crs(), "Map CRS"))
}
fn set_crs(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let crs = args.str("crs")?;
    Ok(Reply::value(s.set_crs(&crs)?, "Map CRS updated"))
}
fn query(_: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let query = args.str("query")?;
    let limit = args.opt::<usize>("limit")?.unwrap_or(20);
    if !(1..=100).contains(&limit) {
        return Err(args.refuse("limit", "range", "limit must be between 1 and 100".into()));
    }
    Ok(Reply::value(
        result_json(&crate::search_crs(&query, limit))?,
        "Matching coordinate reference systems",
    ))
}
fn suggestions(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.suggest_crs()?)?,
        "Suggested coordinate reference systems",
    ))
}
fn preview(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let crs = args.str("crs")?;
    let (width, height) = dimensions(args, 1024)?;
    Ok(Reply::value(
        base64::engine::general_purpose::STANDARD.encode(s.preview_in_crs(&crs, width, height)?),
        "Projection preview PNG bytes",
    ))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("view.extent.get", extent),
    ("view.extent.set", set_extent),
    ("view.data_extent.get", data),
    ("view.extent.set_to_data", fit_data),
    ("view.feature_extent.get", feature),
    ("view.extent.set_to_features", fit_feature),
    ("view.scale.get", scale),
    ("view.scale_hidden.list", hidden),
    ("view.fitted_extent.get", fitted),
    ("view.lonlat_extent.get", lonlat),
    ("projection.crs.get", crs),
    ("projection.crs.set", set_crs),
    ("projection.crs.query", query),
    ("projection.suggestion.list", suggestions),
    ("projection.crs.preview", preview),
];
