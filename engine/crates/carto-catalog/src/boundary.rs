//! Administrative boundaries (#343). Each source represents one country,
//! level and viewpoint. We never coalesce units by display name or ISO label.
use crate::{DatasetDescriptor, SourceSnapshot};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const FULL: &str = "gbopen.usa-adm1-full";
pub const SIMPLIFIED: &str = "gbopen.usa-adm1-simplified";
pub const GADM: &str = "gadm.usa-adm1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryViewpoint {
    Census,
    Gadm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryGeometry {
    Full,
    Simplified,
    Unspecified,
}

/// Field names refer to original properties, independent of styling and
/// labels. Year represented and file build date need separate evidence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BoundaryEdition {
    pub country: String,
    pub level: String,
    pub source: String,
    pub year: Option<u16>,
    pub build_date: Option<String>,
    pub viewpoint: BoundaryViewpoint,
    pub geometry: BoundaryGeometry,
    pub identity: String,
    pub parent: String,
    pub name: String,
    pub credit: Option<String>,
}

impl BoundaryEdition {
    pub fn detail(&self) -> String {
        let policy = match self.viewpoint {
            BoundaryViewpoint::Census => "Census Bureau as published",
            BoundaryViewpoint::Gadm => "GADM as published",
        };
        let detail = match self.geometry {
            BoundaryGeometry::Full => "full",
            BoundaryGeometry::Simplified => "simplified",
            BoundaryGeometry::Unspecified => "unknown detail",
        };
        let year = self
            .year
            .map_or_else(|| "year unknown".into(), |n| n.to_string());
        format!(
            "{} {} · {year} · {policy} · {detail}",
            self.country, self.level
        )
    }

    /// Read only the key, parent, name and geometry type. GDAL imports the
    /// original bytes, including all rings, parts, names and dispute fields.
    /// Identity is reviewed before a local clip can hide an invalid unit.
    pub fn verify(&self, source: impl std::io::Read, expected: u64) -> Result<(), &'static str> {
        #[derive(Deserialize)]
        struct Collection {
            features: Vec<Feature>,
        }
        #[derive(Deserialize)]
        struct Feature {
            properties: serde_json::Value,
            geometry: Geometry,
        }
        #[derive(Deserialize)]
        struct Geometry {
            r#type: String,
        }
        let data: Collection =
            serde_json::from_reader(source).map_err(|_| "Invalid boundary file")?;
        if data.features.len() as u64 != expected || expected == 0 {
            return Err("Boundary unit count changed");
        }
        let mut ids = std::collections::BTreeSet::new();
        for item in &data.features {
            let value = |column: &str| item.properties[column].as_str().unwrap_or("").trim();
            let id = value(&self.identity);
            if id.is_empty() || !ids.insert(id) || value(&self.name).is_empty() {
                return Err("Missing or repeated boundary ID, or missing source name");
            }
            if value(&self.parent) != self.country
                || (self.viewpoint == BoundaryViewpoint::Census && value("shapeType") != self.level)
            {
                return Err("Boundary parent or level changed");
            }
            if !matches!(item.geometry.r#type.as_str(), "Polygon" | "MultiPolygon") {
                return Err("Expected polygon or multipart boundary geometry");
            }
        }
        Ok(())
    }
}

/// A different digest can change even one ID, parent or disputed area.
/// Keep the working copy intact until the new edition has been reviewed.
pub fn review_refresh(old: &SourceSnapshot, next: &DatasetDescriptor) -> Result<(), &'static str> {
    if !matches!(old.provider_id.as_str(), "gbopen" | "gadm") && next.boundary.is_none() {
        return Ok(());
    }
    if old.licence != next.licence || old.attribution != next.licence.attribution {
        return Err(
            "Boundary terms or credit changed. Review the licence before adding a new layer.",
        );
    }
    let edition = next
        .boundary
        .as_ref()
        .ok_or("Boundary edition missing. Compare sources before replacing this layer.")?;
    if old.provider_id != next.provider_id
        || old.delivered_detail.as_ref() != Some(&edition.detail())
    {
        return Err("Boundary viewpoint, level, year or geometry changed. Review a new layer.");
    }
    if old.feature_key != next.feature_key
        || old.release != next.release
        || !matches!((old.resolved_assets.as_slice(), next.pinned_assets.as_slice()),
            ([a], [b]) if a.sha256.is_some() && a.sha256 == b.sha256 && a.location == b.location)
    {
        return Err(
            "Boundary release, IDs or hierarchy may have changed. Compare a new layer before replacing the original.",
        );
    }
    Ok(())
}
