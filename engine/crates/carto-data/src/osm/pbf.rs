//! OSM PBF v0.6 wire fields consumed by the importer. Other fields
//! (including author, changeset and replication service) are skipped.
use super::*;
use flate2::{Decompress, FlushDecompress, Status};
use prost::Message;

// Lower than PBF's 32 MiB absolute maximum. A single protobuf byte can
// expand into a repeated value, a String or a submessage on the heap.
const MAX_BLOB: usize = 2 << 20;

#[derive(Clone, Message)]
struct Header {
    #[prost(string, tag = "1")]
    kind: String,
    #[prost(int32, tag = "3")]
    size: i32,
}

#[derive(Clone, Message)]
struct Blob {
    #[prost(bytes, optional, tag = "1")]
    raw: Option<Vec<u8>>,
    #[prost(int32, optional, tag = "2")]
    size: Option<i32>,
    #[prost(bytes, optional, tag = "3")]
    zlib: Option<Vec<u8>>,
}

#[derive(Clone, Message)]
struct HeaderBlock {
    #[prost(message, optional, tag = "1")]
    bbox: Option<Bounds>,
    #[prost(string, repeated, tag = "4")]
    required: Vec<String>,
    #[prost(int64, optional, tag = "32")]
    date: Option<i64>,
}

#[derive(Clone, Message)]
struct Bounds {
    #[prost(sint64, optional, tag = "1")]
    left: Option<i64>,
    #[prost(sint64, optional, tag = "2")]
    right: Option<i64>,
    #[prost(sint64, optional, tag = "3")]
    top: Option<i64>,
    #[prost(sint64, optional, tag = "4")]
    bottom: Option<i64>,
}

#[derive(Clone, Message)]
struct Block {
    #[prost(message, optional, tag = "1")]
    strings: Option<Strings>,
    // Keep group messages encoded until needed.
    #[prost(bytes, repeated, tag = "2")]
    groups: Vec<Vec<u8>>,
    #[prost(int32, optional, tag = "17")]
    granularity: Option<i32>,
    #[prost(int64, tag = "19")]
    lat: i64,
    #[prost(int64, tag = "20")]
    lon: i64,
}

#[derive(Clone, Message)]
struct Strings {
    #[prost(string, repeated, tag = "1")]
    data: Vec<String>,
}

#[derive(Clone, Message)]
struct Group {
    #[prost(bytes, repeated, tag = "1")]
    nodes: Vec<Vec<u8>>,
    #[prost(message, optional, tag = "2")]
    dense: Option<Dense>,
    #[prost(bytes, repeated, tag = "3")]
    ways: Vec<Vec<u8>>,
    #[prost(bytes, repeated, tag = "4")]
    relations: Vec<Vec<u8>>,
}

#[derive(Clone, Message)]
struct Dense {
    #[prost(sint64, repeated, tag = "1")]
    id: Vec<i64>,
    #[prost(message, optional, tag = "5")]
    info: Option<DenseInfo>,
    #[prost(sint64, repeated, tag = "8")]
    lat: Vec<i64>,
    #[prost(sint64, repeated, tag = "9")]
    lon: Vec<i64>,
}
#[derive(Clone, Message)]
struct DenseInfo {
    #[prost(int32, repeated, tag = "1")]
    versions: Vec<i32>,
    #[prost(bool, repeated, tag = "6")]
    visible: Vec<bool>,
}

#[derive(Clone, Message)]
struct Info {
    #[prost(int32, optional, tag = "1")]
    version: Option<i32>,
    #[prost(bool, optional, tag = "6")]
    visible: Option<bool>,
}

#[derive(Clone, Message)]
struct Node {
    #[prost(sint64, optional, tag = "1")]
    id: Option<i64>,
    #[prost(message, optional, tag = "4")]
    info: Option<Info>,
    #[prost(sint64, optional, tag = "8")]
    lat: Option<i64>,
    #[prost(sint64, optional, tag = "9")]
    lon: Option<i64>,
}

// Field 8 contains *unsigned* string-table indices in relations, but
// zigzag-encoded deltas in ways. Read raw varints and apply zigzag only
// for way references.
#[derive(Clone, Message)]
struct Element {
    #[prost(int64, optional, tag = "1")]
    id: Option<i64>,
    #[prost(uint32, repeated, tag = "2")]
    keys: Vec<u32>,
    #[prost(uint32, repeated, tag = "3")]
    vals: Vec<u32>,
    #[prost(message, optional, tag = "4")]
    info: Option<Info>,
    #[prost(uint64, repeated, tag = "8")]
    refs_or_roles: Vec<u64>,
    #[prost(sint64, repeated, tag = "9")]
    members: Vec<i64>,
    #[prost(int32, repeated, tag = "10")]
    types: Vec<i32>,
}

