use super::Edit;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub type Position = [f64; 2];
type Path = Vec<Position>;
type Area = Vec<Path>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", content = "coordinates", deny_unknown_fields)]
pub enum Geometry {
    Point(Position),
    LineString(Path),
    Polygon(Area),
    MultiPoint(Path),
    MultiLineString(Vec<Path>),
    MultiPolygon(Vec<Area>),
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Vertex {
    pub part: usize,
    /// Zero for a line or the exterior. Interior rings start at one.
    pub ring: usize,
    /// A closing coordinate is an alias of index zero, never independently editable.
    pub index: usize,
}

impl Geometry {
    pub fn family(&self) -> &'static str {
        match self {
            Self::Point(_) | Self::MultiPoint(_) => "point",
            Self::LineString(_) | Self::MultiLineString(_) => "line",
            Self::Polygon(_) | Self::MultiPolygon(_) => "polygon",
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        fn finite(p: &Position) -> bool {
            p.iter().all(|v| v.is_finite())
        }
        let line = |path: &Path| {
            path.len() >= 2 && path.iter().all(finite) && path.windows(2).all(|p| p[0] != p[1])
        };
        let area = |rings: &Area| {
            !rings.is_empty()
                && rings
                    .iter()
                    .all(|p| p.len() >= 4 && line(p) && p.first() == p.last())
        };
        let valid = match self {
            Self::Point(p) => finite(p),
            Self::MultiPoint(p) => !p.is_empty() && p.iter().all(finite),
            Self::LineString(p) => line(p),
            Self::Polygon(p) => area(p),
            Self::MultiLineString(p) => !p.is_empty() && p.iter().all(line),
            Self::MultiPolygon(p) => !p.is_empty() && p.iter().all(area),
        };
        if valid {
            Ok(())
        } else {
            Err("Use finite XY coordinates, nonempty parts, distinct successive vertices and closed rings.".into())
        }
    }
    fn area_mut(&mut self, part: usize) -> Option<&mut Area> {
        match self {
            Self::Polygon(p) if part == 0 => Some(p),
            Self::MultiPolygon(p) => p.get_mut(part),
            _ => None,
        }
    }
    fn change_vertex(&mut self, at: Vertex, edit: &Edit) -> Result<(), String> {
        let bad = "Choose an existing vertex, excluding the closing alias of a ring.";
        let closed = self.family() == "polygon";
        if at.index == 0
            && at.ring == 0
            && let Edit::MoveVertex { position, .. } = edit
        {
            match self {
                Self::Point(p) if at.part == 0 => {
                    *p = *position;
                    return Ok(());
                }
                Self::MultiPoint(points) => {
                    *points.get_mut(at.part).ok_or(bad)? = *position;
                    return Ok(());
                }
                _ => (),
            }
        }
        let path = match self {
            Self::LineString(p) if at.part == 0 && at.ring == 0 => Some(p),
            Self::MultiLineString(lines) if at.ring == 0 => lines.get_mut(at.part),
            _ => self.area_mut(at.part).and_then(|p| p.get_mut(at.ring)),
        }
        .ok_or(bad)?;
        if at.index >= path.len().saturating_sub(usize::from(closed)) {
            return Err(bad.into());
        }
        match edit {
            Edit::MoveVertex { position, .. } => path[at.index] = *position,
            Edit::AddVertex { position, .. } => path.insert(at.index + 1, *position),
            Edit::RemoveVertex { .. } => {
                path.remove(at.index);
            }
            _ => return Err(bad.into()),
        }
        if closed {
            let start = path[0];
            *path.last_mut().ok_or(bad)? = start;
        }
        Ok(())
    }
    pub(super) fn apply(&mut self, edit: &Edit) -> Result<(), String> {
        let invalid = "Select a compatible part or interior ring. Use Delete for the final part.";
        match edit {
            Edit::MoveVertex { at, .. }
            | Edit::RemoveVertex { at, .. }
            | Edit::AddVertex { after: at, .. } => self.change_vertex(*at, edit)?,
            Edit::AddRing { part, ring, .. } => {
                self.area_mut(*part).ok_or(invalid)?.push(ring.clone())
            }
            Edit::RemoveRing { part, ring, .. } => {
                let p = self.area_mut(*part).ok_or(invalid)?;
                if *ring == 0 || *ring >= p.len() {
                    return Err(invalid.into());
                }
                p.remove(*ring);
            }
            Edit::AddPart { geometry, .. } => {
                *self = match (self.clone(), geometry.clone()) {
                    (Self::Point(a), Self::Point(b)) => Self::MultiPoint(vec![a, b]),
                    (Self::LineString(a), Self::LineString(b)) => Self::MultiLineString(vec![a, b]),
                    (Self::Polygon(a), Self::Polygon(b)) => Self::MultiPolygon(vec![a, b]),
                    (Self::MultiPoint(mut a), Self::Point(b)) => {
                        a.push(b);
                        Self::MultiPoint(a)
                    }
                    (Self::MultiLineString(mut a), Self::LineString(b)) => {
                        a.push(b);
                        Self::MultiLineString(a)
                    }
                    (Self::MultiPolygon(mut a), Self::Polygon(b)) => {
                        a.push(b);
                        Self::MultiPolygon(a)
                    }
                    _ => return Err(invalid.into()),
                };
            }
            Edit::RemovePart { part, .. } => match self {
                Self::MultiPoint(p) if p.len() > 1 && *part < p.len() => {
                    p.remove(*part);
                }
                Self::MultiLineString(p) if p.len() > 1 && *part < p.len() => {
                    p.remove(*part);
                }
                Self::MultiPolygon(p) if p.len() > 1 && *part < p.len() => {
                    p.remove(*part);
                }
                _ => return Err(invalid.into()),
            },
            _ => return Err(invalid.into()),
        }
        Ok(())
    }
}
