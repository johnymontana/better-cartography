//! Small, synthetic conformance maps. These exercise the container and the
//! Reader without depending on a project, font installation or local clock.
use crate::{Reader, Writer, pixels, spatial::geographic_fixture};
use anyhow::{Result, ensure};
use carto_core::schema::published::{
    idgrid,
    manifest::*,
    schema,
    tiles::{TILE_PX, level_for, tile_size},
};
use serde_json::{Value, json};
use std::{collections::HashSet, fs, path::Path};

mod hostile;
mod ink;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    View,
    Groups,
    Ladder,
    Page,
    Future,
}

const BOUNDS: [f64; 4] = [-110.522, 43.488, -110.478, 43.512];
const RECT: [f64; 4] = [0., 0., 44., 24.];

fn frame(id: &str, z: i32, rect: [f64; 4], lattices: &mut Vec<Vec<u8>>) -> Result<Frame> {
    let first = lattices.len() as u32 + 1;
    let (georef, data) = geographic_fixture(first, BOUNDS, rect)?;
    lattices.extend(data);
    let [left, top, right, bottom] = rect;
    Ok(Frame {
        id: id.into(),
        name: id.into(),
        z,
        georef,
        opens_sheet: None,
        outline: vec![[left, top], [right, top], [right, bottom], [left, bottom]],
    })
}

