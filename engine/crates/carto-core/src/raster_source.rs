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
            _ => None,
        }
    }
    /// Check a template without contacting its server.
    pub fn validate(&self) -> Result<(), String> {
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
