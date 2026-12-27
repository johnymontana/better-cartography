use super::*;
use carto_core::style::Color;

/// KML stores alpha-blue-green-red. Width is in screen pixels, mapped
/// nominally to 72 pt/in at 96 px/in. We never decode an icon reference.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KmlStyle {
    pub line: Option<Color>,
    pub fill: Option<Color>,
    pub point: Option<Color>,
    pub width_pt: Option<f64>,
    pub diameter_pt: Option<f64>,
}

fn color(node: Node<'_, '_>, warnings: &mut BTreeSet<String>) -> Option<Color> {
    let value = text(node, "color")?;
    if value.len() != 8 || !value.bytes().all(|v| v.is_ascii_hexdigit()) {
        warnings.insert("Unsupported KML color replaced with the default.".into());
        return None;
    }
    let n = u32::from_str_radix(&value, 16).ok()?;
    Some(Color::rgba(
        n as u8,
        (n >> 8) as u8,
        (n >> 16) as u8,
        (n >> 24) as u8,
    ))
}

fn size(
    node: Node<'_, '_>,
    name: &str,
    multiplier: f64,
    warnings: &mut BTreeSet<String>,
) -> Option<f64> {
    let input = text(node, name)?;
    let v = input
        .parse::<f64>()
        .ok()
        .map(|n| n * multiplier)
        .filter(|v| (0.01..=144.).contains(v));
    if v.is_none() {
        warnings.insert("Unsupported KML stroke or icon size replaced with the default.".into());
    }
    v
}

pub(super) fn parse(node: Node<'_, '_>, warnings: &mut BTreeSet<String>) -> KmlStyle {
    let mut value = KmlStyle::default();
    for part in node.children().filter(Node::is_element) {
        if !supported(part) {
            continue;
        }
        match part.tag_name().name() {
            "LineStyle" => {
                value.line = color(part, warnings);
                value.width_pt = size(part, "width", 0.75, warnings);
            }
            "PolyStyle" => {
                value.fill = color(part, warnings);
            }
            "IconStyle" => {
                value.point = color(part, warnings);
                value.diameter_pt = size(part, "scale", 6., warnings);
            }
            _ => {
                warnings.insert("Only fixed line, polygon and circle marker colors, line widths and icon scales are mapped.".into());
            }
        }
        if text(part, "colorMode").is_some_and(|s| s != "normal")
            || child(part, "hotSpot").is_some()
            || child(part, "heading").is_some()
            || child(part, "fill").is_some()
            || child(part, "outline").is_some()
        {
            warnings.insert(
                "Random colors, icon placement and polygon fill or outline switches are ignored."
                    .into(),
            );
        }
    }
    value
}
