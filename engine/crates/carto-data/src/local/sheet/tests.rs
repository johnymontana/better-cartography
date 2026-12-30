use super::*;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/intake/counts.xlsx")
}

#[test]
fn workbook_index_does_not_depend_on_valid_column_headings() {
    let stop = AtomicBool::new(false);
    let options = TableRead {
        worksheet: Some("Two headings".into()),
        range: Some("B2:C5".into()),
        header_row: Some(2),
        ..Default::default()
    };
    assert!(LocalFile::inspect_with(&fixture(), Some(&options), &stop).is_err());
    assert_eq!(
        LocalFile::worksheet_names(&fixture(), &stop).unwrap(),
        ["Counts", "Duplicate keys", "Corrections", "Two headings"]
    );
    stop.store(true, std::sync::atomic::Ordering::Release);
    assert!(LocalFile::worksheet_names(&fixture(), &stop).is_err());
}

#[test]
fn workbook_cells_keep_identifiers_and_only_cached_results() {
    let stop = AtomicBool::new(false);
    let file = LocalFile::inspect(&fixture(), &stop).unwrap();
    let sheet = file.report.sheet.as_ref().unwrap();
    assert_eq!(
        sheet.worksheets,
        ["Counts", "Duplicate keys", "Corrections", "Two headings"]
    );
    assert_eq!(sheet.date_system.as_deref(), Some("1900"));
    assert_eq!(sheet.columns[0].samples, ["001", "002", "003"]);
    assert_eq!(sheet.columns[0].empty, 1);
    assert_eq!(sheet.columns[2].samples[0], "Ås & 高");
    assert_eq!(sheet.columns[3].dates, 4);
    assert_eq!(sheet.columns[4].cached_formulas, 4);
    assert_eq!(sheet.columns[4].samples, ["4", "14", "0"]);
    assert_eq!(sheet.columns[5].uncached_formulas, 4);
    assert!(sheet.columns[5].samples.is_empty());
    assert_eq!(file.report.layers[0].fields[5].suggested, None);
    assert_eq!(sheet.columns[6].samples[0], "1000000000000000002");
    assert_eq!(sheet.columns[6].inferred, FieldPolicy::Text);
    let mut options = TableRead {
        worksheet: Some("Duplicate keys".into()),
        range: Some("B2:C5".into()),
        header_row: Some(2),
        ..Default::default()
    };
    let other = LocalFile::inspect_with(&fixture(), Some(&options), &stop).unwrap();
    assert_ne!(file.report.digest, other.report.digest);
    assert_eq!(
        other.report.sheet.unwrap().columns[0].samples,
        ["001", "001", "002"]
    );
    options.worksheet = Some("Two headings".into());
    assert!(
        LocalFile::inspect_with(&fixture(), Some(&options), &stop)
            .err()
            .unwrap()
            .to_string()
            .contains("Duplicate heading")
    );
    options.range = Some("B2:XFD1048576".into());
    assert!(LocalFile::inspect_with(&fixture(), Some(&options), &stop).is_err());
}

#[test]
fn strict_dialect_and_untrusted_cell_text() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("notes.csv");
    std::fs::write(
        &path,
        b"heading\r\ncode;name\r\n001;\"caf\xe9; \"\"A\"\"\"\r\n002;=1+2\r\n",
    )
    .unwrap();
    let stop = AtomicBool::new(false);
    assert!(LocalFile::inspect(&path, &stop).is_err());
    let mut options = TableRead {
        delimiter: Some(";".into()),
        encoding: Some(Encoding::Latin1),
        header_row: Some(2),
        ..Default::default()
    };
    let file = LocalFile::inspect_with(&path, Some(&options), &stop).unwrap();
    assert_eq!(
        file.report.sheet.unwrap().columns[1].samples,
        ["café; \"A\"", "=1+2"]
    );
    let bytes: Vec<_> = "\u{feff}key,name\n007,\u{661f}"
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect();
    std::fs::write(&path, bytes).unwrap();
    options = TableRead {
        encoding: Some(Encoding::Utf16Be),
        ..Default::default()
    };
    let file = LocalFile::inspect_with(&path, Some(&options), &stop).unwrap();
    assert_eq!(file.report.sheet.unwrap().columns[1].samples, ["星"]);
    for text in [
        "code,name\n1\n",
        "one,two\n\"bad,two\n",
        "code,CODE\n1,2\n",
        "code\n\0",
    ] {
        std::fs::write(&path, text).unwrap();
        assert!(LocalFile::inspect(&path, &stop).is_err());
    }
    let locked = root.path().join("locked.xlsx");
    std::fs::write(&locked, [0xd0, 0xcf, 0x11, 0xe0]).unwrap();
    assert!(
        LocalFile::inspect(&locked, &stop)
            .err()
            .unwrap()
            .to_string()
            .contains("unencrypted")
    );
    assert!(xlsx::parse("<!DOCTYPE root><root/>", &stop, |_| Ok(())).is_err());
}
