use serde::{Deserialize, Serialize};

/// Coordinate reference system: an EPSG code, or a PROJ string / WKT definition.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Crs {
    Epsg { code: u32 },
    Proj { definition: String },
}

impl Crs {
    pub const WGS84: Crs = Crs::Epsg { code: 4326 };
    pub const WEB_MERCATOR: Crs = Crs::Epsg { code: 3857 };

    /// Parse `EPSG:4326` (or a bare EPSG code such as `4326`) into
    /// [`Crs::Epsg`]. Other `AUTHORITY:CODE` strings get an upper-case
    /// authority, as in the PROJ database, so `esri:54030` and `ESRI:54030`
    /// are the same CRS; anything else is kept as a PROJ string or WKT
    /// definition.
    pub fn parse_auth_string(s: &str) -> Crs {
        let t = s.trim();
        if let Ok(code) = t.parse::<u32>() {
            return Crs::Epsg { code };
        }
        let auth_code = t.split_once(':').map(|(a, c)| (a.trim(), c.trim()));
        if let Some((auth, code)) = auth_code
            && is_authority_name(auth)
            && is_authority_code(code)
        {
            let auth = auth.to_ascii_uppercase();
            if auth == "EPSG"
                && let Ok(code) = code.parse::<u32>()
            {
                return Crs::Epsg { code };
            }
            return Crs::Proj {
                definition: format!("{auth}:{code}"),
            };
        }
        Crs::Proj {
            definition: t.to_string(),
        }
    }

    /// The string PROJ, GDAL and DuckDB spatial accept, e.g. `EPSG:3857`.
    pub fn to_auth_string(&self) -> String {
        match self {
            Crs::Epsg { code } => format!("EPSG:{code}"),
            Crs::Proj { definition } => definition.clone(),
        }
    }
}

impl Default for Crs {
    fn default() -> Self {
        Crs::WEB_MERCATOR
    }
}

/// `EPSG`, `ESRI`, `IAU_2015`: a letter, then letters, digits or `_`.
fn is_authority_name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic())
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// `4326`, `LAMB93`: letters, digits, `_` or `.`.
fn is_authority_code(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
}

