//! The files a package keeps under `assets/`: SVG markers now, pattern
//! images and style presets later (PLAN §4.5).
//!
//! Styles refer to an asset by its name only (`"asset": "pin.svg"`), never
//! by a path, so a package stays portable. An [`Assets`] set is the names
//! and bytes of a package's assets, held in memory: they are small, and a
//! session without a package directory (the app's documents, a new map in
//! the CLI) has nowhere else to keep them until it is saved. It is cheap to
//! clone (one shared map), so a scene build can take the set it draws with.

use crate::art::{ArtKind, image::ImageLink};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

use crate::package::PackageError;

/// One asset's bytes, with a hash of them that names this content in
/// caches of what is derived from it (a parsed symbol).
#[derive(Clone, PartialEq, Eq)]
pub struct Asset {
    pub bytes: Arc<[u8]>,
    pub hash: u64,
}

impl Asset {
    pub fn new(bytes: impl Into<Arc<[u8]>>) -> Self {
        let bytes = bytes.into();
        Asset {
            hash: content_hash(&bytes),
            bytes,
        }
    }

    /// What the asset is, from its name's extension: `svg`, `png`, `jpeg`,
    /// `tiff` (a placed image, #874), `icc` (an ICC colour profile, #860),
    /// or `other`.
    pub fn kind(name: &str) -> &'static str {
        let ext = name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "svg" | "svgz" => "svg",
            "png" => "png",
            "jpg" | "jpeg" => "jpeg",
            "tif" | "tiff" => "tiff",
            "icc" | "icm" => "icc",
            _ => "other",
        }
    }
}

impl fmt::Debug for Asset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Asset({} bytes, {:016x})", self.bytes.len(), self.hash)
    }
}

/// [`Asset::hash`] of `bytes`: SipHash with fixed keys, the same in every
/// run.
fn content_hash(bytes: &[u8]) -> u64 {
    let mut h = std::hash::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

/// Why an asset could not be added.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AssetError {
    #[error(
        "“{0}” is not a usable asset name: it must be a plain file name, without `/`, `\\` or a \
         leading `.`"
    )]
    BadName(String),
}

/// Whether `name` can name an asset: a plain file name, not empty, without
/// a path separator, a NUL or a leading `.` (no `..`, no hidden files such
/// as `.DS_Store`), at most 255 bytes.
pub fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0'])
}

/// A package's assets by name.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Assets {
    map: Arc<BTreeMap<String, Asset>>,
    // Render/Undo leases for linked originals. Never enumerated as package assets.
    linked: Arc<BTreeMap<(Uuid, String), Asset>>,
    // Absent = no current grant, None = positively observed missing, Some = observed digest.
    observed: Arc<BTreeMap<Uuid, Option<String>>>,
    // Only materialize explicit embeds still referenced by artwork in the saved revision.
    promoted: Arc<BTreeSet<String>>,
}

impl fmt::Debug for Assets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.map.iter()).finish()
    }
}

