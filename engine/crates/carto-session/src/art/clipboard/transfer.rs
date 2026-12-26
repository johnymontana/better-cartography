//! Cross-document clipboard (#910). Stage the complete destination before
//! touching history. No disk reads, bookmark transfer or ICC installation.
use super::super::image::asset_name;
use super::super::image_links::{LinkStatus, link_status};
use super::{
    ArtKind, ArtworkClipboard, MAX_BYTES, Session, SessionError, group, refused, sha256_hex,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use carto_core::art::image::ImagePortability;
use carto_core::color_profile::{ProfileRef, cmyk_values, own_cmyk_profile, reads_working_cmyk};
use carto_core::{
    Project,
    art::{ArtNode, Page},
    assets::{Asset, Assets},
    command::TransferDefinitions,
};
use carto_data::placed_image::probe_placed_image;
use std::collections::{BTreeMap, BTreeSet};

fn nodes(data: &ArtworkClipboard) -> impl Iterator<Item = &ArtNode> {
    group::all_nodes(&data.items)
        .into_iter()
        .chain(data.symbols.iter().flat_map(|s| group::all_nodes(&s.items)))
}

#[derive(Default)]
pub(super) struct Resources {
    pub assets: BTreeMap<String, String>,
    pub bundle: BTreeMap<String, String>,
}

impl Resources {
    pub fn capture(
        data: &ArtworkClipboard,
        assets: &Assets,
        include_bytes: bool,
    ) -> Result<Self, SessionError> {
        let mut out = Self::default();
        // The bound applies to the entire serialized representation. Stop
        // encoding at the first oversized asset (a link can be 512 MiB).
        let mut remaining = if include_bytes { MAX_BYTES } else { 0 };
        let mut record =
            |key: String, asset: &Asset, expected: Option<&str>| -> Result<(), SessionError> {
                let hash = out
                    .assets
                    .entry(key)
                    .or_insert_with(|| sha256_hex(&asset.bytes));
                if expected.is_some_and(|s| s != hash) {
                    return Err(refused("A placed image changed. Verify it before copying."));
                }
                if remaining > 0 && !out.bundle.contains_key(hash) {
                    let encoded = asset.bytes.len().div_ceil(3) * 4;
                    if encoded > remaining {
                        out.bundle.clear();
                        remaining = 0;
                    } else {
                        out.bundle
                            .insert(hash.clone(), STANDARD.encode(&asset.bytes));
                        remaining -= encoded;
                    }
                }
                Ok(())
            };
        for node in nodes(data) {
            if let ArtKind::Image {
                asset,
                sha256,
                link,
                ..
            } = &node.kind
            {
                if include_bytes
                    && let Some(link) = link
                    && (link.portability != ImagePortability::Permitted
                        || link_status(assets, link) != LinkStatus::Available)
                {
                    return Err(refused(
                        "Copying requires a verified linked image with permission to embed it.",
                    ));
                }
                let image = assets.image_asset(&node.kind).ok_or_else(|| {
                    SessionError::Other(format!("The image “{}” is missing.", node.name))
                })?;
                let key = link
                    .as_ref()
                    .map_or_else(|| asset.clone(), |l| format!("linked:{}", l.bookmark));
                record(key, image, Some(sha256))?;
            }
            for pattern in node.appearance.paints().filter_map(|p| p.pattern()) {
                let asset = assets.get(&pattern.asset).ok_or_else(|| {
                    SessionError::Other(format!("The pattern “{}” is missing.", pattern.asset))
                })?;
                record(pattern.asset.clone(), asset, None)?;
            }
        }
        Ok(out)
    }
}

// Apply the same colour traversal as profile conversion, restricted to the
// selection and its dependencies. RGB artwork does not need a press profile.
#[derive(Default)]
pub(super) struct Profiles {
    needs_cmyk: bool,
    working: bool,
    files: BTreeSet<String>,
}

impl Profiles {
    pub fn required(data: &ArtworkClipboard) -> Self {
        let mut project = Project::new("Clipboard");
        let mut page = Page::new("Selection", [1., 1.]);
        page.items = data.items.clone();
        project.pages = vec![page];
        project.symbols = data.symbols.clone();
        project.graphic_styles = data.graphic_styles.clone();
        project.swatches = data.swatches.clone();
        project.text_styles = data.text_styles.clone();
        let mut required = Self::default();
        for (_, value) in cmyk_values(&project) {
            required.needs_cmyk = true;
            required.working |= reads_working_cmyk(value);
            if let Some(ProfileRef::Asset(name)) =
                own_cmyk_profile(value).and_then(ProfileRef::of_value)
            {
                required.files.insert(name);
            }
        }
        if required.working
            && let Some(ProfileRef::Asset(name)) = &data.color.working_cmyk
        {
            required.files.insert(name.clone());
        }
        required
    }

    pub fn hashes(&self, assets: &Assets) -> BTreeMap<String, String> {
        self.files
            .iter()
            .filter_map(|name| {
                assets
                    .get(name)
                    .map(|file| (name.clone(), sha256_hex(&file.bytes)))
            })
            .collect()
    }

    fn check(&self, data: &ArtworkClipboard, destination: &Session) -> Result<(), SessionError> {
        let color = &destination.project.color;
        if self.needs_cmyk && data.color.intent != color.intent
            || self.working && data.color.working_cmyk != color.working_cmyk
            || self.files.len() != data.profile_hashes.len()
            || self.hashes(&destination.assets) != data.profile_hashes
        {
            return Err(refused(
                "CMYK profiles or rendering intents differ, or a profile is missing. Match the documents’ colour settings before pasting.",
            ));
        }
        Ok(())
    }
}

// Preserve ordinary source filenames. On a case-insensitive volume a
// different casing of an existing filename must never replace its pixels.
// The image's original display name is kept separately on the art node.
fn available_name(assets: &Assets, name: &str, hash: &str) -> String {
    let free = |candidate: &str| {
        !assets
            .iter()
            .any(|(used, _)| used.eq_ignore_ascii_case(candidate))
    };
    if name.is_ascii() && !name.contains(':') && free(name) {
        return name.into();
    }
    let ext = Asset::kind(name);
    (1..)
        .map(|n| format!("artwork-{hash}-{n}.{ext}"))
        .find(|candidate| free(candidate))
        .expect("some asset name is unused")
}

pub(super) fn stage(
    s: &Session,
    data: &mut ArtworkClipboard,
) -> Result<(TransferDefinitions, Assets), SessionError> {
    Profiles::required(data).check(data, s)?;
    if data.assets.values().collect::<BTreeSet<_>>() != data.bundle.keys().collect() {
        return Err(refused(
            "This copy does not contain its assets. Copy fewer or smaller images in Layout (16 MiB limit).",
        ));
    }
    let mut assets = s.assets.clone();
    let mut names = BTreeMap::new();
    let mut by_hash = BTreeMap::new();
    for (hash, encoded) in &data.bundle {
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|_| refused("Invalid clipboard asset encoding."))?;
        if &sha256_hex(&bytes) != hash {
            return Err(refused("Clipboard asset checksum mismatch."));
        }
        by_hash.insert(hash.clone(), bytes);
    }
    names.extend(data.assets.keys().map(|name| (name.clone(), name.clone())));
    let mut probes = BTreeMap::new();
    for node in nodes(data) {
        if let ArtKind::Image {
            asset,
            sha256,
            px,
            profile,
            source_name,
            link,
            ..
        } = &node.kind
        {
            if link
                .as_ref()
                .is_some_and(|l| l.portability != ImagePortability::Permitted)
            {
                return Err(refused("Embedding this linked image is not permitted."));
            }
            let key = link
                .as_ref()
                .map_or_else(|| asset.clone(), |l| format!("linked:{}", l.bookmark));
            if data.assets.get(&key) != Some(sha256) {
                return Err(refused("Clipboard image checksum mismatch."));
            }
            if !probes.contains_key(sha256) {
                let info = probe_placed_image(&by_hash[sha256])
                    .map_err(|e| SessionError::Other(e.to_string()))?;
                probes.insert(sha256.clone(), info);
            }
            let info = &probes[sha256];
            if *px != [info.width, info.height] || profile != &info.profile {
                return Err(refused("Clipboard image dimensions or profile changed."));
            }
            names.insert(
                key,
                asset_name(
                    if link.is_some() { source_name } else { asset },
                    info.format,
                ),
            );
        }
    }
    // An alias may reference an already staged hash. Never copy identical
    // data into multiple package files, even for two different source names.
    let mut stored = BTreeMap::new();
    for (key, name) in &mut names {
        let hash = &data.assets[key];
        let kind = Asset::kind(name);
        if !matches!(kind, "svg" | "png" | "jpeg" | "tiff") {
            return Err(refused("Unsupported clipboard asset type."));
        }
        if let Some(bytes) = by_hash.remove(hash) {
            let preferred = available_name(&assets, name, hash);
            let staged = assets
                .embed_artwork_asset(&preferred, bytes)
                .map_err(|e| SessionError::Other(e.to_string()))?;
            stored.insert(hash, staged);
        }
        let staged = &stored[hash];
        if Asset::kind(staged) != kind {
            return Err(refused("Conflicting clipboard asset types."));
        }
        name.clone_from(staged);
    }
    let definitions =
        TransferDefinitions::prepare(&s.project, data, &names).map_err(SessionError::Other)?;
    Ok((definitions, assets))
}
