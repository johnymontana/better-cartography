//! Editable artwork clipboard (#908, #910). Session operations
//! never access NSPasteboard. The native host publishes one pasteboard item
//! with three representations and only then requests removal for a cut.
use super::{image::sha256_hex, parse_art_id};
use crate::{Session, SessionError};
use carto_core::art::{
    ArtId, ArtKind, Page,
    clipboard::{ArtworkClipboard, MAX_BYTES},
    group,
};
use carto_core::command::{Command, PasteArtwork};
use carto_render::{
    SvgOptions, SvgUnit, effects, page::compile_selection_with, raster::render_png,
    svg::write_svg_page,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{collections::VecDeque, sync::Mutex};
mod transfer;
use transfer::{Profiles, Resources};

// A process-local receipt admits only byte-for-byte copies produced by
// this app. No raw content, paths or filesystem grants in shared state.
static ISSUED: Mutex<VecDeque<[u8; 32]>> = Mutex::new(VecDeque::new());

fn remember(receipts: &mut VecDeque<[u8; 32]>, hash: [u8; 32], limit: usize) {
    receipts.retain(|h| *h != hash);
    receipts.push_front(hash);
    receipts.truncate(limit);
}

/// The native host publishes all three formats together.
pub struct ArtworkCopy {
    pub payload: String,
    pub svg: Vec<u8>,
    pub png: Vec<u8>,
    pub warnings: Vec<String>,
}

fn refused(why: &str) -> SessionError {
    SessionError::Other(why.into())
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

impl Session {
    /// Capture a selection without editing anything or touching the system clipboard.
    pub fn art_clipboard_copy(&self, art_ids: &[String]) -> Result<ArtworkClipboard, SessionError> {
        self.capture_artwork(art_ids, true)
    }

    /// Inspectors have document-read permission, not permission to export
    /// original files. Only explicit native copies include asset bytes.
    pub(crate) fn art_clipboard_inspect(
        &self,
        art_ids: &[String],
    ) -> Result<ArtworkClipboard, SessionError> {
        self.capture_artwork(art_ids, false)
    }

    fn capture_artwork(
        &self,
        art_ids: &[String],
        include_bytes: bool,
    ) -> Result<ArtworkClipboard, SessionError> {
        let ids = art_ids
            .iter()
            .map(|id| parse_art_id(id))
            .collect::<Result<Vec<_>, _>>()?;
        let first = ids
            .first()
            .ok_or_else(|| refused("Select artwork to copy."))?;
        let source = self
            .project
            .art_location(*first)
            .ok_or_else(|| SessionError::ArtNotFound(first.to_string()))?;
        let page = self.project.page(source.page).expect("located artwork");
        let mut data = ArtworkClipboard::capture(
            &self.project,
            page,
            &ids,
            self.agent_document_control().incarnation_id().to_string(),
        )
        .map_err(SessionError::Other)?;
        let resources = Resources::capture(&data, &self.assets, include_bytes)?;
        data.assets = resources.assets;
        data.bundle = resources.bundle;
        data.profile_hashes = Profiles::required(&data).hashes(&self.assets);
        let mut bytes = serde_json::to_vec(&data)?;
        // A large image must not disable same-document editing. Omit the
        // whole bundle, never a partial set, and tell the native user.
        if bytes.len() > MAX_BYTES && !data.bundle.is_empty() {
            data.bundle.clear();
            bytes = serde_json::to_vec(&data)?;
        }
        if bytes.len() > MAX_BYTES {
            return Err(refused(
                "This selection exceeds the 16 MiB artwork clipboard limit.",
            ));
        }
        // A document ID is not authority to inject nodes, external image
        // references or grants. Remember only fixed-size receipts, allowing
        // headless copies and the current native clipboard to coexist.
        let hash = digest(&bytes);
        remember(&mut self.clipboard_copies.borrow_mut(), hash, 32);
        remember(
            &mut ISSUED
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            hash,
            256,
        );
        Ok(data)
    }

    fn copied_artwork(
        &self,
        payload: &str,
        allow_transfer: bool,
    ) -> Result<ArtworkClipboard, SessionError> {
        if payload.len() > MAX_BYTES {
            return Err(refused("This artwork clipboard exceeds 16 MiB."));
        }
        let hash = digest(payload.as_bytes());
        let local = self.clipboard_copies.borrow().contains(&hash);
        if !local
            && (!allow_transfer
                || !ISSUED
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .contains(&hash))
        {
            return Err(refused(
                "Copy the artwork again in this app before pasting.",
            ));
        }
        // Only bytes issued by this app reach the parser. Valid deep
        // groups can exceed serde_json's default nesting limit.
        let mut reader = serde_json::Deserializer::from_str(payload);
        reader.disable_recursion_limit();
        let data = ArtworkClipboard::deserialize(&mut reader)?;
        reader.end()?;
        if data.version != carto_core::art::clipboard::VERSION || data.items.is_empty() {
            return Err(refused("Unsupported or empty artwork clipboard."));
        }
        if allow_transfer && data.document_id != self.project.document_id.to_string() {
            return Ok(data);
        }
        if !local {
            return Err(refused("Copy the artwork again from this open document."));
        }
        data.check_document(
            &self.project,
            &self.agent_document_control().incarnation_id().to_string(),
        )
        .map_err(SessionError::Other)?;
        if Resources::capture(&data, &self.assets, false)?.assets != data.assets
            || Profiles::required(&data).hashes(&self.assets) != data.profile_hashes
        {
            return Err(refused(
                "A referenced asset changed. Copy the artwork again.",
            ));
        }
        Ok(data)
    }

    fn can_cut_artwork(&self, data: &ArtworkClipboard) -> Result<(), SessionError> {
        self.terrain_writable()?;
        data.check_cut(&self.project).map_err(SessionError::Other)?;
        // A frame's per-feature changes live on layers. Never orphan those
        // records by cutting just the page object.
        let frames = group::all_nodes(&data.items)
            .into_iter()
            .filter(|n| matches!(n.kind, ArtKind::Frame { .. }))
            .map(|n| (n.id, None))
            .collect();
        if !self.frame_scope_commands(&frames, false)?.is_empty() {
            return Err(refused(
                "This frame has layer representation edits. Copy the frame instead of cutting it.",
            ));
        }
        Ok(())
    }

    /// Render only the selected roots. Path text and furniture still
    /// resolve their targets on the source page, without drawing the targets.
    pub fn art_clipboard_render(
        &self,
        art_ids: &[String],
        cut: bool,
    ) -> Result<ArtworkCopy, SessionError> {
        let data = self.art_clipboard_copy(art_ids)?;
        if cut {
            self.can_cut_artwork(&data)?;
        }
        let payload = serde_json::to_string(&data)?;
        let mut scene = self.export_scene_options();
        scene.offline = true;
        let mut dl = compile_selection_with(
            &self.project,
            self.db.as_ref(),
            data.source_page,
            &data.items,
            &scene,
        )
        .map_err(|e| SessionError::Other(e.to_string()))?;
        let mut selection = Page::new("Selection", [1., 1.]);
        selection.items = data.items;
        self.hydrate_page_terrain(&selection, &mut dl)?;
        let [x, y, right, bottom] = effects::content_bounds(&dl.root.items)
            .ok_or_else(|| refused("The selected artwork has no visible marks to copy."))?;
        let size = [right - x, bottom - y].map(|s| f64::from(s).max(1.));
        if size.iter().any(|s| !s.is_finite() || *s > 8192.)
            || size[0].ceil() * size[1].ceil() > 16_777_216.
        {
            return Err(refused("This selection is too large to copy as an image."));
        }
        dl.root.transform = [1., 0., 0., 1., -x, -y];
        let options = SvgOptions {
            precision: 4,
            unit: SvgUnit::Pt,
            ..Default::default()
        };
        let svg = write_svg_page(&dl, size, None, &options)?.svg.into_bytes();
        let [w, h] = size.map(|s| s.ceil() as u32);
        let png = render_png(&dl, w, h, None)?;
        if svg.len() > MAX_BYTES || png.len() > MAX_BYTES {
            return Err(refused(
                "A clipboard representation exceeds 16 MiB. Select fewer items.",
            ));
        }
        if !data.assets.is_empty() && data.bundle.is_empty() {
            dl.warnings.insert(
                0,
                "The artwork and assets exceed 16 MiB. Editable paste is available only in this document.".into(),
            );
        }
        Ok(ArtworkCopy {
            payload,
            svg,
            png,
            warnings: dl.warnings,
        })
    }

    /// Commit a cut only after the host has published the captured payload.
    pub fn art_clipboard_cut(&mut self, payload: &str) -> Result<usize, SessionError> {
        let data = self.copied_artwork(payload, false)?;
        self.can_cut_artwork(&data)?;
        let ids: Vec<_> = data.items.iter().map(|n| n.id.to_string()).collect();
        self.remove_art(&ids.iter().map(String::as_str).collect::<Vec<_>>())
    }

    /// Paste on top of a page, preserving drawing order and internal links.
    pub fn art_clipboard_paste(
        &mut self,
        page_id: &str,
        payload: &str,
        in_place: bool,
    ) -> Result<Vec<ArtId>, SessionError> {
        self.terrain_writable()?;
        let mut data = self.copied_artwork(payload, true)?;
        self.check_frame_copies(
            &data.items,
            data.document_id != self.project.document_id.to_string(),
        )?;
        let page = self.existing_page(page_id)?;
        let (definitions, assets) = if data.document_id != self.project.document_id.to_string() {
            let (definitions, assets) = transfer::stage(self, &mut data)?;
            (Some(definitions), Some(assets))
        } else {
            (None, None)
        };
        let paste = PasteArtwork::prepare(
            self.project.page(page).expect("existing page"),
            data.items,
            in_place,
        )?;
        let ids = paste.roots();
        let scopes = self.frame_scope_commands(paste.frames(), true)?;
        self.history
            .transaction(&mut self.project, paste.label(), |h, p| {
                if let Some(definitions) = definitions.filter(|d| !d.is_empty()) {
                    h.execute(p, Box::new(definitions))?;
                }
                h.execute(p, Box::new(paste))?;
                for scope in scopes {
                    h.execute(p, Box::new(scope))?;
                }
                if let Some(assets) = &assets {
                    super::image_links::check_package_images(p, assets)?;
                }
                // Compact clipboard bytes cannot predict the size of the
                // destination's pretty JSON. Include all frame edits before
                // letting history publish this step or clear the redo stack.
                if !crate::package_io::fits_after_import(p.clone())? {
                    return Err(refused(
                        "Pasting would exceed the 32 MiB project metadata limit. Copy fewer items or simplify the artwork.",
                    ));
                }
                Ok::<_, SessionError>(())
            })?;
        if let Some(assets) = assets {
            self.assets = assets;
        }
        Ok(ids)
    }
}

#[cfg(test)]
mod tests;
