//! The Layout workspace in the shared context (#911): the page the host
//! shows ([`PageCard`]), the selected artwork with its kind, lock, text
//! range and frame ([`ArtSelectionCard`]), and the page's map frames with
//! their resolved scale and what is linked to them ([`FrameCard`]).
//!
//! Like the rest of the context these are read on demand from the project
//! and the last host context, never stored, and they commit nothing. A
//! document without pages has none of them, and its snapshot and project
//! card print exactly as before. The card lists at most [`MAX_CARD_ART`]
//! selected items and frames; the rest are paged by `agent.context.list
//! section=art` and `section=frames`, each recorded in `omitted`.

use carto_core::Project;
use carto_core::art::{ArtId, ArtKind, PageId, group};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{ContextSnapshot, HostContext, Omitted, TextRangeRef};
use crate::{FrameScalePolicy, Session, SessionError};

/// The selected items, and the frames, the project card lists before it
/// pages the rest.
pub const MAX_CARD_ART: usize = 12;
/// The longest text preview, in characters, an ellipsis included.
const PREVIEW_CHARS: usize = 80;

/// The page the host shows, as the context reports it (#911).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PageCard {
    pub id: String,
    pub name: String,
    /// Zero-based position among the pages.
    pub index: usize,
    /// How many pages the document has.
    pub page_count: usize,
    /// `[width, height]` of the trim box, in points.
    pub size_pt: [f64; 2],
    /// `[top, right, bottom, left]`, in points.
    pub margins_pt: [f64; 4],
    pub bleed_pt: f64,
    /// The page's top-level items (`art.tree.list` lists them all).
    pub item_count: usize,
    /// The host named it (`active_page_id`). Otherwise it is the page of
    /// the first selected item, or the first page.
    pub active: bool,
}

/// One selected artwork node, as the context reports it (#911).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ArtSelectionCard {
    pub id: String,
    pub name: String,
    /// The kind as an Undo label names it: `text`, `map frame`, `group`, ….
    pub kind: String,
    pub page_id: String,
    /// The group it is in; none at the page's top level.
    pub parent_id: Option<String>,
    /// `[min_x, min_y, max_x, max_y]` on the page, in points, as
    /// `art.node.get` reports it.
    pub bounds_pt: [f64; 4],
    /// It and every group it is in are visible.
    pub visible: bool,
    /// It or a group it is in is locked: every edit but unlocking is
    /// refused.
    pub locked: bool,
    /// The locked group that holds it, when it is not locked itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_holder_id: Option<String>,
    /// The map frame it is (a frame) or measures (a scale bar).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_id: Option<String>,
    /// The N of 1 : N of that frame, as resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_denominator: Option<f64>,
    /// A text's content, at most 80 characters (an ellipsis ends a longer
    /// one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_preview: Option<String>,
    /// A text's length in Unicode scalar values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_chars: Option<usize>,
    /// The host's selected text range, when it is in this node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_range: Option<TextRangeRef>,
    /// The characters of `text_range`, at most 80.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_text: Option<String>,
}

/// Artwork linked to a map frame: a scale bar measuring it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FrameLink {
    pub id: String,
    pub name: String,
    pub kind: String,
}

/// A map frame of the page, as `art.frame.get` resolves it (#911).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FrameCard {
    pub id: String,
    pub name: String,
    pub page_id: String,
    /// The N of 1 : N the frame shows, as resolved: its own under a fixed
    /// scale, the fitting one under `fit_extent`.
    pub scale_denominator: f64,
    pub scale_policy: FrameScalePolicy,
    /// The CRS the map is drawn in.
    pub crs: String,
    /// `[min_x, min_y, max_x, max_y]` in `crs` of the map the box shows.
    pub extent: [f64; 4],
    pub units_per_point: f64,
    /// The artwork linked to it, in `art.tree.list` order.
    pub links: Vec<FrameLink>,
}

