//! `page.*` (#837): each handler adapts its arguments to one `Session` page
//! method.

use carto_core::art::PageSize;

use crate::capabilities::registry::{Arguments, Handler, Reply, result_json};
use crate::{PagePatch, PageSpec, Session, SessionError};

fn list(s: &mut Session, _: &mut Arguments) -> Result<Reply, SessionError> {
    let pages = s.page_list();
    let summary = format!("{} page(s)", pages.len());
    Ok(Reply::value(result_json(&pages)?, summary))
}

fn add(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    // Every argument is read before any is refused, so none is dropped.
    let name = a.opt_str("name")?;
    let size = a.opt_str("size")?;
    let landscape = a.opt_bool("landscape")?.unwrap_or(false);
    let size_pt = a.opt::<[f64; 2]>("size_pt")?;
    let margins_pt = a.opt::<[f64; 4]>("margins_pt")?;
    let bleed_pt = a.opt_f64("bleed_pt")?;
    let index = a.opt::<usize>("index")?;
    let size_pt = match (size, size_pt) {
        (Some(size), None) => {
            let preset = size
                .parse::<PageSize>()
                .map_err(|e| a.refuse("size", "enum", e))?;
            preset.size_pt(landscape)
        }
        (None, Some(size_pt)) => {
            if landscape {
                return Err(a.refuse(
                    "landscape",
                    "format",
                    "landscape turns a preset size; give size_pt as [width, height]".into(),
                ));
            }
            size_pt
        }
        (Some(_), Some(_)) => {
            return Err(a.refuse("size_pt", "format", "give size or size_pt, not both".into()));
        }
        (None, None) => {
            return Err(a.refuse(
                "size",
                "missing_required",
                "give a preset size or size_pt".into(),
            ));
        }
    };
    let page = s.add_page(PageSpec {
        name,
        size_pt,
        margins_pt,
        bleed_pt,
        index,
    })?;
    let summary = format!("Added page “{}”", page.name);
    Ok(Reply::value(result_json(&page)?, summary))
}

fn setup(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("page_id")?;
    let patch: PagePatch = a.get("patch")?;
    Ok(Reply::value(s.set_page(&id, patch)?, "Page set up"))
}

fn remove(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let id = a.str("page_id")?;
    let disposition = a.opt("disposition")?;
    s.remove_page_with(&id, disposition)?;
    Ok(Reply::value(serde_json::Value::Null, "Page removed"))
}

fn duplicate(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let page = s.duplicate_page(&a.str("page_id")?, a.opt_str("name")?)?;
    Ok(Reply::value(
        result_json(&page)?,
        format!("Duplicated page as “{}”", page.name),
    ))
}

fn move_page(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    Ok(Reply::value(
        s.move_page(&a.str("page_id")?, a.get("index")?)?,
        "Page reordered",
    ))
}

fn dependencies(s: &mut Session, a: &mut Arguments) -> Result<Reply, SessionError> {
    let report = s.page_dependencies(&a.str("page_id")?)?;
    Ok(Reply::value(
        result_json(&report)?,
        format!("{} dependencies", report.dependants.len()),
    ))
}

pub(super) const HANDLERS: &[(&str, Handler)] = &[
    ("page.tree.list", list),
    ("page.tree.add_copy", duplicate),
    ("page.tree.move", move_page),
    ("page.tree.list_dependencies", dependencies),
    ("page.tree.add", add),
    ("page.setup.set", setup),
    ("page.tree.remove", remove),
];
