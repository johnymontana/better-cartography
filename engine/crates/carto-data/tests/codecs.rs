//! PL-10. The iOS native smoke probe reads these same Mac-generated files.
//! Opening a TIFF only reads its header, so force every band to decompress.

use std::collections::BTreeSet;
use std::path::Path;

use gdal::{Dataset, DriverManager, Metadata};

#[test]
fn decode_mac_codec_matrix() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../testdata/codecs");

    // Detect both missing fixtures and removed codecs if the Mac GDAL changes.
    let options = DriverManager::get_driver_by_name("GTiff")
        .unwrap()
        .metadata_item("DMD_CREATIONOPTIONLIST", "")
        .unwrap();
    let xml = roxmltree::Document::parse(&options).unwrap();
    let advertised: BTreeSet<_> = xml
        .descendants()
        .find(|node| node.attribute("name") == Some("COMPRESS"))
        .unwrap()
        .children()
        .filter(|node| node.has_tag_name("Value"))
        .map(|node| format!("{}.tif", node.text().unwrap()))
        .collect();
    let committed: BTreeSet<_> = root
        .read_dir()
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".tif"))
        .collect();
    assert!(!advertised.is_empty());
    assert_eq!(advertised, committed, "GTiff COMPRESS options vs fixtures");

    for name in &committed {
        decode(&root, name, "GTiff");
    }
    for (name, driver) in [
        ("RGB.webp", "WEBP"),
        ("RGB.png", "PNG"),
        ("RGB.jpg", "JPEG"),
    ] {
        decode(&root, name, driver);
    }
}

fn decode(root: &Path, name: &str, driver: &str) {
    let ds = Dataset::open(root.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(ds.driver().short_name(), driver, "{name}");
    assert_eq!(ds.raster_size(), (16, 16), "{name}");
    let codec = if let Some(codec) = name.strip_suffix(".tif") {
        let compression = ds.metadata_item("COMPRESSION", "IMAGE_STRUCTURE");
        assert_eq!(compression.as_deref().unwrap_or("NONE"), codec, "{name}");
        codec
    } else {
        driver
    };
    let values: &[u8] = if codec.starts_with("CCITT") {
        &[1]
    } else {
        &[32, 96, 192]
    };
    assert_eq!(ds.raster_count(), values.len(), "{name}");
    let tolerance = if matches!(codec, "JPEG" | "WEBP") {
        4
    } else {
        0
    };
    for (index, &value) in values.iter().enumerate() {
        let band = ds.rasterband(index + 1).unwrap();
        let pixels = band
            .read_band_as::<u8>()
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(
            pixels.data().iter().all(|p| p.abs_diff(value) <= tolerance),
            "{name}: expected {value} ± {tolerance} in band {}",
            index + 1
        );
    }
}
