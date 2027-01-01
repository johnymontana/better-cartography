//! Draft field return reader and writer (PM-27). Validate the observations
//! themselves before trusting the summary used by the import review.
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use carto_core::schema::published::field::*;
use carto_core::schema::published::manifest::{Format, IntegrityTable};
use chrono::{DateTime, FixedOffset};
use rusqlite::{Connection, Row, params};
use uuid::Uuid;

use crate::container;

type Time = DateTime<FixedOffset>;

fn timestamp(value: &str) -> Result<Time> {
    ensure!(
        value.ends_with('Z') && value.len() <= 30 && value.as_bytes().get(10) == Some(&b'T'),
        "expected a UTC timestamp"
    );
    Ok(DateTime::parse_from_rfc3339(value)?)
}

fn limits(counts: &Counts) -> Result<()> {
    ensure!(counts.notes <= MAX_NOTES, "field limit: 10,000 notes");
    ensure!(counts.tracks <= MAX_TRACKS, "field limit: 2,000 tracks");
    ensure!(counts.points <= MAX_POINTS, "field limit: 2,000,000 points");
    Ok(())
}

fn header(m: &FieldManifest) -> Result<()> {
    limits(&m.counts)?;
    timestamp(&m.created_at)?;
    let map = &m.map;
    ensure!(
        !m.return_id.is_nil()
            && !map.document_id.is_nil()
            && !map.build_id.is_nil()
            && !map.map_id.is_nil()
            && map.map_id == map.profile_id,
        "invalid field identity"
    );
    ensure!(m.datum == DATUM, "unknown field datum");
    ensure!(
        !m.app_version.trim().is_empty() && !map.title.trim().is_empty(),
        "missing app version or map title"
    );
    ensure!(
        map.fingerprint
            .strip_prefix("sha256:")
            .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())),
        "invalid map fingerprint"
    );
    Ok(())
}

#[derive(Default)]
struct Summary {
    counts: Counts,
    bounds: Option<[f64; 4]>,
    times: Option<[Time; 2]>,
    notes: HashSet<Uuid>,
    tracks: HashMap<Uuid, TrackState>,
    attachments: HashSet<Uuid>,
}

struct TrackState {
    last: Option<(u32, u32)>,
    time: Time,
    end: Option<Time>,
}

impl Summary {
    fn time(&mut self, value: &str) -> Result<Time> {
        let t = timestamp(value)?;
        let [lo, hi] = self.times.get_or_insert([t, t]);
        *lo = (*lo).min(t);
        *hi = (*hi).max(t);
        Ok(t)
    }

    fn position(&mut self, lat: f64, lon: f64, accuracy: f64) -> Result<()> {
        ensure!(
            (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon),
            "invalid WGS 84 coordinate"
        );
        ensure!(
            accuracy.is_finite() && accuracy >= 0.0,
            "invalid horizontal accuracy"
        );
        let [west, south, east, north] = self.bounds.get_or_insert([lon, lat, lon, lat]);
        *west = west.min(lon);
        *south = south.min(lat);
        *east = east.max(lon);
        *north = north.max(lat);
        Ok(())
    }

    fn fix(&mut self, f: &Fix) -> Result<()> {
        ensure!(
            f.ele_m.is_none_or(f64::is_finite)
                && f.ele_ellipsoid_m.is_none_or(f64::is_finite)
                && f.v_acc_m.is_none_or(|v| v.is_finite() && v >= 0.0),
            "invalid elevation or vertical accuracy"
        );
        self.position(f.lat, f.lon, f.h_acc_m)
    }

    fn note(&mut self, note: &Note) -> Result<()> {
        self.counts.notes += 1;
        limits(&self.counts)?;
        ensure!(
            !note.id.is_nil()
                && self.notes.insert(note.id)
                && !note.build_id.is_nil()
                && note.rev > 0,
            "invalid note id or revision"
        );
        ensure!(
            self.time(&note.created_at)? <= self.time(&note.updated_at)?,
            "invalid note time range"
        );
        ensure!(
            note.feature.is_none_or(|(pick, fid)| pick > 0 && fid > 0),
            "invalid feature reference"
        );
        match &note.anchor {
            Anchor::Gps { fix, fix_time } => {
                self.fix(fix)?;
                self.time(fix_time)?;
            }
            Anchor::Map {
                point,
                frame,
                lat,
                lon,
                registration_m,
            } => {
                check_sheet(point)?;
                ensure!(!frame.trim().is_empty(), "empty map frame");
                self.position(*lat, *lon, *registration_m)?;
            }
            Anchor::Sheet(point) => check_sheet(point)?,
        }
        Ok(())
    }

