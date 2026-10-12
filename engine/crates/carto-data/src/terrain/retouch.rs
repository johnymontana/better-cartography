//! Bounded immutable stroke files. Opening verifies every index entry before
//! bounds may exclude it; an execution read verifies its chunk again. Cache
//! deletion therefore never changes the durable source of edited pixels.
use carto_core::terrain::*;
use carto_terrain::retouch::{PreparedStroke, RetouchField, RetouchWork, TerrainRetouchProvider};
use carto_terrain::{TerrainMemoryReservation, TerrainReadControl, TerrainReadError};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, TerrainReadError>;
const HEADER: usize = RETOUCH_STROKE_HEADER_BYTES as usize;
const MAGIC: &[u8; 8] = b"BCSTROK1";
const MAX_MANIFEST: u64 = RETOUCH_MAX_MANIFEST_BYTES;
pub const DEFAULT_RETOUCH_WORK: u64 = 256_000_000;
fn invalid(message: impl Into<String>) -> TerrainReadError {
    TerrainReadError::InvalidSource(message.into())
}
fn io(error: std::io::Error) -> TerrainReadError {
    TerrainReadError::Io(error.to_string())
}

/// Streaming canonical encoding; the caller owns staging/atomic installation.
pub fn write_stroke(
    stroke: &PreparedStroke,
    mut writer: impl Write,
    control: &TerrainReadControl,
) -> Result<()> {
    control.check_cancelled()?;
    let stroke = stroke.stroke();
    let mut header = [0u8; HEADER];
    header[..8].copy_from_slice(MAGIC);
    header[8..12].copy_from_slice(&RETOUCH_VERSION.to_le_bytes());
    header[12] = match stroke.mode {
        TerrainBrushMode::Lighten => 0,
        TerrainBrushMode::Darken => 1,
        TerrainBrushMode::EraseShade => 2,
        TerrainBrushMode::PaintMask => 3,
        TerrainBrushMode::EraseMask => 4,
    };
    header[16..24].copy_from_slice(&stroke.brush.radius_m.to_le_bytes());
    header[24..32].copy_from_slice(&stroke.brush.hardness.to_le_bytes());
    header[32..40].copy_from_slice(&stroke.brush.strength.to_le_bytes());
    header[40..44].copy_from_slice(&(stroke.points.len() as u32).to_le_bytes());
    writer.write_all(&header).map_err(io)?;
    for (i, point) in stroke.points.iter().enumerate() {
        if i.is_multiple_of(256) {
            control.check_cancelled()?;
        }
        writer.write_all(&point.x.to_le_bytes()).map_err(io)?;
        writer.write_all(&point.y.to_le_bytes()).map_err(io)?;
    }
    control.check_cancelled()
}

