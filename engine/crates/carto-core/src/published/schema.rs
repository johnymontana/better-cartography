//! PM-02, PM-04. Format 1.0, independent of the project schema number.
use super::manifest::{Integrity, IntegrityTable};

pub const APPLICATION_ID: i32 = 0x4243_4d50; // BCMP
pub const FORMAT_MAJOR: u32 = 1;
pub const FORMAT_MINOR: u32 = 0;
pub const KNOWN_REQUIRES: &[&str] = &["labels.v1"];
/// No Reader release has been made. Only an actual release sets this value.
pub const RELEASED_READER: Option<(u32, &[&str])> = None;
pub const MAX_MANIFEST: usize = 1 << 20;
pub const MAX_PROPS: usize = 64 << 10;

/// The distribution schemas are separate from project and capability data.
pub fn files() -> [(&'static str, String); 2] {
    fn json<T: schemars::JsonSchema>() -> String {
        let schema = schemars::generate::SchemaSettings::draft2020_12()
            .into_generator()
            .into_root_schema_for::<T>();
        let mut data = serde_json::to_string_pretty(&schema).expect("schema serializes");
        data.push('\n');
        data
    }
    [
        ("published-map.schema.json", json::<super::Manifest>()),
        ("field-data.schema.json", json::<super::FieldManifest>()),
    ]
}
pub const META_DDL: &str = "CREATE TABLE meta(key TEXT PRIMARY KEY NOT NULL, value BLOB NOT NULL);";
pub const DDL: &str = "
CREATE TABLE tiles(plane INTEGER NOT NULL, level INTEGER NOT NULL, col INTEGER NOT NULL,
 row INTEGER NOT NULL, codec INTEGER NOT NULL, data BLOB NOT NULL, UNIQUE(plane,level,col,row));
CREATE TABLE grids(pick INTEGER NOT NULL, level INTEGER NOT NULL, col INTEGER NOT NULL,
 row INTEGER NOT NULL, data BLOB NOT NULL, UNIQUE(pick,level,col,row));
CREATE TABLE lattices(id INTEGER PRIMARY KEY, data BLOB NOT NULL);
CREATE TABLE features(pick INTEGER NOT NULL, fid INTEGER NOT NULL, title TEXT NOT NULL,
 anchor_x REAL NOT NULL, anchor_y REAL NOT NULL, props TEXT NOT NULL, PRIMARY KEY(pick,fid));
CREATE TABLE assets(name TEXT PRIMARY KEY NOT NULL, mime TEXT NOT NULL, data BLOB NOT NULL);
";
pub const LABELS_DDL: &str = "
CREATE TABLE labels(sheet INTEGER NOT NULL, level INTEGER NOT NULL, seq INTEGER NOT NULL,
 x0 REAL NOT NULL, y0 REAL NOT NULL, x1 REAL NOT NULL, y1 REAL NOT NULL, text TEXT NOT NULL,
 pick INTEGER NOT NULL, fid INTEGER NOT NULL, PRIMARY KEY(sheet,level,seq));";

pub fn integrity(labels: bool) -> Integrity {
    let table = |name: &str, key: &str, columns: &str| IntegrityTable {
        name: name.into(),
        key: key.split_whitespace().map(String::from).collect(),
        columns: columns.split_whitespace().map(String::from).collect(),
    };
    let mut tables = vec![
        table("tiles", "plane level col row", "codec data"),
        table("grids", "pick level col row", "data"),
        table("lattices", "id", "data"),
        table("features", "pick fid", "title anchor_x anchor_y props"),
        table("assets", "name", "mime data"),
    ];
    if labels {
        tables.push(table(
            "labels",
            "sheet level seq",
            "x0 y0 x1 y1 text pick fid",
        ));
    }
    Integrity {
        algorithm: "sha256".into(),
        tables,
    }
}
