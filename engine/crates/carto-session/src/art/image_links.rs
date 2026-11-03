//! Logical links contain no paths or credentials. Only an explicit host grant
//! supplies bytes. File observations are transient and never create Undo steps.
use super::{
    ArtRecord, ImageSpec,
    image::{asset_name, sha256_hex},
};
use crate::{Session, SessionError};
use carto_core::{
    Assets, DocumentId, Project,
    art::{
        ArtId, ArtKind, PageId,
        group::walk,
        image::{ImageLink, ImagePortability},
    },
    command::{ChangeFacet, ChangeSet, Command, CommandError},
};
use carto_data::placed_image::{PlacedImageInfo, probe_placed_image};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

fn error(msg: impl Into<String>) -> SessionError {
    SessionError::Other(msg.into())
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LinkStatus {
    Unverified,
    Available,
    Changed,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct ImageUser {
    pub page_id: PageId,
    pub art_id: ArtId,
    pub name: String,
}
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct ImageLinkRow {
    pub bookmark: Uuid,
    pub last_hash: String,
    pub source_name: String,
    pub portability: ImagePortability,
    pub status: LinkStatus,
    pub observed_hash: Option<String>,
    pub users: Vec<ImageUser>,
}
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct ImageLinkInventory {
    pub document_id: DocumentId,
    pub instance: u64,
    pub revision: u64,
    pub links: Vec<ImageLinkRow>,
}

pub fn link_status(assets: &Assets, link: &ImageLink) -> LinkStatus {
    match assets.observed_link(&link.bookmark) {
        None => LinkStatus::Unverified,
        Some(None) => LinkStatus::Missing,
        Some(Some(hash)) if *hash == link.last_hash => LinkStatus::Available,
        Some(Some(_)) => LinkStatus::Changed,
    }
}

#[derive(Debug)]
struct ChangeImageSources {
    edits: Vec<(ArtId, ArtKind, ArtKind)>,
    label: &'static str,
}
impl ChangeImageSources {
    fn install(&self, project: &mut Project, reverse: bool) -> Result<(), CommandError> {
        for (id, before, after) in &self.edits {
            if !reverse && let Some(node) = project.effective_lock(*id) {
                return Err(CommandError::Other(format!(
                    "Artwork “{}” is locked",
                    node.name
                )));
            }
            let expected = if reverse { after } else { before };
            if project.art(*id).is_none_or(|node| node.kind != *expected) {
                return Err(CommandError::Other(
                    "Image source changed before publication".into(),
                ));
            }
            (if reverse { before } else { after })
                .validate()
                .map_err(|error| CommandError::Other(error.to_string()))?;
        }
        for (id, before, after) in &self.edits {
            project
                .art_mut(*id)
                .expect("all targets checked above")
                .kind = if reverse {
                before.clone()
            } else {
                after.clone()
            };
        }
        Ok(())
    }
}
impl Command for ChangeImageSources {
    fn label(&self) -> String {
        self.label.into()
    }
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Page)
    }
    fn apply(&mut self, p: &mut Project) -> Result<(), CommandError> {
        self.install(p, false)
    }
    fn revert(&mut self, p: &mut Project) -> Result<(), CommandError> {
        self.install(p, true)
    }
}

/// Probed and fingerprinted source bytes. The host does this work before
/// entering the document lock, then publishes against its captured revision.
pub struct LinkedFile {
    link: ImageLink,
    source_name: String,
    asset_name: String,
    info: PlacedImageInfo,
    pixels: carto_core::Asset,
}
impl LinkedFile {
    pub fn prepare(
        bookmark: Uuid,
        source_name: String,
        bytes: Vec<u8>,
        portability: ImagePortability,
    ) -> Result<Self, SessionError> {
        if bookmark.is_nil()
            || !carto_core::assets::is_plain_name(&source_name)
            || source_name.chars().any(char::is_control)
        {
            return Err(error(
                "A linked file needs a valid grant and a plain file name",
            ));
        }
        check_size(&bytes)?;
        let info = probe_placed_image(&bytes).map_err(|e| error(e.to_string()))?;
        // Do not discard a usable source and its crop for a corrupt pixel stream
        // whose dimension header still probes successfully.
        carto_data::placed_image::decode_placed_image(&bytes).map_err(|e| error(e.to_string()))?;
        let link = ImageLink {
            bookmark,
            last_hash: sha256_hex(&bytes),
            portability,
        };
        Ok(Self {
            link,
            asset_name: asset_name(&source_name, info.format),
            source_name,
            info,
            pixels: carto_core::Asset::new(bytes),
        })
    }
}

/// Hash and probe outside the engine mutex. Changed or missing source bytes
/// can never become renderable through an observation.
pub struct LinkObservation {
    digest: Option<String>,
    accepted: Option<(carto_core::Asset, [u32; 2])>,
}
impl LinkObservation {
    pub fn prepare(expected_hash: &str, bytes: Option<Vec<u8>>) -> Result<Self, SessionError> {
        let Some(bytes) = bytes else {
            return Ok(Self {
                digest: None,
                accepted: None,
            });
        };
        check_size(&bytes)?;
        let hash = sha256_hex(&bytes);
        let accepted = if hash == expected_hash {
            let decoded = carto_data::placed_image::decode_placed_image(&bytes)
                .map_err(|e| error(e.to_string()))?;
            Some((
                carto_core::Asset::new(bytes),
                [decoded.width, decoded.height],
            ))
        } else {
            None
        };
        Ok(Self {
            digest: Some(hash),
            accepted,
        })
    }
}

