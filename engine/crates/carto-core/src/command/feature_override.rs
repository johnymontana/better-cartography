//! One feature's representation override as one undo step (#876): set,
//! replace or remove the override of one key in one scope of a vector
//! layer, with the key column the layer's overrides are keyed by. The
//! caller (`carto_session`'s `feature_override_*`) resolves the key and
//! checks the override before it executes the command.

use super::{ChangeFacet, ChangeSet, Command, CommandError, WriteTarget};
use crate::feature_override::{
    FeatureOverride, FeatureOverrideConflict, FeatureOverrides, FeatureScope, MAX_FEATURE_OVERRIDES,
};
use crate::project::{LayerId, LayerKind, Project};

/// Set (`next` `Some`) or remove (`None`) the override of `key` in `scope`
/// of vector layer `layer`. The layer's key column becomes `key_column`
/// while it has any override, `None` once it has none, so the document
/// holds no key column without overrides; revert puts the override and
/// the key column back exactly.
#[derive(Debug)]
pub struct SetFeatureOverride {
    pub layer: LayerId,
    pub scope: FeatureScope,
    pub key: String,
    pub next: Option<FeatureOverride>,
    pub key_column: Option<String>,
    reconcile_geometry: bool,
    previous_conflict: Option<(usize, FeatureOverrideConflict)>,
    /// The override and key column before `apply`, once applied.
    previous: Option<(Option<FeatureOverride>, Option<String>)>,
}

impl SetFeatureOverride {
    pub fn new(
        layer: LayerId,
        scope: FeatureScope,
        key: impl Into<String>,
        next: Option<FeatureOverride>,
        key_column: Option<String>,
    ) -> Self {
        SetFeatureOverride {
            layer,
            scope,
            key: key.into(),
            next,
            key_column,
            previous: None,
            reconcile_geometry: false,
            previous_conflict: None,
        }
    }

    /// Resolve only a changed-source path held at this key, in the same
    /// undo step as accepting replacement vertices against the current source.
    pub fn reconcile_geometry(mut self) -> Self {
        self.reconcile_geometry = true;
        self
    }
}

fn overrides_mut(
    project: &mut Project,
    id: LayerId,
) -> Result<&mut FeatureOverrides, CommandError> {
    let layer = project
        .layer_mut(id)
        .ok_or(CommandError::LayerNotFound(id))?;
    if !matches!(layer.kind, LayerKind::Vector { .. }) {
        return Err(CommandError::Other(format!(
            "layer “{}” is not a vector layer",
            layer.name
        )));
    }
    Ok(&mut layer.feature_overrides)
}

/// A key as one segment of a write path: itself when it is a plain
/// segment, else nothing (the scope's path covers it).
fn segment(key: &str) -> Option<&str> {
    let plain = !key.is_empty() && !key.contains('/') && key != "." && key != "..";
    plain.then_some(key)
}

impl Command for SetFeatureOverride {
    fn write_targets(&self) -> Vec<WriteTarget> {
        let scope = match self.scope {
            FeatureScope::Layer => "layer".to_string(),
            FeatureScope::Frame(id) => id.to_string(),
        };
        let path = match segment(&self.key) {
            Some(key) => format!("/feature_overrides/{scope}/{key}"),
            None => format!("/feature_overrides/{scope}"),
        };
        let mut targets = vec![WriteTarget {
            layer_id: Some(self.layer),
            path,
        }];
        if self.reconcile_geometry {
            targets.push(WriteTarget {
                layer_id: Some(self.layer),
                path: "/feature_overrides/conflicts".into(),
            });
        }
        WriteTarget::canonical(targets)
    }

    /// The layer's style (what the map view redraws), and for a frame's
    /// override the pages too, so the Layout canvas redraws.
    fn changes(&self) -> ChangeSet {
        let mut set = ChangeSet::layer(self.layer, ChangeFacet::Style);
        if let FeatureScope::Frame(_) = self.scope {
            set.document.insert(ChangeFacet::Page);
        }
        set
    }

    fn label(&self) -> String {
        match self.next {
            Some(_) => "Override feature".into(),
            None => "Reset feature".into(),
        }
    }

