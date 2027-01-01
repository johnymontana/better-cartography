//! Geographic and tap queries on the stored bytes only (PM-11 to PM-15).
use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, ensure};
use carto_core::schema::published::{
    idgrid,
    lattice::{
        self, Accuracy, Crs, Domain, Encoding, FrameGeoref, Georef, Lattice, LatticeRef, Operation,
        Tie,
    },
    manifest::{Frame, Level, LevelKind, PickLayer, Sheet},
    tiles,
};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use serde_json::Value;

use crate::Reader;

#[derive(Debug, Serialize)]
pub struct Location {
    pub sheet: u32,
    pub frame: String,
    pub x: f64,
    pub y: f64,
    pub tie: Tie,
    pub accuracy: Accuracy,
}
#[derive(Debug, Serialize)]
pub struct Hit {
    pub pick: u32,
    pub fid: u32,
    pub layer: String,
    pub title: String,
    pub fields: Vec<Attribute>,
    pub label: bool,
}
#[derive(Debug, Serialize)]
pub struct Attribute {
    pub key: String,
    pub label: String,
    pub value: Value,
}

impl Reader {
    fn lattice(&self, reference: &LatticeRef) -> Result<Lattice> {
        let bytes: Vec<u8> = self.db.query_row(
            "SELECT data FROM lattices WHERE id=?1",
            [reference.lattice],
            |row| row.get(0),
        )?;
        Ok(Lattice::decode(reference, &bytes)?)
    }

    pub(crate) fn verify_spatial(&self) -> Result<()> {
        let mut lattice_ids = HashSet::new();
        let mut grids = HashMap::new();
        for sheet in &self.manifest.sheets {
            for frame in &sheet.frames {
                if let FrameGeoref::Lattice(geo) = &frame.georef {
                    geo.validate()?;
                    for reference in [&geo.forward, &geo.inverse] {
                        ensure!(
                            lattice_ids.insert(reference.lattice),
                            "duplicate lattice reference"
                        );
                        self.lattice(reference)?;
                    }
                }
            }
            for pick in &sheet.pick {
                for level in &sheet.levels {
                    if level.kind == LevelKind::Built {
                        let size = grid_size(level, pick)?;
                        let previous = grids.insert((pick.pick, level.level), (size, 0u64));
                        ensure!(previous.is_none(), "duplicate pick and level");
                    }
                }
            }
        }
        let total: i64 = self
            .db
            .query_row("SELECT count(*) FROM lattices", [], |row| row.get(0))?;
        ensure!(total == lattice_ids.len() as i64, "unexpected lattice");
        let mut statement = self
            .db
            .prepare("SELECT pick,level,col,row,data FROM grids ORDER BY pick,level,col,row")?;
        let mut rows = statement.query([])?;
        let mut feature = self
            .db
            .prepare("SELECT 1 FROM features WHERE pick=?1 AND fid=?2")?;
        // Only walk actual rows. The in-order index proves uniqueness and
        // coverage without iterating the untrusted sheet dimensions.
        while let Some(row) = rows.next()? {
            let pick: u32 = row.get(0)?;
            let level: u32 = row.get(1)?;
            let col: u32 = row.get(2)?;
            let r: u32 = row.get(3)?;
            let (size, count) = grids
                .get_mut(&(pick, level))
                .context("grid references an unknown pick or level")?;
            let [w, h] = tiles::tile_size(*size, col, r).context("grid tile outside level")?;
            let row_count = size[1].div_ceil(idgrid::SIDE);
            let index = u64::from(col) * u64::from(row_count) + u64::from(r);
            ensure!(*count == index, "missing or duplicate grid tile");
            *count += 1;
            let ids = idgrid::decode(w, h, row.get_ref(4)?.as_blob()?)?;
            // Bound the working set by one tile, even for a very large layer.
            let mut checked = HashSet::new();
            for id in ids {
                if id != 0 && checked.insert(id) {
                    ensure!(
                        feature.exists([pick, id])?,
                        "grid id is missing its feature"
                    );
                }
            }
        }
        for (size, count) in grids.values() {
            let [cols, rows] = size.map(|n| u64::from(n.div_ceil(idgrid::SIDE)));
            ensure!(*count == cols * rows, "incomplete id grid");
        }
        Ok(())
    }

