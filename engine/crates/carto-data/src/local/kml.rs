//! Geographic KML intake. No GDAL XML driver, resolver, browser or URL
//! handler ever sees this document. Original resource names are inert text.
mod archive;
mod geometry;
mod style;
use super::*;
use geometry::Family;
use roxmltree::{Document, Node, ParsingOptions};
use std::collections::{BTreeMap, BTreeSet};
use style::KmlStyle;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KmlFolder {
    /// Identity within this exact snapshot. Equally named folders stay separate.
    pub ordinal: u32,
    pub name: String,
    pub original_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KmlInfo {
    pub folders: Vec<KmlFolder>,
    pub family: String,
    pub style: KmlStyle,
    pub ignored_assets: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KmlRefresh {
    /// Stable enclosing group UUID, visible snapshot group UUID and prior source digest.
    pub group: String,
    pub batch: String,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KmlSaved {
    pub mapping: KmlInfo,
    pub choice: LocalChoice,
    pub rows: u64,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct KmlBatch {
    pub target: KmlRefresh,
    pub name: String,
    pub file: String,
    pub layers: Vec<KmlSaved>,
}

#[derive(Debug)]
struct Row {
    shape: String,
    fields: BTreeMap<String, String>,
}
#[derive(Debug)]
pub(super) struct Table {
    pub(super) info: KmlInfo,
    rows: Vec<Row>,
}

fn supported(node: Node<'_, '_>) -> bool {
    matches!(
        node.tag_name().namespace(),
        None | Some(
            "http://www.opengis.net/kml/2.2"
                | "http://earth.google.com/kml/2.1"
                | "http://earth.google.com/kml/2.0"
        )
    )
}
fn is(node: Node<'_, '_>, tag: &str) -> bool {
    node.is_element() && supported(node) && node.tag_name().name() == tag
}
fn child<'a, 'input>(node: Node<'a, 'input>, tag: &str) -> Option<Node<'a, 'input>> {
    node.children().find(|n| is(*n, tag))
}
fn text(node: Node<'_, '_>, tag: &str) -> Option<String> {
    child(node, tag)?.text().map(|s| s.trim().to_owned())
}
fn folder_path(item: Node<'_, '_>, cache: &mut BTreeMap<u32, KmlFolder>) -> Result<Vec<KmlFolder>> {
    let mut folders = vec![];
    for node in item.ancestors().skip(1).take_while(Node::is_element) {
        if is(node, "kml") {
            if node.parent_element().is_some() {
                return Err(invalid("Nested KML documents are unsupported"));
            }
            continue;
        }
        if folders.len() >= 12 {
            return Err(invalid("KML nesting exceeds twelve folders and documents"));
        }
        // A folder with thousands of unnamed siblings must only be searched once.
        let ordinal = node.id().get();
        if let Some(folder) = cache.get(&ordinal) {
            folders.push(folder.clone());
            continue;
        }
        let name = text(node, "name")
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| format!("{} {}", node.tag_name().name(), node.id().get()));
        let original_id = node.attribute("id").map(str::to_owned);
        if name.len() > 128
            || name.chars().any(char::is_control)
            || original_id.as_ref().is_some_and(|i| i.len() > 128)
        {
            return Err(invalid(
                "Use at most twelve KML containers with short folder names and IDs",
            ));
        }
        let folder = KmlFolder {
            ordinal,
            name,
            original_id,
        };
        cache.insert(ordinal, folder.clone());
        folders.push(folder);
    }
    folders.reverse();
    Ok(folders)
}

const BASE: &[&str] = &[
    "kml_id",
    "kml_key",
    "name",
    "description",
    "kml_folder",
    "kml_altitude_modes",
    "kml_z",
    "kml_style",
];
fn attributes(
    item: Node<'_, '_>,
    ordinal: usize,
    warnings: &mut BTreeSet<String>,
) -> Result<BTreeMap<String, String>> {
    let mut fields = BTreeMap::new();
    let id = item.attribute("id").filter(|s| !s.is_empty());
    let key = if let Some(id) = id {
        if id.len() > 220 || id.chars().any(char::is_control) {
            return Err(invalid("Invalid KML placemark identifier"));
        }
        fields.insert("kml_id".into(), id.into());
        format!("id:{id}")
    } else {
        warnings.insert(
            "Some placemarks have no ID. Their generated keys identify only this snapshot.".into(),
        );
        format!("position:{ordinal}")
    };
    fields.insert("kml_key".into(), key);
    for name in ["name", "description"] {
        if let Some(node) = child(item, name) {
            let value: String = node
                .descendants()
                .filter(Node::is_text)
                .filter_map(|n| n.text())
                .collect();
            fields.insert(name.into(), value);
        }
    }
    if let Some(url) = text(item, "styleUrl") {
        fields.insert("kml_style".into(), url);
    }
    if let Some(extended) = child(item, "ExtendedData") {
        for field in extended.descendants().filter(Node::is_element) {
            let data = if is(field, "Data") {
                child(field, "value")
                    .and_then(|n| n.text())
                    .map(str::to_owned)
            } else if is(field, "SimpleData") {
                field.text().map(str::to_owned)
            } else {
                if !supported(field) {
                    warnings.insert(
                        "Custom XML attributes outside Data and SimpleData are omitted.".into(),
                    );
                }
                continue;
            };
            let Some(name) = field.attribute("name") else {
                return Err(invalid("An ExtendedData field needs a name"));
            };
            if name.is_empty() || name.len() > 120 || name.chars().any(char::is_control) {
                return Err(invalid("Invalid KML ExtendedData field name"));
            }
            let key = format!("data_{name}");
            if fields.insert(key, data.unwrap_or_default()).is_some() {
                return Err(invalid("Duplicate ExtendedData fields on one placemark"));
            }
        }
    }
    Ok(fields)
}

fn warning(node: Node<'_, '_>) -> Option<&'static str> {
    Some(match node.tag_name().name() {
        "NetworkLink" | "NetworkLinkControl" | "Link" | "Update" => {
            "Network links and live updates are disabled. Import each additional file separately."
        }
        "Icon" | "href" => {
            "Embedded and external icon images are ignored. Point symbols use circles."
        }
        "Tour" | "Playlist" | "Track" | "MultiTrack" | "TimeSpan" | "TimeStamp" => {
            "Tours, animations, tracks and temporal behavior are omitted."
        }
        "ScreenOverlay" | "GroundOverlay" | "PhotoOverlay" | "Model" | "Region" | "Camera"
        | "LookAt" | "extrude" | "tessellate" => {
            "3D scenes, overlays, regions, camera settings, extrusion and tessellation are omitted."
        }
        "StyleMap" | "BalloonStyle" | "ListStyle" | "LabelStyle" | "visibility" => {
            "Style maps, balloons, label and list styles and visibility are ignored."
        }
        _ => return None,
    })
}

pub(super) fn inspect(path: &Path, stop: &AtomicBool) -> Result<Vec<(LocalLayer, Source)>> {
    let (xml, assets) = archive::document(path, stop)?;
    let doc = Document::parse_with_options(
        &xml,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 150_000,
        },
    )
    .map_err(|e| invalid(format!("Invalid KML document: {e}")))?;
    if !is(doc.root_element(), "kml") {
        return Err(invalid("Expected a KML document root"));
    }
    let mut warnings=BTreeSet::from([
        "WGS 84 longitude and latitude only. kml_z records raw altitudes by part, ring and vertex. They are not verified elevations.".to_owned(),
        "Descriptions are inert text. Fixed KML colors are converted from ABGR. Lines use 0.75 pt per pixel. Points use 6 pt circles times scale.".to_owned(),
    ]);
    if assets > 0 {
        warnings.insert(format!(
            "Skipped {assets} embedded image assets. No archive asset is installed or opened."
        ));
    }
    let mut styles = BTreeMap::new();
    let mut ids = BTreeSet::new();
    let mut items = vec![];
    for node in doc.descendants().filter(Node::is_element) {
        check(stop)?;
        if let Some(message) = warning(node) {
            warnings.insert(message.to_owned());
        }
        if !supported(node) {
            continue;
        }
        if let Some(id) = node.attribute("id")
            && !ids.insert(id)
        {
            return Err(invalid("Repeated XML id in KML"));
        }
        if is(node, "Style")
            && let Some(id) = node.attribute("id")
        {
            styles.insert(id, style::parse(node, &mut warnings));
        }
        // Only direct children of Document/Folder/kml are vector data.
        // Do not traverse a NetworkLink update, description or balloon.
        if is(node, "Placemark")
            && node
                .ancestors()
                .skip(1)
                .take(14)
                .take_while(Node::is_element)
                .all(|parent| is(parent, "Folder") || is(parent, "Document") || is(parent, "kml"))
        {
            if items.len() >= 20_000 {
                return Err(invalid("KML exceeds 20,000 placemarks"));
            }
            items.push(node);
        }
    }
    let mut groups: BTreeMap<(Vec<KmlFolder>, Family), Table> = BTreeMap::new();
    let mut folder_cache = BTreeMap::new();
    let mut vertices = 200_000;
    let mut payload = 0;
    for (index, item) in items.into_iter().enumerate() {
        check(stop)?;
        let folders = folder_path(item, &mut folder_cache)?;
        let mut fields = attributes(item, index, &mut warnings)?;
        let path = folders
            .iter()
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>()
            .join(" / ");
        fields.insert("kml_folder".into(), path);
        let style = if let Some(inline) = child(item, "Style") {
            if fields.contains_key("kml_style") {
                warnings.insert(
                    "Inline styles take precedence over style references without merging.".into(),
                );
            }
            style::parse(inline, &mut warnings)
        } else if let Some(url) = fields.get("kml_style") {
            url.strip_prefix('#')
                .and_then(|id| styles.get(id))
                .cloned()
                .unwrap_or_else(|| {
                    warnings.insert(
                        "External or unresolved styles are disabled. Local defaults will be used."
                            .into(),
                    );
                    KmlStyle::default()
                })
        } else {
            KmlStyle::default()
        };
        let mut shapes = BTreeMap::new();
        geometry::collect(item, &mut shapes, &mut warnings, &mut vertices, 0)?;
        if shapes.len() > 1 {
            warnings.insert(
                "Mixed placemarks become one row per geometry family with the same original ID."
                    .into(),
            );
        }
        for (family, shape) in shapes {
            let mut attributes = fields.clone();
            let shape = shape.finish(family, &mut attributes)?;
            payload += shape.len()
                + attributes
                    .iter()
                    .map(|(k, v)| k.len() + v.len())
                    .sum::<usize>();
            if payload > 32 << 20 || attributes.len() > 256 {
                return Err(invalid("KML exceeds 32 MiB of features or 256 attributes"));
            }
            let group = groups
                .entry((folders.clone(), family))
                .or_insert_with(|| Table {
                    info: KmlInfo {
                        folders: folders.clone(),
                        family: family.title().into(),
                        style: style.clone(),
                        ignored_assets: assets,
                    },
                    rows: vec![],
                });
            if group.info.style != style {
                warnings.insert("Layers containing mixed styles use default symbols. Original style references are available in kml_style.".into());
                group.info.style = KmlStyle::default();
            }
            group.rows.push(Row {
                shape,
                fields: attributes,
            });
        }
        if groups.len() > 64 {
            return Err(invalid("Select a file with at most 64 KML layers"));
        }
    }
    if groups.is_empty() {
        return Err(invalid(
            "No supported KML placemarks. Models, tracks, tours, overlays and network references are not imported.",
        ));
    }
    let mut layers = vec![];
    for ((folders, family), table) in groups {
        let mut names: BTreeSet<_> = BASE.iter().map(|s| s.to_string()).collect();
        for row in &table.rows {
            names.extend(row.fields.keys().cloned());
            if names.len() > 256 {
                return Err(invalid("KML exceeds 256 fields in one layer"));
            }
        }
        let mut seen = BTreeSet::new();
        if names.iter().any(|s| !seen.insert(s.to_ascii_lowercase())) {
            return Err(invalid("Ambiguous case-insensitive ExtendedData names"));
        }
        let name = folders
            .iter()
            .map(|f| f.name.as_str())
            .chain([family.title()])
            .collect::<Vec<_>>()
            .join(" › ");
        let layer = LocalLayer {
            index: 0,
            name,
            driver: extension(path).to_uppercase(),
            rows: table.rows.len() as u64,
            geometry: Some(family.title().into()),
            crs: Some("EPSG:4326".into()),
            units: Some("degrees".into()),
            fields: names
                .into_iter()
                .map(|name| LocalField {
                    name,
                    source_type: "KML text".into(),
                    suggested: Some(FieldPolicy::Text),
                })
                .collect(),
            bands: vec![],
            warnings: warnings.iter().cloned().collect(),
            blocked: None,
        };
        layers.push((layer, Source::Kml(table)));
    }
    Ok(layers)
}

impl Table {
    pub(super) fn load(
        &self,
        db: &Database,
        table: &str,
        layer: &LocalLayer,
        choice: &LocalChoice,
        stop: &AtomicBool,
    ) -> Result<()> {
        use duckdb::types::Value;
        let cols = choice.columns(layer)?;
        let stage = format!("{table}_kml_stage");
        let stage_name = crate::quote_ident(&stage);
        let names = (0..cols.len()).map(|i| format!("c{i}")).collect::<Vec<_>>();
        let columns = names
            .iter()
            .map(|n| format!(",{n} VARCHAR"))
            .collect::<String>();
        db.execute_batch(&format!(
            "CREATE TABLE {stage_name} (shape VARCHAR{columns})"
        ))?;
        {
            let mut writer = db.conn().appender(&stage)?;
            for row in &self.rows {
                check(stop)?;
                let mut values = vec![Value::Text(row.shape.clone())];
                for (i, _) in &cols {
                    let name = &layer.fields[*i].name;
                    values.push(
                        row.fields
                            .get(name)
                            .cloned()
                            .map(Value::Text)
                            .unwrap_or(Value::Null),
                    );
                }
                writer.append_row(duckdb::appender_params_from_iter(values))?;
            }
            writer.flush()?;
        }
        db.local_project(
            table,
            choice,
            &names,
            &stage_name,
            "system.main.ST_GeomFromText(shape)",
        )?;
        db.execute_batch(&format!("DROP TABLE {stage_name}"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