    /// Refused, with nothing changed, for an override that is not valid
    /// and for a new key on a layer that already holds
    /// [`MAX_FEATURE_OVERRIDES`], so no accepted edit leaves a document
    /// that cannot be saved.
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let extra = project
            .layer(self.layer)
            .map_or(0, crate::coverage::drawing_vertices);
        let overrides = overrides_mut(project, self.layer)?;
        let held = self
            .reconcile_geometry
            .then(|| overrides.held_geometry(self.scope, &self.key))
            .flatten();
        let remove_held = held.is_some_and(|c| !c.feature_override.has_appearance());
        if let Some(next) = &self.next {
            next.validate().map_err(CommandError::Other)?;
            if let Some(geometry) = &next.geometry {
                let old_count = overrides
                    .get(self.scope, &self.key)
                    .and_then(|o| o.geometry.as_ref())
                    .map_or(0, |g| g.path.vertex_count());
                let held_count = held
                    .and_then(|c| c.feature_override.geometry.as_ref())
                    .map_or(0, |g| g.path.vertex_count());
                overrides
                    .validate_geometry_capacity(
                        old_count + held_count,
                        geometry.path.vertex_count() + extra,
                    )
                    .map_err(CommandError::Other)?;
            }

            if overrides.get(self.scope, &self.key).is_none()
                && overrides.len() - usize::from(remove_held) >= MAX_FEATURE_OVERRIDES
            {
                return Err(CommandError::Other(format!(
                    "a layer holds at most {MAX_FEATURE_OVERRIDES} feature overrides"
                )));
            }
        }
        if held.is_some() {
            let i = overrides
                .conflict_index(self.scope, &self.key)
                .expect("looked up this conflict");
            let previous = if remove_held {
                overrides.conflicts.remove(i)
            } else {
                let previous = overrides.conflicts[i].clone();
                overrides.conflicts[i].feature_override.geometry = None;
                previous
            };
            self.previous_conflict = Some((i, previous));
        }
        let previous = overrides.set(self.scope, &self.key, self.next.clone());
        let column = if overrides.is_empty() {
            None
        } else {
            self.key_column.clone()
        };
        let previous_column = std::mem::replace(&mut overrides.key_column, column);
        self.previous = Some((previous, previous_column));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let overrides = overrides_mut(project, self.layer)?;
        if let Some((previous, column)) = self.previous.take() {
            overrides.set(self.scope, &self.key, previous);
            overrides.key_column = column;
            if let Some((i, held)) = self.previous_conflict.take() {
                if overrides.conflict(self.scope, &self.key).is_some() {
                    overrides.conflicts[i] = held;
                } else {
                    overrides.conflicts.insert(i, held);
                }
            }
        }
        Ok(())
    }
}

