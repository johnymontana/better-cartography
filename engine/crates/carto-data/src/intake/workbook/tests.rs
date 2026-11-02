use super::*;
use std::io::Write;
use zip::{ZipWriter, write::SimpleFileOptions};

fn workbook(sheet: &str) -> (tempfile::TempDir, Workbook) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lookout-roster.xlsx");
    let mut zip = ZipWriter::new(File::create(&path).unwrap());
    let mut add = |path: &str, xml: String| {
        zip.start_file(path, SimpleFileOptions::default()).unwrap();
        zip.write_all(xml.as_bytes()).unwrap();
    };
    add(
        "xl/workbook.xml",
        format!(
            r#"<workbook xmlns="{XML_NS}" xmlns:r="{REL_NS}"><workbookPr date1904="1"/><sheets><sheet name="Montaña" sheetId="1" r:id="r1"/></sheets></workbook>"#
        ),
    );
    add(
        "xl/_rels/workbook.xml.rels",
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="r1" Type="{REL_NS}/worksheet" Target="worksheets/s1.xml"/><Relationship Id="r2" Type="{REL_NS}/styles" Target="styles.xml"/><Relationship Id="r3" Type="{REL_NS}/sharedStrings" Target="sharedStrings.xml"/></Relationships>"#
        ),
    );
    add(
        "xl/styles.xml",
        format!(
            r#"<styleSheet xmlns="{XML_NS}"><numFmts><numFmt numFmtId="171" formatCode="00000"/><numFmt numFmtId="172" formatCode="m/d/yy"/></numFmts><cellXfs><xf numFmtId="0"/><xf numFmtId="171"/><xf numFmtId="172"/></cellXfs></styleSheet>"#
        ),
    );
    add(
        "xl/sharedStrings.xml",
        format!(
            r#"<sst xmlns="{XML_NS}"><si><r><t>Th</t></r><r><t>óma</t></r><rPh><t>other</t></rPh></si></sst>"#
        ),
    );
    add(
        "xl/worksheets/s1.xml",
        format!(r#"<worksheet xmlns="{XML_NS}"><sheetData>{sheet}</sheetData></worksheet>"#),
    );
    zip.finish().unwrap();
    let wb = Workbook::open(&path, &mut || true).unwrap();
    (dir, wb)
}
fn select(range: Option<&str>, header_row: Option<u32>) -> WorksheetSelection {
    WorksheetSelection {
        sheet: "Montaña".into(),
        range: range.map(str::to_owned),
        header_row,
    }
}
#[test]
fn selected_range_retains_stored_values_styles_and_formula_provenance() {
    let (_dir, mut wb) = workbook(
        r#"<row r="2"><c r="B2" t="inlineStr"><is><t>ID</t></is></c><c r="C2" t="inlineStr"><is><t>Name</t></is></c><c r="D2" t="inlineStr"><is><t>Staffed</t></is></c><c r="E2" t="inlineStr"><is><t>Season</t></is></c></row><row r="3"><c r="B3" s="1"><v>7</v></c><c r="C3" t="s"><v>0</v></c><c r="D3"><f>1+1</f><v>2</v></c><c r="E3" s="2"><v>24500</v></c></row><row r="4"><c r="B4"><v>900719925474099312345</v></c><c r="D4"><f>REMOTE()</f></c></row><row r="5"><c r="B5" s="1" t="str"><v>7</v></c><c r="D5" t="e"><v>#N/A</v></c></row><row r="999999"><c r="XFD999999"><v>9</v></c></row>"#,
    );
    assert_eq!(wb.sheet_names().collect::<Vec<_>>(), ["Montaña"]);
    assert!(wb.read(&select(None, Some(2)), &mut || true).is_err());
    let data = wb
        .read(&select(Some("B2:E5"), Some(2)), &mut || true)
        .unwrap();
    assert!(data.epoch_1904);
    assert_eq!(data.headers, ["ID", "Name", "Staffed", "Season"]);
    assert_eq!(data.rows.len(), 3);
    let cell = |r: usize, c: usize| data.rows[r].1[c].as_ref().unwrap();
    assert_eq!(cell(0, 0).as_text().as_deref(), Some("00007"));
    assert_eq!(cell(0, 1).as_text().as_deref(), Some("Thóma"));
    assert!(cell(0, 2).formula);
    assert_eq!(cell(0, 2).value.as_deref(), Some("2"));
    assert_eq!(cell(0, 3).kind, CellKind::ExcelDateSerial);
    assert_eq!(
        cell(1, 0).as_text().as_deref(),
        Some("900719925474099312345")
    );
    assert!(data.rows[1].1[1].is_none());
    assert!(cell(1, 2).formula);
    assert!(cell(1, 2).value.is_none());
    assert_eq!(cell(2, 0).as_text().as_deref(), Some("7"));
    assert_eq!(cell(2, 2).kind, CellKind::Error);
}
#[test]
fn refused_rows_headers_encryption_and_stop_never_discard_values_silently() {
    let (_dir, mut wb) = workbook(
        r#"<row r="3"><c r="A3" t="str"><v>ID</v></c><c r="B3" t="str"><v>id</v></c></row>"#,
    );
    assert!(
        wb.read(&select(Some("A3:B4"), Some(3)), &mut || true)
            .unwrap_err()
            .to_string()
            .contains("duplicate header")
    );
    assert!(
        wb.read(&select(Some("A3:C4"), Some(4)), &mut || true)
            .is_err()
    );
    assert!(wb.read(&select(None, None), &mut || false).is_err());
    assert!(rect("A1:XFD1048576").is_err());
    assert!(rect("B2:A1").is_err());
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(
        file.path(),
        [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1],
    )
    .unwrap();
    assert!(
        Workbook::open(file.path(), &mut || true)
            .err()
            .unwrap()
            .to_string()
            .contains("Encrypted")
    );
}

