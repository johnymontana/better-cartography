//! Sources of on-demand raster pixels. File JSON stays compatible with v1.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum RasterSource {
    File {
        /// Absolute, a URL, or (a managed file) relative to the package.
        path: PathBuf,
        /// The package file this layer owns (#347: a catalog imagery
        /// composite, `assets/rasters/<sha256>.tif`); `path` is then that
        /// relative path.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        managed: Option<crate::terrain::ManagedTerrainFile>,
    },
    Pmtiles {
        path_or_url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attribution: Option<String>,
    },
    Xyz {
        url: String,
        #[serde(default)]
        min_zoom: u8,
        #[serde(default = "default_max_zoom")]
        max_zoom: u8,
        #[serde(default = "default_tile_size")]
        tile_size: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        subdomains: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attribution: Option<String>,
    },
    /// A live WMS or WMTS link (#348): the map reads the service as it is
    /// viewed, through GDAL's WMS/WMTS drivers with a package disk cache.
    /// After `Xyz` and keyed by `ogc_service`, which no other variant has,
    /// so untagged decoding never confuses them.
    OgcService {
        ogc_service: Box<OgcServiceLink>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attribution: Option<String>,
    },
}

/// What a live WMS/WMTS link requests (#348). No secret, no query: the
/// renderer builds each request from these fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OgcServiceLink {
    /// `wms` or `wmts`.
    pub kind: String,
    /// The canonical service URL: https, no query.
    pub url: String,
    pub version: String,
    pub layer: String,
    /// `""` for the service's default style.
    pub style: String,
    /// `EPSG:2056`, `OGC:CRS84`, …
    pub crs: String,
    /// `east_north` or `north_east`: the CRS's axis order, which a WMS
    /// 1.3.0 BBOX follows.
    pub axis_order: String,
    pub format: String,
    pub transparent: bool,
    #[serde(default)]
    pub time: Option<String>,
    #[serde(default)]
    pub elevation: Option<String>,
    /// The WMTS TileMatrixSet; `None` for WMS.
    #[serde(default)]
    pub tile_matrix_set: Option<String>,
    /// The area's extent in `crs`, x/y: what the link's data window covers.
    pub extent: [f64; 4],
    /// Stable identity of the rendered selection. Does not grant disk caching.
    pub cache_key: String,
}

/// Whether `url` is plain `http` to this Mac: the authority is exactly
/// `127.0.0.1`, `localhost` or `[::1]`, optionally with a numeric port, and
/// carries no user info. A prefix match would let `http://localhost.example.org`
/// or `http://localhost:80@example.org` through.
fn is_loopback_http(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or_default();
    let (host, port) = match authority.strip_prefix("[::1]") {
        Some(tail) => ("[::1]", tail),
        None => match authority.find(':') {
            Some(i) => authority.split_at(i),
            None => (authority, ""),
        },
    };
    let port_ok = port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
    port_ok
        && matches!(
            host.to_ascii_lowercase().as_str(),
            "127.0.0.1" | "localhost" | "[::1]"
        )
}

impl OgcServiceLink {
    /// Check the link without contacting its server.
    pub fn validate(&self) -> Result<(), String> {
        if !matches!(self.kind.as_str(), "wms" | "wmts") {
            return Err("an OGC service link is wms or wmts".into());
        }
        if !self.url.starts_with("https://") && !is_loopback_http(&self.url) {
            return Err("an OGC service link must be https".into());
        }
        if self.url.contains(['?', '#'])
            || self
                .url
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
        {
            return Err("an OGC service link's URL has no query, fragment or whitespace".into());
        }
        if self.layer.trim().is_empty() || self.layer.chars().any(char::is_control) {
            return Err("an OGC service link needs a layer".into());
        }
        if !matches!(self.axis_order.as_str(), "east_north" | "north_east") {
            return Err("an OGC service link's axis order is east_north or north_east".into());
        }
        let [x0, y0, x1, y1] = self.extent;
        if !(self.extent.iter().all(|v| v.is_finite()) && x0 < x1 && y0 < y1) {
            return Err("an OGC service link needs a finite extent".into());
        }
        if self.kind == "wmts" && self.tile_matrix_set.as_deref().is_none_or(str::is_empty) {
            return Err("a WMTS link names its tile matrix set".into());
        }
        if self.cache_key.len() != 64 || !self.cache_key.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("an OGC service link's cache key is a SHA-256".into());
        }
        Ok(())
    }
}
const fn default_max_zoom() -> u8 {
    19
}
const fn default_tile_size() -> u32 {
    256
}

