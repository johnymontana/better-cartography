use super::*;
use std::{fs, io::Write};

fn inspect_document(text: &str) -> Result<LocalFile> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("doc.kml");
    fs::write(&path, text).unwrap();
    LocalFile::inspect(&path, &AtomicBool::new(false))
}

#[test]
fn kml_documents_never_follow_external_references() {
    let text = r#"<kml><Document>
        <NetworkLink><Link><href>file:///etc/passwd</href></Link></NetworkLink>
        <Placemark id="safe"><styleUrl>http://127.0.0.1:1/network.kml#bad</styleUrl>
          <Point><coordinates>-108.5,44,123</coordinates></Point></Placemark>
        <Placemark><Model><Link><href>../outside.dae</href></Link></Model></Placemark>
        <NetworkLinkControl><Update><Placemark id="evil"><Point><coordinates>1,2</coordinates></Point></Placemark></Update></NetworkLinkControl>
        </Document></kml>"#;
    let before = inspect_document(text).unwrap().report;
    assert_eq!(before, inspect_document(text).unwrap().report);
    assert_eq!(before.layers[0].rows, 1);
    let warnings = before.layers[0].warnings.join(" ");
    assert!(
        warnings.contains("Network links")
            && warnings.contains("unresolved styles")
            && warnings.contains("models")
    );
    for xml in [
        r#"<!DOCTYPE kml [<!ENTITY e SYSTEM "file:///etc/passwd">]><kml><Placemark><name>&e;</name><Point><coordinates>0,0</coordinates></Point></Placemark></kml>"#,
        r#"<kml><Placemark><Point><coordinates>181,1</coordinates></Point></Placemark></kml>"#,
        r#"<kml><Placemark><Point><coordinates>1,2,NaN</coordinates></Point></Placemark></kml>"#,
        r#"<kml><Placemark id="a"><Point><coordinates>0,0</coordinates></Point></Placemark><Placemark id="a"/></kml>"#,
        r#"<kml><Placemark><LineString><coordinates>3,5</coordinates></LineString></Placemark></kml>"#,
        r#"<kml><Placemark><Point><coordinates>1,2</coordinates></Point></Placemark>"#,
    ] {
        assert!(inspect_document(xml).is_err(), "{xml}");
    }
}

#[test]
fn kmz_resources_are_bounded_and_never_extracted() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("input.kmz");
    for name in [
        "../escape.png",
        "icons/../../escape.png",
        "C:/outside.png",
        "icons/%2e%2e/out.png",
        "nested.kmz",
        "doc2.kml",
        "script.js",
        "ICON.PNG",
    ] {
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("doc.kml", options).unwrap();
        zip.write_all(
            b"<kml><Placemark><Point><coordinates>1,2</coordinates></Point></Placemark></kml>",
        )
        .unwrap();
        zip.start_file("icon.png", options).unwrap();
        zip.start_file(name, options).unwrap();
        zip.write_all(b"untrusted asset").unwrap();
        zip.finish().unwrap();
        assert!(
            LocalFile::inspect(&path, &AtomicBool::new(false)).is_err(),
            "{name}"
        );
        assert!(!dir.path().join("escape.png").exists());
    }
    let file = fs::File::create(&path).unwrap();
    file.set_len((16 << 20) + 1).unwrap();
    assert!(LocalFile::inspect(&path, &AtomicBool::new(false)).is_err());
}