fn check_size(bytes: &[u8]) -> Result<(), SessionError> {
    if bytes.len() as u64 > super::MAX_IMAGE_FILE_BYTES {
        return Err(error("Linked image exceeds the 512 MiB file limit"));
    }
    Ok(())
}

pub(crate) fn check_package_images(project: &Project, assets: &Assets) -> Result<(), SessionError> {
    let package_assets = assets.for_package(project);
    let total = package_assets
        .iter()
        .try_fold(0u64, |n, (_, a)| n.checked_add(a.bytes.len() as u64));
    if total.is_none_or(|n| n > crate::package_io::MAX_SMALL_ASSETS) {
        return Err(error(
            "Embedding these images would exceed the 64 MiB package asset limit",
        ));
    }
    Ok(())
}

impl Session {
    pub fn image_links(&self) -> ImageLinkInventory {
        let mut rows = BTreeMap::new();
        for page in &self.project.pages {
            for node in &page.items {
                walk(node, &mut |n| {
                    if let ArtKind::Image {
                        link: Some(link),
                        source_name,
                        ..
                    } = &n.kind
                    {
                        let row = rows.entry(link.bookmark).or_insert_with(|| ImageLinkRow {
                            bookmark: link.bookmark,
                            last_hash: link.last_hash.clone(),
                            source_name: source_name.clone(),
                            portability: link.portability,
                            status: link_status(&self.assets, link),
                            observed_hash: self
                                .assets
                                .observed_link(&link.bookmark)
                                .cloned()
                                .flatten(),
                            users: vec![],
                        });
                        row.users.push(ImageUser {
                            page_id: page.id,
                            art_id: n.id,
                            name: n.name.clone(),
                        });
                    }
                })
            }
        }
        ImageLinkInventory {
            document_id: self.document_id(),
            instance: self.terrain_instance(),
            revision: self.revision(),
            links: rows.into_values().collect(),
        }
    }