    fn track(&mut self, track: &Track) -> Result<()> {
        self.counts.tracks += 1;
        limits(&self.counts)?;
        let time = self.time(&track.started_at)?;
        let end = track
            .ended_at
            .as_deref()
            .map(|t| self.time(t))
            .transpose()?;
        ensure!(
            end.is_none_or(|t| t >= time) && end.is_some() == track.ended_reason.is_some(),
            "invalid track time range"
        );
        ensure!(
            !track.id.is_nil()
                && !track.build_id.is_nil()
                && track.rev > 0
                && self
                    .tracks
                    .insert(
                        track.id,
                        TrackState {
                            last: None,
                            time,
                            end
                        }
                    )
                    .is_none(),
            "invalid track id or revision"
        );
        Ok(())
    }

    fn point(&mut self, point: &TrackPoint) -> Result<()> {
        self.counts.points += 1;
        limits(&self.counts)?;
        self.fix(&point.fix)?;
        ensure!(
            point.speed_mps.is_none_or(|s| s.is_finite() && s >= 0.0)
                && point.course_deg.is_none_or(|c| (0.0..360.0).contains(&c)),
            "invalid speed or course"
        );
        let time = self.time(&point.time)?;
        let state = self
            .tracks
            .get_mut(&point.track)
            .context("point has no track")?;
        ensure!(
            time >= state.time && state.end.is_none_or(|t| time <= t),
            "track point outside time range"
        );
        let key = (point.seg, point.seq);
        // Counters cannot overflow. Each track starts at (0,0), takes unit
        // steps and contains at most two million points.
        let next = match state.last {
            None => key == (0, 0),
            Some((seg, seq)) => key == (seg, seq + 1) || key == (seg + 1, 0),
        };
        ensure!(next, "invalid track point order");
        state.last = Some(key);
        state.time = time;
        Ok(())
    }

    fn attachment(&mut self, item: &Attachment) -> Result<()> {
        self.counts.attachments += 1;
        ensure!(
            !item.id.is_nil()
                && self.attachments.insert(item.id)
                && self.notes.contains(&item.note),
            "invalid attachment or note reference"
        );
        self.time(&item.created_at)?;
        check_photo(item)
    }

    fn compare(&self, m: &FieldManifest) -> Result<()> {
        ensure!(
            self.counts == m.counts,
            "field counts disagree with records"
        );
        ensure!(
            self.bounds == m.bounds,
            "field bounds disagree with records"
        );
        let times = m
            .time_range
            .as_ref()
            .map(|[a, b]| -> Result<_> { Ok([timestamp(a)?, timestamp(b)?]) })
            .transpose()?;
        ensure!(
            self.times == times,
            "field time range disagrees with records"
        );
        Ok(())
    }
}

fn check_sheet(p: &SheetPoint) -> Result<()> {
    ensure!(
        p.sheet > 0 && p.x.is_finite() && p.y.is_finite() && p.x >= 0.0 && p.y >= 0.0,
        "invalid sheet coordinates"
    );
    Ok(())
}

