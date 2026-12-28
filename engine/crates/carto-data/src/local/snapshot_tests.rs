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

#[test]
fn directory_and_zip_have_the_same_immutable_filegdb_snapshot() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/intake/survey.gdb.zip");
    let stop = AtomicBool::new(false);
    let zip = Snapshot::capture(&path, &stop).unwrap();
    let folder = zip.root.path().join("snapshot.gdb");
    let contents = || {
        fs::read_dir(&folder)
            .unwrap()
            .map(|e| {
                let e = e.unwrap();
                (e.file_name(), fs::read(e.path()).unwrap())
            })
            .collect::<BTreeMap<_, _>>()
    };
    let before = contents();
    let local = crate::local::LocalFile::inspect(&folder, &stop).unwrap();
    assert_eq!(local.report.digest, zip.digest);
    assert_eq!(local.report.layers.len(), 4);
    assert_eq!(before, contents());
    let locked = folder.join("survey.lock");
    fs::write(&locked, "open").unwrap();
    assert!(Snapshot::capture(&folder, &stop).is_err());
    fs::remove_file(&locked).unwrap();
    fs::remove_file(folder.join("a00000001.gdbtablx")).unwrap();
    assert!(Snapshot::capture(&folder, &stop).is_err());
}

#[test]
fn geodatabase_rejects_ambiguous_or_external_paths() {
    use std::io::Write;
    for bad in [
        "survey.gdb/../gdb",
        "/survey.gdb/gdb",
        "bad.gdb/other.gdb/gdb",
        "x.gdb/roads.vrt",
        "second.gdb/timestamps",
    ] {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("example.gdb.zip");
        let mut z = zip::ZipWriter::new(File::create(&path).unwrap());
        for name in ["survey.gdb/gdb", bad] {
            z.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(b"x").unwrap();
        }
        z.finish().unwrap();
        assert!(Snapshot::capture(&path, &AtomicBool::new(false)).is_err());
    }
}
