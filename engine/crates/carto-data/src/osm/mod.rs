//! Bounded OpenStreetMap PBF snapshot reader for editable vector imports.
//! Never follows links or replication references. Scratch files live only
//! inside the acquisition staging directory. Caller owns output cleanup.
mod pbf;
mod store;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use store::Store;

type Result<T> = std::result::Result<T, &'static str>;
type Tags = BTreeMap<String, String>;
const IO: &str = "Cannot read the selected PBF or write scratch data.";
const INVALID: &str =
    "Invalid, truncated or unsupported OSM PBF. Use raw or zlib snapshots with blobs up to 2 MiB.";
const LIMIT: &str =
    "OSM import exceeded the processing or storage budget. Choose a smaller extract.";
const STOP: &str = "OSM import cancelled.";
const MAX_MEMBERS: usize = 32_768;
pub const MAX_BYTES: u64 = 64 << 20;
pub const MAX_SCRATCH: u64 = 256 << 20;

#[derive(Debug, Clone, PartialEq)]
pub struct HeaderFacts {
    pub bounds: Option<[f64; 4]>,
    pub date: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    pub header: HeaderFacts,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct Statistics {
    pub features: u64,
    pub duplicates: u64,
    pub version_conflicts: u64,
    pub dropped: u64,
    pub invalid_ways: u64,
    pub incomplete_relations: u64,
    pub missing_members: u64,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
enum Kind {
    Node,
    Way,
    Relation,
}

#[derive(Serialize, Deserialize)]
enum Entity {
    Node([i64; 2]),
    Way {
        tags: Tags,
        refs: Vec<i64>,
    },
    Relation {
        tags: Tags,
        // Compare member roles too when coalescing overlapping extracts.
        members: Vec<(i32, i64, String)>,
    },
}

impl Entity {
    fn kind(&self) -> Kind {
        match self {
            Self::Node(_) => Kind::Node,
            Self::Way { .. } => Kind::Way,
            Self::Relation { .. } => Kind::Relation,
        }
    }
}

// Digest the exact stream being parsed. A selected file can change between
// review and Add or even while it is open. No path enters a receipt.
struct Input {
    stream: BufReader<File>,
    bytes: u64,
    max: u64,
    hash: Sha256,
}

impl Input {
    fn open(path: &Path, max: u64) -> Result<Self> {
        let meta = path.metadata().map_err(|_| IO)?;
        if !meta.is_file() || meta.len() > max {
            return Err(LIMIT);
        }
        let file = File::open(path).map_err(|_| IO)?;
        Ok(Self {
            stream: BufReader::new(file),
            bytes: 0,
            max,
            hash: Sha256::new(),
        })
    }
    fn finish(self) -> String {
        format!("{:x}", self.hash.finalize())
    }
}

impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.stream.read(buf)?;
        self.bytes += n as u64;
        if self.bytes > self.max {
            return Err(std::io::Error::other(LIMIT));
        }
        self.hash.update(&buf[..n]);
        Ok(n)
    }
}

pub fn inspect(paths: &[PathBuf]) -> Result<Vec<Facts>> {
    if !(1..=4).contains(&paths.len()) {
        return Err("Choose one to four OSM PBF snapshots.");
    }
    let mut remaining = MAX_BYTES;
    paths
        .iter()
        .map(|path| {
            let mut input = Input::open(path, remaining)?;
            let header = pbf::header(&mut input)?;
            std::io::copy(&mut input, &mut std::io::sink()).map_err(|_| IO)?;
            remaining -= input.bytes;
            Ok(Facts {
                header,
                bytes: input.bytes,
                sha256: input.finish(),
            })
        })
        .collect()
}

pub fn extract(
    files: &[(PathBuf, String)],
    preset: &str,
    output: &Path,
    scratch: u64,
    cancel: &dyn Fn() -> bool,
) -> Result<Statistics> {
    if !(1..=4).contains(&files.len()) || !matches!(preset, "trails" | "streets" | "water") {
        return Err(INVALID);
    }
    let mut store = Store::new(output.parent().ok_or(IO)?, scratch.min(MAX_SCRATCH))?;
    let mut remaining = MAX_BYTES;
    for (path, digest) in files {
        if cancel() {
            return Err(STOP);
        }
        let mut input = Input::open(path, remaining)?;
        pbf::ingest(&mut input, &mut store, cancel)?;
        remaining -= input.bytes;
        if input.finish() != *digest {
            return Err("The OSM snapshot changed. Review the files again.");
        }
    }
    store.export(preset, File::create_new(output).map_err(|_| IO)?, cancel)?;
    Ok(store.stats)
}

