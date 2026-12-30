//! Two complete treatments of one page. Shadows share only their private
//! read-only database. Choosing B never applies any of A's changes.
use super::*;
use crate::changeset::layout;
use crate::map_export::MapPreview;
use carto_core::art::PageId;
use carto_terrain::TerrainReadControl;

impl ProposalSpec {
    pub(super) fn all_steps(&self) -> impl Iterator<Item = &ChangeStep> {
        self.steps
            .iter()
            .chain(self.alternative_steps.iter().flatten())
    }
    pub(super) fn layout_page(&self, s: &Session) -> Result<Option<PageId>, ProposalError> {
        if self.alternative_steps.is_none()
            && !self
                .steps
                .iter()
                .any(|step| layout::supports(&step.operation))
        {
            return Ok(None);
        }
        if self
            .alternative_steps
            .as_ref()
            .is_some_and(|rows| rows.is_empty() || rows.len() > crate::changeset::MAX_STEPS)
        {
            return Err(invalid(
                "/alternative_steps",
                "Provide 1 to 64 alternative steps",
            ));
        }
        let mut page = None;
        for step in self.all_steps() {
            let id = layout::target(s, step)?;
            if page.replace(id).is_some_and(|p| p != id) {
                return Err(invalid(
                    "/steps",
                    "Both alternatives must edit the same single page",
                ));
            }
        }
        Ok(page)
    }
}

/// The shadow's database is a snapshot taken during proposal begin.
pub(super) fn shadow(s: &Session) -> Result<Session, SessionError> {
    let mut copy = s.proposal_shadow();
    if let Some(db) = &s.db {
        copy.db = Some(db.try_clone()?);
        copy.data.set(db.try_clone()?);
    }
    Ok(copy)
}

pub(super) struct PageComparison {
    page: PageId,
    before: Session,
    after: Session,
    alternative: Option<Session>,
    control: TerrainReadControl,
}

impl PageComparison {
    pub(super) fn capture(p: &ProposalSession) -> Result<Self, ProposalError> {
        Ok(Self {
            page: p.page.ok_or_else(|| invalid("/steps", "Missing page"))?,
            before: shadow(&p.before)?,
            after: shadow(&p.after)?,
            alternative: p.alternative.as_deref().map(shadow).transpose()?,
            control: p.control.terrain().clone(),
        })
    }
    pub(super) fn render(
        self,
        options: &ProposalPreviewOptions,
    ) -> Result<(MapPreview, MapPreview, Option<MapPreview>), ProposalError> {
        let render = |s: Session| {
            MapPreview::layout_page(&s, self.page, options.width, options.height, &self.control)
        };
        Ok((
            render(self.before)?,
            render(self.after)?,
            self.alternative.map(render).transpose()?,
        ))
    }
}

/// Native proof reads use the staged shadows, never the live page and never
/// the model's overview bytes. They cannot create an Apply receipt.
pub struct PageDetail {
    source: Session,
    page: PageId,
    live: AgentDocumentControl,
}

impl Session {
    pub fn capture_page_detail(
        &self,
        owner: &str,
        revision: u64,
        operation: &str,
        page: &str,
        variant: &str,
    ) -> Result<PageDetail, SessionError> {
        let invalid =
            || SessionError::Other("Review the current page and treatments again.".into());
        let live = self.agent_document_control();
        if live.is_closed()
            || live.incarnation_id().to_string() != owner
            || self.revision() != revision
        {
            return Err(invalid());
        }
        let active = self.proposals.active.as_ref().ok_or_else(invalid)?;
        let p = active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        p.check(self).map_err(|_| invalid())?;
        let id = p.page.ok_or_else(invalid)?;
        if id.to_string() != page
            || p.previewed.is_none()
            || p.record
                .as_ref()
                .is_none_or(|r| r.operation_id != operation || r.alternative_steps.is_none())
        {
            return Err(invalid());
        }
        let source = match variant {
            "Original" => &p.before,
            "A" => &p.after,
            "B" => p.alternative.as_deref().ok_or_else(invalid)?,
            _ => return Err(invalid()),
        };
        Ok(PageDetail {
            source: shadow(source)?,
            page: id,
            live,
        })
    }
}

impl PageDetail {
    /// The supplied origin is in output pixels, registered to page top left.
    /// No full-page raster is allocated. Return opaque, packed RGBA8.
    pub fn render(
        self,
        rect: [u32; 4],
        scale: f64,
        control: &TerrainReadControl,
    ) -> Result<Vec<u8>, SessionError> {
        use carto_render::raster::{SampleDepth, render_export_tile};
        let invalid =
            || SessionError::Other("Choose a smaller proof region within this page.".into());
        let [x, y, w, h] = rect;
        let [width, height] = self
            .source
            .project
            .page(self.page)
            .ok_or_else(invalid)?
            .size_pt;
        if self.live.is_closed()
            || !scale.is_finite()
            || !(0.125..=64.).contains(&scale)
            || !(1..=2048).contains(&w)
            || !(1..=2048).contains(&h)
            || f64::from(x) + f64::from(w) > (scale * width).ceil().min(16_777_216.)
            || f64::from(y) + f64::from(h) > (scale * height).ceil().min(16_777_216.)
        {
            return Err(invalid());
        }
        control.check_cancelled()?;
        let _lease = control.reserve_bytes(12 * u64::from(w) * u64::from(h))?;
        let (_, dl) = self.source.compile_canvas_page(&self.page.to_string())?;
        if !dl.warnings.is_empty() {
            return Err(SessionError::Other(dl.warnings.join(", ")));
        }
        let tile = render_export_tile(
            &dl,
            rect,
            [scale; 2],
            Some(carto_core::style::Color::WHITE),
            SampleDepth::Eight,
            control,
        )
        .map_err(|e| SessionError::Other(e.to_string()))?;
        control.check_cancelled()?;
        if self.live.is_closed() {
            return Err(invalid());
        }
        Ok(tile.rgba)
    }
}
