use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};
use carto_core::art::clipboard::ArtworkClipboard;

fn copy(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let ids: Vec<String> = a.get("art_ids")?;
    let data = s.art_clipboard_inspect(&ids)?;
    Ok(Reply::value(
        result_json(&data)?,
        format!("Copied {} artwork item(s)", data.items.len()),
    ))
}

fn paste(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let page = a.str("page_id")?;
    let payload: ArtworkClipboard = a.get("payload")?;
    let in_place = a.opt_bool("in_place")?.unwrap_or(false);
    let ids = s.art_clipboard_paste(&page, &serde_json::to_string(&payload)?, in_place)?;
    Ok(Reply::value(
        result_json(&ids)?,
        format!("Pasted {} artwork item(s)", ids.len()),
    ))
}

pub(super) const HANDLERS: &[(&str, Handler)] =
    &[("art.clipboard.get", copy), ("art.clipboard.apply", paste)];