fn decode<T: Message + Default>(bytes: &[u8]) -> Result<T> {
    T::decode(bytes).map_err(|_| INVALID)
}

fn blob(input: &mut impl Read, kind: &str) -> Result<Option<Vec<u8>>> {
    let mut len = [0; 4];
    if input.read(&mut len[..1]).map_err(|_| IO)? == 0 {
        return Ok(None);
    }
    input.read_exact(&mut len[1..]).map_err(|_| INVALID)?;
    let n = u32::from_be_bytes(len) as usize;
    if !(1..65536).contains(&n) {
        return Err(INVALID);
    }
    let mut bytes = vec![0; n];
    input.read_exact(&mut bytes).map_err(|_| INVALID)?;
    let h: Header = decode(&bytes)?;
    if h.kind != kind || !(1..=MAX_BLOB as i32).contains(&h.size) {
        return Err(INVALID);
    }
    bytes.resize(h.size as usize, 0);
    input.read_exact(&mut bytes).map_err(|_| INVALID)?;
    let b: Blob = decode(&bytes)?;
    match (b.raw, b.zlib, b.size) {
        (Some(raw), None, size)
            if !raw.is_empty() && size.is_none_or(|s| s as usize == raw.len()) =>
        {
            Ok(Some(raw))
        }
        (None, Some(z), Some(n)) if (1..=MAX_BLOB as i32).contains(&n) => {
            let mut dec = Decompress::new(true);
            let mut body = vec![0; n as usize + 1];
            let status = dec
                .decompress(&z, &mut body, FlushDecompress::Finish)
                .map_err(|_| INVALID)?;
            if status != Status::StreamEnd
                || dec.total_out() != n as u64
                || dec.total_in() != z.len() as u64
            {
                return Err(INVALID);
            }
            body.truncate(n as usize);
            Ok(Some(body))
        }
        _ => Err(INVALID),
    }
}

pub(super) fn header(input: &mut impl Read) -> Result<HeaderFacts> {
    let block: HeaderBlock = decode(&blob(input, "OSMHeader")?.ok_or(INVALID)?)?;
    if !block.required.iter().any(|s| s == "OsmSchema-V0.6")
        || block
            .required
            .iter()
            .any(|s| !matches!(s.as_str(), "OsmSchema-V0.6" | "DenseNodes"))
    {
        return Err("Only OSM v0.6 snapshots are supported. History and replication are excluded.");
    }
    let bounds = if let Some(b) = block.bbox {
        let [w, s, e, n] = [
            b.left.ok_or(INVALID)?,
            b.bottom.ok_or(INVALID)?,
            b.right.ok_or(INVALID)?,
            b.top.ok_or(INVALID)?,
        ]
        .map(|v| v as f64 / 1e9);
        if w < -180. || e > 180. || s < -90. || n > 90. || w >= e || s >= n {
            return Err(INVALID);
        }
        Some([w, s, e, n])
    } else {
        None
    };
    let date = block
        .date
        .map(|v| {
            chrono::DateTime::from_timestamp(v, 0)
                .filter(|_| (1..=253_402_300_799).contains(&v))
                .map(|d| d.format("%Y-%m-%dT%H:%M:%SZ").to_string())
                .ok_or(INVALID)
        })
        .transpose()?;
    Ok(HeaderFacts { bounds, date })
}

fn add(base: &mut i64, delta: i64) -> Result<i64> {
    *base = base.checked_add(delta).ok_or(INVALID)?;
    Ok(*base)
}

fn version(info: Option<Info>) -> Result<i32> {
    let i = info.unwrap_or_default();
    if i.visible == Some(false) {
        return Err(INVALID);
    }
    Ok(i.version.unwrap_or_default())
}

