//! Construct only finite horizontal coordinates. Height remains inert data
//! alongside each part and ring, never a projected Z or a terrain operation.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Family {
    Point,
    Line,
    Polygon,
}

impl Family {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Point => "Points",
            Self::Line => "Lines",
            Self::Polygon => "Polygons",
        }
    }
    fn kind(self) -> &'static str {
        match self {
            Self::Point => "POINT",
            Self::Line => "LINESTRING",
            Self::Polygon => "POLYGON",
        }
    }
}

#[derive(Default)]
pub(super) struct Shape {
    parts: Vec<String>,
    modes: Vec<String>,
    z: Vec<Vec<Vec<Option<f64>>>>,
}

impl Shape {
    pub(super) fn finish(
        self,
        family: Family,
        fields: &mut BTreeMap<String, String>,
    ) -> Result<String> {
        let elevations = serde_json::to_string(&self.z).map_err(|e| invalid(e.to_string()))?;
        let modes = serde_json::to_string(&self.modes).map_err(|e| invalid(e.to_string()))?;
        fields.insert("kml_altitude_modes".into(), modes);
        fields.insert("kml_z".into(), elevations);
        let kind = family.kind();
        Ok(if self.parts.len() == 1 {
            format!("{kind} {}", self.parts[0])
        } else {
            format!("MULTI{kind} ({})", self.parts.join(","))
        })
    }
}

fn coordinates(
    node: Node<'_, '_>,
    family: Family,
    budget: &mut usize,
) -> Result<(String, Vec<Option<f64>>)> {
    let data = child(node, "coordinates").ok_or_else(|| invalid("Missing KML coordinates"))?;
    let mut xy = vec![];
    let mut z = vec![];
    let mut first = None;
    let mut last = None;
    let bad = || invalid("Expected finite longitude, latitude and optional altitude in KML");
    let number = |text: &str| {
        text.parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .ok_or_else(bad)
    };
    for tuple in data.text().unwrap_or_default().split_whitespace() {
        *budget = budget
            .checked_sub(1)
            .ok_or_else(|| invalid("KML exceeds 200,000 vertices"))?;
        let mut values = tuple.split(',');
        let x = number(values.next().ok_or_else(bad)?)?;
        let y = number(values.next().ok_or_else(bad)?)?;
        let height = values.next().map(number).transpose()?;
        if x.abs() > 180. || y.abs() > 90. || values.next().is_some() {
            return Err(bad());
        }
        first.get_or_insert((x, y));
        last = Some((x, y));
        xy.push(format!("{x} {y}"));
        z.push(height);
    }
    let valid = match family {
        Family::Point => xy.len() == 1,
        Family::Line => xy.len() >= 2,
        Family::Polygon => xy.len() >= 4 && first == last,
    };
    if !valid {
        return Err(invalid(
            "A KML point needs one position, a line at least two and a ring four with matching endpoints",
        ));
    }
    Ok((format!("({})", xy.join(",")), z))
}

pub(super) fn collect(
    node: Node<'_, '_>,
    shapes: &mut BTreeMap<Family, Shape>,
    warnings: &mut BTreeSet<String>,
    budget: &mut usize,
    depth: usize,
) -> Result<()> {
    if depth > 12 {
        return Err(invalid("KML MultiGeometry nesting exceeds 12 levels"));
    }
    let mut count = 0;
    for item in node.children().filter(Node::is_element) {
        if !supported(item) {
            continue;
        }
        let family = match item.tag_name().name() {
            "MultiGeometry" => {
                collect(item, shapes, warnings, budget, depth + 1)?;
                count += 1;
                continue;
            }
            "Point" => Family::Point,
            "LineString" => Family::Line,
            "Polygon" => Family::Polygon,
            "LinearRing" | "Model" => {
                warnings.insert("Standalone rings and 3D models are omitted.".into());
                continue;
            }
            _ => continue,
        };
        count += 1;
        let mut mode = text(item, "altitudeMode").unwrap_or_else(|| "clampToGround".into());
        if let Some(gx) = item
            .children()
            .find(|n| n.is_element() && !supported(*n) && n.tag_name().name() == "altitudeMode")
        {
            mode = gx.text().unwrap_or("unknown").into();
        }
        if mode.len() > 128 {
            return Err(invalid("Unreasonably long altitude mode"));
        }
        if mode != "absolute" {
            warnings.insert("Ground, sea-floor and relative altitude modes are recorded as text. No terrain clamping or scene placement is applied.".into());
        }
        let shape = shapes.entry(family).or_default();
        let rings = if family == Family::Polygon {
            let outer = item
                .children()
                .filter(|n| is(*n, "outerBoundaryIs"))
                .collect::<Vec<_>>();
            if outer.len() != 1 {
                return Err(invalid("A polygon requires one outer boundary"));
            }
            outer
                .into_iter()
                .chain(item.children().filter(|n| is(*n, "innerBoundaryIs")))
                .map(|ring| {
                    child(ring, "LinearRing").ok_or_else(|| invalid("Missing polygon ring"))
                })
                .collect::<Result<Vec<_>>>()?
        } else {
            vec![item]
        };
        let mut coords = vec![];
        let mut heights = vec![];
        for ring in rings {
            let (xy, z) = coordinates(ring, family, budget)?;
            coords.push(xy);
            heights.push(z);
        }
        shape.parts.push(if family == Family::Polygon {
            format!("({})", coords.join(","))
        } else {
            coords.remove(0)
        });
        shape.modes.push(mode);
        shape.z.push(heights);
    }
    if count == 0 {
        warnings.insert("Placemarks or collections without supported geometry are omitted.".into());
    }
    Ok(())
}
