//! Frame overrides (#859): per-frame layer visibility and label
//! suppression on top of the project's shared layers. A map frame's view
//! keeps them in [`FrameView::overrides`](super::FrameView::overrides),
//! keyed by layer id, so the difference between one frame and the shared
//! layers is explicit, listed and undoable (`SetFrameOverride`), and a
//! frame without any is exactly what it was before (#844, #850): an empty
//! map is not written.
//!
//! A frame's scene is built from the project with its overrides applied
//! ([`apply_overrides`]): `visible` replaces the layer's own visibility (a
//! hidden group hides its children, as in the map view), and `labels:
//! false` takes every label symbol layer out of the layer's style, and out
//! of every layer inside it for a group, so the label pass places nothing
//! for it. An explicit `labels` on a layer inside a group wins over the
//! group's. `labels: true` adds no label a style does not have. An
//! override whose layer is gone is skipped, and reported, never an error.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::project::{Layer, LayerId, LayerKind, Project};
use crate::style::{SymbolLayer, VectorStyle};

/// How one layer differs in one frame from the shared layers; absent
/// fields follow the shared layer.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct FrameLayerOverride {
    /// Show (`true`) or hide (`false`) the layer in this frame whatever its
    /// shared visibility; a hidden group hides the layers inside it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
    /// `false` places none of the layer's labels in this frame (and none of
    /// the labels of the layers inside a group); `true` keeps the style's
    /// labels, which wins over a group's `false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub labels: Option<bool>,
}

impl FrameLayerOverride {
    /// Whether it changes nothing: neither field is set.
    pub fn is_empty(&self) -> bool {
        self.visible.is_none() && self.labels.is_none()
    }
}

/// Whether `style` has a label symbol layer in any rule.
pub fn style_has_labels(style: &VectorStyle) -> bool {
    style.rules.iter().any(|rule| {
        rule.symbol
            .layers
            .iter()
            .any(|l| matches!(l, SymbolLayer::Label(_)))
    })
}

/// Whether `layer` places labels: a vector layer whose style has a label
/// symbol layer, or a group with such a layer inside it.
pub fn layer_has_labels(layer: &Layer) -> bool {
    match &layer.kind {
        LayerKind::Vector { style, .. } => style_has_labels(style),
        LayerKind::Group { children } => children.iter().any(layer_has_labels),
        LayerKind::Raster { .. } | LayerKind::Terrain { .. } => false,
    }
}