/// A manual drawing belongs to a particular reviewed coverage generation.
/// Swap one key on apply/revert. A failed validation restores both sides.
#[derive(Debug)]
pub struct SwapCoverageDrawing {
    pub layer: LayerId,
    pub table: String,
    pub key: String,
    pub value: Option<crate::feature_override::GeometryOverride>,
    pub resetting: bool,
}
impl SwapCoverageDrawing {
    fn swap(&mut self, layer: &mut crate::Layer) -> Result<(), CommandError> {
        let variant = layer
            .coverage
            .iter_mut()
            .find(|v| v.table == self.table)
            .ok_or_else(|| {
                CommandError::Other("The selected scale representation was replaced.".into())
            })?;
        self.value = match self.value.take() {
            Some(next) => variant.drawings.insert(self.key.clone(), next),
            None => variant.drawings.remove(&self.key),
        };
        Ok(())
    }
}
impl Command for SwapCoverageDrawing {
    fn write_targets(&self) -> Vec<WriteTarget> {
        vec![WriteTarget {
            layer_id: Some(self.layer),
            path: "/coverage".into(),
        }]
    }
    fn changes(&self) -> ChangeSet {
        let mut set = ChangeSet::layer(self.layer, ChangeFacet::Style);
        set.document.insert(ChangeFacet::Page);
        set
    }
    fn label(&self) -> String {
        if self.resetting {
            "Reset scale drawing"
        } else {
            "Move scale anchor"
        }
        .into()
    }
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let layer = project
            .layer_mut(self.layer)
            .ok_or(CommandError::LayerNotFound(self.layer))?;
        self.swap(layer)?;
        if let Err(error) = crate::coverage::validate_layer(layer) {
            self.swap(layer)?;
            return Err(CommandError::Other(error));
        }
        Ok(())
    }
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.swap(
            project
                .layer_mut(self.layer)
                .ok_or(CommandError::LayerNotFound(self.layer))?,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::ArtId;
    use crate::command::History;
    use crate::project::{Layer, VectorSource};
    use crate::style::Color;
    use crate::{Crs, VectorStyle};

    fn content(p: &Project) -> Project {
        Project {
            revision: 0,
            ..p.clone()
        }
    }

    fn sample() -> (Project, LayerId) {
        let layer = Layer::vector(
            "Countries",
            VectorSource::Table {
                table: "countries".into(),
                geometry_column: "geom".into(),
                crs: Crs::default(),
                derived: None,
            },
            VectorStyle::default(),
        );
        let id = layer.id;
        let mut p = Project::new("Overrides");
        p.layers.push(Layer::group("Group", vec![layer]));
        (p, id)
    }

    fn red() -> FeatureOverride {
        FeatureOverride {
            fill: Some(Color::rgb(0xcc, 0, 0)),
            ..FeatureOverride::default()
        }
    }

    /// Set, replace and remove are each one step whose undo restores the
    /// project exactly (key column included) and whose redo repeats it.
    #[test]
    fn set_replace_and_remove_undo_and_redo_exactly() {
        let (mut p, id) = sample();
        let frame = ArtId::new();
        let mut h = History::new();
        let mut states = vec![content(&p)];
        let steps: Vec<Box<dyn Command>> = vec![
            Box::new(SetFeatureOverride::new(
                id,
                FeatureScope::Layer,
                "1159320379",
                Some(red()),
                Some("NE_ID".into()),
            )),
            Box::new(SetFeatureOverride::new(
                id,
                FeatureScope::Frame(frame),
                "1159320379",
                Some(FeatureOverride {
                    offset_pt: Some([3.0, -2.0]),
                    ..FeatureOverride::default()
                }),
                Some("NE_ID".into()),
            )),
            Box::new(SetFeatureOverride::new(
                id,
                FeatureScope::Layer,
                "1159320379",
                None,
                Some("NE_ID".into()),
            )),
            Box::new(SetFeatureOverride::new(
                id,
                FeatureScope::Frame(frame),
                "1159320379",
                None,
                Some("NE_ID".into()),
            )),
        ];
        for step in steps {
            h.execute(&mut p, step).unwrap();
            states.push(content(&p));
        }
        let o = &p.layer(id).unwrap().feature_overrides;
        assert!(o.is_empty());
        assert_eq!(o.key_column, None, "no key column without overrides");
        assert_eq!(o, &FeatureOverrides::default());
        for want in states.iter().rev().skip(1) {
            h.undo(&mut p).unwrap();
            assert_eq!(&content(&p), want);
        }
        for want in states.iter().skip(1) {
            h.redo(&mut p).unwrap();
            assert_eq!(&content(&p), want);
        }
        assert_eq!(
            states[1].layer(id).unwrap().feature_overrides.layer.len(),
            1
        );
        assert_eq!(
            states[1]
                .layer(id)
                .unwrap()
                .feature_overrides
                .key_column
                .as_deref(),
            Some("NE_ID")
        );
    }

    #[test]
    fn changes_name_the_layer_style_and_frame_scope_the_pages() {
        let (mut p, id) = sample();
        let mut cmd =
            SetFeatureOverride::new(id, FeatureScope::Frame(ArtId::new()), "a/b", None, None);
        assert!(cmd.changes().document.contains(&ChangeFacet::Page));
        assert_eq!(cmd.write_targets()[0].path.matches('/').count(), 2);
        let layer = SetFeatureOverride::new(id, FeatureScope::Layer, "7", Some(red()), None);
        assert_eq!(layer.write_targets()[0].path, "/feature_overrides/layer/7");
        assert_eq!(
            layer.changes(),
            ChangeSet::layer(id, ChangeFacet::Style),
            "a layer-wide override does not touch pages"
        );
        cmd.apply(&mut p).unwrap();
        // A group is no vector layer.
        let group = p.layers[0].id;
        let mut bad = SetFeatureOverride::new(group, FeatureScope::Layer, "1", Some(red()), None);
        assert!(bad.apply(&mut p).is_err());
    }

    /// At the cap a new key is refused with nothing changed; an existing
    /// key may still be replaced or removed, and an invalid override is
    /// refused too.
    #[test]
    fn a_full_layer_refuses_a_new_key_and_an_invalid_override_is_refused() {
        let (mut p, id) = sample();
        let o = &mut p.layer_mut(id).unwrap().feature_overrides;
        for i in 0..MAX_FEATURE_OVERRIDES {
            o.layer.insert(i.to_string(), red());
        }
        let before = p.clone();
        let mut new = SetFeatureOverride::new(
            id,
            FeatureScope::Frame(ArtId::new()),
            "0",
            Some(red()),
            None,
        );
        let e = new.apply(&mut p).unwrap_err();
        assert!(e.to_string().contains("at most 10000"), "{e}");
        assert_eq!(p, before);
        let mut bad = SetFeatureOverride::new(
            id,
            FeatureScope::Layer,
            "1",
            Some(FeatureOverride {
                offset_pt: Some([f64::NAN, 0.0]),
                ..FeatureOverride::default()
            }),
            None,
        );
        assert!(bad.apply(&mut p).is_err());
        assert_eq!(p, before);
        let black = FeatureOverride {
            fill: Some(Color::BLACK),
            ..FeatureOverride::default()
        };
        SetFeatureOverride::new(id, FeatureScope::Layer, "1", Some(black), None)
            .apply(&mut p)
            .unwrap();
        SetFeatureOverride::new(id, FeatureScope::Layer, "2", None, None)
            .apply(&mut p)
            .unwrap();
        assert_eq!(
            p.layer(id).unwrap().feature_overrides.len(),
            MAX_FEATURE_OVERRIDES - 1
        );
    }
}
