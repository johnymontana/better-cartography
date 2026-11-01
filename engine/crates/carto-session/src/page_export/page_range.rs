//! Page ranges (#901): the text a tester types into the page export sheet
//! or `carto page export --pages`, resolved to page ids in one place.
//!
//! `all` (any case) is every page; otherwise items separated by commas,
//! each a 1-based page number, a range `a-b` (a hyphen, an en dash or an
//! em dash; `3-1` counts down) or a page id. Duplicates pass through: the
//! export refuses a page listed twice ([`Session::prepare_pages_export`],
//! at `/page_ids`).

use super::refuse;
use crate::{Session, SessionError};

/// The dashes a range may use: `1-2`, `1–2` (U+2013), `1—2` (U+2014).
const RANGE_DASHES: [char; 3] = ['-', '\u{2013}', '\u{2014}'];

impl Session {
    /// A 1-based page number or a page id, as the page's id. A number out
    /// of range (or `0`) is a [`SessionError::Validation`] at `/pages`; an
    /// id no page has is [`SessionError::PageNotFound`].
    pub fn resolve_page(&self, text: &str) -> Result<String, SessionError> {
        let text = text.trim();
        match text.parse::<usize>() {
            Ok(n) => self.page_number(n),
            Err(_) => Ok(self.existing_page(text)?.to_string()),
        }
    }

    /// The pages `text` names, as ids in the order given; `None` for `all`
    /// (every page, in page order). See the module documentation.
    pub fn resolve_page_range(&self, text: &str) -> Result<Option<Vec<String>>, SessionError> {
        if text.trim().eq_ignore_ascii_case("all") {
            return Ok(None);
        }
        let mut ids = Vec::new();
        for item in text.split(',').map(str::trim) {
            if item.is_empty() {
                return Err(refuse(
                    "/pages",
                    format!("pages {text:?} has an empty item; use e.g. 1-2, 3,1 or all"),
                ));
            }
            let numbers = item.split_once(RANGE_DASHES).and_then(|(a, b)| {
                Some((
                    a.trim().parse::<usize>().ok()?,
                    b.trim().parse::<usize>().ok()?,
                ))
            });
            match numbers {
                Some((a, b)) => {
                    // Both ends first, so `1-99999999` is refused at once.
                    self.page_number(a)?;
                    self.page_number(b)?;
                    let range: Box<dyn Iterator<Item = usize>> = if a <= b {
                        Box::new(a..=b)
                    } else {
                        Box::new((b..=a).rev())
                    };
                    for n in range {
                        ids.push(self.page_number(n)?);
                    }
                }
                None => ids.push(self.resolve_page(item)?),
            }
        }
        Ok(Some(ids))
    }

    /// The id of the `n`-th page (1-based).
    fn page_number(&self, n: usize) -> Result<String, SessionError> {
        let pages = &self.project.pages;
        match n.checked_sub(1).and_then(|i| pages.get(i)) {
            Some(page) => Ok(page.id.to_string()),
            None => Err(refuse(
                "/pages",
                format!(
                    "there is no page {n}: the document has {} page(s)",
                    pages.len()
                ),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use carto_core::art::PageSize;

    use super::*;
    use crate::PageSpec;

    fn three_pages() -> (Session, Vec<String>) {
        let mut s = Session::new("Ranges");
        let ids = (0..3)
            .map(|_| {
                s.add_page(PageSpec {
                    name: None,
                    size_pt: PageSize::A4.size_pt(false),
                    margins_pt: None,
                    bleed_pt: None,
                    index: None,
                })
                .unwrap()
                .id
                .to_string()
            })
            .collect();
        (s, ids)
    }

    fn range_problem(error: SessionError) -> String {
        match error {
            SessionError::Validation(problems) => {
                assert_eq!(problems.len(), 1);
                assert_eq!(problems[0].path, "/pages");
                assert_eq!(problems[0].code, "range");
                problems[0].message.clone()
            }
            other => panic!("expected a validation refusal, got {other:?}"),
        }
    }

    #[test]
    fn page_ranges_resolve_numbers_ids_reversed_ranges_all_and_en_dash() {
        let (s, ids) = three_pages();
        let pick = |order: &[usize]| order.iter().map(|&i| ids[i].clone()).collect::<Vec<_>>();
        assert_eq!(s.resolve_page_range("all").unwrap(), None);
        assert_eq!(s.resolve_page_range("  ALL ").unwrap(), None);
        assert_eq!(s.resolve_page_range("1-2").unwrap(), Some(pick(&[0, 1])));
        assert_eq!(s.resolve_page_range("1–2").unwrap(), Some(pick(&[0, 1])));
        assert_eq!(
            s.resolve_page_range("1 — 3").unwrap(),
            Some(pick(&[0, 1, 2]))
        );
        assert_eq!(s.resolve_page_range("3-1").unwrap(), Some(pick(&[2, 1, 0])));
        assert_eq!(s.resolve_page_range("3, 1").unwrap(), Some(pick(&[2, 0])));
        assert_eq!(s.resolve_page_range("2-2").unwrap(), Some(pick(&[1])));
        let by_id = format!("{}, 1", ids[2]);
        assert_eq!(s.resolve_page_range(&by_id).unwrap(), Some(pick(&[2, 0])));
        assert_eq!(s.resolve_page(" 2 ").unwrap(), ids[1]);
        assert_eq!(s.resolve_page(&ids[0]).unwrap(), ids[0]);
    }

    #[test]
    fn page_ranges_refuse_out_of_range_empty_items_and_pass_duplicates_to_prepare() {
        let (s, ids) = three_pages();
        let message = range_problem(s.resolve_page_range("9").unwrap_err());
        assert_eq!(message, "there is no page 9: the document has 3 page(s)");
        let message = range_problem(s.resolve_page_range("0").unwrap_err());
        assert_eq!(message, "there is no page 0: the document has 3 page(s)");
        let message = range_problem(s.resolve_page_range("1-99999999999").unwrap_err());
        assert!(message.contains("no page 99999999999"), "{message}");
        let message = range_problem(s.resolve_page_range("1,,2").unwrap_err());
        assert!(message.contains("has an empty item"), "{message}");
        range_problem(s.resolve_page_range("").unwrap_err());
        assert!(matches!(
            s.resolve_page_range("Page 1"),
            Err(SessionError::PageNotFound(id)) if id == "Page 1"
        ));
        let unknown = uuid_like_but_absent(&ids);
        assert!(matches!(
            s.resolve_page(&unknown),
            Err(SessionError::PageNotFound(id)) if id == unknown
        ));
        // Duplicates resolve; preparing the export refuses them, once.
        let twice = s.resolve_page_range("1,1").unwrap().unwrap();
        assert_eq!(twice, vec![ids[0].clone(), ids[0].clone()]);
        let refused = s
            .prepare_pages_export(Some(&twice), &Default::default())
            .unwrap_err();
        let SessionError::Validation(problems) = refused else {
            panic!("expected a validation refusal");
        };
        assert_eq!(problems[0].path, "/page_ids");
        assert!(problems[0].message.contains("listed twice"));
    }

    /// A well-formed page id that no page of the session has.
    fn uuid_like_but_absent(ids: &[String]) -> String {
        let mut id: Vec<char> = ids[0].chars().collect();
        let last = id.last_mut().unwrap();
        *last = if *last == '0' { '1' } else { '0' };
        let id: String = id.into_iter().collect();
        assert!(!ids.contains(&id));
        id
    }
}
