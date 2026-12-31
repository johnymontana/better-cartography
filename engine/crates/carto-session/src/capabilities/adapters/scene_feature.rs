use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("terrain.scene.list_features", list),
    ("terrain.scene.set_feature", edit),
];

fn list(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        result_json(&s.scene_features(&a.str("scene_id")?)?)?,
        "Scene layers",
    ))
}
fn edit(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let changed = s.edit_scene_feature(
        &a.str("scene_id")?,
        a.get("edit")?,
        a.u64("expected_revision")?,
    )?;
    Ok(Reply::value(
        changed,
        if changed {
            "Scene layers updated"
        } else {
            "Scene layers unchanged"
        },
    ))
}