// Accept only stripped, static RGB PNGs. Refuse all ancillary chunks (in
// particular EXIF and text) and trailing bytes, even if a decoder ignores them.
fn check_photo(item: &Attachment) -> Result<()> {
    ensure!(
        item.mime == "image/png" && item.bytes.len() <= MAX_PHOTO_BYTES,
        "expected a PNG of at most 16 MiB"
    );
    ensure!(
        item.width.min(item.height) > 0 && item.width.max(item.height) <= MAX_PHOTO_EDGE,
        "photo edge exceeds 2048 pixels"
    );
    let mut data = item.bytes.get(8..).context("truncated photo")?;
    loop {
        let chunk = data.first_chunk::<8>().context("truncated PNG chunk")?;
        let len = u32::from_be_bytes(chunk[..4].try_into()?) as usize;
        ensure!(
            matches!(&chunk[4..], b"IHDR" | b"IDAT" | b"IEND"),
            "photo contains metadata"
        );
        data = data
            .get(len.checked_add(12).context("PNG chunk length")?..)
            .context("truncated PNG chunk")?;
        if &chunk[4..] == b"IEND" {
            ensure!(len == 0 && data.is_empty(), "trailing photo bytes");
            break;
        }
    }
    let mut reader = png::Decoder::new(Cursor::new(&item.bytes)).read_info()?;
    let info = reader.info();
    ensure!(
        info.width == item.width
            && info.height == item.height
            && info.color_type == png::ColorType::Rgb
            && info.bit_depth == png::BitDepth::Eight,
        "photo dimensions or format disagree"
    );
    let mut pixels = vec![0; (item.width * item.height * 3) as usize];
    reader.next_frame(&mut pixels)?;
    reader.finish()?;
    Ok(())
}

fn id(row: &Row<'_>, n: usize) -> Result<Uuid> {
    let s: String = row.get(n)?;
    let id = Uuid::parse_str(&s)?;
    ensure!(id.to_string() == s, "expected a canonical UUID");
    Ok(id)
}

fn deleted(row: &Row<'_>, n: usize) -> Result<bool> {
    match row.get::<_, i64>(n)? {
        0 => Ok(false),
        1 => Ok(true),
        _ => bail!("invalid deletion flag"),
    }
}

fn note(row: &Row<'_>) -> Result<Note> {
    let geographic = (row.get(8)?, row.get(9)?, row.get(12)?);
    let altitude = (row.get(10)?, row.get(11)?, row.get(13)?);
    let sheet = (row.get(15)?, row.get(16)?, row.get(17)?);
    let anchor = match (
        row.get::<_, String>(7)?.as_str(),
        geographic,
        altitude,
        row.get(14)?,
        sheet,
        row.get(18)?,
    ) {
        (
            "gps",
            (Some(lat), Some(lon), Some(h_acc_m)),
            (ele_m, ele_ellipsoid_m, v_acc_m),
            Some(fix_time),
            (None, None, None),
            None,
        ) => Anchor::Gps {
            fix: Fix {
                lat,
                lon,
                ele_m,
                ele_ellipsoid_m,
                h_acc_m,
                v_acc_m,
            },
            fix_time,
        },
        (
            "map",
            (Some(lat), Some(lon), Some(registration_m)),
            (None, None, None),
            None,
            (Some(sheet), Some(x), Some(y)),
            Some(frame),
        ) => Anchor::Map {
            point: SheetPoint { sheet, x, y },
            frame,
            lat,
            lon,
            registration_m,
        },
        (
            "sheet",
            (None, None, None),
            (None, None, None),
            None,
            (Some(sheet), Some(x), Some(y)),
            None,
        ) => Anchor::Sheet(SheetPoint { sheet, x, y }),
        _ => bail!("invalid note anchor"),
    };
    let feature = match (row.get(20)?, row.get(21)?) {
        (Some(pick), Some(fid)) => Some((pick, fid)),
        (None, None) => None,
        _ => bail!("incomplete feature reference"),
    };
    Ok(Note {
        id: id(row, 0)?,
        rev: row.get(1)?,
        created_at: row.get(2)?,
        updated_at: row.get(3)?,
        deleted: deleted(row, 4)?,
        text: row.get(5)?,
        category: row.get(6)?,
        anchor,
        build_id: id(row, 19)?,
        feature,
    })
}

fn track(row: &Row<'_>) -> Result<Track> {
    Ok(Track {
        id: id(row, 0)?,
        rev: row.get(1)?,
        name: row.get(2)?,
        started_at: row.get(3)?,
        ended_at: row.get(4)?,
        ended_reason: row.get(5)?,
        deleted: deleted(row, 6)?,
        build_id: id(row, 7)?,
    })
}

fn point(row: &Row<'_>) -> Result<TrackPoint> {
    Ok(TrackPoint {
        track: id(row, 0)?,
        seg: row.get(1)?,
        seq: row.get(2)?,
        time: row.get(3)?,
        fix: Fix {
            lat: row.get(4)?,
            lon: row.get(5)?,
            ele_m: row.get(6)?,
            ele_ellipsoid_m: row.get(7)?,
            h_acc_m: row.get(8)?,
            v_acc_m: row.get(9)?,
        },
        speed_mps: row.get(10)?,
        course_deg: row.get(11)?,
    })
}

