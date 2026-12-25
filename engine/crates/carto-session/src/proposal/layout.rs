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
