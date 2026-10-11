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

/// The dataset name GDAL opens, also the key for a reader kept between
/// frames. WMS XML includes the cache location, so Save As changes the key.
pub fn raster_source_path(
    source: &RasterSource,
    package_dir: Option<&Path>,
) -> Result<PathBuf, DataError> {
    source.validate().map_err(DataError::Other)?;
    let RasterSource::Xyz {
        url,
        min_zoom,
        max_zoom,
        tile_size,
        subdomains,
        ..
    } = source
    else {
        let RasterSource::File { path } = source else {
            unreachable!()
        };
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

#[cfg(test)]
mod tests {
    use super::*;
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
}