struct Bytes {
    bytes: Vec<u8>,
    _memory: TerrainMemoryReservation,
}
fn read_file(
    path: &Path,
    descriptor: &ManagedTerrainFile,
    max: u64,
    control: &TerrainReadControl,
) -> Result<Bytes> {
    control.check_cancelled()?;
    descriptor.validate().map_err(|e| invalid(e.to_string()))?;
    if descriptor.bytes > max {
        return Err(invalid("retouch file exceeds its versioned byte limit"));
    }
    let size =
        usize::try_from(descriptor.bytes).map_err(|_| invalid("retouch byte size overflow"))?;
    let memory = control.reserve_bytes(descriptor.bytes)?;
    let metadata = std::fs::symlink_metadata(path).map_err(io)?;
    if !metadata.is_file() || metadata.len() != descriptor.bytes {
        return Err(invalid(
            "retouch resource is missing, changed or not a regular file",
        ));
    }
    let mut file = std::fs::File::open(path).map_err(io)?;
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(|e| TerrainReadError::AllocationFailed(e.to_string()))?;
    if bytes.capacity() > size {
        return Err(invalid("retouch byte allocator exceeded admission"));
    }
    bytes.resize(size, 0);
    for chunk in bytes.chunks_mut(65536) {
        control.check_cancelled()?;
        file.read_exact(chunk).map_err(io)?;
    }
    let mut extra = [0];
    if file.read(&mut extra).map_err(io)? != 0
        || !format!("{:x}", Sha256::digest(&bytes)).eq_ignore_ascii_case(&descriptor.sha256)
    {
        return Err(TerrainReadError::SourceChanged(
            "retouch resource content no longer matches its recorded SHA-256".into(),
        ));
    }
    control.check_cancelled()?;
    Ok(Bytes {
        bytes,
        _memory: memory,
    })
}
fn decode(
    path: &Path,
    descriptor: &ManagedTerrainFile,
    grid: &ProcessingGrid,
    control: &TerrainReadControl,
) -> Result<PreparedStroke> {
    let input = read_file(
        path,
        descriptor,
        (HEADER + RETOUCH_MAX_POINTS_PER_STROKE * 16) as u64,
        control,
    )?;
    let b = &input.bytes;
    if b.len() < HEADER
        || &b[..8] != MAGIC
        || b[8..12] != RETOUCH_VERSION.to_le_bytes()
        || b[13..16] != [0; 3]
        || b[44..48] != [0; 4]
    {
        return Err(invalid("unsupported retouch stroke header"));
    }
    let mode = match b[12] {
        0 => TerrainBrushMode::Lighten,
        1 => TerrainBrushMode::Darken,
        2 => TerrainBrushMode::EraseShade,
        3 => TerrainBrushMode::PaintMask,
        4 => TerrainBrushMode::EraseMask,
        _ => return Err(invalid("unknown retouch brush mode")),
    };
    let count = u32::from_le_bytes(b[40..44].try_into().expect("fixed header")) as usize;
    if count == 0 || count > RETOUCH_MAX_POINTS_PER_STROKE || b.len() != HEADER + count * 16 {
        return Err(invalid("invalid retouch point count or trailing bytes"));
    }
    let _decoded = control.reserve_bytes(count as u64 * 16 + 256)?;
    let mut points = Vec::new();
    points
        .try_reserve_exact(count)
        .map_err(|e| TerrainReadError::AllocationFailed(e.to_string()))?;
    if points.capacity() > count {
        return Err(invalid("retouch point allocator exceeded admission"));
    }
    for chunk in b[HEADER..].chunks_exact(16) {
        if points.len().is_multiple_of(256) {
            control.check_cancelled()?;
        }
        points.push(TerrainEditPoint {
            x: i64::from_le_bytes(chunk[..8].try_into().expect("fixed point")),
            y: i64::from_le_bytes(chunk[8..].try_into().expect("fixed point")),
        });
    }
    let scalar =
        |start: usize| f64::from_le_bytes(b[start..start + 8].try_into().expect("fixed scalar"));
    let stroke = TerrainStrokeV1 {
        version: RETOUCH_VERSION,
        mode,
        brush: TerrainBrushV1 {
            radius_m: scalar(16),
            hardness: scalar(24),
            strength: scalar(32),
        },
        points,
    };
    let prepared = PreparedStroke::new(&stroke, grid, control)?;
    if prepared.stroke() != &stroke {
        return Err(invalid("retouch stroke is not canonically normalized"));
    }
    Ok(prepared)
}