    /// A fix may fall in several frames, including an inset. No result
    /// means the fix is outside all valid, visible frame domains.
    pub fn locate(&self, lat: f64, lon: f64) -> Result<Vec<Location>> {
        ensure!(
            (-90.0..=90.).contains(&lat) && (-180.0..=180.).contains(&lon),
            "invalid WGS 84 coordinates"
        );
        let mut locations = Vec::new();
        for sheet in &self.manifest.sheets {
            for frame in &sheet.frames {
                let FrameGeoref::Lattice(geo) = &frame.georef else {
                    continue;
                };
                let forward = self.lattice(&geo.forward)?;
                if let Some([x, y]) = geo.sheet_point(&forward, [lon, lat])
                    && on_sheet(sheet, x, y)
                    && lattice::contains(&frame.outline, [x, y])
                {
                    locations.push(Location {
                        sheet: sheet.id,
                        frame: frame.id.clone(),
                        x,
                        y,
                        tie: geo.tie,
                        accuracy: geo.accuracy.clone(),
                    });
                }
            }
        }
        Ok(locations)
    }

    fn sheet_at(&self, sheet: u32, x: f64, y: f64) -> Result<&Sheet> {
        let sheet = self
            .manifest
            .sheets
            .iter()
            .find(|s| s.id == sheet)
            .context("unknown sheet")?;
        ensure!(on_sheet(sheet, x, y), "point outside sheet");
        Ok(sheet)
    }

    /// The topmost frame owns the tap even if it has no georeference.
    pub fn lon_lat(&self, sheet: u32, x: f64, y: f64) -> Result<Option<[f64; 2]>> {
        let sheet = self.sheet_at(sheet, x, y)?;
        let Some(Frame {
            georef: FrameGeoref::Lattice(geo),
            ..
        }) = top_frame(sheet, x, y)
        else {
            return Ok(None);
        };
        Ok(geo.lon_lat(&self.lattice(&geo.inverse)?, [x, y]))
    }

    /// Default to the finest built level, independent of file order or id.
    pub fn finest_built(&self, sheet: u32) -> Result<u32> {
        self.manifest
            .sheets
            .iter()
            .find(|s| s.id == sheet)
            .context("unknown sheet")?
            .levels
            .iter()
            .filter(|l| l.kind == LevelKind::Built)
            .max_by(|a, b| {
                a.px_per_unit
                    .total_cmp(&b.px_per_unit)
                    .then(b.level.cmp(&a.level))
            })
            .map(|l| l.level)
            .context("missing built level")
    }

