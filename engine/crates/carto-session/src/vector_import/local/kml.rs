//! Keep each KML version in its own group. A refresh never rewrites tables
//! or retargets earlier edits to new features sharing a display name.
use super::*;
use carto_core::{
    LayerId, LayerKind, VectorStyle,
    style::{SimpleStyle, SymbolLayer},
};
use carto_data::local::{KmlBatch, KmlInfo, KmlRefresh, KmlSaved};
use std::collections::BTreeMap;

#[derive(Default)]
struct Folder {
    children: BTreeMap<u32, (String, Folder)>,
    layers: Vec<Layer>,
}

impl Folder {
    fn layers(mut self) -> Vec<Layer> {
        self.layers.extend(
            self.children
                .into_values()
                .map(|(name, children)| Layer::group(name, children.layers())),
        );
        self.layers
    }
}

fn style(info: &KmlInfo) -> VectorStyle {
    let mut result = match info.family.as_str() {
        "Points" => VectorStyle::default_point(),
        "Lines" => VectorStyle::default_line(),
        _ => VectorStyle::default_polygon(),
    };
    let point = info.family == "Points";
    result.set_simple_style(&SimpleStyle {
        fill: if point {
            info.style.point
        } else if info.family == "Polygons" {
            info.style.fill
        } else {
            None
        },
        stroke: if point { None } else { info.style.line },
        stroke_width: if point { None } else { info.style.width_pt },
    });
    if let Some(size) = info.style.diameter_pt {
        for symbol in &mut result.rules[0].symbol.layers {
            if let SymbolLayer::Marker(marker) = symbol {
                marker.size = size.into();
            }
        }
    }
    result
}

fn invalid(reason: impl Into<String>) -> SessionError {
    SessionError::Other(reason.into())
}

impl Plan<'_> {
    pub(in crate::vector_import) fn assemble_kml(
        &self,
        name: String,
        layers: Vec<Layer>,
    ) -> Result<Layer, SessionError> {
        let info = self
            .file
            .report
            .kml
            .as_ref()
            .ok_or_else(|| invalid("No KML mapping"))?;
        let mut root = Layer::group(name, vec![]);
        let mut batch = Layer::group(
            format!(
                "KML · {}",
                self.selection.digest.chars().take(12).collect::<String>()
            ),
            vec![],
        );
        let target = KmlRefresh {
            group: self
                .selection
                .refresh
                .as_ref()
                .map_or_else(|| root.id.to_string(), |v| v.group.clone()),
            batch: batch.id.to_string(),
            digest: self.selection.digest.clone(),
        };
        let mut forest = Folder::default();
        for (mut layer, choice) in layers.into_iter().zip(&self.selection.layers) {
            let mapping = &info[choice.index as usize];
            let source = self.file.layer(choice)?;
            let LayerKind::Vector { style: symbol, .. } = &mut layer.kind else {
                return Err(invalid("Expected a KML vector layer"));
            };
            *symbol = style(mapping);
            layer.name = mapping.family.clone();
            let Some(LayerSource::LocalFileV1 { selection, .. }) = &mut layer.source else {
                return Err(invalid("Missing KML source"));
            };
            let saved = KmlSaved {
                mapping: mapping.clone(),
                choice: choice.clone(),
                rows: source.rows,
                warnings: source.warnings.clone(),
            };
            *selection = serde_json::json!({"kml":saved,"target":target});
            let mut folder = &mut forest;
            for part in &mapping.folders {
                folder = &mut folder
                    .children
                    .entry(part.ordinal)
                    .or_insert_with(|| (part.name.clone(), Folder::default()))
                    .1;
            }
            folder.layers.push(layer);
        }
        *batch.children_mut().expect("version group") = forest.layers();
        if self.selection.refresh.is_some() {
            Ok(batch)
        } else {
            root.children_mut().expect("import group").push(batch);
            Ok(root)
        }
    }
}

fn collect(
    layer: &Layer,
    group: &Layer,
    batch: &Layer,
    current: &mut Option<KmlBatch>,
) -> Option<()> {
    if let Some(children) = layer.children() {
        if children.is_empty() {
            return None;
        }
        for child in children {
            collect(child, group, batch, current)?;
        }
        return Some(());
    }
    let LayerSource::LocalFileV1 {
        file,
        driver,
        sha256,
        selection,
        ..
    } = layer.source.as_ref()?
    else {
        return None;
    };
    if !matches!(driver.as_str(), "KML" | "KMZ") {
        return None;
    }
    let target: KmlRefresh = serde_json::from_value(selection.get("target")?.clone()).ok()?;
    if target.batch != batch.id.to_string()
        || target.group != group.id.to_string()
        || target.digest != *sha256
    {
        return None;
    }
    let info = current.get_or_insert_with(|| KmlBatch {
        target: target.clone(),
        name: group.name.clone(),
        file: file.clone(),
        layers: vec![],
    });
    if info.target != target {
        return None;
    }
    info.layers
        .push(serde_json::from_value(selection.get("kml")?.clone()).ok()?);
    Some(())
}

impl Session {
    /// Only a complete, unambiguous first snapshot group can be refreshed.
    pub fn kml_imports(&self) -> Vec<KmlBatch> {
        fn visit(layer: &Layer, out: &mut Vec<KmlBatch>) {
            if let Some(children) = layer.children() {
                if let Some(batch) = children.first()
                    && batch.children().is_some()
                {
                    let mut current = None;
                    if collect(batch, layer, batch, &mut current).is_some()
                        && let Some(saved) = current
                    {
                        out.push(saved);
                        return;
                    }
                }
                for child in children {
                    visit(child, out);
                }
            }
        }
        let mut result = vec![];
        for layer in &self.project.layers {
            visit(layer, &mut result);
        }
        result
    }

    pub(in crate::vector_import) fn kml_refresh_target(
        &self,
        target: &KmlRefresh,
    ) -> Result<(LayerId, LayerId), SessionError> {
        if !self
            .kml_imports()
            .iter()
            .any(|entry| entry.target == *target)
        {
            return Err(invalid(
                "The KML source group changed. Inspect it again or import a separate copy.",
            ));
        }
        let group = target
            .group
            .parse()
            .map_err(|_| invalid("Invalid KML group"))?;
        let batch = target
            .batch
            .parse()
            .map_err(|_| invalid("Invalid KML version"))?;
        self.check_unlocked_within(batch)?;
        if self.active_agent_run().is_some() && self.assistant_protection_holder(batch).is_some() {
            return Err(invalid(
                "Refresh assistant-protected KML groups in the native inspector.",
            ));
        }
        Ok((group, batch))
    }
}