struct IndexedStroke {
    reference: TerrainStrokeReference,
    path: PathBuf,
}
struct Layer {
    descriptor: TerrainRetouchLayer,
    strokes: Vec<IndexedStroke>,
    revision: [u8; 32],
}
/// Metadata only after verified bounded preparation. Asset owners must retain
/// their immutable file leases for this object's lifetime (Session does so).
pub struct PreparedRetouchResources {
    grid: ProcessingGrid,
    layers: Vec<Layer>,
    _memory: TerrainMemoryReservation,
}
impl PreparedRetouchResources {
    pub fn prepare(
        grid: &ProcessingGrid,
        layers: &[TerrainRetouchLayer],
        resolve: impl Fn(&ManagedTerrainFile) -> Result<PathBuf>,
        control: &TerrainReadControl,
    ) -> Result<Self> {
        control.check_cancelled()?;
        grid.validate().map_err(|e| invalid(e.to_string()))?;
        if layers.len() > 64 {
            return Err(invalid("retouch registry exceeds 64 layers"));
        }
        // First scan only borrowed lengths/counts. Structural validators build
        // duplicate-path sets, so even validation follows this admission.
        let mut bytes = 4096u64
            + match &grid.crs {
                carto_core::Crs::Proj { definition } => definition.len() as u64 * 4,
                _ => 0,
            };
        for layer in layers {
            if layer.resources.len() > RETOUCH_MAX_STROKES + 1 {
                return Err(invalid("retouch resource inventory exceeds 4097 files"));
            }
            // The ordered manifest can repeat one content-addressed chunk.
            // Its retained index therefore scales with encoded entries, not
            // only the count of unique files in the registry.
            if let Some(manifest) = &layer.manifest {
                bytes = bytes
                    .checked_add(
                        manifest
                            .bytes
                            .checked_mul(8)
                            .ok_or_else(|| invalid("retouch index allocation overflow"))?,
                    )
                    .ok_or_else(|| invalid("retouch metadata overflow"))?;
            }
            if layer.enabled && &layer.grid != grid {
                return Err(invalid(
                    "retouch grid changed; review the artwork before rendering",
                ));
            }
            for file in &layer.resources {
                bytes = bytes
                    .checked_add(2048 + file.path.len() as u64 * 16)
                    .ok_or_else(|| invalid("retouch metadata overflow"))?;
            }
            bytes = bytes
                .checked_add(
                    4096 + match &layer.grid.crs {
                        carto_core::Crs::Proj { definition } => definition.len() as u64 * 4,
                        _ => 0,
                    },
                )
                .ok_or_else(|| invalid("retouch metadata overflow"))?;
        }
        let memory = control.reserve_bytes(bytes)?;
        let mut prepared = Vec::new();
        prepared
            .try_reserve_exact(layers.len())
            .map_err(|e| TerrainReadError::AllocationFailed(e.to_string()))?;
        for layer in layers {
            control.check_cancelled()?;
            layer.validate().map_err(invalid)?;
            let mut strokes = Vec::new();
            if let Some(file) = &layer.manifest {
                let path = resolve(file)?;
                if path.as_os_str().len() > 1024 {
                    return Err(invalid("retouch managed file path exceeds 1024 bytes"));
                }
                let input = read_file(&path, file, MAX_MANIFEST, control)?;
                let _parse = control.reserve_bytes(
                    file.bytes
                        .checked_mul(8)
                        .and_then(|n| n.checked_add(65536))
                        .ok_or_else(|| invalid("retouch manifest allocation overflow"))?,
                )?;
                let manifest: TerrainRetouchManifest =
                    serde_json::from_slice(&input.bytes).map_err(|e| invalid(e.to_string()))?;
                if manifest.version != RETOUCH_VERSION
                    || manifest.grid != layer.grid
                    || manifest.kind != layer.kind
                    || manifest.strokes.len() > RETOUCH_MAX_STROKES
                {
                    return Err(invalid("retouch manifest metadata mismatch"));
                }
                let mut points = 0usize;
                let mut expected = std::collections::BTreeMap::new();
                expected.insert(file.path.as_str(), file);
                strokes
                    .try_reserve_exact(manifest.strokes.len())
                    .map_err(|e| TerrainReadError::AllocationFailed(e.to_string()))?;
                for reference in manifest.strokes {
                    control.check_cancelled()?;
                    points = points
                        .checked_add(reference.points as usize)
                        .ok_or_else(|| invalid("retouch point total overflow"))?;
                    if points > RETOUCH_MAX_POINTS {
                        return Err(invalid("retouch artwork exceeds 262144 points"));
                    }
                    if !layer.resources.contains(&reference.file) {
                        return Err(invalid("stroke chunk is absent from retained inventory"));
                    }
                    let path = resolve(&reference.file)?;
                    if path.as_os_str().len() > 1024 {
                        return Err(invalid("retouch managed file path exceeds 1024 bytes"));
                    }
                    let stroke = decode(&path, &reference.file, &layer.grid, control)?;
                    if stroke.stroke().mode.kind() != layer.kind
                        || stroke.stroke().points.len() != reference.points as usize
                        || stroke.bounds() != reference.bounds
                    {
                        return Err(invalid(
                            "retouch index differs from verified chunk geometry",
                        ));
                    }
                    strokes.push(IndexedStroke { reference, path });
                }
                for stroke in &strokes {
                    expected.insert(stroke.reference.file.path.as_str(), &stroke.reference.file);
                }
                if expected.len() != layer.resources.len()
                    || layer
                        .resources
                        .iter()
                        .any(|file| expected.get(file.path.as_str()) != Some(&file))
                {
                    return Err(invalid(
                        "retouch resource inventory contains unreferenced or conflicting files",
                    ));
                }
            }
            let revision = retouch_revision(layer, &strokes)?;
            prepared.push(Layer {
                descriptor: layer.clone(),
                strokes,
                revision,
            });
        }
        Ok(Self {
            grid: grid.clone(),
            layers: prepared,
            _memory: memory,
        })
    }
    pub fn layer(&self, id: TerrainRetouchId) -> Option<&TerrainRetouchLayer> {
        self.layers
            .iter()
            .find(|l| l.descriptor.id == id)
            .map(|l| &l.descriptor)
    }
    pub fn references(
        &self,
        id: TerrainRetouchId,
    ) -> Option<impl Iterator<Item = &TerrainStrokeReference>> {
        self.layers
            .iter()
            .find(|l| l.descriptor.id == id)
            .map(|l| l.strokes.iter().map(|s| &s.reference))
    }
    pub fn open(&self, max_work: u64) -> RetouchResourceReader<'_> {
        RetouchResourceReader {
            prepared: self,
            work: ReaderWork::Owned(RetouchWork::new(max_work)),
        }
    }
    /// A page/export owns one counter across all layers, windows and retries.
    /// Reopening native resources must not reset the admitted distance work.
    pub fn open_with_work<'a>(&'a self, work: &'a mut RetouchWork) -> RetouchResourceReader<'a> {
        RetouchResourceReader {
            prepared: self,
            work: ReaderWork::Borrowed(work),
        }
    }
}
fn retouch_revision(layer: &TerrainRetouchLayer, strokes: &[IndexedStroke]) -> Result<[u8; 32]> {
    struct Hash(Sha256);
    impl Write for Hash {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.update(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut hash = Hash(Sha256::new());
    // Only verified ordered chunk content affects pixels. UUIDs, managed paths
    // and the order of the deduplicated package inventory do not.
    serde_json::to_writer(
        &mut hash,
        &(
            RETOUCH_ALGORITHM,
            &layer.grid,
            layer.kind,
            layer.enabled,
            strokes.len(),
        ),
    )
    .map_err(|e| invalid(e.to_string()))?;
    for stroke in strokes {
        serde_json::to_writer(
            &mut hash,
            &(&stroke.reference.file.sha256, stroke.reference.file.bytes),
        )
        .map_err(|e| invalid(e.to_string()))?;
    }
    Ok(hash.0.finalize().into())
}
pub struct RetouchResourceReader<'a> {
    prepared: &'a PreparedRetouchResources,
    work: ReaderWork<'a>,
}
enum ReaderWork<'a> {
    Owned(RetouchWork),
    Borrowed(&'a mut RetouchWork),
}
impl ReaderWork<'_> {
    fn get_mut(&mut self) -> &mut RetouchWork {
        match self {
            Self::Owned(work) => work,
            Self::Borrowed(work) => work,
        }
    }
}
impl TerrainRetouchProvider for RetouchResourceReader<'_> {
    fn validate_grid(&self, grid: &ProcessingGrid) -> Result<()> {
        if &self.prepared.grid != grid {
            Err(invalid(
                "retouch provider grid differs from compiled processing grid",
            ))
        } else {
            Ok(())
        }
    }
    fn revision(&self, id: TerrainRetouchId) -> Option<[u8; 32]> {
        self.prepared
            .layers
            .iter()
            .find(|l| l.descriptor.id == id)
            .map(|l| l.revision)
    }
    fn read(
        &mut self,
        id: TerrainRetouchId,
        window: GridWindow,
        control: &TerrainReadControl,
    ) -> Result<RetouchField> {
        control.check_cancelled()?;
        let layer = self
            .prepared
            .layers
            .iter()
            .find(|l| l.descriptor.id == id)
            .ok_or_else(|| invalid("retouch layer is not prepared"))?;
        let mut field =
            RetouchField::new(&self.prepared.grid, layer.descriptor.kind, window, control)?;
        if !layer.descriptor.enabled {
            return Ok(field);
        }
        let right = window
            .x
            .checked_add(i64::from(window.width))
            .ok_or_else(|| invalid("retouch window overflow"))?;
        let bottom = window
            .y
            .checked_add(i64::from(window.height))
            .ok_or_else(|| invalid("retouch window overflow"))?;
        for stroke in &layer.strokes {
            control.check_cancelled()?;
            let b = stroke.reference.bounds;
            if b.max[0] <= window.x
                || b.max[1] <= window.y
                || b.min[0] >= right
                || b.min[1] >= bottom
            {
                continue;
            }
            let decoded = decode(
                &stroke.path,
                &stroke.reference.file,
                &layer.descriptor.grid,
                control,
            )?;
            field.apply(&decoded, self.work.get_mut(), control)?;
        }
        Ok(field)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::Crs;

    fn grid() -> ProcessingGrid {
        ProcessingGrid {
            crs: Crs::Epsg { code: 2056 },
            origin: [2_600_000., 1_200_000.],
            resolution_m: 1.,
            width: 32,
            height: 32,
        }
    }
    fn control() -> TerrainReadControl {
        TerrainReadControl::new(4 << 20).unwrap()
    }
    fn store(root: &Path, name: &str, bytes: &[u8]) -> ManagedTerrainFile {
        let path = format!("assets/terrain/{name}");
        let full = root.join(&path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(&full, bytes).unwrap();
        ManagedTerrainFile {
            path,
            sha256: format!("{:x}", Sha256::digest(bytes)),
            bytes: bytes.len() as u64,
        }
    }
    fn fixture(root: &Path) -> (TerrainRetouchLayer, TerrainRetouchManifest) {
        let c = control();
        let stroke = PreparedStroke::new(
            &TerrainStrokeV1 {
                version: RETOUCH_VERSION,
                mode: TerrainBrushMode::PaintMask,
                brush: TerrainBrushV1 {
                    radius_m: 2.,
                    hardness: 1.,
                    strength: 0.5,
                },
                points: vec![TerrainEditPoint { x: 512, y: 512 }],
            },
            &grid(),
            &c,
        )
        .unwrap();
        let mut bytes = Vec::new();
        write_stroke(&stroke, &mut bytes, &c).unwrap();
        let chunk = store(root, "stroke.bin", &bytes);
        let manifest = TerrainRetouchManifest {
            version: RETOUCH_VERSION,
            grid: grid(),
            kind: TerrainRetouchKind::Mask,
            strokes: vec![TerrainStrokeReference {
                file: chunk.clone(),
                points: 1,
                bounds: stroke.bounds(),
            }],
        };
        let file = store(
            root,
            "manifest.json",
            &serde_json::to_vec(&manifest).unwrap(),
        );
        (
            TerrainRetouchLayer {
                id: TerrainRetouchId::new(),
                kind: TerrainRetouchKind::Mask,
                grid: grid(),
                enabled: true,
                manifest: Some(file.clone()),
                resources: vec![file, chunk],
            },
            manifest,
        )
    }
    fn open(
        root: &Path,
        layer: &TerrainRetouchLayer,
        c: &TerrainReadControl,
    ) -> Result<PreparedRetouchResources> {
        PreparedRetouchResources::prepare(
            &grid(),
            std::slice::from_ref(layer),
            |file| Ok(root.join(&file.path)),
            c,
        )
    }
    #[test]
    fn canonical_chunk_round_trip_and_cold_reopen_keep_exact_mask() {
        let dir = tempfile::tempdir().unwrap();
        let (layer, _) = fixture(dir.path());
        let c = control();
        let window = GridWindow {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
        for _ in 0..2 {
            let prepared = open(dir.path(), &layer, &c).unwrap();
            let mut reader = prepared.open(1000);
            let field = reader.read(layer.id, window, &c).unwrap();
            assert_eq!(field.coefficients(), &[[0.5, 0.]]);
            assert!(c.used_bytes() > 0);
        }
        assert_eq!(c.used_bytes(), 0);
    }
    #[test]
    fn reopened_readers_share_one_cumulative_distance_allowance() {
        let dir = tempfile::tempdir().unwrap();
        let (layer, _) = fixture(dir.path());
        let c = control();
        let prepared = open(dir.path(), &layer, &c).unwrap();
        let window = GridWindow {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
        let mut work = RetouchWork::new(16);
        {
            let mut first = prepared.open_with_work(&mut work);
            let field = first.read(layer.id, window, &c).unwrap();
            assert_eq!(field.coefficients(), &[[0.5, 0.]]);
        }
        assert_eq!(work.used(), 16);
        {
            let mut next = prepared.open_with_work(&mut work);
            assert!(matches!(
                next.read(layer.id, window, &c),
                Err(TerrainReadError::UnsupportedFootprint(_))
            ));
        }
        assert_eq!(work.used(), 16);
        drop(prepared);
        assert_eq!(c.used_bytes(), 0);
    }
    #[test]
    fn every_spatial_index_is_verified_even_when_outside_requested_region() {
        let dir = tempfile::tempdir().unwrap();
        let (mut layer, mut manifest) = fixture(dir.path());
        manifest.strokes[0].bounds = TerrainStrokeBounds {
            min: [1_000, 1_000],
            max: [1_001, 1_001],
        };
        let changed = store(
            dir.path(),
            "manifest.json",
            &serde_json::to_vec(&manifest).unwrap(),
        );
        layer.resources[0] = changed.clone();
        layer.manifest = Some(changed);
        let c = control();
        assert!(
            matches!(open(dir.path(), &layer, &c), Err(TerrainReadError::InvalidSource(message)) if message.contains("index differs"))
        );
        assert_eq!(c.used_bytes(), 0);
    }
    #[test]
    fn changed_chunk_refuses_preparation_and_subsequent_execution() {
        let dir = tempfile::tempdir().unwrap();
        let (mut layer, manifest) = fixture(dir.path());
        let c = control();
        let prepared = open(dir.path(), &layer, &c).unwrap();
        let path = dir.path().join(&manifest.strokes[0].file.path);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[32..40].copy_from_slice(&0.75f64.to_le_bytes());
        std::fs::write(path, bytes).unwrap();
        let mut reader = prepared.open(1000);
        assert!(matches!(
            reader.read(
                layer.id,
                GridWindow {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 1
                },
                &c
            ),
            Err(TerrainReadError::SourceChanged(_))
        ));
        drop(prepared);
        // Disabling artwork is not permission to accept corrupt durable files.
        layer.enabled = false;
        assert!(matches!(
            open(dir.path(), &layer, &c),
            Err(TerrainReadError::SourceChanged(_))
        ));
        assert_eq!(c.used_bytes(), 0);
    }
    #[test]
    fn cancellation_and_metadata_budget_fail_before_resolver_or_leaked_reservations() {
        let dir = tempfile::tempdir().unwrap();
        let (layer, _) = fixture(dir.path());
        for cancelled in [false, true] {
            let c = TerrainReadControl::new(1).unwrap();
            if cancelled {
                c.cancel();
            }
            let result = PreparedRetouchResources::prepare(
                &grid(),
                std::slice::from_ref(&layer),
                |_| panic!("metadata admission must precede file resolution"),
                &c,
            );
            assert!(matches!(
                result,
                Err(TerrainReadError::Cancelled | TerrainReadError::BudgetExceeded { .. })
            ));
            assert_eq!(c.used_bytes(), 0);
        }
    }
    #[test]
    fn borrowed_metadata_is_admitted_before_allocating_path_validation() {
        let dir = tempfile::tempdir().unwrap();
        let (mut layer, _) = fixture(dir.path());
        // Caller-owned input is intentionally oversized. Admission must fail
        // before a validator allocates lowercase copies or path-segment arrays.
        layer.resources[1].path = format!("assets/terrain/{}", "a/".repeat(100_000));
        let c = TerrainReadControl::new(1).unwrap();
        assert!(matches!(
            open(dir.path(), &layer, &c),
            Err(TerrainReadError::BudgetExceeded { .. })
        ));
        assert_eq!(c.used_bytes(), 0);
    }
    #[test]
    fn revision_uses_ordered_content_not_navigation_or_storage_paths() {
        let dir = tempfile::tempdir().unwrap();
        let (layer, manifest) = fixture(dir.path());
        let first = IndexedStroke {
            reference: manifest.strokes[0].clone(),
            path: PathBuf::from("unused-a"),
        };
        let mut second = IndexedStroke {
            reference: manifest.strokes[0].clone(),
            path: PathBuf::from("unused-b"),
        };
        second.reference.file.sha256 = "a".repeat(64);
        let mut strokes = vec![first, second];
        let original = retouch_revision(&layer, &strokes).unwrap();
        let mut clone = layer.clone();
        clone.id = TerrainRetouchId::new();
        clone.resources.reverse();
        strokes[0].reference.file.path = "assets/terrain/relocated.bin".into();
        assert_eq!(original, retouch_revision(&clone, &strokes).unwrap());
        clone.enabled = false;
        assert_ne!(original, retouch_revision(&clone, &strokes).unwrap());
        strokes.reverse();
        assert_ne!(original, retouch_revision(&layer, &strokes).unwrap());
    }
}
