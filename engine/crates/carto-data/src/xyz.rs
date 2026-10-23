//! XYZ/TMS rasters through GDAL's WMS driver, using its HTTP and disk cache.
use crate::DataError;
use carto_core::RasterSource;
use sha1::{Digest, Sha1};
use std::path::{Path, PathBuf};

pub const WEB_MERCATOR_HALF_WORLD: f64 = 20_037_508.342_789_244;

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// A stable package-relative cache directory for a tile URL.
pub fn tile_cache_path(package_dir: &Path, url: &str) -> PathBuf {
    package_dir
        .join("cache")
        .join("tiles")
        .join(format!("{:x}", Sha1::digest(url.as_bytes())))
}

/// Where the managed rasters of this process are (#347): each one's
/// package-relative path to the installed file of its content, registered
/// by the session's asset store when it installs one, so an unsaved
/// document's composite renders from the store and a saved one from either.
/// Content-addressed (`assets/rasters/<sha256>.tif`), so two documents never
/// disagree about a path's bytes.
/// Several installed copies of one content may exist (two documents, or
/// two adds of the same composite whose private stores come and go): each
/// is kept, and a lookup takes the first that is still there.
static MANAGED_RASTERS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, Vec<PathBuf>>>,
> = std::sync::LazyLock::new(Default::default);

/// Record that `relative` (`assets/rasters/<sha256>.tif`) is installed at
/// `installed`.
pub fn register_managed_raster(relative: &str, installed: &Path) {
    if let Ok(mut map) = MANAGED_RASTERS.lock() {
        let paths = map.entry(relative.to_string()).or_default();
        paths.retain(|p| p.exists());
        if !paths.iter().any(|p| p == installed) {
            paths.push(installed.to_path_buf());
        }
    }
}

/// The file a managed raster reads: the installed copy registered for its
/// path while it exists (with the recorded size), else the file in
/// `package_dir`. A managed raster without either is an error naming it.
pub fn managed_raster_path(
    file: &carto_core::terrain::ManagedTerrainFile,
    package_dir: Option<&Path>,
) -> Result<PathBuf, DataError> {
    file.validate_package_file()
        .map_err(|e| DataError::Other(e.to_string()))?;
    let sized = |p: &Path| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() == file.bytes);
    let registered = MANAGED_RASTERS
        .lock()
        .ok()
        .and_then(|map| map.get(&file.path).cloned())
        .unwrap_or_default();
    if let Some(path) = registered.into_iter().find(|p| sized(p)) {
        return Ok(path);
    }
    if let Some(dir) = package_dir {
        let path = dir.join(&file.path);
        if sized(&path) {
            return Ok(path);
        }
    }
    Err(DataError::Other(format!(
        "the managed raster {} is not in the package; restore the package or add the layer \
         again",
        file.path
    )))
}

/// The local file a `File` raster source reads, for metadata (bounds):
/// its managed copy ([`managed_raster_path`]) or its path; `None` for a
/// tiled source or a managed file that is not available.
pub fn raster_file_path(source: &RasterSource, package_dir: Option<&Path>) -> Option<PathBuf> {
    match source {
        RasterSource::File {
            managed: Some(file),
            ..
        } => managed_raster_path(file, package_dir).ok(),
        RasterSource::File { path, .. } => Some(path.clone()),
        _ => None,
    }
}

