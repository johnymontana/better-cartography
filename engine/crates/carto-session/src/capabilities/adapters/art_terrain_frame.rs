use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError, terrain_frame::TerrainFrameSpec};

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.terrain_frame.add", add),
    ("art.terrain_frame.get", get),
    ("art.terrain_frame.set", set),
];

fn add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let [x, y] = a.get::<[f64; 2]>("at_pt")?;
    let [width, height] = a.get::<[f64; 2]>("size_pt")?;
    let frame = TerrainFrameSpec {
        x,
        y,
        width,
        height,
        scene_id: a.str("scene_id")?,
        view_id: a.str("view_id")?,
        copy_map_id: a.opt_str("copy_map_id")?,
    };
    let info = s.add_terrain_frame(&a.str("page_id")?, frame, a.u64("expected_revision")?)?;
    Ok(Reply::value(result_json(&info)?, "Added terrain frame"))
}

fn get(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let info = s.terrain_frame(&a.str("art_id")?)?;
    Ok(Reply::value(result_json(&info)?, "Terrain frame"))
}

fn set(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let camera = a.opt("camera_override")?;
    if camera.is_some() == a.opt_bool("inherit")?.unwrap_or(false) {
        return Err(a.refuse(
            "camera_override",
            "conflict",
            "Supply either a complete camera or inherit=true.".into(),
        ));
    }
    let before = s.revision();
    let info = s.set_terrain_frame(
        &a.str("art_id")?,
        &a.str("scene_id")?,
        &a.str("view_id")?,
        camera,
        a.u64("expected_revision")?,
    )?;
    Ok(Reply::value(
        result_json(&info)?,
        if info.revision == before {
            "Terrain frame unchanged"
        } else {
            "Updated terrain frame"
        },
    ))
}
