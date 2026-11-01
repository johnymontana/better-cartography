//! `art.font_report.get`, `art.text.set_family` and `art.text_outline.add`
//! (#862): each handler adapts its arguments to one `Session` font method.

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::invoke::Outcome;
use crate::{FontReplaceSpec, FontStatus, Session, SessionError};

fn report(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let report = s.font_report();
    let count = |status| report.fonts.iter().filter(|f| f.status == status).count();
    let summary = format!(
        "{} font(s) in {} text(s): {} substituted, {} with missing glyphs, {} with fallback runs{}",
        report.fonts.len() + report.truncated_fonts,
        report.text_count,
        count(FontStatus::Substituted),
        count(FontStatus::MissingGlyphs),
        count(FontStatus::Fallback),
        match report.truncated_fonts {
            0 => String::new(),
            n => format!(" ({n} more font(s) left out)"),
        }
    );
    Ok(Reply::value(result_json(&report)?, summary))
}

fn set_family(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let spec = FontReplaceSpec {
        from_family: a.str("from_family")?,
        to_family: a.str("to_family")?,
        page_id: a.opt_str("page_id")?,
        preview: a.opt_bool("preview")?.unwrap_or(false),
    };
    let done = s.replace_font(&spec)?;
    let n = done.texts.len() + done.truncated_texts;
    let locked = match done.locked.len() + done.truncated_locked {
        0 => String::new(),
        k => format!("; {k} locked text(s) left as they are"),
    };
    let summary = if done.preview {
        format!(
            "Preview: {n} text(s) would be set in “{}” instead of “{}”{locked}; nothing changed",
            done.to_family, done.from_family
        )
    } else {
        format!(
            "{n} text(s) set in “{}” instead of “{}”{locked}",
            done.to_family, done.from_family
        )
    };
    let result = result_json(&done)?;
    if done.preview {
        // A preview commits nothing, yet its result is the answer: success
        // at the unchanged revision, not `unchanged`.
        return Ok(Reply::Outcome(Outcome::Success {
            revision: s.revision(),
            result,
            summary,
        }));
    }
    Ok(Reply::value(result, summary))
}

fn outline(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let ids: Vec<String> = a.get("art_ids")?;
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let done = s.outline_text(&ids)?;
    let summary = format!(
        "Outlined {} text(s); each text is hidden under its outlines",
        done.outlined.len()
    );
    Ok(Reply::value(result_json(&done)?, summary))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.font_report.get", report),
    ("art.text.set_family", set_family),
    ("art.text_outline.add", outline),
];