/// The dataset name GDAL opens, also the key for a reader kept between
/// frames. WMS XML includes the cache location, so Save As changes the key.
pub fn raster_source_path(
    source: &RasterSource,
    package_dir: Option<&Path>,
) -> Result<PathBuf, DataError> {
    source.validate().map_err(DataError::Other)?;
    if let RasterSource::Pmtiles { path_or_url, .. } = source {
        return Ok(format!("PMTiles:{path_or_url}").into());
    }
    if let RasterSource::OgcService { ogc_service, .. } = source {
        return Ok(ogc_service_dataset(ogc_service, package_dir).into());
    }
    let RasterSource::Xyz {
        url,
        min_zoom,
        max_zoom,
        tile_size,
        subdomains,
        ..
    } = source
    else {
        let RasterSource::File { path, managed } = source else {
            unreachable!()
        };
        if let Some(file) = managed {
            return managed_raster_path(file, package_dir);
        }
        return Ok(path.clone());
    };
    let bottom = url.contains("{-y}");
    // A fixed subdomain is deliberate: all requests share one GDAL cache
    // and HTTP connection pool rather than multiplying server connections.
    let url = url
        .replace("{s}", subdomains.first().map(String::as_str).unwrap_or(""))
        .replace("{z}", "${z}")
        .replace("{x}", "${x}")
        .replace("{-y}", "{y}")
        .replace("{y}", "${y}");
    let cache = package_dir
        .map(|dir| {
            // Hash the unexpanded template, so the cache stays stable when
            // opening the same source from different views.
            let RasterSource::Xyz { url, .. } = source else {
                unreachable!()
            };
            format!(
                "<Cache><Path>{}</Path><Depth>2</Depth><Unique>false</Unique></Cache>",
                xml(&tile_cache_path(dir, url).to_string_lossy())
            )
        })
        .unwrap_or_default();
    let half = WEB_MERCATOR_HALF_WORLD;
    // Alpha, not a per-channel NoData=0, marks missing tiles. Treating zero
    // in an RGB channel as nodata would erase valid black/red/green pixels.
    Ok(format!("<GDAL_WMS><Service name=\"TMS\"><ServerUrl>{}</ServerUrl></Service><DataWindow><UpperLeftX>-{half}</UpperLeftX><UpperLeftY>{half}</UpperLeftY><LowerRightX>{half}</LowerRightX><LowerRightY>-{half}</LowerRightY><TileLevel>{max_zoom}</TileLevel><TileCountX>1</TileCountX><TileCountY>1</TileCountY><YOrigin>{}</YOrigin></DataWindow><Projection>EPSG:3857</Projection><BlockSizeX>{tile_size}</BlockSizeX><BlockSizeY>{tile_size}</BlockSizeY><OverviewCount>{}</OverviewCount><BandsCount>4</BandsCount><ZeroBlockHttpCodes>204,404,403</ZeroBlockHttpCodes><ZeroBlockOnServerException>true</ZeroBlockOnServerException><MaxConnections>8</MaxConnections><Timeout>30</Timeout><UserAgent>BetterCartography/{}</UserAgent>{cache}</GDAL_WMS>", xml(&url), if bottom {"bottom"} else {"top"}, max_zoom-min_zoom, env!("CARGO_PKG_VERSION")).into())
}

/// The package cache directory of a live WMS/WMTS link (#348):
/// `cache/ogc/<cache_key>`, so another layer, style, CRS, dimension,
/// version or account never shares its tiles.
pub fn ogc_cache_path(package_dir: &Path, cache_key: &str) -> PathBuf {
    package_dir.join("cache").join("ogc").join(cache_key)
}

/// The most a live link's disk cache holds (64 MiB).
const OGC_CACHE_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// The live WMS link's raster size on its long side: the finest the map
/// reads it at (GDAL makes the overviews).
const OGC_LIVE_LONG_SIDE: f64 = 16_384.0;