fn build(kind: Kind, path: &Path) -> Result<()> {
    let groups = kind == Kind::Groups;
    let page = kind == Kind::Page;
    let ladder = kind == Kind::Ladder;
    let future = kind == Kind::Future;
    let mut lattices = Vec::new();
    let mut frames = vec![frame("view", 0, RECT, &mut lattices)?];
    if page {
        frames.push(frame("inset", 1, [28., 1., 43., 9.], &mut lattices)?);
    }
    // One document, five distinct profiles. A Reader importing two valid
    // fixtures must never see the same build id with a different digest.
    let (index, fingerprint) = match kind {
        Kind::View => (1, "a"),
        Kind::Groups => (2, "b"),
        Kind::Ladder => (3, "c"),
        Kind::Page => (4, "d"),
        Kind::Future => (5, "e"),
    };
    let profile = format!("{index}0000000-0000-4000-8000-000000000001");
    let build = format!("{index}0000000-0000-4000-8000-000000000003");
    let mut descriptor = json!({
        "format":{"major":1,"minor":0},"requires":[],"optional":["labels.v1"],
        "map":{"map_id":profile,"profile_id":profile,
            "document_id":"10000000-0000-4000-8000-000000000002","build_id":build,
            "sequence":1,"title":"River bend","content_language":"en",
            "fingerprint":format!("sha256:{}",fingerprint.repeat(64)),"published_at":"2027-01-01T00:00:00Z"},
        "writer":{"engine":"conformance","proj":"9.8.1","min_reader":"1.0"},
        "color":{"space":"srgb","bits":8},"tile_px":512,
        "groups":[],"label_policy":"placed_all_on",
        "sheets":[{"id":1,"kind":"view","unit":"pt","name":"River bend","reference_scale":10000,
          "background":"#f2ecd9","size":[44,24],"level_choice":"density","max_upsample":2,
          "levels":[{"level":0,"kind":"built","design_scale":10000,"px_per_unit":12,"size_px":[528,288]},
                    {"level":1,"kind":"overview","px_per_unit":6,"size_px":[264,144]}],
          "planes":[{"plane":1,"role":"base","alpha":false}],"compose":[{"plane":1}],
          "frames":frames,
          "pick":[{"pick":1,"frame":"view","name":"Crossings","grid_divisor":2,"title_field":"name",
                   "fields":[{"key":"name","label":"Name"},{"key":"type","label":"Crossing"}]}]}],
        "legend":[{"sheet":1,"label":"Ford","swatch":"legend/ford.png","min_scale":null,"max_scale":null}],
        "credits":{"on_map":["Synthetic test map"],"full":[{"title":"River bend","credit":"Better Cartography","licence":"Synthetic fixture"}]},
        "return_hint":"Send field notes to the author.","onward_sharing":"ask_author",
        "findings":[],"integrity":schema::integrity(true)
    });
    let sheet = &mut descriptor["sheets"][0];
    if page {
        sheet["kind"] = json!("page");
        sheet["reference_scale"] = Value::Null;
    }
    if ladder {
        sheet["level_choice"] = json!("design_floor");
        sheet["levels"] = json!([
            {"level":0,"kind":"built","design_scale":10000,"px_per_unit":4.25,"size_px":[187,102]},
            {"level":1,"kind":"built","design_scale":14142,"px_per_unit":3.005,"size_px":[133,73]},
            {"level":2,"kind":"built","design_scale":20000,"px_per_unit":2.125,"size_px":[94,51]}
        ]);
    }
    if groups {
        sheet["planes"] = json!([
            {"plane":1,"role":"base","alpha":false},
            {"plane":2,"role":"group","alpha":true,"group":"water"},
            {"plane":3,"role":"group","alpha":true,"group":"crossings"},
            {"plane":4,"role":"mask","alpha":true},
            {"plane":5,"role":"always_on","alpha":true}
        ]);
        sheet["compose"] = json!([{"plane":1},{"frame":"view","mask":4,"steps":[
            {"plane":2,"if":"water"},{"plane":3,"if":"crossings"}]},{"plane":5}]);
        sheet["pick"][0]["group"] = json!("crossings");
        descriptor["groups"] = json!([
            {"id":"water","name":"River","default_on":true},
            {"id":"crossings","name":"Crossings","default_on":true}
        ]);
        descriptor["legend"][0]["group"] = json!("crossings");
    }
    if future {
        descriptor["format"]["minor"] = json!(1);
        descriptor["optional"] = json!(["labels.v1", "edition.note.v2"]);
        descriptor["edition_note"] = json!({"language":"en","text":"Example"});
        descriptor["integrity"]["tables"][0]["columns"] = json!(["codec", "data", "flags"]);
        descriptor["integrity"]["tables"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "name":"notes_v2","key":["idx"],"columns":["body"]
            }));
    }
    let manifest: Manifest = serde_json::from_value(descriptor.clone())?;
    let write = |writer: &Writer<'_>| -> Result<()> {
        if future {
            writer.db.execute_batch(
                "ALTER TABLE tiles ADD COLUMN flags INTEGER NOT NULL DEFAULT 1;
                CREATE TABLE notes_v2(idx INTEGER PRIMARY KEY,body TEXT NOT NULL);
                INSERT INTO notes_v2 VALUES(2,'second'),(1,'first');",
            )?;
        }
        for (i, data) in lattices.iter().enumerate() {
            writer.lattice(i as u32 + 1, data)?;
        }
        let sheet = &manifest.sheets[0];
        for level in &sheet.levels {
            let [width, height] = level.size_px;
            for col in 0..width.div_ceil(TILE_PX) {
                for row in 0..height.div_ceil(TILE_PX) {
                    let [w, h] = tile_size(level.size_px, col, row).unwrap();
                    let mut bands = ink::Bands::default();
                    for y in 0..h {
                        for x in 0..w {
                            let px = (f64::from(col * TILE_PX + x) + 0.5) / level.px_per_unit;
                            let py = (f64::from(row * TILE_PX + y) + 0.5) / level.px_per_unit;
                            bands.sample(px, py, groups, page);
                        }
                    }
                    let (codec, base) = pixels::encode_opaque(w, h, &bands.base, true)?;
                    writer.tile(1, level.level, col, row, codec, &base)?;
                    if groups {
                        for (p, codec, data) in [
                            (2, 2, bands.water),
                            (3, 2, bands.mark),
                            (4, 4, bands.mask),
                            (5, 2, bands.border),
                        ] {
                            if p == 4 || data.iter().any(|v| *v != 0) {
                                writer.tile(
                                    p,
                                    level.level,
                                    col,
                                    row,
                                    codec,
                                    &pixels::deflate(&data)?,
                                )?;
                            }
                        }
                    }
                }
            }
            if level.kind == LevelKind::Built {
                let [w, h] = level.size_px.map(|n| n.div_ceil(2));
                let mut ids = Vec::new();
                for y in 0..h {
                    for x in 0..w {
                        let px = f64::from(2 * x + 1) / level.px_per_unit;
                        let py = f64::from(2 * y + 1) / level.px_per_unit;
                        ids.push(u32::from(ink::ford(px, py)));
                    }
                }
                writer.grid(1, level.level, 0, 0, &idgrid::encode(w, h, &ids)?)?;
            }
            writer.label(1, level.level, 0, [23.5, 9., 29.2, 10.75], "FORD", [1, 1])?;
        }
        writer.feature(
            1,
            1,
            "Ford",
            [22., 12.],
            &json!({"name":"Ford","type":"Seasonal"}),
        )?;
        writer.asset("legend/ford.png", &ink::swatch()?)?;
        Ok(())
    };
    if future {
        Writer::write_bytes(path, &manifest, &serde_json::to_vec(&descriptor)?, write)
    } else {
        Writer::write(path, &manifest, write)
    }
}

