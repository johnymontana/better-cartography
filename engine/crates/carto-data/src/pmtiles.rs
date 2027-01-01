//! On-demand PMTiles v3 reads over local files or GDAL's HTTP range client.
//! Format: https://github.com/protomaps/PMTiles/blob/main/spec/v3/spec.md
use crate::DataError;
use carto_core::Bbox;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex, PoisonError};
const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_ENTRIES: usize = 1_000_000;
const LEAF_CACHE_SIZE: usize = 64;
fn invalid(message: impl std::fmt::Display) -> DataError {
    DataError::Other(format!("PMTiles: {message}"))
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TileType {
    Mvt,
    Png,
    Jpeg,
    Webp,
    Avif,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PmtilesVectorLayer {
    pub id: String,
    #[serde(default)]
    pub fields: BTreeMap<String, String>,
    #[serde(default, rename = "minzoom", alias = "min_zoom")]
    pub min_zoom: Option<u8>,
    #[serde(default, rename = "maxzoom", alias = "max_zoom")]
    pub max_zoom: Option<u8>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PmtilesInfo {
    pub tile_type: TileType,
    pub min_zoom: u8,
    pub max_zoom: u8,
    /// Longitude/latitude degrees.
    pub bounds: Bbox,
    /// Longitude, latitude, zoom.
    pub center: [f64; 3],
    pub metadata: Value,
    pub vector_layers: Vec<PmtilesVectorLayer>,
    pub attribution: Option<String>,
}
/// Reads exactly a byte range; short reads are errors, never partial tiles.
pub trait RangeSource: Send + Sync {
    fn read(&self, offset: u64, len: usize) -> Result<Vec<u8>, DataError>;
}
pub struct FileSource(Mutex<File>);
impl FileSource {
    pub fn open(path: &str) -> Result<Self, DataError> {
        Ok(Self(Mutex::new(
            File::open(path).map_err(|e| invalid(format!("{path}: {e}")))?,
        )))
    }
}
impl RangeSource for FileSource {
    fn read(&self, offset: u64, len: usize) -> Result<Vec<u8>, DataError> {
        checked_len(len)?;
        let mut bytes = vec![0; len];
        let mut file = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        file.seek(SeekFrom::Start(offset)).map_err(invalid)?;
        file.read_exact(&mut bytes).map_err(invalid)?;
        Ok(bytes)
    }
}
struct VsiFile(*mut gdal_sys::VSILFILE);
// SAFETY: the handle is accessed only under VsiRangeSource's mutex. GDAL
// file handles may move between threads but cannot be used concurrently.
unsafe impl Send for VsiFile {}
impl Drop for VsiFile {
    fn drop(&mut self) {
        // SAFETY: this owns one live handle returned by VSIFOpenExL.
        unsafe {
            gdal_sys::VSIFCloseL(self.0);
        }
    }
}
pub struct VsiRangeSource {
    file: Mutex<VsiFile>,
    /// The archive URL, to redact from GDAL's messages.
    url: String,
}
impl VsiRangeSource {
    pub fn open(url: &str) -> Result<Self, DataError> {
        crate::raster::configure_gdal();
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(invalid(
                "remote archive URL must start with http:// or https://",
            ));
        }
        if url.contains('\0') {
            return Err(invalid("archive URL contains a NUL byte"));
        }
        // Archives have no sidecars. Encode the complete URL as one VSI
        // option so signed URLs retain their own query parameters.
        use std::fmt::Write;
        let mut encoded = String::new();
        for byte in url.bytes() {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                encoded.push(char::from(byte));
            } else {
                write!(&mut encoded, "%{byte:02X}").expect("write to String");
            }
        }
        let path = CString::new(format!("/vsicurl?empty_dir=yes&url={encoded}"))
            .expect("percent-encoded URL");
        // SAFETY: path and mode remain valid for the call. The returned
        // handle is checked and owned by the mutex-protected wrapper.
        let file = unsafe {
            VSIErrorReset();
            gdal_sys::CPLErrorReset();
            gdal_sys::VSIFOpenExL(path.as_ptr(), c"rb".as_ptr(), 1)
        };
        if file.is_null() {
            return Err(vsi_error("could not open remote archive", url));
        }
        Ok(Self {
            file: Mutex::new(VsiFile(file)),
            url: url.to_string(),
        })
    }
}
impl RangeSource for VsiRangeSource {
    fn read(&self, offset: u64, len: usize) -> Result<Vec<u8>, DataError> {
        checked_len(len)?;
        let mut bytes = vec![0; len];
        let file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        // SAFETY: handle is live and exclusively locked; bytes has len
        // writable bytes, read with element size one. Seek uses SEEK_SET.
        unsafe {
            VSIErrorReset();
            gdal_sys::CPLErrorReset();
            if gdal_sys::VSIFSeekL(file.0, offset, 0) != 0 {
                return Err(vsi_error("could not seek remote archive", &self.url));
            }
            if gdal_sys::VSIFReadL(bytes.as_mut_ptr().cast(), 1, len, file.0) != len {
                return Err(vsi_error("short read of remote archive", &self.url));
            }
        }
        Ok(bytes)
    }
}
unsafe extern "C" {
    // GDAL's VSI error state (cpl_vsi_error.h), which gdal-sys does not
    // bind: `VSIFOpenExL(…, bSetError = TRUE)` and vsicurl's reads report an
    // HTTP failure there ("HTTP response code on <url>: 403"), not through
    // CPLError.
    fn VSIGetLastErrorMsg() -> *const std::ffi::c_char;
    fn VSIErrorReset();
}

/// GDAL's reason a remote archive could not be read, with `url`
/// redacted (`crate::tiles::redacted_message`): vsicurl's messages name the
/// URL it requested, query and user information included, and a presigned
/// archive's query is a credential.
fn vsi_error(context: &str, url: &str) -> DataError {
    // SAFETY: GDAL owns NUL-terminated thread-local error strings; a null
    // pointer is not dereferenced.
    let read = |ptr: *const std::ffi::c_char| {
        if ptr.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(ptr) }
                .to_string_lossy()
                .into_owned()
        }
    };
    let vsi = read(unsafe { VSIGetLastErrorMsg() });
    let message = if vsi.is_empty() {
        read(unsafe { gdal_sys::CPLGetLastErrorMsg() })
    } else {
        vsi
    };
    let message = crate::tiles::redacted_message(&message, url);
    if message.is_empty() {
        invalid(format!("{context}; check the archive URL and HTTP access"))
    } else {
        invalid(format!("{context}: {message}"))
    }
}
fn checked_len(len: usize) -> Result<(), DataError> {
    if len > MAX_BYTES {
        return Err(invalid("a range or expanded block exceeds 64 MiB"));
    }
    Ok(())
}
#[derive(Debug, Clone, Copy)]
struct Span {
    offset: u64,
    length: u64,
}
impl Span {
    fn subrange(self, offset: u64, length: u64) -> Result<(u64, usize), DataError> {
        if offset
            .checked_add(length)
            .is_none_or(|end| end > self.length)
        {
            return Err(invalid("directory entry lies outside its section"));
        }
        let absolute = self
            .offset
            .checked_add(offset)
            .ok_or_else(|| invalid("offset overflow"))?;
        let len = usize::try_from(length).map_err(invalid)?;
        checked_len(len)?;
        Ok((absolute, len))
    }
    fn read(self, source: &dyn RangeSource) -> Result<Vec<u8>, DataError> {
        let (offset, len) = self.subrange(0, self.length)?;
        source.read(offset, len)
    }
}
#[derive(Clone, Copy)]
struct Header {
    root: Span,
    metadata: Span,
    leaves: Span,
    tiles: Span,
    internal: u8,
    compression: u8,
}
#[derive(Clone, Debug)]
struct Entry {
    id: u64,
    offset: u64,
    length: u64,
    run: u64,
}
type Directory = Arc<Vec<Entry>>;
type LeafCache = VecDeque<((u64, u64), Directory)>;
pub struct PmtilesReader {
    source: Arc<dyn RangeSource>,
    header: Header,
    info: PmtilesInfo,
    root: Directory,
    leaves: Mutex<LeafCache>,
}
impl PmtilesReader {
    pub fn open(path_or_url: &str) -> Result<Self, DataError> {
        let source: Arc<dyn RangeSource> =
            if path_or_url.starts_with("http://") || path_or_url.starts_with("https://") {
                Arc::new(VsiRangeSource::open(path_or_url)?)
            } else {
                Arc::new(FileSource::open(path_or_url)?)
            };
        Self::from_source(source)
    }
    pub fn from_source(source: Arc<dyn RangeSource>) -> Result<Self, DataError> {
        let bytes = source.read(0, 127)?;
        if bytes.len() != 127 || &bytes[..7] != b"PMTiles" || bytes[7] != 3 {
            return Err(invalid("expected a version 3 archive header"));
        }
        let number = |i| u64::from_le_bytes(bytes[i..i + 8].try_into().expect("header field"));
        let span = |i| -> Result<Span, DataError> {
            let s = Span {
                offset: number(i),
                length: number(i + 8),
            };
            if (s.length > 0 && s.offset < 127) || s.offset.checked_add(s.length).is_none() {
                return Err(invalid("invalid archive section offset"));
            }
            Ok(s)
        };
        let header = Header {
            root: span(8)?,
            metadata: span(24)?,
            leaves: span(40)?,
            tiles: span(56)?,
            internal: bytes[97],
            compression: bytes[98],
        };
        if header.root.offset + header.root.length > 16_384 || header.root.length == 0 {
            return Err(invalid("root directory must fit within the first 16 KiB"));
        }
        for c in [header.internal, header.compression] {
            if !matches!(c, 1 | 2 | 4) {
                return Err(invalid(format!(
                    "unsupported compression {c}; expected none, gzip or zstd"
                )));
            }
        }
        let tile_type = match bytes[99] {
            1 => TileType::Mvt,
            2 => TileType::Png,
            3 => TileType::Jpeg,
            4 => TileType::Webp,
            5 => TileType::Avif,
            n => return Err(invalid(format!("unsupported tile type {n}"))),
        };
        let (min_zoom, max_zoom) = (bytes[100], bytes[101]);
        if min_zoom > max_zoom || max_zoom > 30 {
            return Err(invalid(
                "zoom range must satisfy 0 ≤ minimum ≤ maximum ≤ 30",
            ));
        }
        let degree = |i| {
            f64::from(i32::from_le_bytes(
                bytes[i..i + 4].try_into().expect("header coordinate"),
            )) / 10_000_000.0
        };
        let bounds = Bbox::new(degree(102), degree(106), degree(110), degree(114));
        if !bounds.is_valid()
            || bounds.min_x < -180.0
            || bounds.max_x > 180.0
            || bounds.min_y < -90.0
            || bounds.max_y > 90.0
        {
            return Err(invalid("invalid geographic bounds"));
        }
        let center = [degree(119), degree(123), f64::from(bytes[118])];
        if center[0].abs() > 180.0 || center[1].abs() > 90.0 || bytes[118] > 30 {
            return Err(invalid("invalid archive center"));
        }
        let root = Arc::new(directory(&decompress(
            &header.root.read(source.as_ref())?,
            header.internal,
        )?)?);
        let metadata: Value = serde_json::from_slice(&decompress(
            &header.metadata.read(source.as_ref())?,
            header.internal,
        )?)
        .map_err(|e| invalid(format!("invalid metadata: {e}")))?;
        if !metadata.is_object() {
            return Err(invalid("metadata must be a JSON object"));
        }
        let vector_layers = match metadata.get("vector_layers") {
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|e| invalid(format!("invalid vector_layers: {e}")))?,
            None if tile_type == TileType::Mvt => {
                return Err(invalid("vector metadata needs vector_layers"));
            }
            None => Vec::new(),
        };
        let attribution = metadata
            .get("attribution")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let info = PmtilesInfo {
            tile_type,
            min_zoom,
            max_zoom,
            bounds,
            center,
            metadata,
            vector_layers,
            attribution,
        };
        Ok(Self {
            source,
            header,
            info,
            root,
            leaves: Mutex::new(VecDeque::new()),
        })
    }
    /// Verify a linked subset without the network dispatcher or visited
    /// tile cache. Header bounds describe an envelope, not every tile in it.
    /// Validate the section lengths and root, without reading the tile body.
    pub fn local_subset(path: &str) -> Result<PmtilesInfo, DataError> {
        if !std::path::Path::new(path).is_file() {
            return Err(invalid("archive unavailable"));
        }
        let file = File::open(path).map_err(invalid)?;
        let length = file.metadata().map_err(invalid)?.len();
        let reader = Self::from_source(Arc::new(FileSource(Mutex::new(file))))?;
        let header = &reader.header;
        if reader.root.is_empty()
            || header.tiles.length == 0
            || [
                &header.tiles,
                &header.leaves,
                &header.metadata,
                &header.root,
            ]
            .iter()
            .any(|section| section.length > 0 && section.offset + section.length > length)
        {
            return Err(invalid("empty or truncated archive"));
        }
        Ok(reader.info)
    }

    pub fn info(&self) -> &PmtilesInfo {
        &self.info
    }
    pub fn tile(&self, z: u8, x: u32, y: u32) -> Result<Option<Vec<u8>>, DataError> {
        let id = tile_id(z, x, y)?;
        if z < self.info.min_zoom || z > self.info.max_zoom {
            return Ok(None);
        }
        let mut entries = self.root.clone();
        for _ in 0..4 {
            let n = entries.partition_point(|e| e.id <= id);
            let Some(entry) = n.checked_sub(1).and_then(|n| entries.get(n)) else {
                return Ok(None);
            };
            if entry.run > 0 {
                if id - entry.id >= entry.run {
                    return Ok(None);
                }
                return self.read_tile(entry).map(Some);
            }
            entries = self.leaf(entry)?;
        }
        Err(invalid("directory nesting exceeds four levels"))
    }
    /// First stored image establishes raster tile dimensions without
    /// assuming the center exists or downloading a whole zoom level.
    pub(crate) fn first_tile(&self) -> Result<(u64, Vec<u8>), DataError> {
        let mut entries = self.root.clone();
        for _ in 0..4 {
            let entry = entries.first().ok_or_else(|| invalid("empty directory"))?;
            if entry.run > 0 {
                return self.read_tile(entry).map(|bytes| (entry.id, bytes));
            }
            entries = self.leaf(entry)?;
        }
        Err(invalid("directory nesting exceeds four levels"))
    }
    fn read_tile(&self, entry: &Entry) -> Result<Vec<u8>, DataError> {
        let (offset, len) = self.header.tiles.subrange(entry.offset, entry.length)?;
        decompress(&self.source.read(offset, len)?, self.header.compression)
    }
    fn leaf(&self, entry: &Entry) -> Result<Directory, DataError> {
        let key = (entry.offset, entry.length);
        {
            let mut cache = self.leaves.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(i) = cache.iter().position(|(k, _)| *k == key) {
                let cached = cache.remove(i).expect("present leaf");
                let value = cached.1.clone();
                cache.push_back(cached);
                return Ok(value);
            }
        }
        let (offset, len) = self.header.leaves.subrange(entry.offset, entry.length)?;
        let value = Arc::new(directory(&decompress(
            &self.source.read(offset, len)?,
            self.header.internal,
        )?)?);
        let mut cache = self.leaves.lock().unwrap_or_else(PoisonError::into_inner);
        cache.retain(|(k, _)| *k != key);
        cache.push_back((key, value.clone()));
        while cache.len() > LEAF_CACHE_SIZE
            || cache
                .iter()
                .map(|(_, entries)| entries.len() * std::mem::size_of::<Entry>())
                .sum::<usize>()
                > MAX_BYTES
        {
            cache.pop_front();
        }
        Ok(value)
    }
}
fn decompress(bytes: &[u8], compression: u8) -> Result<Vec<u8>, DataError> {
    checked_len(bytes.len())?;
    let reader: Box<dyn Read + '_> = match compression {
        1 => return Ok(bytes.to_vec()),
        2 => Box::new(flate2::read::GzDecoder::new(bytes)),
        4 => Box::new(
            ruzstd::decoding::StreamingDecoder::new_with_max_window_size(bytes, MAX_BYTES as u64)
                .map_err(invalid)?,
        ),
        _ => return Err(invalid("unsupported compression")),
    };
    let mut out = Vec::new();
    reader
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut out)
        .map_err(invalid)?;
    checked_len(out.len())?;
    Ok(out)
}
fn varint(bytes: &mut &[u8]) -> Result<u64, DataError> {
    let mut value = 0;
    for shift in (0..70).step_by(7) {
        let (&byte, rest) = bytes
            .split_first()
            .ok_or_else(|| invalid("truncated directory varint"))?;
        *bytes = rest;
        if shift == 63 && byte > 1 {
            return Err(invalid("directory varint overflow"));
        }
        value |= u64::from(byte & 127) << shift;
        if byte < 128 {
            return Ok(value);
        }
    }
    Err(invalid("directory varint overflow"))
}
fn directory(mut bytes: &[u8]) -> Result<Vec<Entry>, DataError> {
    let count = usize::try_from(varint(&mut bytes)?).map_err(invalid)?;
    if count == 0 || count > MAX_ENTRIES || count > bytes.len() / 4 {
        return Err(invalid("invalid directory entry count"));
    }
    let mut entries = Vec::with_capacity(count);
    let mut id: u64 = 0;
    for i in 0..count {
        let delta = varint(&mut bytes)?;
        if i > 0 && delta == 0 {
            return Err(invalid("directory tile IDs must increase"));
        }
        id = id
            .checked_add(delta)
            .ok_or_else(|| invalid("tile ID overflow"))?;
        entries.push(Entry {
            id,
            offset: 0,
            length: 0,
            run: 0,
        });
    }
    for entry in &mut entries {
        entry.run = varint(&mut bytes)?;
    }
    for entry in &mut entries {
        entry.length = varint(&mut bytes)?;
        if entry.length == 0 {
            return Err(invalid("directory entry has zero length"));
        }
    }
    let mut end = 0;
    for (i, entry) in entries.iter_mut().enumerate() {
        let value = varint(&mut bytes)?;
        entry.offset = if value == 0 && i > 0 {
            end
        } else {
            value
                .checked_sub(1)
                .ok_or_else(|| invalid("invalid first directory offset"))?
        };
        end = entry
            .offset
            .checked_add(entry.length)
            .ok_or_else(|| invalid("directory offset overflow"))?;
    }
    if !bytes.is_empty() {
        return Err(invalid("trailing directory bytes"));
    }
    Ok(entries)
}
/// PMTiles' cumulative Hilbert tile ID; zooms through 30 fit in u64.
pub fn tile_id(z: u8, mut x: u32, mut y: u32) -> Result<u64, DataError> {
    crate::tiles::TileCoord::new(z, x, y)?;
    let n = 1u32 << z;
    let mut distance = 0u64;
    let mut s = n / 2;
    while s > 0 {
        let (rx, ry) = (u32::from(x & s != 0), u32::from(y & s != 0));
        distance += u64::from(s) * u64::from(s) * u64::from((3 * rx) ^ ry);
        if ry == 0 {
            if rx == 1 {
                x = n - 1 - x;
                y = n - 1 - y;
            }
            std::mem::swap(&mut x, &mut y);
        }
        s /= 2;
    }
    Ok(((1u64 << (2 * z)) - 1) / 3 + distance)
}
/// Minimal deterministic fixture writer shared by render/session tests.
#[doc(hidden)]
pub mod test_archives {
    use super::*;
    use std::io::Write;
    fn varint(mut value: u64, out: &mut Vec<u8>) {
        while value >= 128 {
            out.push((value as u8 & 127) | 128);
            value >>= 7;
        }
        out.push(value as u8);
    }
    pub(super) fn directory(entries: &[Entry]) -> Vec<u8> {
        let mut out = Vec::new();
        varint(entries.len() as u64, &mut out);
        let mut last = 0;
        for e in entries {
            varint(e.id - last, &mut out);
            last = e.id;
        }
        for e in entries {
            varint(e.run, &mut out);
        }
        for e in entries {
            varint(e.length, &mut out);
        }
        let mut end = 0;
        for (i, e) in entries.iter().enumerate() {
            varint(
                if i > 0 && e.offset == end {
                    0
                } else {
                    e.offset + 1
                },
                &mut out,
            );
            end = e.offset + e.length;
        }
        out
    }
    pub(super) fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut w = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        w.write_all(bytes).unwrap();
        w.finish().unwrap()
    }
    #[allow(clippy::too_many_arguments)]
    pub(super) fn assemble(
        kind: TileType,
        root: Vec<u8>,
        metadata: Vec<u8>,
        leaves: Vec<u8>,
        tiles: Vec<u8>,
        internal: u8,
        compression: u8,
        zooms: (u8, u8),
    ) -> Vec<u8> {
        let mut out = vec![0; 127];
        out[..7].copy_from_slice(b"PMTiles");
        out[7] = 3;
        for (field, bytes) in [(8, root), (24, metadata), (40, leaves), (56, tiles)] {
            let offset = out.len() as u64;
            out[field..field + 8].copy_from_slice(&offset.to_le_bytes());
            out[field + 8..field + 16].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
            out.extend(bytes);
        }
        out[97] = internal;
        out[98] = compression;
        out[99] = match kind {
            TileType::Mvt => 1,
            TileType::Png => 2,
            TileType::Jpeg => 3,
            TileType::Webp => 4,
            TileType::Avif => 5,
        };
        out[100] = zooms.0;
        out[101] = zooms.1;
        out[118] = zooms.0;
        for (i, value) in [
            (102, -1800000000i32),
            (106, -850511288),
            (110, 1800000000),
            (114, 850511288),
        ] {
            out[i..i + 4].copy_from_slice(&value.to_le_bytes());
        }
        out
    }
    pub fn archive(kind: TileType, tiles: &[(u8, u32, u32, Vec<u8>)], metadata: Value) -> Vec<u8> {
        let mut sorted: Vec<_> = tiles.iter().collect();
        sorted.sort_by_key(|(z, x, y, _)| tile_id(*z, *x, *y).unwrap());
        let (mut entries, mut contents) = (Vec::new(), Vec::new());
        for (z, x, y, bytes) in sorted {
            let bytes = gzip(bytes);
            entries.push(Entry {
                id: tile_id(*z, *x, *y).unwrap(),
                offset: contents.len() as u64,
                length: bytes.len() as u64,
                run: 1,
            });
            contents.extend(bytes);
        }
        assemble(
            kind,
            gzip(&directory(&entries)),
            gzip(&serde_json::to_vec(&metadata).unwrap()),
            Vec::new(),
            contents,
            2,
            2,
            (
                tiles.iter().map(|t| t.0).min().unwrap_or(0),
                tiles.iter().map(|t| t.0).max().unwrap_or(0),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use test_archives::{assemble, directory as encode_directory, gzip};
    struct Memory {
        bytes: Vec<u8>,
        reads: Mutex<Vec<(u64, usize)>>,
    }
    impl RangeSource for Memory {
        fn read(&self, offset: u64, len: usize) -> Result<Vec<u8>, DataError> {
            self.reads.lock().unwrap().push((offset, len));
            let end = (offset as usize)
                .checked_add(len)
                .ok_or_else(|| invalid("overflow"))?;
            self.bytes
                .get(offset as usize..end)
                .map(<[u8]>::to_vec)
                .ok_or_else(|| invalid("short fixture read"))
        }
    }
    fn memory(bytes: Vec<u8>) -> Arc<Memory> {
        Arc::new(Memory {
            bytes,
            reads: Mutex::new(Vec::new()),
        })
    }
    fn metadata() -> Value {
        serde_json::json!({"attribution":"Test contributors","vector_layers":[{"id":"water","fields":{"class":"String"},"minzoom":0,"maxzoom":14}]})
    }
    fn zstd(bytes: &[u8]) -> Vec<u8> {
        // A standard one-block Zstandard frame, with a raw last block.
        // Writing it directly keeps the fixture independent of native zstd.
        assert!(bytes.len() < 256);
        let mut out = vec![0x28, 0xb5, 0x2f, 0xfd, 0x20, bytes.len() as u8];
        let header = ((bytes.len() as u32) << 3) | 1;
        out.extend_from_slice(&header.to_le_bytes()[..3]);
        out.extend(bytes);
        out
    }
    #[test]
    fn hilbert_ids_match_the_format_and_cover_each_zoom() {
        for (z, x, y, id) in [
            (0, 0, 0, 0),
            (1, 0, 0, 1),
            (1, 0, 1, 2),
            (1, 1, 1, 3),
            (1, 1, 0, 4),
            (2, 0, 0, 5),
            (12, 3423, 1763, 19_078_479),
        ] {
            assert_eq!(tile_id(z, x, y).unwrap(), id);
        }
        for z in 0..6 {
            let mut ids: Vec<_> = (0..1 << z)
                .flat_map(|x| (0..1 << z).map(move |y| tile_id(z, x, y).unwrap()))
                .collect();
            ids.sort();
            let first = ((1u64 << (2 * z)) - 1) / 3;
            assert_eq!(ids, (first..first + (1u64 << (2 * z))).collect::<Vec<_>>());
        }
        assert!(tile_id(31, 0, 0).is_err());
        assert!(tile_id(1, 2, 0).is_err());
    }
    #[test]
    fn gzip_mvt_archive_reads_info_tiles_and_missing_entries() {
        let bytes = crate::tiles::test_tiles::mvt();
        let archive = test_archives::archive(
            TileType::Mvt,
            &[(0, 0, 0, bytes.clone()), (1, 0, 0, bytes.clone())],
            metadata(),
        );
        let reader = PmtilesReader::from_source(memory(archive)).unwrap();
        assert_eq!(reader.info().tile_type, TileType::Mvt);
        assert_eq!(
            reader.info().attribution.as_deref(),
            Some("Test contributors")
        );
        assert_eq!(reader.info().vector_layers[0].id, "water");
        assert_eq!(reader.info().vector_layers[0].fields["class"], "String");
        assert_eq!(reader.info().vector_layers[0].max_zoom, Some(14));
        assert_eq!(reader.tile(0, 0, 0).unwrap(), Some(bytes.clone()));
        assert_eq!(reader.tile(1, 0, 0).unwrap(), Some(bytes));
        assert!(reader.tile(1, 1, 1).unwrap().is_none());
        assert!(reader.tile(2, 0, 0).unwrap().is_none());
        assert_eq!(
            crate::tiles::decode_mvt(&reader.tile(0, 0, 0).unwrap().unwrap(), 0, 0, 0)
                .unwrap()
                .len(),
            2
        );
    }
    #[test]
    fn run_lengths_leaves_and_zstd_are_read_with_an_lru() {
        let leaf0 = zstd(&encode_directory(&[Entry {
            id: 0,
            offset: 0,
            length: 3,
            run: 1,
        }]));
        let leaf1 = zstd(&encode_directory(&[Entry {
            id: 1,
            offset: 3,
            length: 3,
            run: 3,
        }]));
        let root = zstd(&encode_directory(&[
            Entry {
                id: 0,
                offset: 0,
                length: leaf0.len() as u64,
                run: 0,
            },
            Entry {
                id: 1,
                offset: leaf0.len() as u64,
                length: leaf1.len() as u64,
                run: 0,
            },
        ]));
        let mut leaves = leaf0;
        leaves.extend(leaf1);
        let source = memory(assemble(
            TileType::Png,
            root,
            zstd(b"{}"),
            leaves,
            b"abcdef".to_vec(),
            4,
            1,
            (0, 1),
        ));
        let reader = PmtilesReader::from_source(source.clone()).unwrap();
        assert_eq!(reader.tile(0, 0, 0).unwrap(), Some(b"abc".to_vec()));
        assert_eq!(reader.tile(1, 0, 0).unwrap(), Some(b"def".to_vec()));
        let reads = source.reads.lock().unwrap().len();
        assert_eq!(reader.tile(1, 0, 1).unwrap(), Some(b"def".to_vec()));
        assert_eq!(
            source.reads.lock().unwrap().len(),
            reads + 1,
            "cached leaf only reads tile bytes"
        );
        assert_eq!(reader.tile(1, 1, 1).unwrap(), Some(b"def".to_vec()));
        assert!(reader.tile(1, 1, 0).unwrap().is_none());
        assert_eq!(reader.leaves.lock().unwrap().len(), 2);
    }
    #[test]
    fn malformed_archives_and_directory_overflows_are_errors() {
        // Reject a 72 MiB Zstandard history window before allocating it,
        // even when the actual expanded payload would be tiny.
        assert!(decompress(&[0x28, 0xb5, 0x2f, 0xfd, 0, 129, 1, 0, 0], 4).is_err());
        let good = test_archives::archive(
            TileType::Png,
            &[(0, 0, 0, b"tile".to_vec())],
            serde_json::json!({}),
        );
        for (offset, value) in [(0, 0), (7, 2), (97, 3), (99, 0), (101, 31)] {
            let mut bad = good.clone();
            bad[offset] = value;
            assert!(PmtilesReader::from_source(memory(bad)).is_err());
        }
        assert!(PmtilesReader::from_source(memory(good[..80].to_vec())).is_err());
        for bytes in [
            vec![0],
            vec![0xff; 12],
            vec![1, 0, 1, 0, 1],
            vec![1, 0, 1, 1, 0],
            vec![2, 0, 0, 1, 1, 1, 1, 1, 1],
        ] {
            assert!(directory(&bytes).is_err(), "{bytes:?}");
        }
        let bad = assemble(
            TileType::Png,
            gzip(&encode_directory(&[Entry {
                id: 0,
                offset: 999,
                length: 4,
                run: 1,
            }])),
            gzip(b"{}"),
            vec![],
            b"tile".to_vec(),
            2,
            1,
            (0, 0),
        );
        assert!(
            PmtilesReader::from_source(memory(bad))
                .unwrap()
                .tile(0, 0, 0)
                .is_err()
        );
    }
    #[test]
    fn local_and_http_range_sources_return_the_same_archive() {
        let bytes = crate::tiles::test_tiles::mvt();
        let archive =
            test_archives::archive(TileType::Mvt, &[(0, 0, 0, bytes.clone())], metadata());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.pmtiles");
        std::fs::write(&path, &archive).unwrap();
        let server = carto_testkit::tiles::TileServer::start(move |path| {
            (path == "/test.pmtiles?token=abc%2F123&expires=123")
                .then(|| ("application/vnd.pmtiles", archive.clone()))
        });
        for path in [
            path.to_string_lossy().into_owned(),
            server.url("/test.pmtiles?token=abc%2F123&expires=123"),
        ] {
            let reader = PmtilesReader::open(&path).unwrap();
            assert_eq!(reader.tile(0, 0, 0).unwrap(), Some(bytes.clone()));
        }
        assert!(!server.requests().is_empty());
        assert!(
            server
                .requests()
                .iter()
                .all(|path| path == "/test.pmtiles?token=abc%2F123&expires=123")
        );
        fn send_sync<T: Send + Sync>() {}
        send_sync::<PmtilesReader>();
    }

    #[test]
    fn leaf_directory_cache_keeps_the_most_recent_sixty_four() {
        let mut coords: Vec<_> = (0..16)
            .flat_map(|x| (0..16).map(move |y| (4, x, y)))
            .collect();
        coords.sort_by_key(|(z, x, y)| tile_id(*z, *x, *y).unwrap());
        coords.truncate(70);
        let (mut root, mut leaves) = (Vec::new(), Vec::new());
        for (z, x, y) in &coords {
            let id = tile_id(*z, *x, *y).unwrap();
            let leaf = gzip(&encode_directory(&[Entry {
                id,
                offset: 0,
                length: 1,
                run: 1,
            }]));
            root.push(Entry {
                id,
                offset: leaves.len() as u64,
                length: leaf.len() as u64,
                run: 0,
            });
            leaves.extend(leaf);
        }
        let source = memory(assemble(
            TileType::Png,
            gzip(&encode_directory(&root)),
            gzip(b"{}"),
            leaves,
            vec![42],
            2,
            1,
            (4, 4),
        ));
        let reader = PmtilesReader::from_source(source.clone()).unwrap();
        for (z, x, y) in &coords {
            assert_eq!(reader.tile(*z, *x, *y).unwrap(), Some(vec![42]));
        }
        assert_eq!(reader.leaves.lock().unwrap().len(), 64);
        let (z, x, y) = coords[69];
        let before = source.reads.lock().unwrap().len();
        reader.tile(z, x, y).unwrap();
        assert_eq!(
            source.reads.lock().unwrap().len(),
            before + 1,
            "recent directory hit"
        );
        let (z, x, y) = coords[0];
        reader.tile(z, x, y).unwrap();
        assert_eq!(
            source.reads.lock().unwrap().len(),
            before + 3,
            "old directory was evicted"
        );
    }

    /// Protomaps' public daily build. Only header/directory/tile ranges are fetched.
    #[test]
    #[ignore = "requires public Protomaps archive network access"]
    fn pmtiles_remote_reads_a_public_archive_by_range() {
        let url = std::env::var("CARTO_PMTILES_URL")
            .unwrap_or_else(|_| "https://build.protomaps.com/20261010.pmtiles".into());
        let reader = PmtilesReader::open(&url).unwrap();
        assert_eq!(reader.info().tile_type, TileType::Mvt);
        assert!(
            reader
                .info()
                .vector_layers
                .iter()
                .any(|layer| layer.id == "water")
        );
        let bytes = reader.tile(0, 0, 0).unwrap().expect("world tile");
        let features = crate::tiles::decode_mvt(&bytes, 0, 0, 0).unwrap();
        assert!(
            features
                .iter()
                .any(|feature| feature.source_layer == "water")
        );
    }
}