/// The GDAL dataset (`<GDAL_WMS>` or `<GDAL_WMTS>` XML) of a live link.
/// Rendering only: an acquisition job never opens GDAL's WMS/WMTS drivers.
///
/// - WMS: `<BBoxOrder>` is explicit. WMS 1.1.1 always sends x,y
///   (`xyXY`); WMS 1.3.0 sends the CRS's own axis order, `yxYX` for a
///   north-first CRS (EPSG:4326, EPSG:31467), `xyXY` otherwise (CRS:84,
///   EPSG:2056). `TIME` and `ELEVATION` ride on the server URL only when
///   set. The data window is the link's extent.
/// - WMTS: the capabilities URL, layer, style, tile matrix set, format and
///   dimension values; GDAL reads the matrices from the capabilities.
///
/// Both use the package cache `cache/ogc/<cache_key>` (at most 64 MiB) and
/// treat a 204 or 404 tile as empty.
fn ogc_service_dataset(link: &carto_core::OgcServiceLink, package_dir: Option<&Path>) -> String {
    let cache = package_dir
        .map(|dir| {
            format!(
                "<Cache><Path>{}</Path><MaxSize>{OGC_CACHE_MAX_BYTES}</MaxSize></Cache>",
                xml(&ogc_cache_path(dir, &link.cache_key).to_string_lossy())
            )
        })
        .unwrap_or_default();
    let agent = format!(
        "<UserAgent>BetterCartography/{}</UserAgent>",
        env!("CARGO_PKG_VERSION")
    );
    let common = format!(
        "<BandsCount>4</BandsCount><ZeroBlockHttpCodes>204,404</ZeroBlockHttpCodes>\
         <MaxConnections>4</MaxConnections><Timeout>30</Timeout>{agent}{cache}"
    );
    if link.kind == "wmts" {
        let capabilities = if link.url.to_ascii_lowercase().ends_with(".xml") {
            link.url.clone()
        } else {
            format!(
                "{}?SERVICE=WMTS&REQUEST=GetCapabilities&VERSION=1.0.0",
                link.url
            )
        };
        let mut dimensions = String::new();
        if let Some(time) = &link.time {
            dimensions.push_str(&format!(
                "<DimensionValue name=\"Time\">{}</DimensionValue>",
                xml(time)
            ));
        }
        if let Some(elevation) = &link.elevation {
            dimensions.push_str(&format!(
                "<DimensionValue name=\"Elevation\">{}</DimensionValue>",
                xml(elevation)
            ));
        }
        return format!(
            "<GDAL_WMTS><GetCapabilitiesUrl>{}</GetCapabilitiesUrl><Layer>{}</Layer>\
             <Style>{}</Style><TileMatrixSet>{}</TileMatrixSet>{dimensions}<Format>{}</Format>\
             {common}</GDAL_WMTS>",
            xml(&capabilities),
            xml(&link.layer),
            xml(&link.style),
            xml(link.tile_matrix_set.as_deref().unwrap_or_default()),
            xml(&link.format),
        );
    }
    let v130 = link.version == "1.3.0";
    // WMS 1.1.1: always x,y. WMS 1.3.0: the CRS's axis order.
    let order = if v130 && link.axis_order == "north_east" {
        "yxYX"
    } else {
        "xyXY"
    };
    // CRS84 is sent as the WMS code `CRS:84`.
    let crs = if link.crs == "OGC:CRS84" {
        "CRS:84"
    } else {
        link.crs.as_str()
    };
    let crs_tag = if v130 { "CRS" } else { "SRS" };
    let mut server = format!("{}?", link.url);
    let mut params = Vec::new();
    if let Some(time) = &link.time {
        params.push(format!("TIME={}", query(time)));
    }
    if let Some(elevation) = &link.elevation {
        params.push(format!("ELEVATION={}", query(elevation)));
    }
    server.push_str(&params.join("&"));
    let [x0, y0, x1, y1] = link.extent;
    let long = (x1 - x0).max(y1 - y0);
    let size_x = ((x1 - x0) / long * OGC_LIVE_LONG_SIDE).round().max(1.0) as u64;
    let size_y = ((y1 - y0) / long * OGC_LIVE_LONG_SIDE).round().max(1.0) as u64;
    format!(
        "<GDAL_WMS><Service name=\"WMS\"><Version>{}</Version><ServerUrl>{}</ServerUrl>\
         <{crs_tag}>{}</{crs_tag}><ImageFormat>{}</ImageFormat><Transparent>{}</Transparent>\
         <Layers>{}</Layers><Styles>{}</Styles><BBoxOrder>{order}</BBoxOrder></Service>\
         <DataWindow><UpperLeftX>{x0}</UpperLeftX><UpperLeftY>{y1}</UpperLeftY>\
         <LowerRightX>{x1}</LowerRightX><LowerRightY>{y0}</LowerRightY><SizeX>{size_x}</SizeX>\
         <SizeY>{size_y}</SizeY></DataWindow><Projection>{}</Projection><BlockSizeX>256</BlockSizeX>\
         <BlockSizeY>256</BlockSizeY>{common}</GDAL_WMS>",
        xml(&link.version),
        xml(&server),
        xml(crs),
        xml(&link.format),
        if link.transparent { "TRUE" } else { "FALSE" },
        xml(&link.layer),
        xml(&link.style),
        xml(&link.crs),
    )
}

