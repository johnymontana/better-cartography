//! Format 1.0 field returns (PM-27). SQLite I/O belongs in carto-published.
//! UUIDs and UTC times are TEXT, coordinates and observations are REAL,
//! and missing observations are NULL. Each record retains its own edition.

use super::manifest::{Format, Integrity, IntegrityTable};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const APPLICATION_ID: i32 = 0x4243_4644; // BCFD
pub const DATUM: &str = "WGS 84 as reported by Core Location";
pub const MAX_BYTES: u64 = 256 << 20;
pub const MAX_NOTES: u32 = 10_000;
pub const MAX_TRACKS: u32 = 2_000;
pub const MAX_POINTS: u32 = 2_000_000;
pub const MAX_PHOTO_EDGE: u32 = 2048;
pub const MAX_PHOTO_BYTES: usize = 16 << 20;

// The shared container supplies meta. Deliberately ordinary rowid tables.
pub const DDL: &str = "
CREATE TABLE notes(
 id TEXT PRIMARY KEY NOT NULL, rev INTEGER NOT NULL,
 created_at TEXT NOT NULL, updated_at TEXT NOT NULL, deleted INTEGER NOT NULL,
 text TEXT NOT NULL, category TEXT, anchor TEXT NOT NULL,
 lat REAL, lon REAL, ele_m REAL, ele_ellipsoid_m REAL, h_acc_m REAL, v_acc_m REAL, fix_time TEXT,
 sheet INTEGER, sheet_x REAL, sheet_y REAL, frame TEXT, build_id TEXT NOT NULL,
 pick INTEGER, fid INTEGER
);
CREATE TABLE tracks(
 id TEXT PRIMARY KEY NOT NULL, rev INTEGER NOT NULL, name TEXT NOT NULL,
 started_at TEXT NOT NULL, ended_at TEXT, ended_reason TEXT, deleted INTEGER NOT NULL,
 build_id TEXT NOT NULL
);
CREATE TABLE track_points(
 track TEXT NOT NULL REFERENCES tracks(id), seg INTEGER NOT NULL, seq INTEGER NOT NULL,
 time TEXT NOT NULL, lat REAL NOT NULL, lon REAL NOT NULL, ele_m REAL, ele_ellipsoid_m REAL,
 h_acc_m REAL NOT NULL, v_acc_m REAL, speed_mps REAL, course_deg REAL,
 PRIMARY KEY(track,seg,seq)
);
CREATE TABLE attachments(
 id TEXT PRIMARY KEY NOT NULL, note TEXT NOT NULL REFERENCES notes(id),
 mime TEXT NOT NULL, width INTEGER NOT NULL, height INTEGER NOT NULL, bytes BLOB NOT NULL,
 created_at TEXT NOT NULL
);";

/// Canonical field digest order, also used for explicit read and write projections.
pub fn integrity() -> Integrity {
    let table = |name: &str, key: &str, columns: &str| IntegrityTable {
        name: name.into(),
        key: key.split_whitespace().map(String::from).collect(),
        columns: columns.split_whitespace().map(String::from).collect(),
    };
    Integrity {
        algorithm: "sha256".into(),
        tables: vec![
            table(
                "notes",
                "id",
                "rev created_at updated_at deleted text category anchor lat lon ele_m ele_ellipsoid_m h_acc_m v_acc_m fix_time sheet sheet_x sheet_y frame build_id pick fid",
            ),
            table(
                "tracks",
                "id",
                "rev name started_at ended_at ended_reason deleted build_id",
            ),
            table(
                "track_points",
                "track seg seq",
                "time lat lon ele_m ele_ellipsoid_m h_acc_m v_acc_m speed_mps course_deg",
            ),
            table(
                "attachments",
                "id",
                "note mime width height bytes created_at",
            ),
        ],
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct FieldManifest {
    pub format: Format,
    pub requires: Vec<String>,
    pub optional: Vec<String>,
    pub return_id: Uuid,
    pub created_at: String,
    pub app_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author_label: Option<String>,
    pub map: MapBinding,
    pub datum: String,
    pub counts: Counts,
    /// Earliest and latest record or observation times in UTC.
    pub time_range: Option<[String; 2]>,
    /// West, south, east, north. Absent when no record has geography.
    pub bounds: Option<[f64; 4]>,
    pub integrity: Integrity,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct MapBinding {
    pub map_id: Uuid,
    pub document_id: Uuid,
    pub profile_id: Uuid,
    pub build_id: Uuid,
    pub sequence: u64,
    pub fingerprint: String,
    pub title: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Counts {
    #[schemars(range(max = 10000))]
    pub notes: u32,
    #[schemars(range(max = 2000))]
    pub tracks: u32,
    #[schemars(range(max = 2000000))]
    pub points: u32,
    pub attachments: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Records {
    pub notes: Vec<Note>,
    pub tracks: Vec<Track>,
    pub track_points: Vec<TrackPoint>,
    pub attachments: Vec<Attachment>,
}

#[derive(Clone, Debug)]
pub struct Note {
    pub id: Uuid,
    pub rev: u32,
    pub created_at: String,
    pub updated_at: String,
    pub deleted: bool,
    pub text: String,
    pub category: Option<String>,
    pub anchor: Anchor,
    pub build_id: Uuid,
    pub feature: Option<(u32, u32)>,
}

#[derive(Clone, Debug)]
pub enum Anchor {
    Gps {
        fix: Fix,
        fix_time: String,
    },
    Map {
        point: SheetPoint,
        frame: String,
        lat: f64,
        lon: f64,
        registration_m: f64,
    },
    Sheet(SheetPoint),
}

#[derive(Clone, Copy, Debug)]
pub struct SheetPoint {
    pub sheet: u32,
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Fix {
    pub lat: f64,
    pub lon: f64,
    pub ele_m: Option<f64>,
    pub ele_ellipsoid_m: Option<f64>,
    pub h_acc_m: f64,
    pub v_acc_m: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct Track {
    pub id: Uuid,
    pub rev: u32,
    pub name: String,
    pub started_at: String,
    pub ended_at: Option<String>,
    pub ended_reason: Option<String>,
    pub deleted: bool,
    pub build_id: Uuid,
}

#[derive(Clone, Debug)]
pub struct TrackPoint {
    pub track: Uuid,
    pub seg: u32,
    pub seq: u32,
    pub time: String,
    pub fix: Fix,
    pub speed_mps: Option<f64>,
    pub course_deg: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct Attachment {
    pub id: Uuid,
    pub note: Uuid,
    pub mime: String,
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
    pub created_at: String,
}