fn role(tags: &Tags, preset: &str) -> Option<&'static str> {
    let value = |key: &str| tags.get(key).map(String::as_str).unwrap_or_default();
    match preset {
        "trails"
            if matches!(
                value("route"),
                "hiking" | "foot" | "bicycle" | "mtb" | "horse"
            ) =>
        {
            Some("trail_route")
        }
        "trails"
            if matches!(
                value("highway"),
                "path" | "footway" | "cycleway" | "bridleway" | "steps" | "track"
            ) =>
        {
            Some("trail")
        }
        "streets"
            if matches!(
                value("highway"),
                "motorway"
                    | "trunk"
                    | "primary"
                    | "secondary"
                    | "tertiary"
                    | "unclassified"
                    | "residential"
                    | "living_street"
                    | "service"
                    | "pedestrian"
                    | "road"
                    | "motorway_link"
                    | "trunk_link"
                    | "primary_link"
                    | "secondary_link"
                    | "tertiary_link"
            ) =>
        {
            Some("street")
        }
        "water" if value("natural") == "water" || value("waterway") == "riverbank" => {
            Some("shoreline")
        }
        "water"
            if matches!(
                value("waterway"),
                "river" | "stream" | "ditch" | "canal" | "drain"
            ) =>
        {
            Some("waterway")
        }
        _ => None,
    }
}

fn line(
    store: &mut Store,
    refs: Vec<i64>,
    cancel: &dyn Fn() -> bool,
) -> Result<Option<Vec<[f64; 2]>>> {
    let mut points = Vec::new();
    for id in refs {
        if cancel() {
            return Err(STOP);
        }
        let Some(Entity::Node(p)) = store.get(Kind::Node, id)? else {
            return Ok(None);
        };
        let p = p.map(|v| v as f64 / 1e9);
        if points.last() != Some(&p) {
            points.push(p)
        }
    }
    Ok((points.len() >= 2).then_some(points))
}

fn feature(
    store: &mut Store,
    data: Entity,
    preset: &str,
    cancel: &dyn Fn() -> bool,
) -> Result<Option<Value>> {
    let tags = match &data {
        Entity::Node(_) => return Ok(None),
        Entity::Way { tags, .. } | Entity::Relation { tags, .. } => tags,
    };
    let Some(style) = role(tags, preset) else {
        return Ok(None);
    };
    let mut parts = vec![];
    let mut missing = 0u64;
    let mut points = 0;
    match data {
        Entity::Way { ref refs, .. } => {
            if let Some(part) = line(store, refs.clone(), cancel)? {
                parts.push(part)
            } else {
                store.stats.invalid_ways += 1
            }
        }
        Entity::Relation { ref members, .. } => {
            for &(kind, id, _) in members {
                if cancel() {
                    return Err(STOP);
                }
                let part = if kind == 1 {
                    if let Some(Entity::Way { refs, .. }) = store.get(Kind::Way, id)? {
                        points += refs.len();
                        if points > 100_000 {
                            return Err(LIMIT);
                        }
                        line(store, refs, cancel)?
                    } else {
                        None
                    }
                } else {
                    None
                };
                // Retain only complete lines, never bridge missing members.
                if let Some(part) = part {
                    parts.push(part)
                } else {
                    missing += 1
                }
            }
            if missing > 0 || parts.is_empty() {
                store.stats.incomplete_relations += 1
            }
            store.stats.missing_members += missing;
        }
        Entity::Node(_) => unreachable!(),
    }
    if parts.is_empty() {
        store.stats.dropped += 1;
        return Ok(None);
    }
    Ok(Some(json!({
        "type":"Feature",
        "properties":{
            "name":tags.get("name"),"style_role":style,
            "tags_json":serde_json::to_string(tags).map_err(|_|IO)?,
            "missing_members":missing,"incomplete":missing!=0
        },
        "geometry":{"type":"MultiLineString","coordinates":parts}
    })))
}

#[cfg(test)]
mod tests;
