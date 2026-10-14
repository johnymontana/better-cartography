//! Fake primitive operations (#43): rows and handlers that exercise the
//! registry's validation, dispatch and every outcome shape before the
//! domain adapters land. Test-only; they never reach the manifest, and
//! production `invoke` does not find them (`Registry::with_fakes` does).

use serde_json::{Map, Value, json};

use super::prelude::*;
use super::registry::{Arguments, Handler, Reply};
use crate::invoke::Outcome;
use crate::{Session, SessionError};

pub(crate) const JOB_ID: &str = "00000000-0000-4000-8000-00000000f00b";

const fn fake(
    id: &'static str,
    kind: Kind,
    effect: Effect,
    arguments: &'static [Parameter],
    prerequisites: &'static [Prerequisite],
) -> Capability {
    Capability {
        id,
        version: 1,
        domain: Domain::Agent,
        kind,
        summary: "A fake primitive for registry tests.",
        arguments,
        result: ValueType::Object {
            doc: "Whatever the fake returns.",
        },
        availability: Availability::Implemented,
        effect,
        prerequisites,
        cancellable: matches!(kind, Kind::Job),
        undoable: matches!(effect, Effect::ReversibleEdit),
        owner: "#43",
        tests: &["registry_run_dispatches_one_level_only"],
        bindings: Bindings::NONE,
    }
}

/// One argument of every value type, and every unit.
const ECHO_ARGS: &[Parameter] = &[
    arg("text", ValueType::String, Unit::None, "Required text."),
    opt("page_width", ValueType::Integer, Unit::Pixels, "Pixels."),
    opt("size_pt", ValueType::Number, Unit::Points, "Points."),
    opt("width_mm", ValueType::Number, Unit::Millimetres, "mm."),
    opt("dpi", ValueType::Number, Unit::Dpi, "DPI."),
    opt("x", ValueType::Number, Unit::MapUnits, "Map units."),
    opt(
        "degrees",
        ValueType::Array {
            of: &ValueType::Number,
        },
        Unit::Degrees,
        "Degrees.",
    ),
    opt("metres", ValueType::Number, Unit::Metres, "m."),
    opt("feet", ValueType::Number, Unit::InternationalFeet, "ft."),
    opt("us_feet", ValueType::Number, Unit::UsSurveyFeet, "US ft."),
    opt("scale", ValueType::Number, Unit::ScaleDenominator, "1:N."),
    opt("fraction", ValueType::Number, Unit::Fraction, "0 to 1."),
    opt("size", ValueType::Integer, Unit::Bytes, "Bytes."),
    opt("seconds", ValueType::Number, Unit::Seconds, "s."),
    opt("zoom", ValueType::Integer, Unit::ZoomLevel, "Zoom."),
    opt("flag", ValueType::Boolean, Unit::None, "A flag."),
    opt("color", ValueType::Color, Unit::None, "A colour."),
    opt("path", ValueType::Path, Unit::None, "A path."),
    opt("url", ValueType::Url, Unit::None, "A URL."),
    opt("crs", ValueType::Crs, Unit::None, "A CRS."),
    opt("layer", ValueType::LayerId, Unit::None, "A layer id."),
    opt("feature", ValueType::FeatureId, Unit::None, "A feature id."),
    opt("node", ValueType::NodeId, Unit::None, "A node id."),
    opt("preset", ValueType::PresetId, Unit::None, "A preset."),
    opt("sql", ValueType::Sql, Unit::None, "SQL."),
    opt("blob", ValueType::Bytes, Unit::None, "Bytes."),
    opt(
        "extent",
        ValueType::Json {
            schema: "project.schema.json#/$defs/Bbox",
        },
        Unit::MapUnits,
        "An extent.",
    ),
    opt(
        "choice",
        ValueType::Enum {
            values: &["a", "b"],
        },
        Unit::None,
        "A choice.",
    ),
    opt(
        "record",
        ValueType::Object { doc: "Anything." },
        Unit::None,
        "A record.",
    ),
];

pub(crate) const ROWS: &[Capability] = &[
    fake(
        "agent.fake_approval.set",
        Kind::Action,
        Effect::StagedDestructiveEdit,
        &[],
        &[],
    ),
    fake(
        "agent.fake_cancel.run",
        Kind::Job,
        Effect::Inspect,
        &[],
        &[],
    ),
    fake(
        "agent.fake_crs.set",
        Kind::Action,
        Effect::ReversibleEdit,
        &[arg("crs", ValueType::Crs, Unit::None, "The map CRS.")],
        &[],
    ),
    fake(
        "agent.fake_database.get",
        Kind::Inspect,
        Effect::Inspect,
        &[],
        &[Prerequisite::Database],
    ),
    fake(
        "agent.fake_echo.get",
        Kind::Inspect,
        Effect::Inspect,
        ECHO_ARGS,
        &[],
    ),
    fake(
        "agent.fake_input.get",
        Kind::Inspect,
        Effect::Inspect,
        &[],
        &[],
    ),
    fake(
        "agent.fake_job.run",
        Kind::Job,
        Effect::Inspect,
        &[opt(
            "progress",
            ValueType::Boolean,
            Unit::None,
            "Report progress instead of the start.",
        )],
        &[],
    ),
    fake(
        "agent.fake_target.set",
        Kind::Action,
        Effect::ReversibleEdit,
        &[LAYER],
        &[],
    ),
    // #322's policy classes, over real engine calls where one exists.
    fake(
        "agent.fake_remove.remove",
        Kind::Action,
        Effect::StagedDestructiveEdit,
        &[LAYER],
        &[Prerequisite::Unlocked],
    ),
    fake(
        "agent.fake_export.run",
        Kind::Action,
        Effect::FileOverwrite,
        &[arg(
            "path",
            ValueType::Path,
            Unit::None,
            "The file written.",
        )],
        &[Prerequisite::FileWrite],
    ),
    fake(
        "agent.fake_download.add",
        Kind::Action,
        Effect::Download,
        &[
            arg("url", ValueType::Url, Unit::None, "The source."),
            opt("bytes", ValueType::Integer, Unit::Bytes, "Its size."),
        ],
        &[Prerequisite::Network],
    ),
    fake(
        "agent.fake_setting.set",
        Kind::Action,
        Effect::SettingsChange,
        &[arg("value", ValueType::String, Unit::None, "The setting.")],
        &[],
    ),
    fake(
        "agent.fake_lock.set",
        Kind::Action,
        Effect::ReversibleEdit,
        &[
            LAYER,
            arg("locked", ValueType::Boolean, Unit::None, "Lock it."),
        ],
        &[Prerequisite::UserConsent],
    ),
];

