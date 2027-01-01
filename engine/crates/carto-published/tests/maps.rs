//! Test the same committed bytes that the Swift package will consume.
use anyhow::Result;
use carto_core::schema::published::{schema, tiles::level_for};
use carto_published::{Reader, Writer, fixtures, verify};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/published-map")
}

fn digest(file: &Path) -> Result<Vec<u8>> {
    let db = Connection::open_with_flags(file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    Ok(
        db.query_row("SELECT value FROM meta WHERE key='digest'", [], |r| {
            r.get(0)
        })?,
    )
}

#[test]
fn fixtures_are_deterministic_and_match_the_schemas() -> Result<()> {
    let root = corpus();
    let generated = tempfile::tempdir()?;
    fixtures::make(generated.path())?;
    let schemas = schema::files();
    for (name, contents) in &schemas {
        assert_eq!(
            &fs::read_to_string(root.join("../../schemas").join(name))?,
            contents
        );
    }
    let validators = schemas
        .map(|(_, s)| jsonschema::validator_for(&serde_json::from_str(&s).unwrap()).unwrap());
    for name in [
        "view.bcmap",
        "groups.bcmap",
        "ladder.bcmap",
        "two-frame.bcmap",
        "future.bcmap",
        "needs-newer.bcmap",
        "return.bcfield",
    ] {
        let file = root.join(name);
        assert_eq!(
            digest(&file)?,
            digest(&generated.path().join(name))?,
            "{name} digest"
        );
        let db = Connection::open_with_flags(&file, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let data: Vec<u8> =
            db.query_row("SELECT value FROM meta WHERE key='manifest'", [], |r| {
                r.get(0)
            })?;
        let manifest: Value = serde_json::from_slice(&data)?;
        let validator = &validators[usize::from(name.ends_with(".bcfield"))];
        if let Err(e) = validator.validate(&manifest) {
            panic!("{name}: {e}")
        }
    }
    for file in ["groups.png", "groups-hidden.png"] {
        assert_eq!(
            fs::read(root.join(file))?,
            fs::read(generated.path().join(file))?
        );
    }
    for file in ["locate.json", "level_choice.json", "identify.json"] {
        let read = |root: &Path| -> Result<Value> {
            Ok(serde_json::from_slice(&fs::read(root.join(file))?)?)
        };
        assert_eq!(read(&root)?, read(generated.path())?);
    }
    Ok(())
}

#[test]
fn optional_data_is_verified_and_required_data_refuses_without_changes() -> Result<()> {
    let root = corpus();
    let src = root.join("future.bcmap");
    let future = Reader::open(&src)?;
    let view = Reader::open(&root.join("view.bcmap"))?;
    assert_eq!(
        future.render(1, 0, None, &HashSet::new())?,
        view.render(1, 0, None, &HashSet::new())?
    );
    let temp = tempfile::tempdir()?;
    let changed = temp.path().join("extension ?& #%.bcmap");
    fs::copy(&src, &changed)?;
    verify(&changed)?;
    for sql in [
        "UPDATE notes_v2 SET body='altered' WHERE idx=2",
        "UPDATE tiles SET flags=7",
        "UPDATE notes_v2 SET idx=8 WHERE idx=2",
    ] {
        fs::copy(&src, &changed)?;
        Connection::open(&changed)?.execute_batch(sql)?;
        assert!(
            verify(&changed)
                .unwrap_err()
                .to_string()
                .contains("digest mismatch")
        );
    }
    let newer = root.join("needs-newer.bcmap");
    let before = fs::read(&newer)?;
    let err = verify(&newer).unwrap_err().to_string();
    assert!(
        err.starts_with("needs_newer_reader") && err.contains("2.0"),
        "{err}"
    );
    assert_eq!(fs::read(&newer)?, before);
    Ok(())
}

#[test]
fn hostile_corpus_is_refused_and_never_written() -> Result<()> {
    let root = corpus();
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("hostile.bcmap");
    let mut cases = 0;
    for entry in fs::read_dir(root.join("hostile"))? {
        let file = entry?.path();
        let mut input = fs::read(&file)?;
        if file.extension().is_some_and(|v| v == "deflate") {
            let mut data = Vec::new();
            flate2::read::DeflateDecoder::new(&input[..])
                .take(8 << 20)
                .read_to_end(&mut data)?;
            input = data;
        }
        fs::write(&path, &input)?;
        let error = verify(&path).expect_err("accepted hostile case");
        if file.file_name().unwrap() != "digest.bcmap" {
            assert!(
                !error.to_string().contains("digest mismatch"),
                "did not reach the decoder in {}",
                file.display()
            );
        }
        assert_eq!(fs::read(&path)?, input);
        cases += 1;
    }
    assert!(cases >= 9);
    assert_eq!(fs::read_dir(temp.path())?.count(), 1);
    Ok(())
}

#[test]
fn refused_writes_preserve_the_destination() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let dest = temp.path().join("existing.bcmap");
    fs::write(&dest, b"author copy")?;
    let m = verify(&corpus().join("view.bcmap"))?;
    assert!(
        Writer::write(&dest, &m, |writer| {
            writer.feature(
                1,
                1,
                "Ford",
                [22., 12.],
                &json!({"name":"Ford","private":"sentinel"}),
            )
        })
        .unwrap_err()
        .to_string()
        .contains("unlisted")
    );
    assert_eq!(fs::read(&dest)?, b"author copy");
    assert_eq!(fs::read_dir(temp.path())?.count(), 1);
    Ok(())
}

#[test]
fn bounds_composition_and_query_vectors() -> Result<()> {
    let root = corpus();
    let groups = Reader::open(&root.join("groups.bcmap"))?;
    let center = |hidden| groups.render(1, 0, Some([257, 139, 14, 10]), &hidden);
    assert_ne!(
        center(HashSet::new())?,
        center(HashSet::from(["crossings".into()]))?
    );
    assert!(
        groups
            .identify(1, 0, 22., 12., 0., &HashSet::new())?
            .iter()
            .any(|h| h.fid == 1 && !h.label)
    );
    assert!(groups.identify(1, 0, 25., 10., 0., &HashSet::new())?[0].label);
    assert!(
        groups
            .identify(1, 0, 22., 12., 22., &HashSet::from(["crossings".into()]))?
            .is_empty()
    );
    let page = Reader::open(&root.join("two-frame.bcmap"))?;
    assert_eq!(page.locate(43.5, -110.5)?.len(), 2);
    let [lon, lat] = page.lon_lat(1, 35.5, 5.)?.unwrap();
    assert!((lat - 43.5).abs() < 1e-9 && (lon + 110.5).abs() < 1e-9);
    assert!(page.locate(0., 0.)?.is_empty());
    let ladder = Reader::open(&root.join("ladder.bcmap"))?;
    assert_eq!(level_for(&ladder.manifest().sheets[0], 0., 12500.), Some(1));
    assert_eq!(level_for(&groups.manifest().sheets[0], 6., 0.), Some(1));
    Ok(())
}

#[test]
fn maps_coexist_and_the_return_belongs_to_the_view() -> Result<()> {
    let root = corpus();
    let mut profiles = HashSet::new();
    let mut builds = HashSet::new();
    let mut fingerprints = HashSet::new();
    let field = carto_published::field::describe(&root.join("return.bcfield"))?;
    for stem in ["view", "groups", "ladder", "two-frame", "future"] {
        let map = verify(&root.join(format!("{stem}.bcmap")))?.map;
        assert_eq!(map.map_id, map.profile_id);
        assert!(profiles.insert(map.map_id));
        assert!(builds.insert(map.build_id));
        if stem == "view" {
            assert_eq!(map.map_id, field.map.map_id);
            assert_eq!(map.document_id, field.map.document_id);
            assert_eq!(map.build_id, field.map.build_id);
            assert_eq!(map.fingerprint, field.map.fingerprint);
        }
        assert!(fingerprints.insert(map.fingerprint));
    }
    Ok(())
}

#[test]
fn overview_taps_reuse_the_built_grid_and_respect_visibility() -> Result<()> {
    let groups = Reader::open(&corpus().join("groups.bcmap"))?;
    assert_eq!(groups.finest_built(1)?, 0);
    let hit = groups.identify(1, 1, 22., 12., 0., &HashSet::new())?;
    assert_eq!(hit[0].title, "Ford");
    assert!(!hit[0].label);
    assert!(groups.identify(1, 1, 25., 10., 0., &HashSet::new())?[0].label);
    assert!(
        groups
            .identify(1, 1, 22., 12., 0., &HashSet::from(["crossings".into()]))?
            .is_empty()
    );
    Ok(())
}