    /// Radius is in sheet units, after applying the camera zoom to the
    /// 22 pt screen radius. Zero performs a direct cell lookup.
    pub fn identify(
        &self,
        sheet: u32,
        level: u32,
        x: f64,
        y: f64,
        radius: f64,
        hidden: &HashSet<String>,
    ) -> Result<Vec<Hit>> {
        let sheet = self.sheet_at(sheet, x, y)?;
        ensure!(radius.is_finite() && radius >= 0., "invalid tap radius");
        let level = sheet
            .levels
            .iter()
            .find(|l| l.level == level)
            .context("unknown level")?;
        // Overviews reuse the coarsest built display list, with label boxes
        // in sheet units at the displayed level and a grid at source density.
        let grid = if level.kind == LevelKind::Overview {
            sheet
                .levels
                .iter()
                .filter(|l| l.kind == LevelKind::Built)
                .min_by(|a, b| {
                    a.px_per_unit
                        .total_cmp(&b.px_per_unit)
                        .then(a.level.cmp(&b.level))
                })
                .context("missing built level")?
        } else {
            level
        };
        let Some(frame) = top_frame(sheet, x, y) else {
            return Ok(vec![]);
        };
        let labels = self
            .manifest
            .integrity
            .tables
            .iter()
            .any(|t| t.name == "labels");
        let mut hits = Vec::new();
        for pick in sheet.pick.iter().rev() {
            if pick.frame != frame.id
                || pick
                    .group
                    .as_ref()
                    .is_some_and(|name| hidden.contains(name))
            {
                continue;
            }
            let label: Option<u32> = if labels {
                self.db
                    .query_row(
                        "SELECT fid FROM labels WHERE sheet=?1 AND level=?2 AND pick=?3
                     AND x0<=?4 AND x1>=?4 AND y0<=?5 AND y1>=?5 ORDER BY seq DESC LIMIT 1",
                        params![sheet.id, level.level, pick.pick, x, y],
                        |row| row.get(0),
                    )
                    .optional()?
            } else {
                None
            };
            let (fid, label) = match label {
                Some(id) => (id, true),
                None => {
                    let Some(id) = self.nearest(pick, grid, [x, y], radius)? else {
                        continue;
                    };
                    (id, false)
                }
            };
            let (title, json): (String, String) = self.db.query_row(
                "SELECT title,props FROM features WHERE pick=?1 AND fid=?2",
                [pick.pick, fid],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let mut props: serde_json::Map<String, Value> = serde_json::from_str(&json)?;
            let fields = pick
                .fields
                .iter()
                .filter_map(|f| {
                    props.remove(&f.key).map(|value| Attribute {
                        key: f.key.clone(),
                        label: f.label.clone(),
                        value,
                    })
                })
                .collect();
            hits.push(Hit {
                pick: pick.pick,
                fid,
                layer: pick.name.clone(),
                title,
                fields,
                label,
            });
        }
        Ok(hits)
    }

    fn nearest(
        &self,
        pick: &PickLayer,
        level: &Level,
        point: [f64; 2],
        radius: f64,
    ) -> Result<Option<u32>> {
        let dims = grid_size(level, pick)?;
        let scale = level.px_per_unit / f64::from(pick.grid_divisor);
        let mut search = idgrid::Search::new(point.map(|v| v * scale), radius * scale)?;
        let [left, top, right, bottom] = search.tile_range();
        let mut stmt = self.db.prepare(
            "SELECT col,row,data FROM grids WHERE pick=?1 AND level=?2
            AND col BETWEEN ?3 AND ?4 AND row BETWEEN ?5 AND ?6",
        )?;
        let mut rows = stmt.query([pick.pick, level.level, left, right, top, bottom])?;
        while let Some(row) = rows.next()? {
            let col = row.get(0)?;
            let r = row.get(1)?;
            let size = tiles::tile_size(dims, col, r).context("grid tile outside level")?;
            let ids = idgrid::decode(size[0], size[1], row.get_ref(2)?.as_blob()?)?;
            search.consider([col, r], size, &ids)?;
        }
        Ok(search.fid())
    }
}

fn grid_size(level: &Level, pick: &PickLayer) -> Result<[u32; 2]> {
    ensure!(pick.grid_divisor > 0, "zero grid divisor");
    Ok(level.size_px.map(|axis| axis.div_ceil(pick.grid_divisor)))
}
fn on_sheet(sheet: &Sheet, x: f64, y: f64) -> bool {
    (0.0..=sheet.size[0]).contains(&x) && (0.0..=sheet.size[1]).contains(&y)
}
fn top_frame(sheet: &Sheet, x: f64, y: f64) -> Option<&Frame> {
    sheet
        .frames
        .iter()
        .filter(|frame| lattice::contains(&frame.outline, [x, y]))
        .max_by_key(|frame| frame.z)
}

/// Synthetic identity transform for the conformance fixtures. The two
/// axes are longitude and latitude in degrees. Sheet y increases down.
pub fn geographic_fixture(
    first_id: u32,
    bounds: [f64; 4],
    sheet_rect: [f64; 4],
) -> Result<(FrameGeoref, [Vec<u8>; 2])> {
    let [west, south, east, north] = bounds;
    let [left, top, right, bottom] = sheet_rect;
    ensure!(left < right && top < bottom, "invalid fixture rectangle");
    let dx = east - west;
    let dy = north - south;
    let sx = (right - left) / dx;
    let sy = (bottom - top) / dy;
    let forward = LatticeRef {
        lattice: first_id,
        cols: 2,
        rows: 2,
        encoding: Encoding::F64,
        domain: Domain::Geographic {
            lon0: west,
            lat0: south,
            dlon: dx,
            dlat: dy,
            lon_wrap: east > 180.,
        },
    };
    let inverse = LatticeRef {
        lattice: first_id
            .checked_add(1)
            .context("fixture lattice id overflow")?,
        domain: Domain::Projected {
            x0: west,
            y0: south,
            dx,
            dy,
        },
        ..forward
    };
    const WGS84: &str = concat!(
        r#"GEOGCRS["WGS 84",DATUM["World Geodetic System 1984","#,
        r#"ELLIPSOID["WGS 84",6378137,298.257223563]],PRIMEM["Greenwich",0],"#,
        r#"CS[ellipsoidal,2],AXIS["latitude",north],AXIS["longitude",east],"#,
        r#"ANGLEUNIT["degree",0.0174532925199433],ID["EPSG",4326]]"#,
    );
    let geo = Georef {
        tie: Tie::Exact,
        crs: Crs {
            id: "EPSG:4326".into(),
            name: "WGS 84".into(),
            wkt2: WGS84.into(),
        },
        crs_to_sheet: [sx, 0., left - sx * west, 0., -sy, top + sy * north],
        operation: Operation {
            pipeline: "+proj=noop".into(),
            proj_version: "9.8.1".into(),
            proj_db_sha256: "98ceaeb9b3daff13c12f9ce5c37132b027396ff9a1cf78584cb4caabfa973183"
                .into(),
            grids: vec![],
            area_of_use_wgs84: [-180., -90., 180., 90.],
        },
        forward,
        inverse,
        accuracy: Accuracy {
            tolerance_m: 0.05,
            registration_m: 0.,
            drawn_data_offset_m: 0.,
            datum_m: Some(0.),
            datum_operation: "Identity".into(),
        },
    };
    geo.validate()?;
    let nodes = [[west, south], [east, south], [west, north], [east, north]];
    let blobs = [
        Lattice::encode(&forward, &nodes, &[true])?,
        Lattice::encode(&inverse, &nodes, &[true])?,
    ];
    Ok((FrameGeoref::Lattice(Box::new(geo)), blobs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_round_trips_geo_and_sheet_points_even_when_rotated() -> Result<()> {
        let (reference, [a, b]) = geographic_fixture(1, [169., -1., 191., 1.], [0., 0., 44., 4.])?;
        let json = serde_json::to_value(&reference)?;
        assert_eq!(json["kind"], "lattice");
        assert_eq!(json["forward"]["encoding"], "f64le");
        assert_eq!(json["forward"]["lon_wrap"], true);
        assert_eq!(json["inverse"]["y0"], -1.);
        let FrameGeoref::Lattice(mut geo) = serde_json::from_value(json)? else {
            panic!("expected lattice")
        };
        let forward = Lattice::decode(&geo.forward, &a)?;
        let inverse = Lattice::decode(&geo.inverse, &b)?;
        let fix = [-179., 0.25];
        let expected = [24., 1.5];
        assert_eq!(geo.sheet_point(&forward, fix), Some(expected));
        assert_eq!(geo.lon_lat(&inverse, expected), Some(fix));
        assert_eq!(geo.sheet_point(&inverse, fix), None);
        assert_eq!(geo.lon_lat(&forward, expected), None);
        geo.crs_to_sheet = [0., 2., 2., 2., 0., -338.];
        geo.validate()?;
        assert_eq!(geo.sheet_point(&forward, fix), Some([2.5, 24.]));
        assert_eq!(geo.lon_lat(&inverse, [2.5, 24.]), Some(fix));
        geo.crs_to_sheet = [1., 2., 3., 2., 4., 6.];
        assert!(geo.validate().is_err());
        Ok(())
    }

    #[test]
    fn approximate_ties_omit_datum_and_registration_includes_drawing_offset() -> Result<()> {
        let (reference, _) = geographic_fixture(4, [0., 0., 1., 1.], [10., 10., 20., 20.])?;
        let FrameGeoref::Lattice(mut geo) = reference else {
            panic!("expected lattice")
        };
        geo.tie = Tie::Approximate;
        assert!(geo.validate().is_err());
        geo.accuracy.datum_m = None;
        geo.accuracy.drawn_data_offset_m = 0.504;
        assert!(geo.validate().is_err());
        geo.accuracy.registration_m = 0.54;
        geo.validate()?;
        Ok(())
    }

    /// Exercise the reader against real rows independently of the conformance
    /// files. The two picks overlap. Only the upper one belongs to a group.
    fn sample() -> Result<Reader> {
        use carto_core::schema::published::schema;
        use serde_json::json;
        let db = rusqlite::Connection::open_in_memory()?;
        db.execute_batch(schema::DDL)?;
        db.execute_batch(schema::LABELS_DDL)?;
        let writer = crate::Writer { db: &db };
        let (georef, [forward, inverse]) =
            geographic_fixture(1, [-1., -1., 1., 1.], [0., 0., 4., 4.])?;
        writer.lattice(1, &forward)?;
        writer.lattice(2, &inverse)?;
        let mut picks = Vec::new();
        for pick in [1, 2] {
            let props = json!({"kind":"lake","area":12});
            writer.feature(pick, 1, "Ink", [1., 1.], &props)?;
            writer.feature(pick, 2, "Label", [3., 3.], &props)?;
            writer.grid(pick, 0, 0, 0, &idgrid::encode(2, 2, &[1, 0, 0, 2])?)?;
            picks.push(
                json!({"pick":pick,"frame":"main","name":"Lake","grid_divisor":2,
                "title_field":"name","group":(pick==2).then_some("lakes"),
                "fields":[{"key":"area","label":"Area"},{"key":"kind","label":"Type"}]}),
            );
        }
        // Both boxes contain the tap. The later label has a different fid.
        writer.label(1, 0, 0, [0., 0., 2., 2.], "Ink", [2, 1])?;
        writer.label(1, 0, 1, [0., 0., 2., 2.], "Label", [2, 2])?;
        let id = "00000000-0000-4000-8000-000000000001";
        let manifest = serde_json::from_value(json!({
            "format":{"major":1,"minor":0},"requires":["labels.v1"],"optional":[],
            "map":{"map_id":id,"document_id":id,"profile_id":id,"build_id":id,
                "fingerprint":format!("sha256:{}","0".repeat(64)), "title":"Spatial","sequence":1,
                "published_at":"2027-01-01T00:00:00Z","content_language":"en"},
            "writer":{"engine":"test","proj":"9.8.1","min_reader":"1.0"},
            "color":{"space":"srgb","bits":8},"tile_px":512,
            "groups":[{"id":"lakes","name":"Lakes","default_on":true}],"label_policy":"placed_all_on",
            "sheets":[{"id":1,"kind":"page","name":"Page","unit":"pt","size":[4,4],
                "background":"#ffffff","level_choice":"density","max_upsample":2,
                "levels":[{"level":0,"kind":"built","design_scale":1,"px_per_unit":1,"size_px":[4,4]}],
                "planes":[{"plane":1,"role":"base","alpha":false}],"compose":[{"plane":1}],
                "frames":[{"id":"main","name":"Area","z":0,
                    "outline":[[0,0],[4,0],[4,4],[0,4]],"georef":georef}],"pick":picks}],
            "legend":[],"credits":{"on_map":[],"full":[]},"onward_sharing":"allowed",
            "findings":[],"integrity":schema::integrity(true)
        }))?;
        let reader = Reader { db, manifest };
        reader.verify_spatial()?;
        Ok(reader)
    }

    #[test]
    fn topmost_label_beats_direct_ink_and_hidden_layers_drop_out() -> Result<()> {
        let reader = sample()?;
        let hits = reader.identify(1, 0, 1., 1., 0., &HashSet::new())?;
        assert_eq!(hits.len(), 2);
        assert_eq!((hits[0].pick, hits[0].fid, hits[0].label), (2, 2, true));
        assert_eq!((hits[1].pick, hits[1].fid, hits[1].label), (1, 1, false));
        assert_eq!(hits[1].fields[0].label, "Area");
        assert_eq!(hits[1].fields[1].value, "lake");
        let hidden = HashSet::from(["lakes".to_string()]);
        let visible = reader.identify(1, 0, 1., 1., 0., &hidden)?;
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].pick, 1);
        assert!(reader.identify(1, 0, 3., 1., 0., &hidden)?.is_empty());
        assert_eq!(reader.identify(1, 0, 3., 1., 2., &hidden)?[0].fid, 2);
        Ok(())
    }

    #[test]
    fn grids_require_coverage_and_foreign_keys() -> Result<()> {
        for sql in [
            "DELETE FROM grids WHERE pick=2",
            "UPDATE grids SET row=1 WHERE pick=2",
            "UPDATE grids SET level=3 WHERE pick=2",
            "DELETE FROM features WHERE pick=2 AND fid=1",
            "DELETE FROM lattices WHERE id=2",
        ] {
            let reader = sample()?;
            reader.db.execute(sql, [])?;
            assert!(reader.verify_spatial().is_err(), "{sql}");
        }
        Ok(())
    }

    #[test]
    fn several_frames_accept_one_fix_but_only_topmost_receives_tap() -> Result<()> {
        let mut reader = sample()?;
        let (georef, [a, b]) = geographic_fixture(3, [-1., -1., 1., 1.], [1., 1., 3., 3.])?;
        let writer = crate::Writer { db: &reader.db };
        writer.lattice(3, &a)?;
        writer.lattice(4, &b)?;
        let mut inset = reader.manifest.sheets[0].frames[0].clone();
        inset.id = "inset".into();
        inset.z = 1;
        inset.outline = vec![[1., 1.], [3., 1.], [3., 3.], [1., 3.]];
        inset.georef = georef;
        reader.manifest.sheets[0].frames.push(inset);
        reader.verify_spatial()?;
        let dots = reader.locate(0., 0.5)?;
        assert_eq!(dots.len(), 2);
        assert_eq!(dots[0].x, 3.);
        assert_eq!(dots[1].x, 2.5);
        assert_eq!(reader.lon_lat(1, 2.5, 2.)?, Some([0.5, 0.]));
        assert!(
            reader
                .identify(1, 0, 1.5, 1.5, 0., &HashSet::new())?
                .is_empty()
        );
        assert_eq!(
            reader.identify(1, 0, 0.5, 0.5, 0., &HashSet::new())?.len(),
            2
        );
        assert!(reader.locate(0., 2.)?.is_empty());
        Ok(())
    }
}