pub(crate) fn find(id: &str) -> Option<&'static Capability> {
    ROWS.iter().find(|r| r.id == id)
}

fn echo(_: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let mut out = Map::new();
    for p in ECHO_ARGS {
        if let Some(v) = args.json(p.name) {
            out.insert(p.name.into(), v);
        }
    }
    Ok(Reply::value(Value::Object(out), "Echo"))
}

fn crs(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let crs = args.str("crs")?;
    let changed = s.set_crs(&crs)?;
    Ok(Reply::value(changed, format!("Map CRS {crs}")))
}

fn target(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    Ok(Reply::value(s.layer_revision(&id)?, "Target"))
}

fn input(_: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::Outcome(Outcome::NeedsInput {
        field: "layer_id".into(),
        question: "Which layer named Rivers?".into(),
    }))
}

fn cancel(_: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Err(SessionError::Cancelled)
}

/// A job whose id is the caller's idempotency key when one was given, so
/// that tests see the key reach a handler (as #497 maps it to
/// `JobRequest.idempotency_key`).
fn job(_: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let job_id = args.idempotency_key().unwrap_or(JOB_ID).to_string();
    Ok(Reply::Outcome(
        if args.opt_bool("progress")? == Some(true) {
            Outcome::JobProgress {
                job_id,
                stage: "tiles".into(),
                done: 12,
                total: None,
            }
        } else {
            Outcome::JobStarted {
                job_id,
                kind: "agent.fake_job.run".into(),
            }
        },
    ))
}

/// Runs only once approved: the policy stages it (#322).
fn approval(_: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(true, "Approved"))
}

fn remove(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    s.remove_layer(&id)?;
    Ok(Reply::value(true, "Removed"))
}

/// Writes nothing (only the policy's handling of the path is under test),
/// and fails while the path's directory does not exist, so that a test can
/// fail a call and retry it at the same revision.
fn export(_: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let path = args.str("path")?;
    let parent = std::path::Path::new(&path).parent();
    if !parent.is_some_and(std::path::Path::is_dir) {
        return Err(SessionError::Other(format!("no directory for {path}")));
    }
    Ok(Reply::value(path, "Exported"))
}

/// Contacts nothing: only the policy's handling of the URL is under test.
fn download(_: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let url = args.str("url")?;
    let bytes = args.opt_u64("bytes")?;
    Ok(Reply::value(
        json!({"url": url, "bytes": bytes}),
        "Downloaded",
    ))
}

fn setting(_: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(args.str("value")?, "Set"))
}

fn lock(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let id = args.layer_id("layer_id")?;
    let locked = args.bool("locked")?;
    Ok(Reply::value(s.set_layer_locked(&id, locked)?, "Lock"))
}

fn database(_: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(json!(null), "Database"))
}

pub(crate) const HANDLERS: &[(&str, Handler)] = &[
    ("agent.fake_approval.set", approval),
    ("agent.fake_cancel.run", cancel),
    ("agent.fake_crs.set", crs),
    ("agent.fake_database.get", database),
    ("agent.fake_echo.get", echo),
    ("agent.fake_input.get", input),
    ("agent.fake_job.run", job),
    ("agent.fake_target.set", target),
    ("agent.fake_remove.remove", remove),
    ("agent.fake_export.run", export),
    ("agent.fake_download.add", download),
    ("agent.fake_setting.set", setting),
    ("agent.fake_lock.set", lock),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::conformance;

    #[test]
    fn fake_rows_follow_the_row_rules_and_stay_out_of_the_manifest() {
        let mut problems = Vec::new();
        for row in ROWS {
            super::super::row_problems(row, &mut problems);
            assert!(super::super::find(row.id).is_none(), "{} leaked", row.id);
        }
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[test]
    fn the_echo_reads_and_returns_every_argument() {
        let mut s = Session::new("Echo");
        let row = find("agent.fake_echo.get").unwrap();
        let full = super::super::registry::tests::full_example(row);
        conformance::assert_reads_every_argument(&mut s, row.id, full.clone());
        conformance::assert_inspect_matches(&mut s, row.id, full.clone(), full);
    }
}
