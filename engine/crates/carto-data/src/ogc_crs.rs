//! The CRS identifiers OGC map services advertise (#348): WMS 1.1.1 `SRS`,
//! WMS 1.3.0 `CRS`, WMTS `SupportedCRS`, read into an EPSG or OGC code with
//! its axis order and unit.
//!
//! The axis order comes from PROJ's definition of the CRS as its authority
//! gives it (GDAL's `OSRGetAxis` on a `SpatialRef` parsed without file or
//! network access, before any axis-mapping strategy is applied): EPSG:4326
//! is north (latitude) first, EPSG:2056 east first, EPSG:31467 north
//! first. `CRS:84` and OGC's CRS84 URNs are longitude first by definition.
//! A WMS 1.3.0 `BBOX` and a WMTS `TopLeftCorner` are written in this order;
//! WMS 1.1.1 is always x,y (see `carto-session`'s imagery runner).
//!
//! Only these spellings are read: `EPSG:n`, `urn:ogc:def:crs:EPSG::n` (and
//! with a version, `urn:ogc:def:crs:EPSG:9.6:n`),
//! `http(s)://www.opengis.net/def/crs/EPSG/0/n`, `CRS:84`,
//! `urn:ogc:def:crs:OGC:1.3:CRS84` and
//! `http(s)://www.opengis.net/def/crs/OGC/1.3/CRS84`. `AUTO:` and
//! `AUTO2:` CRSs, compound and vertical CRSs and codes PROJ does not know
//! are refused explicitly.

use crate::DataError;

/// Metres per degree on the WMTS 1.0.0 sphere (6378137 · 2π / 360), the
/// value the standard's scale-denominator formula uses for a CRS in degrees.
pub const METRES_PER_DEGREE: f64 = 6_378_137.0 * 2.0 * std::f64::consts::PI / 360.0;

/// Which axis comes first in a CRS's authority-defined coordinate order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OgcAxisOrder {
    /// x (easting or longitude) first.
    EastNorth,
    /// y (northing or latitude) first.
    NorthEast,
}

/// A service CRS as this build reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct OgcCrs {
    /// `EPSG:2056`, or `OGC:CRS84` for CRS84.
    pub code: String,
    /// What GDAL and the renderer take (`EPSG:2056`; `OGC:CRS84`).
    pub definition: String,
    pub axis_order: OgcAxisOrder,
    /// `metre`, `degree` or GDAL's name of the linear unit.
    pub unit: String,
    /// Metres per CRS unit: 1 for metres, [`METRES_PER_DEGREE`] for
    /// degrees, otherwise GDAL's linear units.
    pub metres_per_unit: f64,
    pub geographic: bool,
}

const UNSUPPORTED: &str = "AUTO:…, compound or unknown CRS is not supported";

fn refuse(identifier: &str, reason: impl Into<String>) -> DataError {
    DataError::InvalidCrs {
        definition: identifier.chars().take(80).collect(),
        reason: reason.into(),
    }
}

/// The EPSG code `identifier` names, `Ok(None)` for CRS84, or a refusal.
fn parse_identifier(identifier: &str) -> Result<Option<u32>, DataError> {
    let id = identifier.trim();
    let lower = id.to_ascii_lowercase();
    let crs84 = [
        "crs:84",
        "urn:ogc:def:crs:ogc:1.3:crs84",
        "urn:ogc:def:crs:ogc::crs84",
        "http://www.opengis.net/def/crs/ogc/1.3/crs84",
        "https://www.opengis.net/def/crs/ogc/1.3/crs84",
    ];
    if crs84.contains(&lower.as_str()) {
        return Ok(None);
    }
    if lower.starts_with("auto") || lower.contains(":auto") || lower.contains("/auto") {
        return Err(refuse(id, UNSUPPORTED));
    }
    let code = if let Some(rest) = lower.strip_prefix("epsg:") {
        rest
    } else if let Some(rest) = lower.strip_prefix("urn:ogc:def:crs:epsg:") {
        // `urn:ogc:def:crs:EPSG::4326` or with a version, `…:EPSG:9.6:4326`.
        rest.rsplit(':').next().unwrap_or("")
    } else if let Some(rest) = lower
        .strip_prefix("http://www.opengis.net/def/crs/epsg/")
        .or_else(|| lower.strip_prefix("https://www.opengis.net/def/crs/epsg/"))
    {
        rest.split_once('/').map_or("", |(_, code)| code)
    } else {
        return Err(refuse(id, UNSUPPORTED));
    };
    let code: u32 = code
        .trim_end_matches('/')
        .parse()
        .map_err(|_| refuse(id, UNSUPPORTED))?;
    Ok(Some(code))
}