impl crate::Project {
    /// Files needed by the document's artwork and symbols, including grouped
    /// items and symbol definitions. External image links are host resources.
    pub fn art_asset_names(&self) -> BTreeSet<&str> {
        let mut names = BTreeSet::new();
        for node in self.resource_nodes() {
            if let ArtKind::Image {
                asset, link: None, ..
            } = &node.kind
            {
                names.insert(asset.as_str());
            }
        }
        for appearance in self
            .resource_nodes()
            .map(|n| &n.appearance)
            .chain(self.graphic_styles.iter().map(|s| &s.appearance))
        {
            for slot in appearance.slots() {
                if let Some(pattern) = slot.paint.pattern() {
                    names.insert(pattern.asset.as_str());
                }
            }
        }
        fn symbols<'a>(layers: &'a [crate::Layer], names: &mut BTreeSet<&'a str>) {
            use crate::{LayerKind, style::SymbolLayer};
            for layer in layers {
                match &layer.kind {
                    LayerKind::Group { children } => symbols(children, names),
                    LayerKind::Vector { style, .. } => {
                        for rule in &style.rules {
                            for symbol in &rule.symbol.layers {
                                match symbol {
                                    SymbolLayer::Pattern(p) => {
                                        names.insert(&p.asset);
                                    }
                                    SymbolLayer::SvgMarker(m) => {
                                        names.insert(&m.asset);
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        symbols(&self.layers, &mut names);
        names
    }
}

impl Assets {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, name: &str) -> Option<&Asset> {
        self.map.get(name)
    }

    /// A linked image can draw its last accepted pixels while a change awaits review.
    /// Package bytes with a matching name never satisfy an external link.
    pub fn image_asset(&self, kind: &ArtKind) -> Option<&Asset> {
        match kind {
            ArtKind::Image {
                link: Some(link), ..
            } if self.observed.contains_key(&link.bookmark) => {
                self.linked.get(&(link.bookmark, link.last_hash.clone()))
            }
            ArtKind::Image {
                link: None, asset, ..
            } => self.get(asset),
            _ => None,
        }
    }

    pub fn observed_link(&self, bookmark: &Uuid) -> Option<&Option<String>> {
        self.observed.get(bookmark)
    }

    pub fn observe_link(&mut self, bookmark: Uuid, digest: Option<String>) {
        if self.observed.get(&bookmark) != Some(&digest) {
            Arc::make_mut(&mut self.observed).insert(bookmark, digest);
        }
    }

    pub fn forget_observation(&mut self, bookmark: Uuid) {
        if self.observed.contains_key(&bookmark) {
            Arc::make_mut(&mut self.observed).remove(&bookmark);
        }
    }

    pub fn retain_link_pixels(&mut self, link: &ImageLink, pixels: Asset) {
        let key = (link.bookmark, link.last_hash.clone());
        if !self.linked.contains_key(&key) {
            Arc::make_mut(&mut self.linked).insert(key, pixels);
        }
        self.observe_link(link.bookmark, Some(link.last_hash.clone()));
    }

    pub fn promote_image(&mut self, kind: &ArtKind, name: &str) -> Option<String> {
        let ArtKind::Image {
            link: Some(link), ..
        } = kind
        else {
            return None;
        };
        if link.portability != crate::art::image::ImagePortability::Permitted
            || self.observed_link(&link.bookmark)?.as_ref()? != &link.last_hash
        {
            return None;
        }
        let asset = self.image_asset(kind)?.clone();
        if let Some((name, _)) = self.iter().find(|(name, other)| {
            crate::art::image::IMAGE_ASSET_KINDS.contains(&Asset::kind(name))
                && other.hash == asset.hash
                && other.bytes == asset.bytes
        }) {
            return Some(name.into());
        }
        let name = self.free_name(name);
        Arc::make_mut(&mut self.map).insert(name.clone(), asset);
        Arc::make_mut(&mut self.promoted).insert(name.clone());
        Some(name)
    }

    /// Stage an embedded image or a repeat tile in a copy of the session's
    /// assets. Redo can still reach its bytes after Undo, but a save of the
    /// undone revision must not include them. Never retire a preexisting asset.
    pub fn embed_artwork_asset(
        &mut self,
        name: &str,
        bytes: Vec<u8>,
    ) -> Result<String, AssetError> {
        if let Some(existing) =
            self.find_identical_where(&bytes, |other| Asset::kind(other) == Asset::kind(name))
        {
            return Ok(existing.to_owned());
        }
        let installed = self.add(name, bytes)?;
        Arc::make_mut(&mut self.promoted).insert(installed.clone());
        Ok(installed)
    }

    /// Stage a snapshot image. As with an explicitly embedded link, only a
    /// reference in the committed tree publishes it to the saved package.
    pub fn stage_snapshot(&mut self, name: &str, bytes: Vec<u8>) -> Result<String, AssetError> {
        if let Some(existing) = self.find_identical_where(&bytes, |name| Asset::kind(name) == "png")
        {
            return Ok(existing.to_owned());
        }
        let name = self.free_name(name);
        self.insert(&name, bytes)?;
        Arc::make_mut(&mut self.promoted).insert(name.clone());
        Ok(name)
    }

    /// Before writing, drop all transient pixels and retired explicit embeds.
    /// Retain their names so an atomic resave cannot recover them from its old package.
    pub fn for_package(&self, project: &crate::Project) -> Self {
        let mut result = Self {
            map: self.map.clone(),
            promoted: self.promoted.clone(),
            ..Default::default()
        };
        if !self.promoted.is_empty() {
            let mut retired = (*self.promoted).clone();
            for name in project.art_asset_names() {
                retired.remove(name);
            }
            if !retired.is_empty() {
                Arc::make_mut(&mut result.map).retain(|name, _| !retired.contains(name));
            }
        }
        result
    }

    pub fn owns_package_name(&self, name: &str) -> bool {
        self.contains(name) || self.promoted.contains(name)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.map.contains_key(name)
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// The assets in name order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Asset)> {
        self.map.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// Whether `self` and `other` are the same set, without comparing
    /// bytes: one is a clone of the other, unchanged since.
    pub fn same(&self, other: &Assets) -> bool {
        Arc::ptr_eq(&self.map, &other.map)
            && Arc::ptr_eq(&self.linked, &other.linked)
            && Arc::ptr_eq(&self.observed, &other.observed)
    }

    /// `file_name` if no asset has that name yet, else `stem-2.ext`,
    /// `stem-3.ext`, … the first that is free.
    pub fn free_name(&self, file_name: &str) -> String {
        if !self.contains(file_name) {
            return file_name.to_string();
        }
        let (stem, ext) = match file_name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() => (stem, Some(ext)),
            _ => (file_name, None),
        };
        (2..)
            .map(|n| match ext {
                Some(ext) => format!("{stem}-{n}.{ext}"),
                None => format!("{stem}-{n}"),
            })
            .find(|name| !self.contains(name))
            .expect("some number is free")
    }

    /// Add `bytes` under `file_name`, or under the [free
    /// name](Self::free_name) it gets when that is taken; returns the name.
    pub fn add(&mut self, file_name: &str, bytes: Vec<u8>) -> Result<String, AssetError> {
        if !is_plain_name(file_name) {
            return Err(AssetError::BadName(file_name.to_string()));
        }
        let name = self.free_name(file_name);
        Arc::make_mut(&mut self.map).insert(name.clone(), Asset::new(bytes));
        Ok(name)
    }

    /// The name of an asset whose bytes are exactly `bytes`, the first in
    /// name order, or `None`: identical content placed twice shares one
    /// asset (#874). The content hash narrows the search; the bytes decide.
    pub fn find_identical(&self, bytes: &[u8]) -> Option<&str> {
        self.find_identical_where(bytes, |_| true)
    }

    /// [`find_identical`](Self::find_identical) among the assets whose
    /// name `accept` takes: every identical copy is considered, so one
    /// under an accepted name is found when another sorts first.
    pub fn find_identical_where(
        &self,
        bytes: &[u8],
        accept: impl Fn(&str) -> bool,
    ) -> Option<&str> {
        let hash = content_hash(bytes);
        self.iter()
            .find(|(name, a)| a.hash == hash && *a.bytes == *bytes && accept(name))
            .map(|(name, _)| name)
    }

    /// Set the asset `name` to `bytes`, replacing one of that name.
    pub fn insert(&mut self, name: &str, bytes: Vec<u8>) -> Result<(), AssetError> {
        if !is_plain_name(name) {
            return Err(AssetError::BadName(name.to_string()));
        }
        Arc::make_mut(&mut self.map).insert(name.to_string(), Asset::new(bytes));
        Ok(())
    }

    /// The assets in `dir` (a package's `assets/`): every regular file with
    /// a [plain name](is_plain_name); subdirectories and hidden files are
    /// left out. A missing directory is an empty set.
    pub fn read_dir(dir: &Path) -> Result<Assets, PackageError> {
        let io = |source| PackageError::Io {
            path: dir.to_path_buf(),
            source,
        };
        let mut assets = Assets::new();
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(assets),
            Err(e) => return Err(io(e)),
        };
        for entry in entries {
            let entry = entry.map_err(io)?;
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if !is_plain_name(&name) || !entry.file_type().map_err(io)?.is_file() {
                continue;
            }
            let path = entry.path();
            let bytes = fs::read(&path).map_err(|source| PackageError::Io { path, source })?;
            assets.insert(&name, bytes).expect("a plain name");
        }
        Ok(assets)
    }

    /// Write every asset into `dir`, creating it if needed; a file of the
    /// same name and content is left alone. Files in `dir` that are no
    /// asset are kept.
    pub fn write_dir(&self, dir: &Path) -> Result<(), PackageError> {
        fs::create_dir_all(dir).map_err(|source| PackageError::Io {
            path: dir.to_path_buf(),
            source,
        })?;
        for (name, asset) in self.iter() {
            let path = dir.join(name);
            if fs::read(&path).is_ok_and(|b| *b == *asset.bytes) {
                continue;
            }
            fs::write(&path, &asset.bytes).map_err(|source| PackageError::Io { path, source })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_plain_file_names() {
        for good in ["pin.svg", "a b.png", "ünïcode.svg", "x"] {
            assert!(is_plain_name(good), "{good}");
        }
        for bad in [
            "",
            "a/b.svg",
            "..",
            ".hidden",
            "a\\b",
            "a\0b",
            &"x".repeat(256),
        ] {
            assert!(!is_plain_name(bad), "{bad:?}");
        }
        let mut a = Assets::new();
        assert_eq!(
            a.add("../pin.svg", vec![1]),
            Err(AssetError::BadName("../pin.svg".into()))
        );
        assert!(a.is_empty());
    }

    #[test]
    fn added_names_are_made_unique() {
        let mut a = Assets::new();
        assert_eq!(a.add("pin.svg", b"1".to_vec()).unwrap(), "pin.svg");
        assert_eq!(a.add("pin.svg", b"2".to_vec()).unwrap(), "pin-2.svg");
        assert_eq!(a.add("pin.svg", b"3".to_vec()).unwrap(), "pin-3.svg");
        assert_eq!(a.add("README", b"4".to_vec()).unwrap(), "README");
        assert_eq!(a.add("README", b"5".to_vec()).unwrap(), "README-2");
        assert_eq!(a.add("pin-2.svg", b"6".to_vec()).unwrap(), "pin-2-2.svg");
        assert_eq!(&*a.get("pin-2.svg").unwrap().bytes, b"2");
        let names: Vec<&str> = a.iter().map(|(n, _)| n).collect();
        assert_eq!(
            names,
            [
                "README",
                "README-2",
                "pin-2-2.svg",
                "pin-2.svg",
                "pin-3.svg",
                "pin.svg"
            ]
        );
        // Clones share the map until one changes.
        let mut b = a.clone();
        assert!(a.same(&b));
        b.insert("pin.svg", b"new".to_vec()).unwrap();
        assert!(!a.same(&b));
        assert_eq!(&*a.get("pin.svg").unwrap().bytes, b"1");
        assert_ne!(
            a.get("pin.svg").unwrap().hash,
            b.get("pin.svg").unwrap().hash
        );
    }

    /// #874: identical bytes are found under the name they were first
    /// added as; a different byte, or no asset, finds nothing.
    #[test]
    fn identical_content_is_found_by_its_bytes() {
        let mut a = Assets::new();
        assert_eq!(a.find_identical(b"photo"), None);
        a.add("b.png", b"photo".to_vec()).unwrap();
        a.add("a.png", b"other".to_vec()).unwrap();
        a.add("c.png", b"photo".to_vec()).unwrap();
        assert_eq!(a.find_identical(b"photo"), Some("b.png"));
        assert_eq!(a.find_identical(b"other"), Some("a.png"));
        assert_eq!(a.find_identical(b"photO"), None);
        assert_eq!(a.find_identical(b""), None);
        // A predicate looks past an identical copy it does not take.
        a.add("a-tile", b"photo".to_vec()).unwrap();
        assert_eq!(a.find_identical(b"photo"), Some("a-tile"));
        assert_eq!(
            a.find_identical_where(b"photo", |n| n.ends_with(".png")),
            Some("b.png")
        );
        assert_eq!(
            a.find_identical_where(b"photo", |n| n.ends_with(".tif")),
            None
        );
    }

    #[test]
    fn artwork_tiles_follow_their_last_use_without_retiring_existing_assets() {
        use crate::art::{
            Appearance, ArtNode, Page, Paint,
            surface_paint::{ArtPattern, SurfacePaint},
        };

        let mut a = Assets::new();
        a.add("tiles.svg", b"existing".to_vec()).unwrap();
        assert_eq!(
            a.embed_artwork_asset("copy.svg", b"existing".to_vec())
                .unwrap(),
            "tiles.svg"
        );
        let installed = a.embed_artwork_asset("tiles.svg", b"new".to_vec()).unwrap();
        assert_eq!(installed, "tiles-2.svg");
        let mut project = crate::Project::new("Tiles");
        let mut page = Page::new("Artwork", [72., 72.]);
        let mut rect = ArtNode::new(
            "Forest",
            ArtKind::Rect {
                w: 40.,
                h: 30.,
                corner: 0.,
            },
        );
        rect.appearance =
            Appearance::fill(Paint::from_surface(SurfacePaint::Pattern(ArtPattern {
                asset: installed.clone(),
                scale: 1.,
                rotation_deg: 0.,
                origin_pt: [0., 0.],
            })));
        page.items.push(rect);
        project.pages.push(page);
        assert_eq!(a.for_package(&project).len(), 2);
        project.pages.clear();
        let saved = a.for_package(&project);
        assert_eq!(saved.len(), 1);
        assert!(saved.contains("tiles.svg"));
        assert!(saved.owns_package_name(&installed));
        assert!(a.contains(&installed), "redo can reuse the staged tile");
    }

    #[test]
    fn assets_round_trip_through_a_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("assets");
        assert!(
            Assets::read_dir(&dir).unwrap().is_empty(),
            "missing is empty"
        );
        let mut a = Assets::new();
        a.add("pin.svg", b"<svg/>".to_vec()).unwrap();
        a.add("pin.svg", b"<svg></svg>".to_vec()).unwrap();
        a.write_dir(&dir).unwrap();
        // Hidden files and directories are no assets.
        fs::write(dir.join(".DS_Store"), b"x").unwrap();
        fs::create_dir(dir.join("sub")).unwrap();
        let back = Assets::read_dir(&dir).unwrap();
        assert_eq!(back, a);
        assert_eq!(Asset::kind("pin.SVG"), "svg");
        assert_eq!(Asset::kind("photo.jpg"), "jpeg");
        assert_eq!(Asset::kind("scan.TIF"), "tiff");
        assert_eq!(Asset::kind("scan.tiff"), "tiff");
        assert_eq!(Asset::kind("notes"), "other");
        assert_eq!(Asset::kind("Coated.ICC"), "icc");
        assert_eq!(Asset::kind("press.icm"), "icc");
    }
}