pub(super) fn page_exists(project: &Project, id: &str) -> bool {
    id.parse::<PageId>()
        .ok()
        .and_then(|id| project.page(id))
        .is_some()
}

/// The content of text node `id`; `None` for another kind or no node.
fn text_content<'a>(project: &'a Project, id: &str) -> Option<&'a str> {
    match &project.art(id.parse::<ArtId>().ok()?)?.kind {
        ArtKind::Text { content, .. } => Some(content),
        _ => None,
    }
}

/// The range names a text node that holds it.
pub(super) fn text_range_fits(project: &Project, range: &TextRangeRef) -> bool {
    text_content(project, &range.art_id)
        .is_some_and(|c| range.start <= range.end && range.end <= c.chars().count())
}

/// Why a pushed text range is refused: reversed, in a node that is not a
/// text, or past the text's end. A range in a node that does not exist is
/// not refused; it is dropped, as selected ids of removed nodes are.
pub(super) fn text_range_problem(project: &Project, range: &TextRangeRef) -> Option<String> {
    if range.start > range.end {
        return Some(format!(
            "selected_text_range: start {} is after end {}",
            range.start, range.end
        ));
    }
    let node = project.art(range.art_id.parse::<ArtId>().ok()?)?;
    let ArtKind::Text { content, .. } = &node.kind else {
        return Some(format!(
            "selected_text_range: artwork {} is a {}, not a text",
            range.art_id,
            node.kind.noun()
        ));
    };
    let len = content.chars().count();
    (range.end > len).then(|| {
        format!(
            "selected_text_range: end {} is past the {len} characters of text {}",
            range.end, range.art_id
        )
    })
}

/// At most [`PREVIEW_CHARS`] characters of `s`, an ellipsis ending a
/// longer one.
fn preview(s: &str) -> String {
    if s.chars().count() <= PREVIEW_CHARS {
        return s.to_string();
    }
    let mut out: String = s.chars().take(PREVIEW_CHARS - 1).collect();
    out.push('…');
    out
}