/// `identifier` as an OGC service CRS, with its authority-defined axis
/// order and unit. See the [module documentation](self).
pub fn ogc_crs(identifier: &str) -> Result<OgcCrs, DataError> {
    let Some(code) = parse_identifier(identifier)? else {
        // CRS84: WGS 84 with longitude first, by its definition.
        return Ok(OgcCrs {
            code: "OGC:CRS84".into(),
            definition: "OGC:CRS84".into(),
            axis_order: OgcAxisOrder::EastNorth,
            unit: "degree".into(),
            metres_per_unit: METRES_PER_DEGREE,
            geographic: true,
        });
    };
    let definition = format!("EPSG:{code}");
    let srs = crate::vector::quiet_spatial_ref(&definition)
        .ok_or_else(|| refuse(identifier, UNSUPPORTED))?;
    if srs.is_compound() || srs.is_vertical() || srs.is_geocentric() || srs.is_local() {
        return Err(refuse(identifier, UNSUPPORTED));
    }
    let geographic = srs.is_geographic();
    if !(geographic || srs.is_projected()) {
        return Err(refuse(identifier, UNSUPPORTED));
    }
    let key = if geographic { "GEOGCS" } else { "PROJCS" };
    let first = srs
        .axis_orientation(key, 0)
        .map_err(|_| refuse(identifier, "PROJ does not give the CRS's axes"))?;
    use gdal_sys::OGRAxisOrientation as axis;
    let axis_order = match first {
        axis::OAO_East | axis::OAO_West => OgcAxisOrder::EastNorth,
        axis::OAO_North | axis::OAO_South => OgcAxisOrder::NorthEast,
        // A polar CRS's axes ("North along 90°E") are reported as Other;
        // their first axis is x by the EPSG definitions this build reads.
        _ => {
            let name = srs.axis_name(key, 0).unwrap_or_default().to_lowercase();
            if name.contains("north") || name.contains("lat") || name == "y" {
                OgcAxisOrder::NorthEast
            } else {
                OgcAxisOrder::EastNorth
            }
        }
    };
    let (unit, metres_per_unit) = if geographic {
        ("degree".to_string(), METRES_PER_DEGREE)
    } else {
        let factor = srs.linear_units();
        let name = srs.linear_units_name().unwrap_or_else(|| "metre".into());
        if (factor - 1.0).abs() < 1e-12 {
            ("metre".to_string(), 1.0)
        } else if factor.is_finite() && factor > 0.0 {
            (name, factor)
        } else {
            return Err(refuse(identifier, "PROJ does not give the CRS's unit"));
        }
    };
    Ok(OgcCrs {
        code: definition.clone(),
        definition,
        axis_order,
        unit,
        metres_per_unit,
        geographic,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ogc_crs_reads_axis_order_from_the_authority() {
        let epsg4326 = ogc_crs("EPSG:4326").unwrap();
        assert_eq!(epsg4326.axis_order, OgcAxisOrder::NorthEast);
        assert_eq!(epsg4326.unit, "degree");
        assert!((epsg4326.metres_per_unit - 111_319.490_793_273_57).abs() < 1e-6);
        for spelling in [
            "urn:ogc:def:crs:EPSG::4326",
            "urn:ogc:def:crs:EPSG:6.18:4326",
            "http://www.opengis.net/def/crs/EPSG/0/4326",
            "https://www.opengis.net/def/crs/EPSG/0/4326",
            " epsg:4326 ",
        ] {
            assert_eq!(ogc_crs(spelling).unwrap(), epsg4326, "{spelling}");
        }
        for crs84 in [
            "CRS:84",
            "urn:ogc:def:crs:OGC:1.3:CRS84",
            "http://www.opengis.net/def/crs/OGC/1.3/CRS84",
        ] {
            let c = ogc_crs(crs84).unwrap();
            assert_eq!(c.code, "OGC:CRS84");
            assert_eq!(c.axis_order, OgcAxisOrder::EastNorth, "{crs84}");
        }
        let lv95 = ogc_crs("EPSG:2056").unwrap();
        assert_eq!(lv95.axis_order, OgcAxisOrder::EastNorth);
        assert_eq!((lv95.unit.as_str(), lv95.metres_per_unit), ("metre", 1.0));
        // DHDN / 3-degree Gauss-Krüger zone 3: northing first.
        assert_eq!(
            ogc_crs("EPSG:31467").unwrap().axis_order,
            OgcAxisOrder::NorthEast
        );
        assert_eq!(
            ogc_crs("EPSG:3857").unwrap().axis_order,
            OgcAxisOrder::EastNorth
        );
        // A CRS in US survey feet keeps GDAL's factor.
        let feet = ogc_crs("EPSG:2263").unwrap();
        assert!((feet.metres_per_unit - 0.304_800_609_601_219).abs() < 1e-9);
    }

    #[test]
    fn ogc_crs_refuses_auto_compound_and_unknown() {
        for refused in [
            "AUTO:42001,9001,-100,45",
            "AUTO2:42001,1,-100,45",
            "EPSG:5972",   // ETRS89 / UTM 32N + NN2000 height: compound
            "EPSG:5703",   // NAVD88 height: vertical
            "EPSG:999999", // unknown
            "EPSG:abc",
            "urn:ogc:def:crs:OGC:2:84",
            "IAU:30100",
            "",
        ] {
            let error = ogc_crs(refused).expect_err(refused).to_string();
            assert!(
                error.contains("not supported") || error.contains("PROJ"),
                "{error}"
            );
        }
    }
}