fn attachment(row: &Row<'_>) -> Result<Attachment> {
    Ok(Attachment {
        id: id(row, 0)?,
        note: id(row, 1)?,
        mime: row.get(2)?,
        width: row.get(3)?,
        height: row.get(4)?,
        bytes: row.get(5)?,
        created_at: row.get(6)?,
    })
}

// Only the fixed projections from the compiled schema reach this function.
// Extra optional columns do not affect the indices above.
fn scan<T>(
    db: &Connection,
    table: &IntegrityTable,
    decode: fn(&Row<'_>) -> Result<T>,
    mut check: impl FnMut(&T) -> Result<()>,
    mut output: Option<&mut Vec<T>>,
) -> Result<()> {
    let key = table.key.join(",");
    let sql = format!(
        "SELECT {key},{} FROM main.{} ORDER BY {key}",
        table.columns.join(","),
        table.name
    );
    let mut query = db.prepare(&sql)?;
    let mut rows = query.query([])?;
    while let Some(row) = rows.next()? {
        let value = decode(row)?;
        check(&value)?;
        if let Some(sink) = output.as_deref_mut() {
            sink.push(value);
        }
    }
    Ok(())
}

fn decode(path: &Path, mut records: Option<&mut Records>) -> Result<FieldManifest> {
    let db = container::open(path, APPLICATION_ID)?;
    let bytes = container::manifest(&db)?;
    #[derive(serde::Deserialize)]
    struct Header {
        format: Format,
        requires: Vec<String>,
    }
    let version: Header = serde_json::from_slice(&bytes)?;
    container::check_version(&version.format, &version.requires, &[], "unspecified")?;
    let m: FieldManifest = serde_json::from_slice(&bytes)?;
    header(&m)?;
    let required = integrity();
    container::verify_digest(&db, &bytes, &m.integrity, &required)?;
    let mut summary = Summary::default();
    let tables = &required.tables;
    scan(
        &db,
        &tables[0],
        note,
        |n| summary.note(n),
        records.as_deref_mut().map(|r| &mut r.notes),
    )?;
    scan(
        &db,
        &tables[1],
        track,
        |t| summary.track(t),
        records.as_deref_mut().map(|r| &mut r.tracks),
    )?;
    scan(
        &db,
        &tables[2],
        point,
        |p| summary.point(p),
        records.as_deref_mut().map(|r| &mut r.track_points),
    )?;
    scan(
        &db,
        &tables[3],
        attachment,
        |a| summary.attachment(a),
        records.map(|r| &mut r.attachments),
    )?;
    summary.compare(&m)?;
    Ok(m)
}

/// Verify every record for review without retaining the track points or photos.
pub fn describe(path: &Path) -> Result<FieldManifest> {
    decode(path, None)
}

pub fn read(path: &Path) -> Result<(FieldManifest, Records)> {
    let mut records = Records::default();
    let manifest = decode(path, Some(&mut records))?;
    Ok((manifest, records))
}

fn insert<'db>(db: &'db Connection, table: &IntegrityTable) -> Result<rusqlite::Statement<'db>> {
    let slots = std::iter::repeat_n("?", table.columns.len() + table.key.len())
        .collect::<Vec<_>>()
        .join(",");
    Ok(db.prepare(&format!(
        "INSERT INTO {} ({},{}) VALUES ({slots})",
        table.name,
        table.key.join(","),
        table.columns.join(",")
    ))?)
}

