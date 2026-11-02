//! `feature.override.*` (#876): each handler adapts its arguments to one
//! `Session` feature-override method; edits run as the agent's
//! (`EditIntent::Capability`), so live region constraints apply.

use carto_core::Color;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::constraint_edits::EditIntent;
use crate::{FeatureOverrideField, FeatureOverridePatch, Session, SessionError};

fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let layer = a.layer_id("layer_id")?;
    let key = a.str("key")?;
    let frame = a.opt_str("frame_id")?;
    let report = s.feature_override_get(&layer, &key, frame.as_deref())?;
    let summary = format!("Feature “{key}” in scope {}", report.scope);
    Ok(Reply::value(result_json(&report)?, summary))
}

fn list(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let layer = a.layer_id("layer_id")?;
    let list = s.feature_override_list(&layer)?;
    let summary = format!("{} feature override(s)", list.overrides.len());
    Ok(Reply::value(result_json(&list)?, summary))
}

fn set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let layer = a.layer_id("layer_id")?;
    let key = a.str("key")?;
    let frame = a.opt_str("frame_id")?;
    let patch = FeatureOverridePatch {
        fill: a.opt::<Color>("fill")?,
        stroke: a.opt::<Color>("stroke")?,
        hidden: a.opt_bool("hidden")?,
        offset_pt: a.opt::<[f64; 2]>("offset_pt")?,
        clear: a
            .opt::<Vec<FeatureOverrideField>>("clear")?
            .unwrap_or_default(),
    };
    let edit = s.feature_override_set_for(
        &layer,
        &key,
        frame.as_deref(),
        patch,
        EditIntent::Capability,
    )?;
    let summary = if edit.changed {
        format!("Feature “{key}” overridden")
    } else {
        format!("Feature “{key}” unchanged")
    };
    Ok(Reply::value(result_json(&edit)?, summary))
}

fn remove(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let layer = a.layer_id("layer_id")?;
    let key = a.str("key")?;
    let frame = a.opt_str("frame_id")?;
    let edit =
        s.feature_override_remove_for(&layer, &key, frame.as_deref(), EditIntent::Capability)?;
    let summary = if edit.changed {
        format!("Feature “{key}” back to its rule")
    } else {
        format!("Feature “{key}” had no override")
    };
    Ok(Reply::value(result_json(&edit)?, summary))
}

fn geometry_get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let layer = a.layer_id("layer_id")?;
    let key = a.str("key")?;
    let frame = a.opt_str("frame_id")?;
    let report = s.feature_geometry_get(&layer, &key, frame.as_deref())?;
    Ok(Reply::value(
        result_json(&report)?,
        format!("Source nodes of {key} in {}", report.scope),
    ))
}

fn geometry_set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let path = a.get("path")?;
    geometry_edit(s, a, Some(path))
}

fn geometry_remove(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    geometry_edit(s, a, None)
}

fn geometry_edit(
    s: &mut Session,
    a: &mut Arguments,
    path: Option<carto_core::feature_override::SourcePath>,
) -> Result<Reply, SessionError> {
    let layer = a.layer_id("layer_id")?;
    let key = a.str("key")?;
    let frame = a.opt_str("frame_id")?;
    let edit = crate::FeatureGeometryEdit {
        document_id: a.str("document_id")?,
        revision: a.get("expected_revision")?,
        base_hash: a.str("base_hash")?,
        path,
    };
    let result =
        s.feature_geometry_edit_for(&layer, &key, frame.as_deref(), edit, EditIntent::Capability)?;
    Ok(Reply::value(
        result_json(&result)?,
        format!("Representation geometry of {key} in {}", result.scope),
    ))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("feature.override_geometry.get", geometry_get),
    ("feature.override_geometry.set", geometry_set),
    ("feature.override_geometry.remove", geometry_remove),
    ("feature.override.get", get),
    ("feature.override.list", list),
    ("feature.override.set", set),
    ("feature.override.remove", remove),
];