/// Axis-aligned bounding box in the units of whatever CRS it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Bbox {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl Bbox {
    pub fn new(min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> Self {
        Bbox {
            min_x,
            min_y,
            max_x,
            max_y,
        }
    }

    pub fn width(&self) -> f64 {
        self.max_x - self.min_x
    }

    pub fn height(&self) -> f64 {
        self.max_y - self.min_y
    }

    pub fn center(&self) -> [f64; 2] {
        [
            self.min_x + self.width() / 2.0,
            self.min_y + self.height() / 2.0,
        ]
    }

    /// Include points on the boundary.
    pub fn contains_point(&self, [x, y]: [f64; 2]) -> bool {
        (self.min_x..=self.max_x).contains(&x) && (self.min_y..=self.max_y).contains(&y)
    }

    /// Finite, nondecreasing geometry bounds may describe a point or a line.
    /// A usable view additionally needs positive width and height (`is_valid`).
    pub fn has_finite_bounds(&self) -> bool {
        self.width() >= 0.0
            && self.height() >= 0.0
            && self.min_x.is_finite()
            && self.min_y.is_finite()
            && self.max_x.is_finite()
            && self.max_y.is_finite()
            && self.width().is_finite()
            && self.height().is_finite()
    }

    pub fn is_valid(&self) -> bool {
        self.has_finite_bounds() && self.width() > 0.0 && self.height() > 0.0
    }

    /// Grow (never shrink) this box so that width/height equals `aspect`,
    /// keeping the center fixed.
    pub fn fit_aspect(&self, aspect: f64) -> Bbox {
        let [cx, cy] = self.center();
        let (mut w, mut h) = (self.width(), self.height());
        if w / h < aspect {
            w = h * aspect;
        } else {
            h = w / aspect;
        }
        Bbox::new(cx - w / 2.0, cy - h / 2.0, cx + w / 2.0, cy + h / 2.0)
    }

    /// Grow by a fraction of the larger side on every edge (0.05 = 5 %).
    pub fn padded(&self, fraction: f64) -> Bbox {
        let pad = self.width().max(self.height()) * fraction;
        Bbox::new(
            self.min_x - pad,
            self.min_y - pad,
            self.max_x + pad,
            self.max_y + pad,
        )
    }

    pub fn expand_to_include(&mut self, other: &Bbox) {
        self.min_x = self.min_x.min(other.min_x);
        self.min_y = self.min_y.min(other.min_y);
        self.max_x = self.max_x.max(other.max_x);
        self.max_y = self.max_y.max(other.max_y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_aspect_grows_to_match() {
        let b = Bbox::new(0.0, 0.0, 10.0, 10.0).fit_aspect(2.0);
        assert_eq!(b.width(), 20.0);
        assert_eq!(b.height(), 10.0);
        assert_eq!(b.center(), [5.0, 5.0]);
    }

    #[test]
    fn usable_extents_require_finite_endpoints_and_derived_dimensions() {
        for invalid in [
            Bbox::new(0.0, 0.0, f64::INFINITY, 1.0),
            Bbox::new(0.0, f64::NEG_INFINITY, 1.0, 1.0),
            Bbox::new(-1e308, 0.0, 1e308, 1.0),
            Bbox::new(0.0, -1e308, 1.0, 1e308),
            Bbox::new(0.0, 0.0, 0.0, 1.0),
            Bbox::new(f64::NAN, 0.0, 1.0, 1.0),
        ] {
            assert!(!invalid.is_valid(), "{invalid:?}");
        }
        let large = Bbox::new(1e308, 0.0, 1.2e308, 1.0);
        assert!(large.is_valid());
        assert!(large.center()[0].is_finite());
        assert!(large.fit_aspect(large.width()).is_valid());
        assert!(!Bbox::new(0.0, 0.0, 1.0, 1e308).fit_aspect(2.0).is_valid());
        assert!(Bbox::new(1.0, 2.0, 1.0, 2.0).has_finite_bounds());
        assert!(!Bbox::new(1.0, 2.0, 1.0, 2.0).is_valid());
    }

    #[test]
    fn crs_strings() {
        assert_eq!(Crs::WEB_MERCATOR.to_auth_string(), "EPSG:3857");
        let json = serde_json::to_string(&Crs::WGS84).unwrap();
        assert_eq!(json, r#"{"kind":"epsg","code":4326}"#);
        assert_eq!(
            Crs::parse_auth_string("EPSG:8857"),
            Crs::Epsg { code: 8857 }
        );
        assert_eq!(Crs::parse_auth_string(" 8857 "), Crs::Epsg { code: 8857 });
        assert_eq!(Crs::parse_auth_string("epsg:3857"), Crs::WEB_MERCATOR);
        assert_eq!(Crs::parse_auth_string("Epsg: 4326"), Crs::WGS84);
        for esri in ["ESRI:54030", "esri:54030", " Esri:54030 "] {
            assert_eq!(Crs::parse_auth_string(esri).to_auth_string(), "ESRI:54030");
        }
        assert_eq!(
            Crs::parse_auth_string("IGNF:LAMB93").to_auth_string(),
            "IGNF:LAMB93"
        );
        // Not AUTHORITY:CODE, so kept exactly as given.
        for kept in [
            "+proj=laea +lat_0=45",
            "epsg:4326+5773",
            "AUTO:42001,9001,-100,45",
            "urn:ogc:def:crs:EPSG::3857",
        ] {
            assert_eq!(
                Crs::parse_auth_string(kept),
                Crs::Proj {
                    definition: kept.into()
                }
            );
        }
    }
}
