//! An append-only scratch index. Keep a fixed number of bucket heads in
//! memory, with links and object bodies on disk. No reliance on PBF element
//! ordering, contiguous IDs or all members being in the same extract.
use super::*;
use std::hash::{BuildHasher, RandomState};
use std::io::{Seek, SeekFrom};

const HEADERS: usize = 1 << 19;
const RECORD: usize = 25;

pub(super) struct Store {
    heads: Vec<u64>,
    hash: RandomState,
    file: File,
    end: u64,
    budget: u64,
    work: usize,
    pub stats: Statistics,
}

struct Entry {
    next: u64,
    id: i64,
    kind: Kind,
    version: i32,
    len: usize,
    offset: u64,
}

impl Store {
    pub fn new(dir: &Path, budget: u64) -> Result<Self> {
        Ok(Self {
            heads: vec![0; HEADERS],
            hash: RandomState::new(),
            file: tempfile::tempfile_in(dir).map_err(|_| IO)?,
            end: 1,
            budget,
            work: 0,
            stats: Statistics::default(),
        })
    }

    fn bucket(&self, kind: Kind, id: i64) -> usize {
        self.hash.hash_one((kind, id)) as usize % HEADERS
    }

    pub fn charge_work(&mut self, bytes: usize) -> Result<()> {
        self.work += bytes;
        if self.work > 512 << 20 {
            return Err(LIMIT);
        }
        Ok(())
    }

    fn entry(&mut self, offset: u64) -> Result<Entry> {
        let mut b = [0; RECORD];
        self.file.seek(SeekFrom::Start(offset)).map_err(|_| IO)?;
        self.file.read_exact(&mut b).map_err(|_| IO)?;
        Ok(Entry {
            next: u64::from_le_bytes(b[..8].try_into().unwrap()),
            id: i64::from_le_bytes(b[8..16].try_into().unwrap()),
            version: i32::from_le_bytes(b[16..20].try_into().unwrap()),
            len: u32::from_le_bytes(b[20..24].try_into().unwrap()) as usize,
            kind: match b[24] {
                0 => Kind::Node,
                1 => Kind::Way,
                2 => Kind::Relation,
                _ => return Err(IO),
            },
            offset,
        })
    }

    fn read(&mut self, entry: &Entry) -> Result<Vec<u8>> {
        self.charge_work(entry.len)?;
        let mut bytes = vec![0; entry.len];
        self.file
            .seek(SeekFrom::Start(entry.offset + RECORD as u64))
            .map_err(|_| IO)?;
        self.file.read_exact(&mut bytes).map_err(|_| IO)?;
        Ok(bytes)
    }

    fn lookup(
        &mut self,
        kind: Kind,
        id: i64,
        version: Option<i32>,
    ) -> Result<(Option<Entry>, bool)> {
        let mut offset = self.heads[self.bucket(kind, id)];
        let mut first = None;
        let mut count = 0;
        let mut links = 0;
        while offset != 0 {
            links += 1;
            if links > 256 {
                return Err(LIMIT);
            }
            let e = self.entry(offset)?;
            offset = e.next;
            if e.kind == kind && e.id == id {
                count += 1;
                if version.is_some_and(|v| v == e.version) {
                    return Ok((Some(e), false));
                }
                if first.as_ref().is_none_or(|a: &Entry| a.version < e.version) {
                    first = Some(e)
                }
            }
        }
        Ok((first, count > 1))
    }

    pub fn insert(
        &mut self,
        id: i64,
        version: i32,
        data: Entity,
        cancel: &dyn Fn() -> bool,
    ) -> Result<()> {
        if cancel() {
            return Err(STOP);
        }
        if id <= 0 || version < 0 {
            return Err(INVALID);
        }
        let kind = data.kind();
        let bucket = self.bucket(kind, id);
        let payload = serde_json::to_vec(&data).map_err(|_| IO)?;
        if self.heads[bucket] != 0 {
            let (existing, conflict) = self.lookup(kind, id, Some(version))?;
            if let Some(e) = existing {
                if e.version == version {
                    if self.read(&e)? != payload {
                        return Err(
                            "Extracts disagree on an object with the same OSM identity and version.",
                        );
                    }
                    self.stats.duplicates += 1;
                    return Ok(());
                }
                if version == 0 || e.version == 0 {
                    return Err(
                        "An overlapping object lacks a comparable version. Choose the extracts separately.",
                    );
                }
                if !conflict {
                    self.stats.version_conflicts += 1
                }
            }
        }
        let next = self.end + RECORD as u64 + payload.len() as u64;
        if next > self.budget {
            return Err(LIMIT);
        }
        let mut b = [0; RECORD];
        b[..8].copy_from_slice(&self.heads[bucket].to_le_bytes());
        b[8..16].copy_from_slice(&id.to_le_bytes());
        b[16..20].copy_from_slice(&version.to_le_bytes());
        b[20..24].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        b[24] = kind as u8;
        self.file.seek(SeekFrom::Start(self.end)).map_err(|_| IO)?;
        self.file
            .write_all(&b)
            .and_then(|_| self.file.write_all(&payload))
            .map_err(|_| IO)?;
        self.heads[bucket] = self.end;
        self.end = next;
        Ok(())
    }

    pub fn get(&mut self, kind: Kind, id: i64) -> Result<Option<Entity>> {
        let (e, _) = self.lookup(kind, id, None)?;
        e.map(|entry| serde_json::from_slice(&self.read(&entry)?).map_err(|_| IO))
            .transpose()
    }

    pub fn export(&mut self, preset: &str, output: File, cancel: &dyn Fn() -> bool) -> Result<()> {
        let mut writer = BufWriter::new(output);
        let mut written = self.end + 64;
        writer
            .write_all(br#"{"type":"FeatureCollection","features":["#)
            .map_err(|_| IO)?;
        let mut offset = 1;
        while offset < self.end {
            if cancel() {
                return Err(STOP);
            }
            let entry = self.entry(offset)?;
            offset += RECORD as u64 + entry.len as u64;
            if entry.kind == Kind::Node {
                continue;
            }
            let (latest, conflict) = self.lookup(entry.kind, entry.id, None)?;
            if latest.is_none_or(|e| e.offset != entry.offset) {
                continue;
            }
            let data: Entity = serde_json::from_slice(&self.read(&entry)?).map_err(|_| IO)?;
            if let Some(mut feature) = feature(self, data, preset, cancel)? {
                let kind = if entry.kind == Kind::Way {
                    "way"
                } else {
                    "relation"
                };
                let properties = &mut feature["properties"];
                properties["osm_type"] = json!(kind);
                properties["osm_id"] = json!(entry.id.to_string());
                properties["osm_key"] = json!(format!("{kind}/{}", entry.id));
                properties["osm_version"] = json!((entry.version != 0).then_some(entry.version));
                properties["version_conflict"] = json!(conflict);
                let bytes = serde_json::to_vec(&feature).map_err(|_| IO)?;
                written += bytes.len() as u64 + 1;
                if written > self.budget || written - self.end > 64 << 20 {
                    return Err(LIMIT);
                }
                if self.stats.features > 0 {
                    writer.write_all(b",").map_err(|_| IO)?
                }
                writer.write_all(&bytes).map_err(|_| IO)?;
                self.stats.features += 1;
            }
        }
        if self.stats.features == 0 {
            return Err("No complete OSM geometry matched this preset.");
        }
        writer
            .write_all(b"]}")
            .and_then(|_| writer.flush())
            .map_err(|_| IO)
    }
}