#[test]
fn date_formats_cover_time_only_single_tokens_and_elapsed_time_without_currency_literals() {
    for format in ["h:mm", "d-mmm", "[h]:mm:ss", "m/d", "h AM/PM", "[$-F800]"] {
        assert!(temporal_format(format).unwrap(), "{format}");
    }
    for format in [
        "00000",
        "[Red]#,##0.00",
        "0.00E+00",
        r#"0.00 "days""#,
        r"0.00\h",
        "[$USD-409]0",
        "General",
    ] {
        assert!(!temporal_format(format).unwrap(), "{format}");
    }
    let parsed = parse_styles(&format!(r#"<styleSheet xmlns="{XML_NS}"><numFmts><numFmt numFmtId="170" formatCode="h:mm"/><numFmt numFmtId="171" formatCode="d-mmm"/></numFmts><cellXfs><xf numFmtId="170"/><xf numFmtId="171"/></cellXfs></styleSheet>"#)).unwrap();
    assert!(parsed.iter().all(|style| style.date));
}

#[test]
fn identical_central_directory_names_and_false_entry_counts_are_refused_before_indexing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ambiguous.xlsx");
    let mut writer = ZipWriter::new(File::create(&path).unwrap());
    for name in ["xl/sheet-a.xml", "xl/sheet-b.xml"] {
        writer
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(name.as_bytes()).unwrap();
    }
    writer.finish().unwrap();
    let raw = std::fs::read(&path).unwrap();
    let central = raw.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    let start = raw[central..]
        .windows(14)
        .position(|w| w == b"xl/sheet-b.xml")
        .unwrap()
        + central;
    let mut duplicate = raw.clone();
    duplicate[start..start + 14].copy_from_slice(b"xl/sheet-a.xml");
    std::fs::write(&path, duplicate).unwrap();
    assert!(
        Workbook::open(&path, &mut || true)
            .err()
            .unwrap()
            .to_string()
            .contains("Duplicate part")
    );
    let mut forged = raw;
    let footer = forged.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
    forged[footer + 8..footer + 12].copy_from_slice(&[1, 0, 1, 0]);
    std::fs::write(&path, forged).unwrap();
    assert!(
        Workbook::open(&path, &mut || true)
            .err()
            .unwrap()
            .to_string()
            .contains("entry count")
    );
}
