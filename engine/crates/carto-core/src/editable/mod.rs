//! Reviewed edits in the geographic layer's native CRS. The document points
//! at an immutable local generation. No action addresses a provider or uses
//! a view transform, drawing displacement or a physical row position.
mod geometry;
mod movement;
pub use geometry::{Geometry, Position, Vertex};
pub use movement::*;

use crate::{DocumentId, LayerId, derived::DerivedColumn};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const FEATURE: &str = "bc_feature_id";
pub const PARENTS: &str = "bc_parents";
pub const SOURCES: &str = "bc_sources";
pub const MAX_FEATURES: usize = 2048;
pub const MAX_BYTES: usize = 4 << 20;
pub type Attributes = BTreeMap<String, Option<String>>;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Feature {
    /// Local UUID. Never a provider key, row number or drawing index.
    pub id: String,
    pub parents: BTreeSet<String>,
    pub sources: BTreeSet<String>,
    pub geometry: Geometry,
    /// Exact text representations of the original scalar column types.
    pub attributes: Attributes,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Edit {
    /// The only action whose target is an acquired layer.
    Fork {
        name: String,
        key_column: String,
    },
    Adjust {
        change: Adjustment,
    },
    Resolve {
        key: String,
        choice: Resolution,
    },
    Create {
        geometry: Geometry,
        attributes: Attributes,
    },
    Delete {
        id: String,
    },
    SetAttributes {
        id: String,
        values: Attributes,
    },
    AddVertex {
        id: String,
        after: Vertex,
        position: Position,
    },
    MoveVertex {
        id: String,
        at: Vertex,
        position: Position,
    },
    RemoveVertex {
        id: String,
        at: Vertex,
    },
    /// At an existing interior vertex of a single line. Both outputs inherit
    /// all attributes and receive fresh IDs with one common parent.
    Split {
        id: String,
        vertex: usize,
    },
    /// Two features of one family. Every differing column requires a value
    /// (including an explicit null). GEOS computes the topological union.
    Merge {
        left: String,
        right: String,
        resolve: Attributes,
    },
    AddRing {
        id: String,
        part: usize,
        ring: Vec<Position>,
    },
    RemoveRing {
        id: String,
        part: usize,
        ring: usize,
    },
    AddPart {
        id: String,
        geometry: Geometry,
    },
    RemovePart {
        id: String,
        part: usize,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditRequest {
    pub expected_revision: u64,
    pub edit: Edit,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditReview {
    pub document_id: DocumentId,
    pub layer_id: LayerId,
    pub request: EditRequest,
    pub nonce: LayerId,
    pub fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditPreview {
    pub review: EditReview,
    pub result_layer_id: LayerId,
    pub crs: String,
    pub before: Vec<Feature>,
    pub after: Vec<Feature>,
    pub rows: usize,
    pub adjustment: Option<AdjustmentResult>,
    pub resolution: Option<Difference>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Resolution {
    KeepLocal,
    UseIncoming,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RefreshState {
    IncomingAdded,
    IncomingRemoved,
    IncomingChanged,
    Conflict,
    SameChange,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Incoming {
    pub key: String,
    pub geometry: Geometry,
    pub attributes: Attributes,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Difference {
    pub key: String,
    pub state: RefreshState,
    pub base: Option<Feature>,
    /// Look up these local descendants in the same inspection's features.
    pub local_ids: Vec<String>,
    pub incoming: Option<Incoming>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditInspection {
    pub revision: u64,
    pub layer_id: LayerId,
    pub source: LayerId,
    pub crs: String,
    pub key_column: String,
    pub columns: Vec<DerivedColumn>,
    pub family: String,
    pub surface: Option<Surface>,
    pub canvas_error: Option<String>,
    pub units: String,
    pub metres_per_unit: Option<f64>,
    pub render_ids: BTreeMap<String, i64>,
    pub base_snapshot: String,
    pub features: Vec<Feature>,
    pub differences: Vec<Difference>,
    /// An absent source or incompatible incoming snapshot never prevents
    /// inspection of the local generation.
    pub incoming_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditResult {
    pub layer_id: LayerId,
    pub revision: u64,
    pub feature_ids: Vec<String>,
}

#[derive(JsonSchema)]
pub struct EditSchema {
    pub request: EditRequest,
    pub inspection: EditInspection,
    pub preview: EditPreview,
    pub result: EditResult,
}

/// Only differing incoming rows need discussion. A local deletion, split,
/// merge, or adjustment to any field is a change, including geometry alone.
pub fn compare(base: Vec<Feature>, local: &[Feature], incoming: Vec<Incoming>) -> Vec<Difference> {
    compare_after_review(base, local, incoming, &BTreeMap::new())
}

/// Also inspect previously reviewed source keys, even when an addition was
/// subsequently removed or a value was restored to its original state. The
/// session filters only the matching incoming digest.
pub fn compare_after_review(
    base: Vec<Feature>,
    local: &[Feature],
    incoming: Vec<Incoming>,
    decisions: &BTreeMap<String, String>,
) -> Vec<Difference> {
    let mut pending: BTreeSet<_> = decisions.keys().cloned().collect();
    let mut current: BTreeMap<_, _> = incoming.into_iter().map(|v| (v.key.clone(), v)).collect();
    let mut report = vec![];
    for original in base {
        let Some(key) = original.sources.first().cloned() else {
            continue;
        };
        let new = current.remove(&key);
        let same = |feature: &Feature| {
            new.as_ref().is_some_and(|n| {
                n.geometry == feature.geometry && n.attributes == feature.attributes
            })
        };
        if !pending.remove(&key) && same(&original) {
            continue;
        }
        let descendants: Vec<_> = local.iter().filter(|f| f.sources.contains(&key)).collect();
        let state = match descendants.as_slice() {
            [only] if **only == original => {
                if new.is_none() {
                    RefreshState::IncomingRemoved
                } else {
                    RefreshState::IncomingChanged
                }
            }
            [only] if only.id == original.id && same(only) => RefreshState::SameChange,
            [] if new.is_none() => RefreshState::SameChange,
            _ => RefreshState::Conflict,
        };
        report.push(Difference {
            key,
            state,
            base: Some(original),
            local_ids: descendants.iter().map(|f| f.id.clone()).collect(),
            incoming: new,
        });
    }
    pending.extend(current.keys().cloned());
    for key in pending {
        let incoming = current.remove(&key);
        let local_ids: Vec<_> = local
            .iter()
            .filter(|f| f.sources.contains(&key))
            .map(|f| f.id.clone())
            .collect();
        let state = if decisions.contains_key(&key) {
            RefreshState::Conflict
        } else {
            RefreshState::IncomingAdded
        };
        report.push(Difference {
            key,
            state,
            base: None,
            local_ids,
            incoming,
        });
    }
    report.sort_by(|a, b| a.key.cmp(&b.key));
    report
}

pub struct Delta {
    pub before: Vec<Feature>,
    pub after: Vec<Feature>,
}

impl Difference {
    /// Only one-to-one edits can accept a source value without discarding a
    /// descendant or a second source lineage. Other cases can be kept locally.
    pub fn resolve(
        &self,
        choice: &Resolution,
        features: &[Feature],
        fresh: String,
    ) -> Result<Delta, String> {
        if *choice == Resolution::KeepLocal {
            return Ok(Delta {
                before: vec![],
                after: vec![],
            });
        }
        let before: Vec<_> = features
            .iter()
            .filter(|f| f.sources.contains(&self.key))
            .cloned()
            .collect();
        if before.len() > 1
            || before
                .iter()
                .any(|f| f.sources.len() != 1 || !f.parents.is_empty())
        {
            return Err("A split or merged feature cannot be replaced automatically. Review its descendants and keep the local result.".into());
        }
        let mut after = vec![];
        if let Some(value) = &self.incoming {
            value.geometry.validate()?;
            after.push(Feature {
                id: before.first().map(|f| f.id.clone()).unwrap_or(fresh),
                geometry: value.geometry.clone(),
                attributes: value.attributes.clone(),
                parents: BTreeSet::new(),
                sources: [self.key.clone()].into(),
            });
        }
        Ok(Delta { before, after })
    }
}

impl Edit {
    pub fn plan(
        &self,
        features: &[Feature],
        fresh: impl Fn(usize) -> String,
        union: impl FnOnce(&str, &str) -> Result<Geometry, String>,
    ) -> Result<Delta, String> {
        let get = |id: &str| {
            features
                .iter()
                .find(|f| f.id == id)
                .cloned()
                .ok_or_else(|| format!("Unknown local feature {id}."))
        };
        let mut before = vec![];
        let mut after = vec![];
        match self {
            Self::Adjust { .. } | Self::Resolve { .. } => {
                return Err("This action requires current session context.".into());
            }
            Self::Fork { .. } => return Err("Fork an imported source before editing.".into()),
            Self::Create {
                geometry,
                attributes,
            } => after.push(Feature {
                id: fresh(0),
                geometry: geometry.clone(),
                attributes: attributes.clone(),
                parents: BTreeSet::new(),
                sources: BTreeSet::new(),
            }),
            Self::Delete { id } => before.push(get(id)?),
            Self::Split { id, vertex } => {
                let old = get(id)?;
                let Geometry::LineString(path) = &old.geometry else {
                    return Err("Split a single line at an interior vertex.".into());
                };
                if *vertex == 0 || *vertex >= path.len().saturating_sub(1) {
                    return Err("Select an interior line vertex.".into());
                }
                for (i, points) in [&path[..=*vertex], &path[*vertex..]]
                    .into_iter()
                    .enumerate()
                {
                    after.push(Feature {
                        id: fresh(i),
                        parents: BTreeSet::from([id.clone()]),
                        geometry: Geometry::LineString(points.to_vec()),
                        ..old.clone()
                    });
                }
                before.push(old);
            }
            Self::Merge {
                left,
                right,
                resolve,
            } => {
                let (a, b) = (get(left)?, get(right)?);
                if left == right || a.geometry.family() != b.geometry.family() {
                    return Err("Choose two distinct features of one geometry family.".into());
                }
                let differences: BTreeSet<_> = a
                    .attributes
                    .iter()
                    .filter(|(k, v)| b.attributes.get(*k) != Some(*v))
                    .map(|(k, _)| k)
                    .collect();
                if differences != resolve.keys().collect() {
                    return Err(format!(
                        "Resolve exactly the differing attributes: {differences:?}"
                    ));
                }
                let mut attributes = a.attributes.clone();
                attributes.extend(resolve.clone());
                after.push(Feature {
                    id: fresh(0),
                    geometry: union(left, right)?,
                    attributes,
                    parents: BTreeSet::from([left.clone(), right.clone()]),
                    sources: a.sources.union(&b.sources).cloned().collect(),
                });
                before.extend([a, b]);
            }
            Self::SetAttributes { id, .. }
            | Self::AddVertex { id, .. }
            | Self::MoveVertex { id, .. }
            | Self::RemoveVertex { id, .. }
            | Self::AddRing { id, .. }
            | Self::RemoveRing { id, .. }
            | Self::AddPart { id, .. }
            | Self::RemovePart { id, .. } => {
                let old = get(id)?;
                let mut changed = old.clone();
                if let Self::SetAttributes { values, .. } = self {
                    if values.keys().any(|name| !old.attributes.contains_key(name)) {
                        return Err("Choose an existing editable field.".into());
                    }
                    changed.attributes.extend(values.clone());
                } else {
                    changed.geometry.apply(self)?;
                }
                if changed == old {
                    return Err("No feature change to review.".into());
                }
                before.push(old);
                after.push(changed);
            }
        }
        for feature in &after {
            feature.geometry.validate()?;
        }
        Ok(Delta { before, after })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn feature(id: &str, geometry: Geometry) -> Feature {
        Feature {
            id: id.into(),
            geometry,
            parents: BTreeSet::new(),
            attributes: [("name".into(), Some(id.into()))].into(),
            sources: [id.into()].into(),
        }
    }

    #[test]
    fn geographic_edits_preserve_all_versions_and_validate_shapes() {
        let line = feature(
            "a",
            Geometry::LineString(vec![[0., 0.], [1., 1.], [2., 2.]]),
        );
        let split = Edit::Split {
            id: "a".into(),
            vertex: 1,
        }
        .plan(
            std::slice::from_ref(&line),
            |i| format!("new{i}"),
            |_, _| unreachable!(),
        )
        .unwrap();
        assert_eq!(split.after.len(), 2);
        assert_ne!(split.after[0].id, split.after[1].id);
        for child in &split.after {
            assert_eq!(child.attributes, line.attributes);
            assert!(child.parents.contains("a"));
        }
        let changed = Incoming {
            key: "a".into(),
            geometry: line.geometry.clone(),
            attributes: Attributes::new(),
        };
        let diff = compare(vec![line.clone()], &split.after, vec![changed.clone()]);
        assert_eq!(diff[0].state, RefreshState::Conflict);
        assert_eq!(diff[0].base, Some(line.clone()));
        assert_eq!(diff[0].incoming, Some(changed));
        assert_eq!(diff[0].local_ids.len(), 2);
        let other = feature("b", line.geometry.clone());
        let merge = Edit::Merge {
            left: "a".into(),
            right: "b".into(),
            resolve: Attributes::new(),
        };
        assert!(
            merge
                .plan(&[line, other], |_| "merged".into(), |_, _| unreachable!())
                .is_err()
        );
        let mut area = Geometry::Polygon(vec![vec![[0., 0.], [3., 0.], [0., 3.], [0., 0.]]]);
        area.apply(&Edit::MoveVertex {
            id: "z".into(),
            at: Vertex {
                part: 0,
                ring: 0,
                index: 0,
            },
            position: [1., 0.],
        })
        .unwrap();
        area.validate().unwrap();
        let ring = vec![[1., 1.], [1., 1.1], [1.1, 1.], [1., 1.]];
        area.apply(&Edit::AddRing {
            id: "z".into(),
            part: 0,
            ring,
        })
        .unwrap();
        area.validate().unwrap();
        assert!(
            area.apply(&Edit::RemoveRing {
                id: "z".into(),
                part: 0,
                ring: 0
            })
            .is_err()
        );
        area.apply(&Edit::RemoveRing {
            id: "z".into(),
            part: 0,
            ring: 1,
        })
        .unwrap();
        area.apply(&Edit::AddPart {
            id: "z".into(),
            geometry: area.clone(),
        })
        .unwrap();
        area.apply(&Edit::RemovePart {
            id: "z".into(),
            part: 1,
        })
        .unwrap();
        area.validate().unwrap();
        assert!(
            Geometry::LineString(vec![[1., 2.], [1., 2.]])
                .validate()
                .is_err()
        );
        assert!(
            serde_json::from_str::<Geometry>(r#"{"type":"Point","coordinates":[1,2,3]}"#).is_err()
        );
    }
}