    pub(crate) fn check_link_document(&self, id: &str, revision: u64) -> Result<(), SessionError> {
        if self.agent_epoch.is_invalidated() || id != self.document_id().to_string() {
            return Err(error("The image-link document was closed or replaced"));
        }
        self.check_revision(Some(revision))
    }
    /// The host must apply actions to the same live inventory instance it displayed.
    pub fn check_image_link_instance(&self, instance: u64) -> Result<(), SessionError> {
        if self.terrain_instance() != instance {
            return Err(error("The image-link document was replaced"));
        }
        Ok(())
    }
    fn link_row(&self, id: Uuid) -> Result<ImageLinkRow, SessionError> {
        self.image_links()
            .links
            .into_iter()
            .find(|l| l.bookmark == id)
            .ok_or_else(|| error("The image link is no longer present"))
    }
    fn check_observation(
        &self,
        id: &str,
        instance: u64,
        revision: u64,
        bookmark: Uuid,
        hash: &str,
    ) -> Result<ImageLinkRow, SessionError> {
        self.check_link_document(id, revision)?;
        self.check_image_link_instance(instance)?;
        let row = self.link_row(bookmark)?;
        if row.last_hash != hash {
            return Err(error(
                "The source observation belongs to a different image or document instance",
            ));
        }
        Ok(row)
    }
    pub fn observe_image_link(
        &mut self,
        id: &str,
        instance: u64,
        revision: u64,
        bookmark: Uuid,
        expected_hash: &str,
        observation: LinkObservation,
    ) -> Result<ImageLinkInventory, SessionError> {
        let row = self.check_observation(id, instance, revision, bookmark, expected_hash)?;
        if observation.digest.as_ref() == Some(&row.last_hash) {
            let (pixels, dims) = observation
                .accepted
                .ok_or_else(|| error("Image observation was prepared for a different source"))?;
            for user in &row.users {
                if !matches!(self.project.art(user.art_id).map(|n|&n.kind),Some(ArtKind::Image{px,..}) if *px==dims)
                {
                    return Err(error(
                        "The source dimensions disagree with the recorded image",
                    ));
                }
            }
            let link = ImageLink {
                bookmark,
                last_hash: row.last_hash,
                portability: row.portability,
            };
            self.assets.retain_link_pixels(&link, pixels);
        } else {
            self.assets.observe_link(bookmark, observation.digest);
        }
        Ok(self.image_links())
    }
    pub fn unverify_image_link(
        &mut self,
        id: &str,
        instance: u64,
        revision: u64,
        bookmark: Uuid,
        expected_hash: &str,
    ) -> Result<ImageLinkInventory, SessionError> {
        self.check_observation(id, instance, revision, bookmark, expected_hash)?;
        self.assets.forget_observation(bookmark);
        Ok(self.image_links())
    }
    pub fn add_linked_image(
        &mut self,
        id: &str,
        revision: u64,
        page: &str,
        spec: ImageSpec,
        file: LinkedFile,
    ) -> Result<ArtRecord, SessionError> {
        self.terrain_writable()?;
        self.check_link_document(id, revision)?;
        let LinkedFile {
            link,
            info,
            asset_name: asset,
            source_name,
            pixels,
        } = file;
        if let Ok(row) = self.link_row(link.bookmark)
            && (row.last_hash != link.last_hash
                || row.portability != link.portability
                || row.source_name != source_name)
        {
            return Err(error(
                "This grant already identifies a different image source",
            ));
        }
        let mut cmd = self.prepare_add_image(
            page,
            &spec,
            &info,
            &source_name,
            asset,
            link.last_hash.clone(),
        )?;
        if let ArtKind::Image { link: dest, .. } = &mut cmd.node.kind {
            *dest = Some(link.clone())
        }
        let art = cmd.node.id;
        self.execute_art_command(Box::new(cmd))?;
        self.assets.retain_link_pixels(&link, pixels);
        self.art_record(art)
    }
    pub fn relink_image(
        &mut self,
        id: &str,
        revision: u64,
        old: Uuid,
        file: LinkedFile,
    ) -> Result<ImageLinkInventory, SessionError> {
        self.terrain_writable()?;
        self.check_link_document(id, revision)?;
        let row = self.link_row(old)?;
        let LinkedFile {
            link: new_link,
            info,
            asset_name: new_asset,
            source_name: replacement_name,
            pixels,
        } = file;
        if old != new_link.bookmark && self.link_row(new_link.bookmark).is_ok() {
            return Err(error(
                "The replacement grant already belongs to a different image link",
            ));
        }
        let mut edits = vec![];
        for user in row.users {
            let node = self
                .project
                .art(user.art_id)
                .expect("inventory from this session");
            let mut next = node.kind.clone();
            if let ArtKind::Image {
                link,
                sha256,
                asset,
                px,
                crop_px,
                profile,
                source_name,
                ..
            } = &mut next
            {
                // Keep the same fraction of each source axis in the placed
                // box. A new scan can have a different pixel resolution.
                for (axis, new_len) in [info.width, info.height].into_iter().enumerate() {
                    if px[axis] != new_len {
                        let scale = f64::from(new_len) / f64::from(px[axis]);
                        crop_px[axis] *= scale;
                        crop_px[axis + 2] =
                            (crop_px[axis + 2] * scale).min(f64::from(new_len) - crop_px[axis]);
                        px[axis] = new_len;
                    }
                }
                *link = Some(new_link.clone());
                *sha256 = new_link.last_hash.clone();
                *asset = new_asset.clone();
                *profile = info.profile.clone();
                *source_name = replacement_name.clone();
            }
            if next != node.kind {
                edits.push((user.art_id, node.kind.clone(), next))
            }
        }
        if !edits.is_empty() {
            self.execute_art_command(Box::new(ChangeImageSources {
                edits,
                label: "Relink image",
            }))?;
        }
        self.assets.retain_link_pixels(&new_link, pixels);
        Ok(self.image_links())
    }
    pub fn embed_image_link(
        &mut self,
        id: &str,
        revision: u64,
        bookmark: Uuid,
    ) -> Result<ImageLinkInventory, SessionError> {
        self.terrain_writable()?;
        self.check_link_document(id, revision)?;
        let row = self.link_row(bookmark)?;
        let mut assets = self.assets.clone();
        let edits = embedding_edits(&self.project, &mut assets, &row)?;
        let command = ChangeImageSources {
            edits,
            label: "Embed image",
        };
        let mut candidate = self.project.clone();
        command.install(&mut candidate, false)?;
        check_package_images(&candidate, &assets)?;
        self.execute_art_command(Box::new(command))?;
        self.assets = assets;
        Ok(self.image_links())
    }
}

pub(crate) fn embedding_edits(
    project: &Project,
    assets: &mut Assets,
    row: &ImageLinkRow,
) -> Result<Vec<(ArtId, ArtKind, ArtKind)>, SessionError> {
    if row.portability != ImagePortability::Permitted || row.status != LinkStatus::Available {
        return Err(error(format!(
            "{} ({}) cannot be embedded: {:?} copy permission, {:?} source",
            row.source_name, row.bookmark, row.portability, row.status
        )));
    }
    let mut edits = vec![];
    let mut embedded_name = None;
    for user in &row.users {
        let node = project
            .art(user.art_id)
            .ok_or_else(|| error("Image link changed"))?;
        let mut next = node.kind.clone();
        if let ArtKind::Image { asset, link, .. } = &mut next {
            let name = match &embedded_name {
                Some(name) => name,
                None => embedded_name.insert(
                    assets
                        .promote_image(&node.kind, asset)
                        .ok_or_else(|| error("Verified linked pixels are missing"))?,
                ),
            };
            *asset = name.clone();
            *link = None;
        }
        edits.push((user.art_id, node.kind.clone(), next));
    }
    Ok(edits)
}
#[cfg(test)]
mod tests;
