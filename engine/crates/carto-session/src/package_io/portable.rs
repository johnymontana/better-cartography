use super::{Assets, Project, Session, SessionError, fail};
use crate::{OfflineState, TerrainSourceCheck};
use carto_core::{LayerKind, terrain::TerrainLocation};
use std::sync::Arc;

/// The normal offline report counts local links as readable on this Mac.
/// A portable copy also needs every rendering dependency on another Mac.
/// Terrain tile selections can have a complete, bounded, pinned manifest;
/// let the normal provider prove that by reopening the tiles with all
/// network resolution refused, after releasing the session lock.
pub(super) fn layer_dependencies(
    session: &Session,
    blocked: &mut Vec<String>,
) -> Result<Vec<(String, TerrainSourceCheck)>, SessionError> {
    let mut tiles = Vec::new();
    for row in session.offline_readiness(None)?.layers {
        let issue = match row.state {
            OfflineState::Offline if row.linked_files.is_empty() => continue,
            OfflineState::Offline => {
                "rendering depends on a local file outside the package".to_owned()
            }
            OfflineState::Unknown { reason } => reason,
            OfflineState::NeedsNetwork { reason, .. } => {
                let layer = session
                    .project
                    .layer(row.layer_id.parse().expect("engine layer ID"));
                if let Some(LayerKind::Terrain { document }) = layer.map(|layer| &layer.kind)
                    && document.sources.iter().all(|source| {
                        matches!(
                            source.location,
                            TerrainLocation::TerrainTiles { .. } | TerrainLocation::Managed { .. }
                        )
                    })
                {
                    let mut selected = document.clone();
                    selected.sources.retain(|source| {
                        matches!(source.location, TerrainLocation::TerrainTiles { .. })
                    });
                    let check = TerrainSourceCheck::new(selected, session.terrain_assets.clone())
                        .with_url_resolver(Arc::new(|_| {
                            Err(carto_terrain::TerrainReadError::InvalidSource(
                                "elevation tile is not pinned in the package".into(),
                            ))
                        }));
                    tiles.push((row.layer_name, check));
                    continue;
                }
                reason
            }
        };
        blocked.push(format!(
            "Layer “{}” ({}): {issue}. Prepare a managed offline copy first.",
            row.layer_name, row.layer_id
        ));
    }
    Ok(tiles)
}

pub(super) fn verify_images(project: &Project, assets: &Assets) -> Result<(), SessionError> {
    let mut blocked = Vec::new();
    // An ordinary embedded image may also be missing or damaged. A successful
    // portable package must open offline even when the source map predates links.
    use carto_core::art::{ArtKind, group::walk};
    use sha2::{Digest, Sha256};
    let mut verified = std::collections::BTreeSet::new();
    for page in &project.pages {
        for node in &page.items {
            walk(node, &mut |n| {
                let ArtKind::Image {
                    asset,
                    sha256,
                    px,
                    link: None,
                    ..
                } = &n.kind
                else {
                    return;
                };
                if !verified.insert((asset, sha256, *px)) {
                    return;
                }
                let valid = assets.get(asset).is_some_and(|a| {
                    format!("{:x}", Sha256::digest(&*a.bytes)) == *sha256
                        && carto_data::placed_image::decode_placed_image(&a.bytes)
                            .is_ok_and(|info| [info.width, info.height] == *px)
                });
                if !valid {
                    blocked.push(format!("Embedded image {asset} is missing or damaged"));
                }
            });
        }
    }
    if !blocked.is_empty() {
        return Err(fail(blocked.join("\n")));
    }
    Ok(())
}
