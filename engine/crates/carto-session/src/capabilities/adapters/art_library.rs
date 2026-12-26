use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{Session, SessionError};

fn list(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let library = s.art_library_list();
    Ok(Reply::value(
        result_json(&library)?,
        format!(
            "{} symbol(s), {} graphic style(s)",
            library.symbols.len(),
            library.graphic_styles.len()
        ),
    ))
}
fn preview(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let review = s.art_library_preview(args.get("edit")?)?;
    Ok(Reply::value(
        result_json(&review)?,
        format!(
            "{} affects {} page(s)",
            review.title,
            review.affected_pages.len()
        ),
    ))
}
fn apply(s: &mut Session, args: &mut Arguments) -> Result<Reply, SessionError> {
    let result = s.art_library_apply(args.get("edit")?)?;
    Ok(Reply::value(
        result_json(&result)?,
        format!("Updated artwork on {} page(s)", result.affected_pages.len()),
    ))
}
pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("art.library.list", list),
    ("art.library.preview", preview),
    ("art.library.apply", apply),
];
