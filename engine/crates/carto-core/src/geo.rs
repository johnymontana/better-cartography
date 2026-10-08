use serde::{Deserialize, Serialize};

/// Coordinate reference system: an EPSG code, or a PROJ string / WKT definition.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Crs {
    Epsg { code: u32 },
    Proj { definition: String },
}

impl Crs {
    pub const WGS84: Crs = Crs::Epsg { code: 4326 };
    pub const WEB_MERCATOR: Crs = Crs::Epsg { code: 3857 };

    /// Parse `EPSG:4326` (or a bare EPSG code such as `4326`) into
    /// [`Crs::Epsg`]; anything else is kept as a PROJ string or WKT definition.
    pub fn parse_auth_string(s: &str) -> Crs {
        let t = s.trim();
        let code = t
            .strip_prefix("EPSG:")
            .or_else(|| t.strip_prefix("epsg:"))
            .unwrap_or(t);
        if let Ok(code) = code.trim().parse::<u32>() {
            return Crs::Epsg { code };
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

/// Axis-aligned bounding box in the units of whatever CRS it belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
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
            (self.min_x + self.max_x) / 2.0,
            (self.min_y + self.max_y) / 2.0,
        ]
    }

    pub fn is_valid(&self) -> bool {
        self.width() > 0.0
            && self.height() > 0.0
            && self.min_x.is_finite()
            && self.max_y.is_finite()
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
    fn crs_strings() {
        assert_eq!(Crs::WEB_MERCATOR.to_auth_string(), "EPSG:3857");
        let json = serde_json::to_string(&Crs::WGS84).unwrap();
        assert_eq!(json, r#"{"kind":"epsg","code":4326}"#);
        assert_eq!(
            Crs::parse_auth_string("EPSG:8857"),
            Crs::Epsg { code: 8857 }
        );
        assert_eq!(Crs::parse_auth_string(" 8857 "), Crs::Epsg { code: 8857 });
        assert_eq!(
            Crs::parse_auth_string("ESRI:54030").to_auth_string(),
            "ESRI:54030"
        );
        assert!(matches!(
            Crs::parse_auth_string("+proj=laea +lat_0=45"),
            Crs::Proj { .. }
        ));
    }
}