/// `value` percent-encoded for a query.
fn query(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn link(kind: &str, version: &str, crs: &str, axis: &str) -> carto_core::OgcServiceLink {
        carto_core::OgcServiceLink {
            kind: kind.into(),
            url: "https://maps.example.org/service".into(),
            version: version.into(),
            layer: "fx:relief".into(),
            style: "grey".into(),
            crs: crs.into(),
            axis_order: axis.into(),
            format: "image/png".into(),
            transparent: true,
            time: Some("2026-01-01".into()),
            elevation: None,
            tile_matrix_set: (kind == "wmts").then(|| "lv95".to_string()),
            extent: [2_600_000.0, 1_200_000.0, 2_602_000.0, 1_201_000.0],
            cache_key: "ab".repeat(32),
        }
    }
    #[test]
    fn ogc_live_links_are_gdal_wms_and_wmts_xml() {
        let wms = |version: &str, crs: &str, axis: &str| {
            let source = RasterSource::OgcService {
                ogc_service: Box::new(link("wms", version, crs, axis)),
                attribution: None,
            };
            raster_source_path(&source, Some(Path::new("/tmp/map.bcarto")))
                .unwrap()
                .to_string_lossy()
                .into_owned()
        };
        let lv95 = wms("1.3.0", "EPSG:2056", "east_north");
        assert_eq!(
            lv95,
            format!(
                "<GDAL_WMS><Service name=\"WMS\"><Version>1.3.0</Version>\
                 <ServerUrl>https://maps.example.org/service?TIME=2026-01-01</ServerUrl>\
                 <CRS>EPSG:2056</CRS><ImageFormat>image/png</ImageFormat>\
                 <Transparent>TRUE</Transparent><Layers>fx:relief</Layers><Styles>grey</Styles>\
                 <BBoxOrder>xyXY</BBoxOrder></Service><DataWindow>\
                 <UpperLeftX>2600000</UpperLeftX><UpperLeftY>1201000</UpperLeftY>\
                 <LowerRightX>2602000</LowerRightX><LowerRightY>1200000</LowerRightY>\
                 <SizeX>16384</SizeX><SizeY>8192</SizeY></DataWindow>\
                 <Projection>EPSG:2056</Projection><BlockSizeX>256</BlockSizeX>\
                 <BlockSizeY>256</BlockSizeY><BandsCount>4</BandsCount>\
                 <ZeroBlockHttpCodes>204,404</ZeroBlockHttpCodes><MaxConnections>4</MaxConnections>\
                 <Timeout>30</Timeout><UserAgent>BetterCartography/{}</UserAgent><Cache>\
                 <Path>/tmp/map.bcarto/cache/ogc/{}</Path><MaxSize>67108864</MaxSize></Cache>\
                 </GDAL_WMS>",
                env!("CARGO_PKG_VERSION"),
                "ab".repeat(32)
            )
        );
        // 1.3.0 in a north-first CRS: y,x; CRS84 is sent as CRS:84, x,y.
        assert!(wms("1.3.0", "EPSG:4326", "north_east").contains("<BBoxOrder>yxYX</BBoxOrder>"));
        assert!(wms("1.3.0", "EPSG:31467", "north_east").contains("<BBoxOrder>yxYX</BBoxOrder>"));
        let crs84 = wms("1.3.0", "OGC:CRS84", "east_north");
        assert!(
            crs84.contains("<CRS>CRS:84</CRS>") && crs84.contains("<BBoxOrder>xyXY</BBoxOrder>")
        );
        // 1.1.1: SRS, and always x,y, even in EPSG:4326.
        let old = wms("1.1.1", "EPSG:4326", "north_east");
        assert!(
            old.contains("<SRS>EPSG:4326</SRS>") && old.contains("<BBoxOrder>xyXY</BBoxOrder>")
        );
        // No package: no disk cache.
        let source = RasterSource::OgcService {
            ogc_service: Box::new(link("wms", "1.3.0", "EPSG:2056", "east_north")),
            attribution: None,
        };
        assert!(
            !raster_source_path(&source, None)
                .unwrap()
                .to_string_lossy()
                .contains("<Cache>")
        );
        let wmts = RasterSource::OgcService {
            ogc_service: Box::new(link("wmts", "1.0.0", "EPSG:2056", "east_north")),
            attribution: None,
        };
        assert_eq!(
            raster_source_path(&wmts, Some(Path::new("/p")))
                .unwrap()
                .to_string_lossy(),
            format!(
                "<GDAL_WMTS><GetCapabilitiesUrl>https://maps.example.org/service?SERVICE=WMTS&amp;\
                 REQUEST=GetCapabilities&amp;VERSION=1.0.0</GetCapabilitiesUrl>\
                 <Layer>fx:relief</Layer><Style>grey</Style><TileMatrixSet>lv95</TileMatrixSet>\
                 <DimensionValue name=\"Time\">2026-01-01</DimensionValue><Format>image/png</Format>\
                 <BandsCount>4</BandsCount><ZeroBlockHttpCodes>204,404</ZeroBlockHttpCodes>\
                 <MaxConnections>4</MaxConnections><Timeout>30</Timeout>\
                 <UserAgent>BetterCartography/{}</UserAgent><Cache><Path>/p/cache/ogc/{}</Path>\
                 <MaxSize>67108864</MaxSize></Cache></GDAL_WMTS>",
                env!("CARGO_PKG_VERSION"),
                "ab".repeat(32)
            )
        );
        assert_eq!(
            ogc_cache_path(Path::new("p"), "k"),
            Path::new("p/cache/ogc/k")
        );
    }
    fn source(url: &str) -> RasterSource {
        RasterSource::Xyz {
            url: url.into(),
            min_zoom: 0,
            max_zoom: 4,
            tile_size: 256,
            subdomains: vec!["a".into(), "b".into()],
            attribution: None,
        }
    }
    #[test]
    fn templates_are_escaped_and_tms_and_cache_are_explicit() {
        let xyz = source("https://{s}.example/{z}/{x}/{y}.png?key=a&theme=b");
        let name = raster_source_path(&xyz, None)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(name.contains("https://a.example/${z}/${x}/${y}.png?key=a&amp;theme=b"));
        assert!(name.contains("<YOrigin>top</YOrigin>"));
        assert!(!name.contains("<Cache>"));
        let tms = source("https://example/{z}/{x}/{-y}.png");
        let name = raster_source_path(&tms, Some(Path::new("/tmp/a&b.bcarto")))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert!(name.contains("<YOrigin>bottom</YOrigin>"));
        assert!(name.contains("/${z}/${x}/${y}.png"));
        assert!(!name.contains("$${y}"));
        assert!(name.contains("/tmp/a&amp;b.bcarto/cache/tiles/"));
        assert_eq!(
            tile_cache_path(Path::new("p"), "abc"),
            Path::new("p/cache/tiles/a9993e364706816aba3e25717850c26c9cd0d89d")
        );
    }
    fn tile_server() -> carto_testkit::tiles::TileServer {
        carto_testkit::tiles::TileServer::start(|path| {
            let (z, x, y) = carto_testkit::tiles::coordinates(path)?;
            (z <= 4 && x < (1 << z) && y < (1 << z))
                .then(|| ("image/png", carto_testkit::tiles::png(z, x, y, 256)))
        })
    }
    #[test]
    fn xyz_windows_choose_zoom_cache_on_disk_and_keep_black_opaque() {
        use crate::RasterReader;
        use carto_core::{Bbox, Resampling};
        let server = tile_server();
        let src = source(&server.url("/{z}/{x}/{y}.png"));
        let dir = tempfile::tempdir().unwrap();
        let half = WEB_MERCATOR_HALF_WORLD;
        let world = Bbox::new(-half, -half, half, half);
        {
            let reader = RasterReader::open_source(&src, Some(dir.path())).unwrap();
            assert_eq!(reader.info().bands, 4);
            assert_eq!(reader.info().alpha_band, Some(4));
            assert!(reader.is_current());
            let window = reader
                .read_window(
                    "EPSG:3857",
                    world,
                    256,
                    256,
                    &[1, 2, 3, 4],
                    Resampling::Nearest,
                    true,
                )
                .unwrap();
            assert_eq!(window.bands[0][0], 0.0);
            assert_eq!(window.bands[3][0], 255.0);
            assert!(
                server
                    .requests()
                    .iter()
                    .all(|path| carto_testkit::tiles::coordinates(path).unwrap().0 <= 1)
            );
        }
        let requests = server.requests().len();
        assert!(requests > 0);
        let reader = RasterReader::open_source(&src, Some(dir.path())).unwrap();
        reader
            .read_window(
                "EPSG:3857",
                world,
                256,
                256,
                &[1, 2, 3, 4],
                Resampling::Nearest,
                true,
            )
            .unwrap();
        assert_eq!(
            server.requests().len(),
            requests,
            "a fresh dataset uses the package disk cache"
        );
        let RasterSource::Xyz { url, .. } = &src else {
            unreachable!()
        };
        assert!(tile_cache_path(dir.path(), url).exists());
        let span = 2.0 * half / 16.0;
        let city = Bbox::new(
            -half + 9.01 * span,
            half - 6.99 * span,
            -half + 9.99 * span,
            half - 6.01 * span,
        );
        reader
            .read_window(
                "EPSG:3857",
                city,
                256,
                256,
                &[1, 2, 3, 4],
                Resampling::Nearest,
                true,
            )
            .unwrap();
        let added = &server.requests()[requests..];
        assert!(!added.is_empty());
        assert!(
            added
                .iter()
                .all(|p| carto_testkit::tiles::coordinates(p) == Some((4, 9, 6))),
            "{added:?}"
        );
    }
    #[test]
    fn missing_tiles_are_transparent_and_minimum_zoom_is_respected() {
        use crate::RasterReader;
        use carto_core::{Bbox, Resampling};
        let half = WEB_MERCATOR_HALF_WORLD;
        let world = Bbox::new(-half, -half, half, half);
        let missing = carto_testkit::tiles::TileServer::start(|_| None);
        let reader =
            RasterReader::open_source(&source(&missing.url("/{z}/{x}/{y}.png")), None).unwrap();
        let window = reader
            .read_window(
                "EPSG:3857",
                world,
                64,
                64,
                &[1, 2, 3, 4],
                Resampling::Nearest,
                true,
            )
            .unwrap();
        assert!(window.bands[3].iter().all(|a| *a == 0.0));
        let server = tile_server();
        let mut src = source(&server.url("/{z}/{x}/{y}.png"));
        if let RasterSource::Xyz { min_zoom, .. } = &mut src {
            *min_zoom = 2;
        }
        let reader = RasterReader::open_source(&src, None).unwrap();
        reader
            .read_window(
                "EPSG:3857",
                world,
                64,
                64,
                &[1, 2, 3, 4],
                Resampling::Nearest,
                true,
            )
            .unwrap();
        assert!(!server.requests().is_empty());
        assert!(
            server
                .requests()
                .iter()
                .all(|p| carto_testkit::tiles::coordinates(p).unwrap().0 == 2)
        );
    }
}
