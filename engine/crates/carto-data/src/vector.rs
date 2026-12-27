use std::ffi::{CStr, CString};
use std::path::Path;

use carto_core::Crs;
use gdal::Dataset;
use gdal::cpl::CslStringList;
use gdal::spatial_ref::SpatialRef;
use gdal::vector::LayerAccess;

use crate::DataError;

/// Check that `definition` is a geographic or projected CRS that GDAL's PROJ
/// understands: an authority code (`EPSG:8857`, `ESRI:54030`), a PROJ string,
/// WKT or PROJJSON. DuckDB has its own PROJ and accepts fewer spellings, so
/// follow this with [`Database::check_crs`](crate::Database::check_crs)
/// before a CRS reaches the project; otherwise `ST_Transform` fails at render
/// time, with an opaque error.
///
/// The agent must not be able to make the engine read files or fetch URLs
/// through a CRS definition. GDAL parses it with `ALLOW_FILE_ACCESS=NO` and
/// `ALLOW_NETWORK_ACCESS=NO` (its `SET_FROM_USER_INPUT_LIMITATIONS`), which
/// stop the fallbacks that open the definition as a path (`/etc/hosts`,
/// `crs.prj`, `/vsicurl/…`) or fetch it as a URL, with or without a leading
/// `ESRI::`. Those options do not cover two syntaxes that still read files, so
/// they are refused before GDAL sees them: `DICT:file,code`, and PROJ `init=`
/// files (`+init=/path:key`, also inside a WKT `EXTENSION["PROJ4", …]`).
pub fn validate_crs(definition: &str) -> Result<(), DataError> {
    let d = definition.trim();
    let invalid = |reason: &str| DataError::invalid_crs(d, reason);
    if d.is_empty() {
        return Err(invalid("it is empty"));
    }
    let lower = d.to_ascii_lowercase();
    // GDAL drops one leading `ESRI::` before it looks at the syntax.
    let body = lower.strip_prefix("esri::").unwrap_or(&lower);
    if body.starts_with("dict:") || lower.contains("init=") {
        return Err(invalid("it refers to a file, and CRS files are not read"));
    }
    // GDAL forwards PROJ's diagnostic through its thread-local CPL error.
    // Reset it first: a parser refusal can leave no diagnostic of its own.
    unsafe { gdal_sys::CPLErrorReset() };
    let Some(srs) = spatial_ref_without_io(d) else {
        let looks_like_location = body.starts_with(['/', '~', '.']) || body.contains("://");
        if looks_like_location {
            return Err(invalid("file paths and URLs are not accepted"));
        }
        // SAFETY: CPL owns a NUL-terminated, thread-local error string. Copy
        // it before another GDAL call can replace it.
        let message = unsafe {
            let p = gdal_sys::CPLGetLastErrorMsg();
            if p.is_null() {
                String::new()
            } else {
                CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        };
        return Err(invalid(if message.is_empty() {
            "PROJ cannot parse the definition"
        } else {
            &message
        }));
    };
    if !(srs.is_geographic() || srs.is_projected()) {
        return Err(invalid("it is not a geographic or projected CRS"));
    }
    Ok(())
}

/// `OSRSetFromUserInputEx` with no file or network access. The `gdal` crate
/// only wraps `OSRSetFromUserInput`, which allows both.
pub(crate) fn spatial_ref_without_io(definition: &str) -> Option<SpatialRef> {
    let definition = CString::new(definition).ok()?;
    let options = CslStringList::from_iter(["ALLOW_NETWORK_ACCESS=NO", "ALLOW_FILE_ACCESS=NO"]);
    let srs = SpatialRef::new().ok()?;
    // SAFETY: `srs` owns a valid handle, and `definition` and `options` are
    // NUL-terminated and outlive the call, which copies what it keeps.
    let rv = unsafe {
        gdal_sys::OSRSetFromUserInputEx(srs.to_c_hsrs(), definition.as_ptr(), options.as_ptr())
    };
    (rv == gdal_sys::OGRErr::OGRERR_NONE).then_some(srs)
}

/// [`spatial_ref_without_io`] with GDAL's error handler silenced for the
/// call: for callers to whom a definition GDAL cannot parse is an answer,
/// not a message to print.
pub(crate) fn quiet_spatial_ref(definition: &str) -> Option<SpatialRef> {
    // SAFETY: CPLQuietErrorHandler is a valid handler, and the push is
    // popped on this thread right after the call (handlers are per thread).
    unsafe { gdal_sys::CPLPushErrorHandler(Some(gdal_sys::CPLQuietErrorHandler)) };
    let srs = spatial_ref_without_io(definition);
    unsafe { gdal_sys::CPLPopErrorHandler() };
    srs
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct VectorLayerInfo {
    pub name: String,
    pub feature_count: u64,
    /// Serialized as its authority string (`EPSG:4326`), or `null`.
    #[serde(serialize_with = "auth_string")]
    pub crs: Option<Crs>,
}

fn auth_string<S: serde::Serializer>(crs: &Option<Crs>, s: S) -> Result<S::Ok, S::Error> {
    match crs {
        Some(crs) => s.serialize_str(&crs.to_auth_string()),
        None => s.serialize_none(),
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct VectorInfo {
    pub driver: String,
    pub layers: Vec<VectorLayerInfo>,
}

thread_local! {
    static VECTOR_INFO_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many times [`vector_info`] has run on this thread: lets a test check
/// that a path (such as routing an import) never counts features.
#[doc(hidden)]
pub fn vector_info_calls() -> usize {
    VECTOR_INFO_CALLS.with(|c| c.get())
}

/// KML is parsed by the offline intake adapter only. Generic drivers must
/// never be allowed to resolve a link or read an unreviewed scene.
pub(crate) fn guard_kml(path: &Path) -> Result<(), DataError> {
    if path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("kml") || ext.eq_ignore_ascii_case("kmz"))
    {
        return Err(DataError::Other("Use Inspect and Import Local Data for KML or KMZ (data.local.describe followed by data.local.import)".into()));
    }
    Ok(())
}

/// The layers in the file at `path` and their feature counts. Counting
/// features reads the whole file for formats without an index (GeoJSON,
/// KML), so use [`vector_layer_count`] to only tell whether it has layers.
pub fn vector_info(path: &Path) -> Result<VectorInfo, DataError> {
    guard_kml(path)?;
    VECTOR_INFO_CALLS.with(|c| c.set(c.get() + 1));
    let ds = Dataset::open(path)?;
    let mut layers = Vec::new();
    for layer in ds.layers() {
        let crs = layer.spatial_ref().and_then(|srs| crs_from_srs(&srs));
        layers.push(VectorLayerInfo {
            name: layer.name(),
            feature_count: layer.feature_count(),
            crs,
        });
    }
    Ok(VectorInfo {
        driver: ds.driver().short_name(),
        layers,
    })
}

/// How many vector layers GDAL finds in the file at `path`, without reading
/// any features: the cheap check for routing a file to an importer.
pub fn vector_layer_count(path: &Path) -> Result<usize, DataError> {
    guard_kml(path)?;
    Ok(Dataset::open(path)?.layer_count())
}

/// CRS of the first layer, if GDAL can identify it. An import reads the CRS
/// from the geometry column's type ([`ImportSummary::crs`]) and asks this
/// only when the type has none (a source without a CRS DuckDB recognises).
///
/// [`ImportSummary::crs`]: crate::ImportSummary::crs
pub fn vector_crs(path: &Path) -> Option<Crs> {
    vector_info(path).ok()?.layers.into_iter().next()?.crs
}

pub(crate) fn crs_from_srs(srs: &gdal::spatial_ref::SpatialRef) -> Option<Crs> {
    match (srs.auth_name(), srs.auth_code().ok()) {
        (Some(name), Some(code)) if name.eq_ignore_ascii_case("EPSG") && code > 0 => {
            Some(Crs::Epsg { code: code as u32 })
        }
        _ => srs
            .to_wkt()
            .ok()
            .filter(|w| !w.is_empty())
            .map(|definition| Crs::Proj { definition }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_map_projections() {
        let wkt = SpatialRef::from_epsg(3857).unwrap().to_wkt().unwrap();
        let projjson = SpatialRef::from_epsg(8857).unwrap().to_projjson().unwrap();
        for ok in [
            "EPSG:3857",
            "EPSG:8857",
            "EPSG:4326",
            "ESRI:54030",
            "+proj=robin +datum=WGS84",
            "+proj=merc +a=6378137 +b=6378137 +nadgrids=@null +units=m +no_defs",
            " EPSG:2056 ",
            "urn:ogc:def:crs:EPSG::3857",
            wkt.as_str(),
            projjson.as_str(),
        ] {
            validate_crs(ok).unwrap_or_else(|e| panic!("{ok}: {e}"));
        }
    }

    fn assert_rejected(bad: &str, reason: &str) {
        match validate_crs(bad) {
            Err(DataError::InvalidCrs { reason: r, .. }) => {
                assert!(r.contains(reason), "{bad}: {r}")
            }
            other => panic!("{bad}: expected InvalidCrs, got {other:?}"),
        }
    }

    #[test]
    fn rejects_unusable_definitions() {
        for (bad, reason) in [
            ("", "empty"),
            ("EPSG:999999", "crs not found"),
            ("not a projection", "cannot parse"),
            ("EPSG:5703", "geographic or projected"), // vertical (NAVD88 height)
            ("EPSG:4978", "geographic or projected"), // geocentric
            ("/etc/hosts", "file paths"),
            ("./crs.prj", "file paths"),
            ("https://example.com/crs.prj", "URLs"),
            ("ESRI::/etc/hosts", "file paths"),
            ("ESRI::https://example.com/x", "URLs"),
            ("ESRI::/vsicurl/https://example.com/x.prj", "file paths"),
            ("etc/hosts", "cannot parse"),
            ("crs.prj", "cannot parse"),
            ("DICT:epsg,4326", "file"),
            ("ESRI::dict:epsg,4326", "file"),
            ("+init=epsg:3857", "file"),
            ("+proj=longlat init=/etc/hosts:x", "file"),
        ] {
            assert_rejected(bad, reason);
        }
        let long = format!("+proj=nonsense {}", "x".repeat(200));
        let err = validate_crs(&long).unwrap_err();
        let DataError::InvalidCrs { definition, reason } = err else {
            panic!("{err}");
        };
        assert_eq!(definition.chars().count(), 60);
        assert!(reason.contains("Unknown projection"), "{reason}");
    }

    #[test]
    fn reports_invalid_projection_parameters_and_clears_stale_errors() {
        let degenerate =
            "+proj=aea +lat_1=-60 +lat_2=60 +lat_0=0 +lon_0=0 +datum=WGS84 +units=m +no_defs";
        let err = validate_crs(degenerate).unwrap_err().to_string();
        assert!(err.contains("Invalid value for lat_1 and lat_2"), "{err}");
        assert!(err.contains("|lat_1 + lat_2| should be > 0"), "{err}");
        assert!(!err.contains("does not recognise"), "{err}");
        // This parser refusal produces no CPL error, and must not reuse
        // the degenerate conic's diagnostic from the preceding call.
        assert_rejected("not a projection", "cannot parse the definition");
    }

    /// GDAL's plain `SetFromUserInput` opens any definition it does not
    /// recognise as a file, also after an `ESRI::` prefix and also relative
    /// to the working directory (`/` for an app launched from Finder). A real
    /// `.prj` that it would read and accept shows that `validate_crs` does not.
    #[test]
    fn never_reads_a_crs_from_a_file() {
        let tmp = tempfile::tempdir().unwrap();
        let prj = tmp.path().join("crs.prj");
        let wkt = SpatialRef::from_epsg(4326).unwrap().to_wkt().unwrap();
        std::fs::write(&prj, wkt).unwrap();
        let absolute = prj.to_str().unwrap().to_string();
        let cwd = std::env::current_dir().unwrap();
        let relative = format!(
            "{}{}",
            "../".repeat(cwd.components().count() - 1),
            absolute.trim_start_matches('/')
        );
        for path in [
            absolute.clone(),
            format!("ESRI::{absolute}"),
            relative.clone(),
            format!("ESRI::{relative}"),
        ] {
            assert!(
                SpatialRef::from_definition(&path).is_ok(),
                "GDAL without limits reads {path}"
            );
            assert!(
                matches!(validate_crs(&path), Err(DataError::InvalidCrs { .. })),
                "{path}"
            );
        }
    }
}