fn populate(db: &Connection, data: &Records) -> Result<()> {
    let tables = integrity().tables;
    let mut notes = insert(db, &tables[0])?;
    for n in &data.notes {
        let (anchor, fix, fix_time, point, frame) = match &n.anchor {
            Anchor::Gps { fix, fix_time } => ("gps", Some(*fix), Some(fix_time), None, None),
            Anchor::Map {
                point,
                frame,
                lat,
                lon,
                registration_m,
            } => (
                "map",
                Some(Fix {
                    lat: *lat,
                    lon: *lon,
                    h_acc_m: *registration_m,
                    v_acc_m: None,
                    ele_m: None,
                    ele_ellipsoid_m: None,
                }),
                None,
                Some(point),
                Some(frame),
            ),
            Anchor::Sheet(point) => ("sheet", None, None, Some(point), None),
        };
        notes.execute(params![
            n.id.to_string(),
            n.rev,
            n.created_at,
            n.updated_at,
            n.deleted,
            n.text,
            n.category,
            anchor,
            fix.map(|v| v.lat),
            fix.map(|v| v.lon),
            fix.and_then(|v| v.ele_m),
            fix.and_then(|v| v.ele_ellipsoid_m),
            fix.map(|v| v.h_acc_m),
            fix.and_then(|v| v.v_acc_m),
            fix_time,
            point.map(|p| p.sheet),
            point.map(|p| p.x),
            point.map(|p| p.y),
            frame,
            n.build_id.to_string(),
            n.feature.map(|v| v.0),
            n.feature.map(|v| v.1)
        ])?;
    }
    let mut tracks = insert(db, &tables[1])?;
    for t in &data.tracks {
        tracks.execute(params![
            t.id.to_string(),
            t.rev,
            t.name,
            t.started_at,
            t.ended_at,
            t.ended_reason,
            t.deleted,
            t.build_id.to_string()
        ])?;
    }
    let mut points = insert(db, &tables[2])?;
    for p in &data.track_points {
        let f = p.fix;
        points.execute(params![
            p.track.to_string(),
            p.seg,
            p.seq,
            p.time,
            f.lat,
            f.lon,
            f.ele_m,
            f.ele_ellipsoid_m,
            f.h_acc_m,
            f.v_acc_m,
            p.speed_mps,
            p.course_deg
        ])?;
    }
    let mut attachments = insert(db, &tables[3])?;
    for a in &data.attachments {
        attachments.execute(params![
            a.id.to_string(),
            a.note.to_string(),
            a.mime,
            a.width,
            a.height,
            a.bytes,
            a.created_at
        ])?;
    }
    Ok(())
}

/// Publish a validated return. Require a matching summary so the reviewed
/// counts and extent cannot silently diverge from the data being shared.
pub fn write(path: &Path, manifest: &FieldManifest, data: &Records) -> Result<()> {
    container::check_version(&manifest.format, &manifest.requires, &[], "1.0")?;
    header(manifest)?;
    let required = integrity();
    ensure!(
        manifest.integrity == required,
        "unexpected field digest projection"
    );
    let mut summary = Summary::default();
    for n in &data.notes {
        summary.note(n)?;
    }
    for t in &data.tracks {
        summary.track(t)?;
    }
    for p in &data.track_points {
        summary.point(p)?;
    }
    for a in &data.attachments {
        summary.attachment(a)?;
    }
    summary.compare(manifest)?;
    let bytes = serde_json::to_vec(manifest)?;
    container::write(path, APPLICATION_ID, DDL, &bytes, &required, |db| {
        populate(db, data)
    })
}