fn write_vectors(dir: &Path) -> Result<()> {
    let mut levels = Vec::new();
    for (name, values) in [
        ("view.bcmap", vec![1., 6., 6.01, 12., 24.]),
        (
            "ladder.bcmap",
            vec![5000., 10000., 10001., 14142., 15000., 25000.],
        ),
    ] {
        let map = Reader::open(&dir.join(name))?;
        let sheet = &map.manifest.sheets[0];
        for v in values {
            levels.push(json!({"file":name,"sheet":1,"density":v,"scale":v,"expected":level_for(sheet,v,v)}));
        }
    }
    let groups = Reader::open(&dir.join("groups.bcmap"))?;
    for (name, hidden) in [
        ("groups", HashSet::new()),
        (
            "groups-hidden",
            HashSet::from(["water".into(), "crossings".into()]),
        ),
    ] {
        fs::write(
            dir.join(format!("{name}.png")),
            groups.render(1, 0, None, &hidden)?,
        )?;
    }
    let mut identify = Vec::new();
    for (level, x, y, radius, hidden) in [
        (0, 22., 12., 0., vec![]),
        (0, 22., 12., 1., vec!["crossings"]),
        (0, 25., 10., 0., vec![]),
        (0, 2., 2., 1., vec![]),
        (0, 24., 12., 2., vec![]),
        (1, 22., 12., 0., vec![]),
        (1, 22., 12., 0., vec!["crossings"]),
        (1, 25., 10., 0., vec![]),
    ] {
        let hits = groups.identify(
            1,
            level,
            x,
            y,
            radius,
            &hidden.iter().map(|s| s.to_string()).collect(),
        )?;
        identify.push(json!({"file":"groups.bcmap","sheet":1,"level":level,"x":x,"y":y,"radius":radius,"hidden":hidden,"expected":hits}));
    }
    let page = Reader::open(&dir.join("two-frame.bcmap"))?;
    let mut locate = Vec::new();
    for (lat, lon) in [
        (43.5, -110.5),
        (43.51, -110.52),
        (43.511, -110.492),
        (0., 0.),
    ] {
        locate.push(
            json!({"file":"two-frame.bcmap","lat":lat,"lon":lon,"expected":page.locate(lat,lon)?}),
        );
    }
    for (name, data) in [
        ("level_choice", levels),
        ("locate", locate),
        ("identify", identify),
    ] {
        fs::write(
            dir.join(format!("{name}.json")),
            format!("{}\n", serde_json::to_string_pretty(&data)?),
        )?;
    }
    let original = Reader::open(&dir.join("view.bcmap"))?;
    let future = Reader::open(&dir.join("future.bcmap"))?;
    ensure!(
        original.render(1, 0, None, &HashSet::new())?
            == future.render(1, 0, None, &HashSet::new())?,
        "additive fields changed the render"
    );
    Ok(())
}

/// Rebuild the conformance set in a private staging directory. Never follow
/// an existing destination link while producing the hostile examples.
pub fn make(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    let staging = tempfile::tempdir_in(dir)?;
    let root = staging.path();
    for (name, kind) in [
        ("view", Kind::View),
        ("groups", Kind::Groups),
        ("ladder", Kind::Ladder),
        ("two-frame", Kind::Page),
        ("future", Kind::Future),
    ] {
        build(kind, &root.join(format!("{name}.bcmap")))?;
    }
    crate::field::make_fixture(&root.join("return.bcfield"))?;
    write_vectors(root)?;
    hostile::generate(root)?;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let dest = dir.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            if dest.try_exists()? {
                ensure!(
                    dest.symlink_metadata()?.is_dir(),
                    "invalid corpus directory"
                );
            }
            fs::create_dir_all(&dest)?;
            for case in fs::read_dir(entry.path())? {
                let case = case?;
                fs::rename(case.path(), dest.join(case.file_name()))?;
            }
        } else {
            fs::rename(entry.path(), dest)?;
        }
    }
    Ok(())
}