impl RasterSource {
    pub fn file_path(&self) -> Option<&Path> {
        match self {
            Self::File { path, .. } => Some(path),
            Self::Xyz { .. } | Self::Pmtiles { .. } => None,
            Self::OgcService { .. } => None,
        }
    }
    /// The package file a managed raster owns.
    pub fn managed_file(&self) -> Option<&crate::terrain::ManagedTerrainFile> {
        match self {
            Self::File { managed, .. } => managed.as_ref(),
            _ => None,
        }
    }
    pub fn attribution(&self) -> Option<&str> {
        match self {
            Self::Xyz { attribution, .. } | Self::Pmtiles { attribution, .. } => {
                attribution.as_deref()
            }
            Self::OgcService { attribution, .. } => attribution.as_deref(),
            _ => None,
        }
    }
    /// Check a template without contacting its server.
    pub fn validate(&self) -> Result<(), String> {
        if let Self::OgcService { ogc_service, .. } = self {
            return ogc_service.validate();
        }
        if let Self::Pmtiles { path_or_url, .. } = self {
            if path_or_url.trim().is_empty() || path_or_url.chars().any(char::is_control) {
                return Err("a PMTiles source needs a file path or HTTP URL".into());
            }
            return Ok(());
        }
        let Self::Xyz {
            url,
            min_zoom,
            max_zoom,
            tile_size,
            subdomains,
            ..
        } = self
        else {
            return Ok(());
        };
        let rest = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"))
            .ok_or("tile URL must start with http:// or https://")?;
        if rest.split('/').next().is_none_or(str::is_empty)
            || url.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err("tile URL must have a host and contain no whitespace".into());
        }
        if !url.contains("{z}")
            || !url.contains("{x}")
            || !(url.contains("{y}") ^ url.contains("{-y}"))
        {
            return Err("tile URL needs {z}, {x}, and either {y} or {-y}".into());
        }
        let expanded = url
            .replace("{z}", "0")
            .replace("{x}", "0")
            .replace("{y}", "0")
            .replace("{-y}", "0")
            .replace("{s}", "a");
        if expanded.contains(['{', '}']) || url.contains("${") {
            return Err("tile URL contains an unsupported placeholder".into());
        }
        if min_zoom > max_zoom || *max_zoom > 22 {
            return Err("tile zooms must satisfy 0 ≤ minimum ≤ maximum ≤ 22".into());
        }
        if !tile_size.is_power_of_two() || *tile_size > 4096 {
            return Err("tile size must be a power of two between 1 and 4096".into());
        }
        if u64::from(*tile_size) * (1u64 << max_zoom) > i32::MAX as u64 {
            return Err("tile size and maximum zoom exceed GDAL’s raster size limit; lower the maximum zoom".into());
        }
        if url.contains("{s}") && subdomains.is_empty() {
            return Err("a tile URL containing {s} needs at least one subdomain".into());
        }
        if subdomains
            .iter()
            .any(|s| s.is_empty() || !s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        {
            return Err("tile subdomains must contain only letters, digits and hyphens".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_files_and_defaulted_tiles_round_trip() {
        let old: RasterSource = serde_json::from_str(r#"{"path":"dem.tif"}"#).unwrap();
        assert_eq!(old.file_path(), Some(Path::new("dem.tif")));
        assert_eq!(
            serde_json::to_string(&old).unwrap(),
            r#"{"path":"dem.tif"}"#
        );
        let tiles: RasterSource =
            serde_json::from_str(r#"{"url":"https://tiles.example/{z}/{x}/{y}.png"}"#).unwrap();
        assert!(matches!(
            &tiles,
            RasterSource::Xyz {
                min_zoom: 0,
                max_zoom: 19,
                tile_size: 256,
                ..
            }
        ));
        tiles.validate().unwrap();
        assert_eq!(
            serde_json::from_str::<RasterSource>(&serde_json::to_string(&tiles).unwrap()).unwrap(),
            tiles
        );
    }
    #[test]
    fn tile_validation_refuses_invalid_templates_and_dimensions() {
        for url in [
            "file:///tmp/{z}/{x}/{y}.png",
            "https:///{z}/{x}/{y}",
            "https://a/{x}/{y}",
            "https://a/{z}/{x}/{y}/{-y}",
            "https://a/{z}/{x}/{y}/{bad}",
            "https://a/{z}/{x}/{y} with space",
            "https://{s}.a/{z}/{x}/{y}",
        ] {
            let source: RasterSource =
                serde_json::from_value(serde_json::json!({"url":url})).unwrap();
            assert!(source.validate().is_err(), "{url}");
        }
        for values in [(5, 4, 256), (0, 23, 256), (0, 19, 0), (0, 22, 512)] {
            let source: RasterSource = serde_json::from_value(serde_json::json!({"url":"https://a/{z}/{x}/{y}","min_zoom":values.0,"max_zoom":values.1,"tile_size":values.2})).unwrap();
            assert!(source.validate().is_err());
        }
    }

    fn link() -> OgcServiceLink {
        OgcServiceLink {
            kind: "wms".into(),
            url: "https://wms.example.org/service".into(),
            version: "1.3.0".into(),
            layer: "relief".into(),
            style: String::new(),
            crs: "EPSG:2056".into(),
            axis_order: "east_north".into(),
            format: "image/png".into(),
            transparent: true,
            time: None,
            elevation: None,
            tile_matrix_set: None,
            extent: [2_600_000.0, 1_200_000.0, 2_601_000.0, 1_201_000.0],
            cache_key: "0".repeat(64),
        }
    }

    #[test]
    fn ogc_service_links_round_trip_untagged_and_validate() {
        let source = RasterSource::OgcService {
            ogc_service: Box::new(link()),
            attribution: Some("© Example".into()),
        };
        source.validate().unwrap();
        let json = serde_json::to_string(&source).unwrap();
        assert!(json.starts_with(r#"{"ogc_service":"#), "{json}");
        assert_eq!(serde_json::from_str::<RasterSource>(&json).unwrap(), source);
        assert_eq!(source.attribution(), Some("© Example"));
        assert_eq!(source.file_path(), None);
        // Older variants still decode as themselves.
        let xyz: RasterSource =
            serde_json::from_str(r#"{"url":"https://t.example/{z}/{x}/{y}.png"}"#).unwrap();
        assert!(matches!(xyz, RasterSource::Xyz { .. }));
        for broken in [
            OgcServiceLink {
                url: "http://wms.example.org/s".into(),
                ..link()
            },
            OgcServiceLink {
                url: "http://localhost.example.org/s".into(),
                ..link()
            },
            OgcServiceLink {
                url: "http://127.0.0.1.nip.io/s".into(),
                ..link()
            },
            OgcServiceLink {
                url: "http://localhost:80@example.org/s".into(),
                ..link()
            },
            OgcServiceLink {
                url: "http://[::1].example.org/s".into(),
                ..link()
            },
            OgcServiceLink {
                url: "http://localhost:x/s".into(),
                ..link()
            },
            OgcServiceLink {
                url: "https://wms.example.org/s?key=1".into(),
                ..link()
            },
            OgcServiceLink {
                layer: " ".into(),
                ..link()
            },
            OgcServiceLink {
                extent: [1.0, 0.0, 0.0, 1.0],
                ..link()
            },
            OgcServiceLink {
                extent: [0.0, 0.0, f64::INFINITY, 1.0],
                ..link()
            },
            OgcServiceLink {
                kind: "wmts".into(),
                ..link()
            },
            OgcServiceLink {
                kind: "wcs".into(),
                ..link()
            },
            OgcServiceLink {
                cache_key: "x".into(),
                ..link()
            },
        ] {
            assert!(broken.validate().is_err(), "{broken:?}");
        }
        for loopback in [
            "http://127.0.0.1/s",
            "http://127.0.0.1:8080/s",
            "http://localhost/s",
            "http://localhost:9",
            "http://[::1]:8080/s",
            "http://[::1]",
        ] {
            let link = OgcServiceLink {
                url: loopback.into(),
                ..link()
            };
            link.validate()
                .unwrap_or_else(|e| panic!("{loopback}: {e}"));
        }
    }

    #[test]
    fn pmtiles_file_and_url_sources_round_trip_with_attribution() {
        for path in [
            "/tmp/My imagery.pmtiles",
            "https://example.test/map.pmtiles?token=abc",
        ] {
            let source = RasterSource::Pmtiles {
                path_or_url: path.into(),
                attribution: Some("Contributors".into()),
            };
            source.validate().unwrap();
            let json = serde_json::to_string(&source).unwrap();
            assert_eq!(serde_json::from_str::<RasterSource>(&json).unwrap(), source);
            assert_eq!(source.attribution(), Some("Contributors"));
        }
        assert!(
            RasterSource::Pmtiles {
                path_or_url: " ".into(),
                attribution: None
            }
            .validate()
            .is_err()
        );
    }
}