/// `s` as a JSON string: quoted, its quotes and line breaks escaped.
fn quoted(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

fn named(name: &str, id: &str) -> String {
    if name.is_empty() {
        format!("({id})")
    } else {
        format!("{name} ({id})")
    }
}

impl Session {
    /// The page the host shows, else the page of the first selected item,
    /// else the first; `None` without pages.
    pub(super) fn page_card(&self, host: Option<&HostContext>) -> Option<PageCard> {
        let pages = self.page_list();
        let position = |page: PageId| pages.iter().position(|p| p.id == page);
        let active = host
            .and_then(|h| h.active_page_id.as_deref())
            .and_then(|id| id.parse::<PageId>().ok())
            .and_then(position);
        let of_selection = || {
            host?.selected_art_ids.iter().find_map(|id| {
                let at = self.project.art_location(id.parse::<ArtId>().ok()?)?;
                position(at.page)
            })
        };
        let index = match active {
            Some(i) => i,
            None => of_selection().or((!pages.is_empty()).then_some(0))?,
        };
        let page = &pages[index];
        Some(PageCard {
            id: page.id.to_string(),
            name: page.name.clone(),
            index,
            page_count: pages.len(),
            size_pt: page.size_pt,
            margins_pt: page.margins_pt,
            bleed_pt: page.bleed_pt,
            item_count: page.item_count,
            active: active.is_some(),
        })
    }

    /// The host's selected artwork, in its order: of page `page` only when
    /// given. Ids whose node is gone are left out.
    pub(super) fn art_selection_cards(
        &self,
        host: Option<&HostContext>,
        page: Option<PageId>,
    ) -> Vec<ArtSelectionCard> {
        let Some(host) = host else {
            return Vec::new();
        };
        host.selected_art_ids
            .iter()
            .filter_map(|id| self.art_selection_card(id, host.selected_text_range.as_ref()))
            .filter(|card| page.is_none_or(|p| card.page_id == p.to_string()))
            .collect()
    }

    fn art_selection_card(
        &self,
        id: &str,
        range: Option<&TextRangeRef>,
    ) -> Option<ArtSelectionCard> {
        let record = self.art_get(id).ok()?;
        let art = record.node.id;
        let holder = self.project.effective_lock(art);
        let frame_id = match &record.node.kind {
            ArtKind::Frame { .. } => Some(art),
            kind => kind.linked_frame(),
        };
        let scale_denominator = frame_id
            .and_then(|f| self.frame_get(&f.to_string()).ok())
            .map(|f| f.scale_denominator);
        let mut card = ArtSelectionCard {
            id: art.to_string(),
            name: record.node.name.clone(),
            kind: record.node.kind.noun().to_string(),
            page_id: record.page_id.to_string(),
            parent_id: record.parent_id.map(|p| p.to_string()),
            bounds_pt: record.bounds_pt,
            visible: self.project.effectively_visible(art),
            locked: holder.is_some(),
            lock_holder_id: holder.filter(|h| h.id != art).map(|h| h.id.to_string()),
            frame_id: frame_id.map(|f| f.to_string()),
            scale_denominator,
            content_preview: None,
            content_chars: None,
            text_range: None,
            selected_text: None,
        };
        if let ArtKind::Text { content, .. } = &record.node.kind {
            card.content_preview = Some(preview(content));
            card.content_chars = Some(content.chars().count());
            if let Some(r) = range.filter(|r| {
                r.art_id.parse::<ArtId>().ok() == Some(art) && text_range_fits(&self.project, r)
            }) {
                let selected: String = content
                    .chars()
                    .skip(r.start)
                    .take(r.end - r.start)
                    .collect();
                card.selected_text = Some(preview(&selected));
                card.text_range = Some(r.clone());
            }
        }
        Some(card)
    }

    /// The map frames of `page`, in `art.tree.list` order (groups' included),
    /// each with the artwork linked to it.
    pub(super) fn frame_cards(&self, page: PageId) -> Vec<FrameCard> {
        let Some(p) = self.project.page(page) else {
            return Vec::new();
        };
        let nodes = group::all_nodes(&p.items);
        nodes
            .iter()
            .filter(|n| matches!(n.kind, ArtKind::Frame { .. }))
            .filter_map(|n| {
                let f = self.frame_get(&n.id.to_string()).ok()?;
                let links = nodes
                    .iter()
                    .filter(|l| l.kind.linked_frame() == Some(n.id))
                    .map(|l| FrameLink {
                        id: l.id.to_string(),
                        name: l.name.clone(),
                        kind: l.kind.noun().to_string(),
                    })
                    .collect();
                Some(FrameCard {
                    id: n.id.to_string(),
                    name: n.name.clone(),
                    page_id: page.to_string(),
                    scale_denominator: f.scale_denominator,
                    scale_policy: f.scale_policy,
                    crs: f.crs,
                    extent: f.extent,
                    units_per_point: f.units_per_point,
                    links,
                })
            })
            .collect()
    }

    /// The page of `page_id`, else the card's; `None` without pages.
    pub(super) fn context_page_id(
        &self,
        page_id: Option<&str>,
    ) -> Result<Option<PageId>, SessionError> {
        match page_id {
            Some(id) => self.existing_page(id).map(Some),
            None => Ok(self
                .page_card(self.context.host.as_ref())
                .and_then(|p| p.id.parse().ok())),
        }
    }
}

impl Session {
    /// The card's `## Page` section of `snap`, never shortened but for the
    /// selected items and frames past [`MAX_CARD_ART`], which are paged and
    /// recorded as omitted; `None` without pages.
    pub(super) fn page_section(&self, snap: &ContextSnapshot) -> Option<(String, Vec<Omitted>)> {
        let page = snap.page.as_ref()?;
        let mut lines = vec!["## Page".to_string()];
        let mut omitted = Vec::new();
        let [w, h] = page.size_pt;
        let m = page.margins_pt;
        lines.push(format!(
            "{} {} {} of {}; {}x{} pt; margins [{}, {}, {}, {}] pt; bleed {} pt; {} items",
            if page.active { "active page" } else { "page" },
            named(&page.name, &page.id),
            page.index + 1,
            page.page_count,
            super::short(w),
            super::short(h),
            super::short(m[0]),
            super::short(m[1]),
            super::short(m[2]),
            super::short(m[3]),
            super::short(page.bleed_pt),
            page.item_count
        ));
        let names = |id: &str| -> String {
            id.parse::<ArtId>()
                .ok()
                .and_then(|a| self.project.art(a))
                .map(|n| n.name.clone())
                .unwrap_or_default()
        };
        let mut more = |section: &str, shown: usize, total: usize, lines: &mut Vec<String>| {
            if total <= shown {
                return;
            }
            let next = format!(
                "agent.context.list section={section} page_id={} page=2 page_size={shown}",
                page.id
            );
            lines.push(format!("... {} more: {next}", total - shown));
            omitted.push(Omitted {
                section: section.into(),
                shown,
                total,
                next,
            });
        };
        let on_page: Vec<&ArtSelectionCard> = snap
            .selection
            .art
            .iter()
            .filter(|a| a.page_id == page.id)
            .collect();
        lines.push(format!("selected art ({}):", on_page.len()));
        for a in on_page.iter().take(MAX_CARD_ART) {
            lines.push(art_line(a, &names));
        }
        more("art", MAX_CARD_ART, on_page.len(), &mut lines);
        let elsewhere = snap.selection.art.len() - on_page.len();
        if elsewhere > 0 {
            lines.push(format!(
                "{elsewhere} selected on other pages: agent.context.list section=art"
            ));
        }
        lines.push(format!("frames ({}):", snap.frames.len()));
        for f in snap.frames.iter().take(MAX_CARD_ART) {
            let mut line = format!(
                "- {} scale 1:{}{}, {}",
                named(&f.name, &f.id),
                f.scale_denominator.round(),
                match f.scale_policy {
                    FrameScalePolicy::Fixed => "",
                    FrameScalePolicy::FitExtent => " (fit extent)",
                },
                f.crs
            );
            for l in &f.links {
                line.push_str(&format!("; {} {}", l.kind, named(&l.name, &l.id)));
            }
            lines.push(line);
        }
        more("frames", MAX_CARD_ART, snap.frames.len(), &mut lines);
        Some((lines.join("\n"), omitted))
    }
}

/// One selected item on the card: kind, name and id, then hidden, lock,
/// frame scale, text range and content.
fn art_line(a: &ArtSelectionCard, names: &impl Fn(&str) -> String) -> String {
    let mut flags: Vec<String> = Vec::new();
    if !a.visible {
        flags.push("hidden".into());
    }
    match &a.lock_holder_id {
        Some(holder) => flags.push(format!("locked by group {}", named(&names(holder), holder))),
        None if a.locked => flags.push("locked".into()),
        None => {}
    }
    if let (Some(frame), Some(scale)) = (&a.frame_id, a.scale_denominator) {
        if *frame == a.id {
            flags.push(format!("scale 1:{}", scale.round()));
        } else {
            flags.push(format!(
                "measures {} scale 1:{}",
                named(&names(frame), frame),
                scale.round()
            ));
        }
    }
    if let Some(r) = &a.text_range {
        flags.push(format!(
            "text range {}..{} {}",
            r.start,
            r.end,
            quoted(a.selected_text.as_deref().unwrap_or_default())
        ));
    }
    if let Some(content) = &a.content_preview {
        flags.push(format!("content {}", quoted(content)));
    }
    let mut line = format!("- {} {}", a.kind, named(&a.name, &a.id));
    if !flags.is_empty() {
        line.push_str(", ");
        line.push_str(&flags.join(", "));
    }
    line
}
