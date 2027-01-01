use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError, terrain_frame::TerrainFrameSpec};

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("page.terrain_proof.preview", proof),
    ("page.terrain_proof.export_png", export_png),
    ("page.terrain_proof.export_svg", export_svg),
    ("art.terrain_frame.add", add),
    ("art.terrain_frame.get", get),
    ("art.terrain_frame.preview_cameras", compare),
    ("art.terrain_frame.check_routes", routes),
    ("art.terrain_frame.check_labels", labels),
    ("art.terrain_frame.set_label", set_label),
    ("art.terrain_frame.set_requirements", set_requirements),
    ("art.terrain_frame.set", set),
];

fn export_png(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    use super::terrain::{existing, request_of};
    use crate::terrain_proof::{PROOF_MEMORY_BYTES, TerrainPngOptions};
    let page_id = a.str("page_id")?;
    let expected = a.u64("expected_revision")?;
    let path = std::path::PathBuf::from(a.local_path("path")?);
    let options = TerrainPngOptions {
        draft: a.get("draft")?,
        transparent: a.opt_bool("transparent")?.unwrap_or(false),
        replace: a.opt_bool("replace")?.unwrap_or(false),
        review: a.opt("review")?,
    };
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(a.refuse(
            "path",
            "destination",
            "Choose an absolute file path for the PNG.".into(),
        ));
    }
    let control = carto_terrain::TerrainReadControl::new(PROOF_MEMORY_BYTES)?;
    let snapshot =
        match s.capture_terrain_png(&page_id, expected, options, control, request_of(a))? {
            crate::Started::Existing(record) => return existing(&record),
            crate::Started::New(snapshot) => snapshot,
        };
    let prepared = snapshot.prepare(&path)?;
    let report = s.finish_terrain_png(prepared)?.publish()?;
    Ok(Reply::value(
        result_json(&report)?,
        "Exported the terrain page as a 300 ppi PNG",
    ))
}

fn export_svg(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    use super::terrain::{existing, request_of};
    use crate::terrain_proof::{PROOF_MEMORY_BYTES, TerrainSvgOptions};
    let page_id = a.str("page_id")?;
    let expected = a.u64("expected_revision")?;
    let path = std::path::PathBuf::from(a.local_path("path")?);
    let options = TerrainSvgOptions {
        draft: a.get("draft")?,
        outline_text: a.opt_bool("outline_text")?.unwrap_or(false),
        transparent: a.opt_bool("transparent")?.unwrap_or(false),
        replace: a.opt_bool("replace")?.unwrap_or(false),
        review: a.opt("review")?,
    };
    if !path.is_absolute() || path.file_name().is_none() {
        return Err(a.refuse(
            "path",
            "destination",
            "Choose an absolute file path for the SVG.".into(),
        ));
    }
    let control = carto_terrain::TerrainReadControl::new(PROOF_MEMORY_BYTES)?;
    let snapshot =
        match s.capture_terrain_svg(&page_id, expected, options, control, request_of(a))? {
            crate::Started::Existing(record) => return existing(&record),
            crate::Started::New(snapshot) => snapshot,
        };
    let prepared = snapshot.prepare(&path)?;
    let report = s.finish_terrain_svg(prepared)?.publish()?;
    Ok(Reply::value(
        result_json(&report)?,
        "Exported the terrain page as a 300 ppi SVG",
    ))
}

fn proof(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    use super::terrain::{existing, request_of};
    let control = carto_terrain::TerrainReadControl::new(crate::terrain_proof::PROOF_MEMORY_BYTES)?;
    let snapshot = match s.capture_terrain_proof(
        &a.str("page_id")?,
        a.u64("expected_revision")?,
        a.get("dpi")?,
        a.get("tile_side")?,
        control,
        request_of(a),
    )? {
        crate::Started::Existing(record) => return existing(&record),
        crate::Started::New(snapshot) => snapshot,
    };
    let job = snapshot.job_id().clone();
    let usage = s.finish_terrain_proof(snapshot.prepare()?)?.usage();
    Ok(Reply::value(
        serde_json::json!({"job_id":job.as_str(),"usage":result_json(&usage)?}),
        "Inspected a terrain draft without publishing",
    ))
}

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

fn compare(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    use super::terrain::{existing, request_of};
    let id = a.str("art_id")?;
    let targets = a.get::<Vec<String>>("feature_ids")?;
    let rev = a.u64("expected_revision")?;
    let (job, comparison) = match s.compare_terrain_frame_job(&id, &targets, rev, request_of(a))? {
        crate::Started::Existing(record) => return existing(&record),
        crate::Started::New(result) => result,
    };
    Ok(Reply::value(
        serde_json::json!({"job_id":job.as_str(), "comparison":result_json(&comparison)?}),
        format!(
            "Compared {} cameras without changing the frame",
            comparison.candidates.len()
        ),
    ))
}

fn routes(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    use super::terrain::{existing, request_of};
    let id = a.str("art_id")?;
    let targets = a.get::<Vec<String>>("feature_ids")?;
    let rev = a.u64("expected_revision")?;
    let (job, report) = match s.inspect_terrain_routes_job(&id, &targets, rev, request_of(a))? {
        crate::Started::Existing(record) => return existing(&record),
        crate::Started::New(result) => result,
    };
    let gaps = report.routes.iter().filter(|r| r.required_gap).count();
    Ok(Reply::value(
        serde_json::json!({"job_id":job.as_str(), "report":result_json(&report)?}),
        format!(
            "Inspected {} routes. {gaps} with gaps to review.",
            report.routes.len()
        ),
    ))
}

fn labels(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    use super::terrain::{existing, request_of};
    let id = a.str("art_id")?;
    let rev = a.u64("expected_revision")?;
    let (job, report) = match s.review_terrain_labels_job(&id, rev, request_of(a))? {
        crate::Started::Existing(record) => return existing(&record),
        crate::Started::New(result) => result,
    };
    Ok(Reply::value(
        serde_json::json!({"job_id":job.as_str(),"report":result_json(&report)?}),
        "Terrain label review",
    ))
}

fn set_requirements(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let before = s.revision();
    let ids = a.get::<Vec<String>>("feature_ids")?;
    let info = s.set_terrain_requirements(&a.str("art_id")?, &ids, a.u64("expected_revision")?)?;
    Ok(Reply::value(
        result_json(&info)?,
        if info.revision == before {
            "Required landmarks unchanged"
        } else {
            "Updated required landmarks"
        },
    ))
}

fn set_label(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let changed = s.set_terrain_label(
        &a.str("art_id")?,
        a.get("edit")?,
        a.u64("expected_revision")?,
    )?;
    Ok(Reply::value(
        serde_json::json!({"changed":changed,"revision":s.revision()}),
        if changed {
            "Updated terrain lettering"
        } else {
            "Terrain lettering unchanged"
        },
    ))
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
