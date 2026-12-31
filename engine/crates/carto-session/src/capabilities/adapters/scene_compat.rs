use crate::{
    Session, SessionError,
    capabilities::registry::{Arguments, Handler, Reply, result_json},
};
pub(super) const HANDLERS: &[(&str, Handler)] = &[("terrain.scene.check_compatibility", check)];

fn check(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let read = s.scene_compatibility(&args.str("document_id")?, args.u64("expected_revision")?)?;
    let report = read.verify()?;
    read.check_origin(s)?;
    Ok(Reply::value(
        result_json(&report)?,
        "Offline scene compatibility",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::conformance::assert_inspect_matches;
    #[test]
    fn compatibility_check_is_read_only() {
        let mut s = Session::new("Guide");
        let id = s.document_id().to_string();
        let revision = s.revision();
        let report = s
            .scene_compatibility(&id, revision)
            .unwrap()
            .verify()
            .unwrap();
        assert!(report.verified);
        assert_inspect_matches(
            &mut s,
            "terrain.scene.check_compatibility",
            serde_json::json!({"document_id":id,"expected_revision":revision}),
            result_json(&report).unwrap(),
        );
        assert!(s.scene_compatibility(&id, revision + 1).is_err());
        assert!(s.scene_compatibility("another-document", revision).is_err());
    }
}
