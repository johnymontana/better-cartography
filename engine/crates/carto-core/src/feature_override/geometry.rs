//! Planar representation vertices in the layer's own CRS. Multi-part geometry
//! retains its part and ring boundaries. Polygon rings include the closing
//! vertex, as in GeoJSON; no replacement is ever written to the source table.
use crate::Crs;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub type Vertex = [f64; 2];
pub const MAX_REPRESENTATION_VERTICES: usize = 16_384;
/// Bound retained edit paths in each layer, including held refresh conflicts.
pub const MAX_LAYER_REPRESENTATION_VERTICES: usize = 262_144;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", content = "coordinates", deny_unknown_fields)]
pub enum SourcePath {
    Point(Vertex),
    MultiPoint(Vec<Vertex>),
    LineString(Vec<Vertex>),
    MultiLineString(Vec<Vec<Vertex>>),
    Polygon(Vec<Vec<Vertex>>),
    MultiPolygon(Vec<Vec<Vec<Vertex>>>),
}

impl SourcePath {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Point(_) => "Point",
            Self::MultiPoint(_) => "MultiPoint",
            Self::LineString(_) => "LineString",
            Self::MultiLineString(_) => "MultiLineString",
            Self::Polygon(_) => "Polygon",
            Self::MultiPolygon(_) => "MultiPolygon",
        }
    }

    pub fn vertex_count(&self) -> usize {
        match self {
            Self::Point(_) => 1,
            Self::MultiPoint(p) | Self::LineString(p) => p.len(),
            Self::MultiLineString(parts) | Self::Polygon(parts) => parts.iter().map(Vec::len).sum(),
            Self::MultiPolygon(polygons) => polygons.iter().flatten().map(Vec::len).sum(),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        let n = self.vertex_count();
        if !(1..=MAX_REPRESENTATION_VERTICES).contains(&n) {
            return Err(format!(
                "an editable representation needs 1–{MAX_REPRESENTATION_VERTICES} vertices"
            ));
        }
        let finite = |v: &Vertex| v.iter().all(|n| n.is_finite());
        let line = |v: &Vec<Vertex>| v.len() >= 2 && v.iter().all(finite);
        let polygon = |rings: &Vec<Vec<Vertex>>| {
            !rings.is_empty()
                && rings
                    .iter()
                    .all(|r| r.len() >= 4 && r.first() == r.last() && r.iter().all(finite))
        };
        let valid = match self {
            Self::Point(p) => finite(p),
            Self::MultiPoint(p) => p.iter().all(finite),
            Self::LineString(p) => line(p),
            Self::MultiLineString(parts) => parts.iter().all(line),
            Self::Polygon(rings) => polygon(rings),
            Self::MultiPolygon(parts) => parts.iter().all(polygon),
        };
        if valid {
            Ok(())
        } else {
            Err("representation coordinates must be finite, each line must have two or more vertices, and every polygon ring must have at least four vertices and close".into())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GeometryOverride {
    /// SHA-256 of the authoritative source geometry's WKB. A CRS comparison
    /// is also mandatory before reusing those coordinates.
    #[schemars(extend("pattern" = "^[0-9a-f]{64}$"))]
    pub base_hash: String,
    pub crs: Crs,
    pub path: SourcePath,
}

impl GeometryOverride {
    pub fn validate(&self) -> Result<(), String> {
        if self.base_hash.len() != 64
            || !self
                .base_hash
                .bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        {
            return Err("base_hash must be a lowercase SHA-256".into());
        }
        self.path.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn representation_paths_bound_vertices_parts_dimensions_and_rings() {
        let a = [1., 2.];
        let b = [3., 4.];
        let c = [-5., 6.];
        let ring = vec![a, b, c, a];
        for path in [
            SourcePath::Point(a),
            SourcePath::MultiPoint(vec![a, b]),
            SourcePath::LineString(vec![a, b]),
            SourcePath::MultiLineString(vec![vec![a, b], vec![b, c]]),
            SourcePath::Polygon(vec![ring.clone()]),
            SourcePath::MultiPolygon(vec![vec![ring.clone()], vec![ring]]),
        ] {
            path.validate().unwrap();
            let encoded = serde_json::to_string(&path).unwrap();
            assert_eq!(serde_json::from_str::<SourcePath>(&encoded).unwrap(), path);
        }
        for invalid in [
            SourcePath::Point([f64::NAN, 2.]),
            SourcePath::LineString(vec![a]),
            SourcePath::MultiLineString(vec![vec![], vec![a, b]]),
            SourcePath::Polygon(vec![vec![a, b, c, b]]),
            SourcePath::MultiPolygon(vec![vec![]]),
            SourcePath::MultiPoint(vec![a; MAX_REPRESENTATION_VERTICES + 1]),
        ] {
            assert!(invalid.validate().is_err());
        }
        assert!(
            serde_json::from_str::<SourcePath>(r#"{"type":"Point","coordinates":[1,2,3]}"#)
                .is_err()
        );
        assert!(
            serde_json::from_str::<SourcePath>(
                r#"{"type":"LineString","coordinates":[],"extra":false}"#
            )
            .is_err()
        );
    }
}
