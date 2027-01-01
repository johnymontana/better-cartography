use anyhow::Result;
use carto_core::schema::published::field::{APPLICATION_ID, Anchor, FieldManifest, MAX_BYTES};
use carto_published::field::{describe, make_fixture, read, write};
use rusqlite::Connection;
use std::path::Path;

fn digest(path: &Path) -> Result<Vec<u8>> {
    Ok(Connection::open(path)?.query_row(
        "SELECT value FROM meta WHERE key='digest'",
        [],
        |row| row.get(0),
    )?)
}

#[test]
fn demo_data_cannot_replace_a_project_or_an_existing_return() -> Result<()> {
    let dir = tempfile::tempdir()?;
    assert!(make_fixture(&dir.path().join("project.json")).is_err());
    let path = dir.path().join("notes.bcfield");
    std::fs::write(&path, b"real notes")?;
    assert!(make_fixture(&path).is_err());
    assert_eq!(std::fs::read(&path)?, b"real notes");
    assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn field_round_trip_keeps_anchors_editions_segments_and_low_accuracy() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("track #1 ?.bcfield");
    make_fixture(&path)?;
    let (m, mut data) = read(&path)?;
    let summary = describe(&path)?;
    assert_eq!(serde_json::to_value(&m)?, serde_json::to_value(&summary)?);
    assert!(jsonschema::is_valid(
        &serde_json::to_value(schemars::schema_for!(FieldManifest))?,
        &serde_json::to_value(&m)?
    ));
    assert_eq!(m.counts.notes, 3);
    assert_eq!(m.counts.tracks, 1);
    assert_eq!(m.counts.attachments, 1);
    assert_eq!(m.bounds, Some([-110.501, 43.499, -110.499, 43.501]));
    assert!(m.author_label.is_none());
    assert!(matches!(data.notes[0].anchor, Anchor::Gps { .. }));
    assert!(matches!(data.notes[1].anchor, Anchor::Map { .. }));
    assert_eq!(data.notes[1].feature, Some((1, 1)));
    assert!(matches!(data.notes[2].anchor, Anchor::Sheet(_)));
    assert!(data.notes[2].deleted);
    assert_ne!(data.notes[2].build_id, m.map.build_id);
    assert_eq!(data.track_points[1].fix.h_acc_m, 875.0);
    assert_eq!(data.track_points[1].fix.ele_ellipsoid_m, Some(2156.0));
    assert_eq!(data.track_points[2].seg, 1);
    assert_eq!(data.track_points[2].seq, 0);
    assert_eq!(data.attachments[0].note, data.notes[0].id);

    // Digest order is independent of input ordering.
    data.notes.reverse();
    let other = dir.path().join("other.bcfield");
    write(&other, &m, &data)?;
    assert_eq!(digest(&path)?.len(), 32);
    assert_eq!(digest(&path)?, digest(&other)?);
    Ok(())
}

#[test]
fn field_rejects_bad_links_times_observations_and_photo_metadata_before_replacing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("notes.bcfield");
    make_fixture(&path)?;
    let before = std::fs::read(&path)?;
    let (mut m, data) = read(&path)?;
    let mut bad = data.clone();
    bad.track_points[0].track = m.map.document_id;
    assert!(write(&path, &m, &bad).is_err());
    let mut bad = data.clone();
    bad.track_points[0].fix.h_acc_m = -1.0;
    assert!(write(&path, &m, &bad).is_err());
    let mut bad = data.clone();
    bad.track_points[0].fix.lat = 91.0;
    assert!(write(&path, &m, &bad).is_err());
    let mut bad = data.clone();
    bad.track_points[0].time = m.created_at.clone();
    assert!(write(&path, &m, &bad).is_err());
    let mut bad = data.clone();
    bad.track_points[2].seq = 1;
    assert!(write(&path, &m, &bad).is_err());
    let mut bad = data.clone();
    bad.attachments[0].bytes.extend_from_slice(b"GPS");
    assert!(write(&path, &m, &bad).is_err());
    let mut bad = data.clone();
    let attachment = &mut bad.attachments[0];
    attachment.width = 2049;
    assert!(
        write(&path, &m, &bad)
            .unwrap_err()
            .to_string()
            .contains("2048")
    );
    let mut bad = data.clone();
    bad.attachments[0]
        .bytes
        .splice(33..33, *b"\0\0\0\0eXIf\0\0\0\0");
    assert!(
        write(&path, &m, &bad)
            .unwrap_err()
            .to_string()
            .contains("metadata")
    );
    let mut bad = data.clone();
    bad.attachments[0].note = m.return_id;
    assert!(write(&path, &m, &bad).is_err());
    m.counts.notes += 1;
    assert!(write(&path, &m, &data).is_err());
    m.counts.notes = 10_001;
    assert!(
        write(&path, &m, &data)
            .unwrap_err()
            .to_string()
            .contains("10,000")
    );
    assert_eq!(std::fs::read(&path)?, before);
    Ok(())
}

#[test]
fn field_refuses_damaged_and_newer_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("return.bcfield");
    make_fixture(&path)?;
    let db = Connection::open(&path)?;
    let application_id: i32 = db.pragma_query_value(None, "application_id", |r| r.get(0))?;
    assert_eq!(application_id, APPLICATION_ID);
    db.execute("UPDATE notes SET text='changed'", [])?;
    drop(db);
    assert!(
        describe(&path)
            .unwrap_err()
            .to_string()
            .contains("digest mismatch")
    );
    Connection::open(&path)?
        .execute_batch("CREATE TRIGGER unexpected AFTER DELETE ON notes BEGIN SELECT 1; END;")?;
    assert!(describe(&path).unwrap_err().to_string().contains("trigger"));

    let path = dir.path().join("future.bcfield");
    make_fixture(&path)?;
    let (mut manifest, _) = read(&path)?;
    manifest.requires.push("unreleased.feature".into());
    Connection::open(&path)?.execute(
        "UPDATE meta SET value=?1 WHERE key='manifest'",
        [serde_json::to_vec(&manifest)?],
    )?;
    assert!(
        describe(&path)
            .unwrap_err()
            .to_string()
            .contains("needs_newer_reader")
    );
    let path = dir.path().join("oversize.bcfield");
    std::fs::File::create(&path)?.set_len(MAX_BYTES + 1)?;
    assert!(describe(&path).unwrap_err().to_string().contains("256 MiB"));
    Ok(())
}

#[test]
fn sheet_only_return_keeps_the_edition_without_inventing_geography() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("previous.bcfield");
    make_fixture(&path)?;
    let (mut manifest, mut records) = read(&path)?;
    let mut page = records.notes.pop().unwrap();
    page.deleted = false;
    manifest.time_range = Some([page.created_at.clone(), page.updated_at.clone()]);
    manifest.bounds = None;
    manifest.counts = carto_core::schema::published::field::Counts {
        notes: 1,
        ..Default::default()
    };
    manifest.optional.push("future.annotation".into());
    manifest.format.minor += 1;
    let data = carto_core::schema::published::field::Records {
        notes: vec![page],
        ..Default::default()
    };
    let out = dir.path().join("page.bcfield");
    write(&out, &manifest, &data)?;
    let (actual, records) = read(&out)?;
    assert_eq!(actual.bounds, None);
    assert_eq!(actual.time_range, manifest.time_range);
    assert_ne!(records.notes[0].build_id, actual.map.build_id);
    assert_eq!(records.notes[0].build_id, data.notes[0].build_id);
    Ok(())
}