/// `project` with `overrides` applied to its layers (see the module
/// documentation). Returns the ids of overrides whose layer is not in the
/// project, which are skipped. The map view, pages and everything else are
/// left as they are.
pub fn apply_overrides(
    project: &mut Project,
    overrides: &BTreeMap<LayerId, FrameLayerOverride>,
) -> Vec<LayerId> {
    fn walk(
        layers: &mut [Layer],
        overrides: &BTreeMap<LayerId, FrameLayerOverride>,
        labels: bool,
        seen: &mut usize,
    ) {
        for layer in layers {
            let own = overrides.get(&layer.id);
            if own.is_some() {
                *seen += 1;
            }
            if let Some(visible) = own.and_then(|o| o.visible) {
                layer.visible = visible;
            }
            let labels = own.and_then(|o| o.labels).unwrap_or(labels);
            match &mut layer.kind {
                LayerKind::Vector { style, .. } if !labels => {
                    for rule in &mut style.rules {
                        rule.symbol
                            .layers
                            .retain(|l| !matches!(l, SymbolLayer::Label(_)));
                    }
                }
                LayerKind::Group { children } => walk(children, overrides, labels, seen),
                _ => {}
            }
        }
    }
    if overrides.is_empty() {
        return Vec::new();
    }
    let mut seen = 0;
    walk(&mut project.layers, overrides, true, &mut seen);
    if seen == overrides.len() {
        return Vec::new();
    }
    overrides
        .keys()
        .filter(|id| project.layer(**id).is_none())
        .copied()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::Crs;
    use crate::project::VectorSource;

    fn vector(name: &str, style: &str) -> Layer {
        Layer::vector(
            name,
            VectorSource::Table {
                table: name.into(),
                geometry_column: "geom".into(),
                crs: Crs::WGS84,
                derived: None,
            },
            VectorStyle::from_json(style).unwrap(),
        )
    }

    const LABELLED: &str = r##"{"rules": [{"name": "a", "symbol": {"layers": [
      {"type": "marker", "shape": "circle", "size": 4, "fill": "#e53935"},
      {"type": "label", "text": {"sql": "name"}, "size": 9}]}},
      {"name": "b", "symbol": {"layers": [{"type": "label", "text": {"sql": "name"}}]}}]}"##;

    fn labels(layer: &Layer) -> usize {
        let LayerKind::Vector { style, .. } = &layer.kind else {
            panic!()
        };
        style
            .rules
            .iter()
            .flat_map(|r| &r.symbol.layers)
            .filter(|l| matches!(l, SymbolLayer::Label(_)))
            .count()
    }

    fn project() -> (Project, [LayerId; 4]) {
        let mut p = Project::new("P");
        let peaks = vector("peaks", LABELLED);
        let towns = vector("towns", LABELLED);
        let lakes = vector(
            "lakes",
            r##"{"rules": [{"name": "l", "symbol": {"layers": [{"type": "fill", "color": "#9cf"}]}}]}"##,
        );
        let group = Layer::group("places", vec![towns]);
        let ids = [
            peaks.id,
            group.id,
            group.children().unwrap()[0].id,
            lakes.id,
        ];
        p.layers = vec![peaks, group, lakes];
        (p, ids)
    }

    #[test]
    fn an_empty_override_map_writes_nothing_and_round_trips() {
        let o = FrameLayerOverride {
            visible: Some(false),
            labels: None,
        };
        assert_eq!(
            serde_json::to_value(o).unwrap(),
            serde_json::json!({"visible": false})
        );
        assert!(FrameLayerOverride::default().is_empty() && !o.is_empty());
        assert_eq!(
            serde_json::from_value::<FrameLayerOverride>(serde_json::json!({})).unwrap(),
            FrameLayerOverride::default()
        );
        assert!(
            serde_json::from_value::<FrameLayerOverride>(serde_json::json!({"hidden": true}))
                .is_err()
        );
    }

    /// An empty map leaves a frame's JSON byte-identical to #850's; a
    /// non-empty one round-trips, keyed by layer id in a stable order.
    #[test]
    fn a_frame_view_writes_its_overrides_only_when_it_has_some() {
        use crate::art::FrameView;
        let plain = FrameView::fixed([1.0, 2.0], 5000.0);
        let text = serde_json::to_string(&plain).unwrap();
        assert_eq!(
            text,
            r#"{"center":[1.0,2.0],"scale_denominator":5000.0,"rotation_deg":0.0}"#
        );
        assert_eq!(serde_json::from_str::<FrameView>(&text).unwrap(), plain);
        let (a, b) = (LayerId::new(), LayerId::new());
        let mut view = plain.clone();
        view.overrides.insert(
            b,
            FrameLayerOverride {
                visible: None,
                labels: Some(false),
            },
        );
        view.overrides.insert(
            a,
            FrameLayerOverride {
                visible: Some(false),
                labels: None,
            },
        );
        let text = serde_json::to_string(&view).unwrap();
        assert_eq!(serde_json::from_str::<FrameView>(&text).unwrap(), view);
        let (first, second) = if a < b { (a, b) } else { (b, a) };
        assert!(
            text.find(&first.to_string()).unwrap() < text.find(&second.to_string()).unwrap(),
            "{text}"
        );
        assert_eq!(serde_json::to_string(&view.clone()).unwrap(), text);
    }

    #[test]
    fn overrides_hide_layers_and_strip_labels_and_groups_reach_their_children() {
        let (base, [peaks, group, towns, lakes]) = project();
        assert!(layer_has_labels(base.layer(peaks).unwrap()));
        assert!(layer_has_labels(base.layer(group).unwrap()));
        assert!(!layer_has_labels(base.layer(lakes).unwrap()));

        // Nothing to apply: the project is unchanged.
        let mut p = base.clone();
        assert!(apply_overrides(&mut p, &BTreeMap::new()).is_empty());
        assert_eq!(p, base);

        // A hidden layer and a layer without labels.
        let mut p = base.clone();
        let overrides = BTreeMap::from([
            (
                lakes,
                FrameLayerOverride {
                    visible: Some(false),
                    labels: None,
                },
            ),
            (
                peaks,
                FrameLayerOverride {
                    visible: None,
                    labels: Some(false),
                },
            ),
        ]);
        assert!(apply_overrides(&mut p, &overrides).is_empty());
        assert!(!p.layer(lakes).unwrap().visible);
        assert_eq!(labels(p.layer(peaks).unwrap()), 0);
        assert_eq!(labels(p.layer(towns).unwrap()), 2, "untouched");
        // Only the labels went: the marker stays.
        let LayerKind::Vector { style, .. } = &p.layer(peaks).unwrap().kind else {
            panic!()
        };
        assert_eq!(style.rules[0].symbol.layers.len(), 1);
        assert_eq!(style.rules.len(), 2, "rules are kept");

        // A group's labels: false reaches its children; a child's own
        // labels: true wins.
        let mut p = base.clone();
        let mut overrides = BTreeMap::from([(
            group,
            FrameLayerOverride {
                visible: None,
                labels: Some(false),
            },
        )]);
        apply_overrides(&mut p, &overrides);
        assert_eq!(labels(p.layer(towns).unwrap()), 0);
        overrides.insert(
            towns,
            FrameLayerOverride {
                visible: None,
                labels: Some(true),
            },
        );
        let mut p = base.clone();
        apply_overrides(&mut p, &overrides);
        assert_eq!(labels(p.layer(towns).unwrap()), 2);

        // visible: true shows a layer the shared layers hide.
        let mut hidden = base.clone();
        hidden.layer_mut(peaks).unwrap().visible = false;
        apply_overrides(
            &mut hidden,
            &BTreeMap::from([(
                peaks,
                FrameLayerOverride {
                    visible: Some(true),
                    labels: None,
                },
            )]),
        );
        assert!(hidden.layer(peaks).unwrap().visible);
    }

    #[test]
    fn an_override_of_a_layer_that_is_gone_is_skipped_and_reported() {
        let (base, [peaks, ..]) = project();
        let gone = LayerId::new();
        let mut p = base.clone();
        let missing = apply_overrides(
            &mut p,
            &BTreeMap::from([
                (
                    gone,
                    FrameLayerOverride {
                        visible: Some(false),
                        labels: None,
                    },
                ),
                (
                    peaks,
                    FrameLayerOverride {
                        visible: Some(false),
                        labels: None,
                    },
                ),
            ]),
        );
        assert_eq!(missing, [gone]);
        assert!(!p.layer(peaks).unwrap().visible, "the rest still apply");
    }
}