pub(super) fn ingest(
    input: &mut impl Read,
    store: &mut Store,
    cancel: &dyn Fn() -> bool,
) -> Result<()> {
    header(input)?;
    let mut blocks = 0;
    while let Some(data) = blob(input, "OSMData")? {
        if cancel() {
            return Err(STOP);
        }
        blocks += 1;
        store.charge_work(data.len())?;
        let block: Block = decode(&data)?;
        let gran = block.granularity.unwrap_or(100);
        let strings = block.strings.ok_or(INVALID)?.data;
        if gran <= 0 || !strings.first().is_some_and(String::is_empty) {
            return Err(INVALID);
        }
        let point = |lon: i64, lat: i64| -> Result<[i64; 2]> {
            let x = lon
                .checked_mul(gran as i64)
                .and_then(|v| v.checked_add(block.lon))
                .ok_or(INVALID)?;
            let y = lat
                .checked_mul(gran as i64)
                .and_then(|v| v.checked_add(block.lat))
                .ok_or(INVALID)?;
            if x.unsigned_abs() > 180_000_000_000 || y.unsigned_abs() > 90_000_000_000 {
                return Err(INVALID);
            }
            Ok([x, y])
        };
        for group in block.groups {
            let g: Group = decode(&group)?;
            for bytes in g.nodes {
                let n: Node = decode(&bytes)?;
                store.insert(
                    n.id.ok_or(INVALID)?,
                    version(n.info)?,
                    Entity::Node(point(n.lon.ok_or(INVALID)?, n.lat.ok_or(INVALID)?)?),
                    cancel,
                )?;
            }
            if let Some(d) = g.dense {
                let info = d.info.unwrap_or_default();
                let n = d.id.len();
                if n != d.lon.len()
                    || n != d.lat.len()
                    || (!info.versions.is_empty() && n != info.versions.len())
                    || (!info.visible.is_empty()
                        && (n != info.visible.len() || info.visible.contains(&false)))
                {
                    return Err(INVALID);
                }
                let (mut id, mut x, mut y) = (0, 0, 0);
                for i in 0..n {
                    store.insert(
                        add(&mut id, d.id[i])?,
                        info.versions.get(i).copied().unwrap_or_default(),
                        Entity::Node(point(add(&mut x, d.lon[i])?, add(&mut y, d.lat[i])?)?),
                        cancel,
                    )?;
                }
            }
            for (kind, objects) in [(Kind::Way, g.ways), (Kind::Relation, g.relations)] {
                for bytes in objects {
                    let e: Element = decode(&bytes)?;
                    let tags = tags(&strings, &e)?;
                    let mut id = 0;
                    let data = match kind {
                        Kind::Way if e.refs_or_roles.len() <= MAX_MEMBERS => {
                            let refs = e
                                .refs_or_roles
                                .into_iter()
                                .map(|raw| {
                                    let delta = (raw >> 1) as i64 ^ -((raw & 1) as i64);
                                    let node = add(&mut id, delta)?;
                                    if node <= 0 {
                                        return Err(INVALID);
                                    }
                                    Ok(node)
                                })
                                .collect::<Result<_>>()?;
                            Entity::Way { tags, refs }
                        }
                        Kind::Relation
                            if e.members.len() <= MAX_MEMBERS
                                && e.members.len() == e.types.len()
                                && e.members.len() == e.refs_or_roles.len() =>
                        {
                            let mut role_bytes = 0;
                            let members = e
                                .members
                                .into_iter()
                                .zip(e.types)
                                .zip(e.refs_or_roles)
                                .map(|((delta, t), raw)| {
                                    if !(0..=2).contains(&t) {
                                        return Err(INVALID);
                                    }
                                    let index = usize::try_from(raw).map_err(|_| INVALID)?;
                                    let role = strings.get(index).ok_or(INVALID)?;
                                    role_bytes += role.len();
                                    if role_bytes > 65536 {
                                        return Err(LIMIT);
                                    }
                                    let member = add(&mut id, delta)?;
                                    if member <= 0 {
                                        return Err(INVALID);
                                    }
                                    Ok((t, member, role.clone()))
                                })
                                .collect::<Result<_>>()?;
                            Entity::Relation { tags, members }
                        }
                        _ => return Err(INVALID),
                    };
                    store.insert(e.id.ok_or(INVALID)?, version(e.info)?, data, cancel)?;
                }
            }
        }
    }
    if blocks == 0 {
        return Err(INVALID);
    }
    Ok(())
}

fn tags(strings: &[String], e: &Element) -> Result<Tags> {
    if e.keys.len() != e.vals.len() || e.keys.len() > 1024 {
        return Err(INVALID);
    }
    let mut tags = Tags::new();
    let mut size = 0;
    for (&k, &v) in e.keys.iter().zip(&e.vals) {
        let key = strings.get(k as usize).ok_or(INVALID)?;
        let value = strings.get(v as usize).ok_or(INVALID)?;
        size += key.len() + value.len();
        if key.is_empty() || size > 65536 || tags.insert(key.clone(), value.clone()).is_some() {
            return Err(INVALID);
        }
    }
    Ok(tags)
}
