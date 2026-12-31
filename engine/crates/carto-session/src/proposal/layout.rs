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
pub(crate) fn shadow(s: &Session) -> Result<Session, SessionError> {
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
    pub(super) fn capture(
        p: &ProposalSession,
        control: &TerrainReadControl,
    ) -> Result<Self, ProposalError> {
        Ok(Self {
            page: p.page.ok_or_else(|| invalid("/steps", "Missing page"))?,
            before: shadow(&p.before)?,
            after: shadow(&p.after)?,
            alternative: p.alternative.as_deref().map(shadow).transpose()?,
            control: control.clone(),
        })
    }
    pub(super) fn render(
        self,
        options: &ProposalPreviewOptions,
    ) -> Result<(MapPreview, MapPreview, Option<MapPreview>), ProposalError> {
        let keep_detail = self.alternative.is_some();
        let mut terrain = crate::page_export::ComparisonTerrain::default();
        let mut render = |s: Session| {
            MapPreview::layout_page(
                &s,
                self.page,
                keep_detail,
                options.width,
                options.height,
                &self.control,
                Some(&mut terrain),
            )
        };
        Ok((
            render(self.before)?,
            render(self.after)?,
            self.alternative.map(render).transpose()?,
        ))
    }
}

use carto_core::display_list::{DisplayList, Item};
use std::sync::atomic::{AtomicU64, Ordering};

/// Keep exactly the immutable IR used for the bounded overview. Detail reads
/// never re-open a raster, rebuild features, or mutate the proposal receipt.
pub(crate) struct ProofPage {
    list: Arc<DisplayList>,
    trim: [f64; 2],
    raster: bool,
    _memory: carto_terrain::TerrainMemoryReservation,
}

impl ProofPage {
    pub(crate) fn retain(
        list: Arc<DisplayList>,
        trim: [f64; 2],
        control: &TerrainReadControl,
    ) -> Option<Arc<Self>> {
        // Cap each retained scene, including its terrain pixels. The warp
        // producer already reserves their full allocation on this control.
        // ImagePixels keeps that lease alive until the last clone drops.
        // Only reserve the rest here, independently for each variant.
        const MAX: usize = 64 << 20;
        fn visit(
            items: &Vec<Item>,
            bytes: &mut usize,
            raster: &mut bool,
            leased: &mut usize,
        ) -> Option<()> {
            let path_cost = |path: &carto_core::display_list::Path| {
                path.commands.capacity() * size_of::<carto_core::display_list::PathCmd>()
            };
            *bytes = bytes.checked_add(items.capacity() * size_of::<Item>())?;
            for item in items {
                let cost = match item {
                    Item::Group(g) => {
                        visit(&g.items, bytes, raster, leased)?;
                        if let Some(m) = &g.mask {
                            visit(&m.items, bytes, raster, leased)?;
                        }
                        g.clip.as_ref().map_or(0, path_cost)
                    }
                    Item::Path(p) => path_cost(&p.path),
                    Item::Text(t) => t.text.capacity() + t.path.as_ref().map_or(0, path_cost),
                    Item::Image(i) => {
                        *raster = true;
                        if i.rgba.terrain_quality().is_some() && i.rgba.has_owner() {
                            let payload = i.rgba.len();
                            *leased = leased.checked_add(payload)?;
                            payload
                        } else {
                            i.rgba.capacity()
                        }
                    }
                };
                // Allow for per-node paint, string and metadata allocations.
                *bytes = bytes.checked_add(cost)?.checked_add(256)?;
                if *bytes > MAX {
                    return None;
                }
            }
            Some(())
        }
        let mut bytes = size_of::<DisplayList>();
        let mut raster = false;
        let mut leased = 0;
        visit(&list.root.items, &mut bytes, &mut raster, &mut leased)?;
        if let Some(mask) = &list.root.mask {
            visit(&mask.items, &mut bytes, &mut raster, &mut leased)?;
        }
        if bytes > MAX {
            return None;
        }
        let memory = control
            .reserve_bytes(bytes.checked_sub(leased)? as u64)
            .ok()?;
        Some(Arc::new(Self {
            list,
            trim,
            raster,
            _memory: memory,
        }))
    }
}

pub(super) struct ProofSet {
    pages: [Arc<ProofPage>; 3],
    generation: u64,
}
impl ProofSet {
    pub(super) fn capture(preview: &ProposalPreview) -> Option<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let pages = [
            preview._before.detail.clone()?,
            preview._after.detail.clone()?,
            preview._alternative.as_ref()?.detail.clone()?,
        ];
        Some(Self {
            pages,
            generation: NEXT.fetch_add(1, Ordering::Relaxed),
        })
    }
}

/// Read-only. Capturing a detail can never confer authority to Apply.
pub struct PageDetail {
    source: Arc<ProofPage>,
    live: AgentDocumentControl,
    pub bounds: [f64; 2],
    pub raster: bool,
    pub generation: u64,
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
        let set = p.detail.as_ref().ok_or_else(|| {
            SessionError::Other(
                "This comparison exceeds the detail budget. Return to the page overview.".into(),
            )
        })?;
        let index = match variant {
            "Original" => 0,
            "A" => 1,
            "B" => 2,
            _ => return Err(invalid()),
        };
        Ok(PageDetail {
            source: set.pages[index].clone(),
            bounds: std::array::from_fn(|i| set.pages.iter().map(|p| p.trim[i]).fold(0., f64::max)),
            raster: set.pages.iter().any(|p| p.raster),
            generation: set.generation,
            live,
        })
    }
}

impl PageDetail {
    /// Use the same display pixels in the command line proof.
    pub fn render_png(
        self,
        rect: [u32; 4],
        scale: f64,
        control: &TerrainReadControl,
    ) -> Result<Vec<u8>, SessionError> {
        use carto_render::raster::{SampleDepth, Strip};
        let [_, _, width, height] = rect;
        let rgba = self.render(rect, scale, control)?;
        let encode = |e: std::io::Error| SessionError::Other(e.to_string());
        let mut writer =
            carto_render::PngWriter::new(Vec::new(), width, height, false, 72. * scale)
                .map_err(encode)?;
        writer
            .write_strip(&Strip {
                y: 0,
                width,
                height,
                depth: SampleDepth::Eight,
                rgba,
            })
            .map_err(encode)?;
        writer.finish().map_err(encode)
    }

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
        let [width, height] = self.bounds;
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
        let mut tile = render_export_tile(
            &self.source.list,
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
        // Register all three trim boxes to the top left. Outside a
        // smaller sheet, show the pasteboard rather than invented paper.
        let [right, bottom] = self.source.trim.map(|v| (scale * v).ceil() as u32);
        if x + w > right || y + h > bottom {
            for (row, line) in tile.rgba.chunks_exact_mut(w as usize * 4).enumerate() {
                let start = if y + row as u32 >= bottom {
                    0
                } else {
                    right.saturating_sub(x).min(w)
                };
                for pixel in line[start as usize * 4..].chunks_exact_mut(4) {
                    pixel.copy_from_slice(&[71, 71, 71, 255]);
                }
            }
        }
        Ok(tile.rgba)
    }
}
