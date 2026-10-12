//! Immutable image storage whose allocation owner follows every renderer clone.
use crate::terrain::TerrainQuality;
use std::{
    fmt,
    ops::Deref,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

/// Renderer pixels with optional opaque allocation/lifetime ownership.
///
/// The owner is deliberately not serialized or compared: it accounts for live
/// memory/resources, not the image's value. There is no operation that detaches
/// budgeted bytes from their owner or makes their contents mutable.
#[derive(Clone)]
pub struct ImagePixels(Arc<Storage>);

/// Immutable origin of a computed canvas image, retained by scene/picture clones.
/// Durations are elapsed wall time; queue/prepare/worker spans are nested.
#[derive(Debug, Clone, Copy)]
pub struct TerrainImageOrigin {
    pub channel: u128,
    pub generation: u64,
    pub requested_at: Instant,
    pub queue_ns: u64,
    pub prepare_ns: u64,
    pub worker_ns: u64,
}

#[derive(Clone)]
struct Storage {
    identity: u64,
    bytes: Arc<Vec<u8>>,
    _owner: Option<Arc<dyn Send + Sync>>,
    terrain_quality: Option<TerrainQuality>,
    terrain_origin: Option<TerrainImageOrigin>,
}

impl ImagePixels {
    /// Transfer immutable bytes together with their retained allocation lease.
    /// The producer must charge the vector's capacity before publishing it.
    pub fn with_owner(bytes: Vec<u8>, owner: Arc<dyn Send + Sync>) -> Self {
        Self(Arc::new(Storage {
            identity: next_identity(),
            bytes: Arc::new(bytes),
            _owner: Some(owner),
            terrain_quality: None,
            terrain_origin: None,
        }))
    }

    /// Terrain provenance travels with this exact immutable image through
    /// retained scenes. It is not inferred from the latest worker completion.
    pub fn with_terrain_owner(
        bytes: Vec<u8>,
        owner: Arc<dyn Send + Sync>,
        quality: TerrainQuality,
    ) -> Self {
        Self(Arc::new(Storage {
            identity: next_identity(),
            bytes: Arc::new(bytes),
            _owner: Some(owner),
            terrain_quality: Some(quality),
            terrain_origin: None,
        }))
    }

    /// Tag a newly produced canvas image before it enters any scene. An already
    /// tagged image retains its first origin; cache/revalidation reuse cannot
    /// relabel old pixels as a new computation. Storage/pixel identity is unchanged.
    pub fn with_terrain_origin(mut self, origin: TerrainImageOrigin) -> Self {
        if self.0.terrain_quality.is_some() && self.0.terrain_origin.is_none() {
            Arc::make_mut(&mut self.0).terrain_origin = Some(origin);
        }
        self
    }

    pub fn terrain_origin(&self) -> Option<TerrainImageOrigin> {
        self.0.terrain_origin
    }

    /// Process-unique immutable resource identity, preserved by clones. Native
    /// picture caches use this instead of document IDs, sampled controller
    /// versions or reusable addresses. It is not a durable/content hash and
    /// does not participate in value equality or serialized project metadata.
    pub fn cache_identity(&self) -> u64 {
        self.0.identity
    }

    pub fn terrain_quality(&self) -> Option<TerrainQuality> {
        self.0.terrain_quality
    }

    /// Whether native rendering must retain an explicit producer allocation
    /// owner. Used for terrain upload/in-flight workload admission.
    pub fn has_owner(&self) -> bool {
        self.0._owner.is_some()
    }

    pub fn capacity(&self) -> usize {
        self.0.bytes.capacity()
    }
}

fn next_identity() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |next| {
        next.checked_add(1)
    })
    .expect("immutable image identity space exhausted")
}

impl From<Vec<u8>> for ImagePixels {
    fn from(bytes: Vec<u8>) -> Self {
        Arc::new(bytes).into()
    }
}

impl From<Arc<Vec<u8>>> for ImagePixels {
    fn from(bytes: Arc<Vec<u8>>) -> Self {
        Self(Arc::new(Storage {
            identity: next_identity(),
            bytes,
            _owner: None,
            terrain_quality: None,
            terrain_origin: None,
        }))
    }
}

impl Deref for ImagePixels {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0.bytes
    }
}

impl AsRef<[u8]> for ImagePixels {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl PartialEq for ImagePixels {
    fn eq(&self, other: &Self) -> bool {
        self.as_ref() == other.as_ref()
    }
}
impl Eq for ImagePixels {}

impl fmt::Debug for ImagePixels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ImagePixels")
            .field("len", &self.len())
            .field("capacity", &self.capacity())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Lease(Arc<AtomicUsize>);
    impl Drop for Lease {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn last_pixel_clone_releases_owner_and_equality_only_compares_pixels() {
        let drops = Arc::new(AtomicUsize::new(0));
        let pixels = ImagePixels::with_owner(vec![1, 2, 3, 4], Arc::new(Lease(drops.clone())));
        let cloned = pixels.clone();
        assert_eq!(cloned.cache_identity(), pixels.cache_identity());
        assert_ne!(
            pixels.cache_identity(),
            ImagePixels::from(vec![1, 2, 3, 4]).cache_identity()
        );
        assert_eq!(pixels, ImagePixels::from(vec![1, 2, 3, 4]));
        assert_ne!(pixels, ImagePixels::from(vec![1, 2, 3, 5]));
        drop(pixels);
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        assert_eq!(cloned.as_ref(), &[1, 2, 3, 4]);
        drop(cloned);
        assert_eq!(drops.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn terrain_quality_belongs_to_each_retained_immutable_image() {
        let preview =
            ImagePixels::with_terrain_owner(vec![0; 4], Arc::new(()), TerrainQuality::Preview);
        let retained = preview.clone();
        let final_image =
            ImagePixels::with_terrain_owner(vec![0; 4], Arc::new(()), TerrainQuality::Final);
        assert_eq!(
            preview, final_image,
            "provenance does not change pixel value equality"
        );
        drop(preview);
        assert_eq!(retained.terrain_quality(), Some(TerrainQuality::Preview));
        assert_eq!(final_image.terrain_quality(), Some(TerrainQuality::Final));
        assert_eq!(ImagePixels::from(vec![0; 4]).terrain_quality(), None);
    }
    #[test]
    fn origin_is_clone_stable_and_cannot_relabel_a_cached_image() {
        let origin = TerrainImageOrigin {
            channel: 1,
            generation: 9,
            requested_at: Instant::now(),
            queue_ns: 3,
            prepare_ns: 5,
            worker_ns: 13,
        };
        let pixels =
            ImagePixels::with_terrain_owner(vec![1, 2, 3, 4], Arc::new(()), TerrainQuality::Final)
                .with_terrain_origin(origin);
        let clone = pixels.clone().with_terrain_origin(TerrainImageOrigin {
            channel: 2,
            ..origin
        });
        assert_eq!(clone.cache_identity(), pixels.cache_identity());
        assert_eq!(clone.terrain_origin().unwrap().channel, 1);
        assert_eq!(clone.terrain_origin().unwrap().generation, 9);
        assert_eq!(
            clone.terrain_origin().unwrap().requested_at,
            origin.requested_at
        );
        assert!(
            ImagePixels::from(vec![1, 2, 3, 4])
                .with_terrain_origin(origin)
                .terrain_origin()
                .is_none()
        );
    }
}