/// A deterministic return bound to the River bend conformance map.
pub fn make_fixture(path: &Path) -> Result<()> {
    use carto_core::schema::published::{FORMAT_MAJOR, FORMAT_MINOR};
    ensure!(
        path.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("bcfield")),
        "use a new .bcfield destination"
    );
    let id = |n: u128| Uuid::from_u128(0x1000_0000_0000_4000_8000_0000_0000_0000 | n);
    let time = |s: u32| format!("2027-01-01T00:01:{s:02}Z");
    let manifest = FieldManifest {
        format: Format {
            major: FORMAT_MAJOR,
            minor: FORMAT_MINOR,
        },
        requires: vec![],
        optional: vec![],
        return_id: id(4),
        created_at: time(20),
        app_version: "1.0".into(),
        author_label: None,
        map: MapBinding {
            map_id: id(1),
            document_id: id(2),
            profile_id: id(1),
            build_id: id(3),
            sequence: 1,
            fingerprint: format!("sha256:{}", "a".repeat(64)),
            title: "River bend".into(),
        },
        datum: DATUM.into(),
        counts: Counts {
            notes: 3,
            tracks: 1,
            points: 4,
            attachments: 1,
        },
        time_range: Some([time(0), time(15)]),
        bounds: Some([-110.501, 43.499, -110.499, 43.501]),
        integrity: integrity(),
    };
    let fix = Fix {
        lat: 43.5,
        lon: -110.5,
        ele_m: Some(2170.0),
        ele_ellipsoid_m: Some(2156.0),
        h_acc_m: 8.0,
        v_acc_m: Some(15.0),
    };
    let point = SheetPoint {
        sheet: 1,
        x: 22.0,
        y: 12.0,
    };
    let note = Note {
        id: id(5),
        rev: 1,
        created_at: time(2),
        updated_at: time(2),
        deleted: false,
        text: "Trail marker".into(),
        category: Some("trail".into()),
        anchor: Anchor::Gps {
            fix,
            fix_time: time(1),
        },
        build_id: id(3),
        feature: None,
    };
    let map_note = Note {
        id: id(6),
        text: "Footbridge".into(),
        anchor: Anchor::Map {
            point,
            frame: "view".into(),
            lat: 43.5,
            lon: -110.5,
            registration_m: 0.0,
        },
        feature: Some((1, 1)),
        ..note.clone()
    };
    // Sheet-only notes keep their original build across a map update.
    let sheet_note = Note {
        id: id(7),
        rev: 2,
        updated_at: time(12),
        text: "Check old page margin".into(),
        anchor: Anchor::Sheet(SheetPoint { sheet: 2, ..point }),
        build_id: id(10),
        deleted: true,
        ..note.clone()
    };
    let track = Track {
        id: id(8),
        rev: 1,
        name: "River walk".into(),
        started_at: time(0),
        ended_at: Some(time(15)),
        ended_reason: Some("stopped".into()),
        deleted: false,
        build_id: id(3),
    };
    let mut photo = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut photo, 1, 1);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&[65, 92, 51])?;
        writer.finish()?;
    }
    let data = Records {
        notes: vec![note, map_note, sheet_note],
        tracks: vec![track],
        track_points: [
            (43.499, -110.501, 8.0),
            (43.5, -110.5, 875.0),
            (43.501, -110.499, 8.0),
            (43.5, -110.5, 8.0),
        ]
        .into_iter()
        .zip(0u32..)
        .map(|((lat, lon, h_acc_m), i)| TrackPoint {
            track: id(8),
            seg: i / 2,
            seq: i % 2,
            time: time(i * 4),
            fix: Fix {
                lat,
                lon,
                h_acc_m,
                ..fix
            },
            speed_mps: None,
            course_deg: None,
        })
        .collect(),
        attachments: vec![Attachment {
            id: id(9),
            note: id(5),
            mime: "image/png".into(),
            width: 1,
            height: 1,
            bytes: photo,
            created_at: time(3),
        }],
    };
    // The general writer can replace an edited return. Demo data must
    // never replace a real one, even if the name appears during the write.
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let scratch = tempfile::NamedTempFile::new_in(parent)?.into_temp_path();
    write(&scratch, &manifest, &data)?;
    scratch
        .persist_noclobber(path)
        .context("field fixture needs a new .bcfield destination")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Isolate the row decoder: these malformed records cannot be produced
    // by the typed writer and a post-write edit would fail the digest first.
    #[test]
    fn ambiguous_anchor_and_partial_feature_are_rejected() -> Result<()> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(DDL)?;
        db.execute_batch("INSERT INTO notes(id,rev,created_at,updated_at,deleted,text,anchor,sheet,sheet_x,sheet_y,build_id)
            VALUES ('10000000-0000-4000-8000-000000000005',1,'2027-01-01T00:00:00Z','2027-01-01T00:00:00Z',
            0,'Page only','sheet',1,3,7,'10000000-0000-4000-8000-000000000003')")?;
        let read_note = || scan(&db, &integrity().tables[0], note, |_| Ok(()), None);
        read_note()?;
        db.execute("UPDATE notes SET lat=43,lon=-110", [])?;
        assert!(read_note().is_err());
        db.execute("UPDATE notes SET lat=NULL,lon=NULL,pick=1", [])?;
        assert!(read_note().is_err());
        db.execute("UPDATE notes SET pick=NULL,deleted=2", [])?;
        assert!(read_note().is_err());
        Ok(())
    }
}
