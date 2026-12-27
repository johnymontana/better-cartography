use super::*;

#[test]
fn incomplete_sets_and_empty_archives_are_not_layers() {
    let d = tempfile::tempdir().unwrap();
    let file = d.path().join("points.shp");
    fs::write(&file, []).unwrap();
    let stop = AtomicBool::new(false);
    assert!(matches!(Snapshot::capture(&file,&stop),Err(e) if e.to_string().contains("sidecar")));
    let zip = d.path().join("places.zip");
    zip::ZipWriter::new(File::create_new(&zip).unwrap())
        .finish()
        .unwrap();
    assert!(Snapshot::capture(&zip, &stop).is_err());
}

#[test]
fn extraction_never_trusts_archive_paths_or_expanded_lengths() {
    let d = tempfile::tempdir().unwrap();
    let stop = AtomicBool::new(false);
    let mut b = Builder {
        root: tempfile::tempdir_in(d.path()).unwrap(),
        names: BTreeMap::new(),
        bytes: 0,
        stop: &stop,
    };
    for name in [
        "../oops.shp",
        "/escape.shp",
        "C:\\outside.shp",
        "hidden/points.shp",
        ".hidden.shp",
        "bad\n.dbf",
    ] {
        assert!(b.copy(name, &b"bad"[..]).is_err());
    }
    assert!(fs::read_dir(b.root.path()).unwrap().next().is_none());
    b.copy("xyz.shp", &b"012"[..]).unwrap();
    assert!(b.copy("XYZ.shp", &b""[..]).is_err());
    b.bytes = MAX_BYTES - 2;
    assert!(b.copy("xyz.shx", &b"123"[..]).is_err());
    assert!(!d.path().join("oops.shp").exists());
}

#[cfg(unix)]
#[test]
fn local_sidecar_symlinks_are_refused() {
    let d = tempfile::tempdir().unwrap();
    for ext in ["dbf", "shp"] {
        fs::write(d.path().join(format!("sites.{ext}")), b"").unwrap()
    }
    std::os::unix::fs::symlink("sites.dbf", d.path().join("sites.shx")).unwrap();
    assert!(Snapshot::capture(&d.path().join("sites.shp"), &AtomicBool::new(false)).is_err());
}
