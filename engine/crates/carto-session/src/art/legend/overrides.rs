//! Manual legend edits share a single checked, undoable command.
use super::*;
use carto_core::art::legend::LegendOverrideId;
use carto_core::art::{LegendEntryId, LegendEntryOverride, LegendOverrides};
use carto_render::page::legend::{LegendOverrideList, LegendSourceRow};

#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct LegendOverridesRecord {
    pub revision: u64,
    #[serde(flatten)]
    pub list: LegendOverrideList,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum LegendOverrideAction {
    Set {
        entry_id: LegendEntryId,
        /// Omitted leaves the label alone, null restores the rule's name.
        #[serde(
            default,
            deserialize_with = "double_option",
            skip_serializing_if = "Option::is_none"
        )]
        label: Option<Option<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hidden: Option<bool>,
    },
    Reorder {
        entry_ids: Vec<LegendEntryId>,
    },
    Reconcile {
        override_id: LegendOverrideId,
        entry_id: Option<LegendEntryId>,
    },
}

fn row<'a>(
    rows: &'a [LegendSourceRow],
    target: &LegendEntryId,
) -> Result<&'a LegendSourceRow, SessionError> {
    rows.iter().find(|r| r.entry_id == *target).ok_or_else(|| {
        problem(
            "/entry_id",
            "missing",
            "that configured legend entry no longer exists",
        )
    })
}

fn entry_mut<'a>(
    edits: &'a mut LegendOverrides,
    row: &LegendSourceRow,
) -> &'a mut LegendEntryOverride {
    let id = row.override_id.unwrap_or_else(LegendOverrideId::new_v4);
    edits.entry(id).or_insert_with(|| LegendEntryOverride {
        entry: row.entry_id.clone(),
        detached: false,
        label: None,
        order: None,
        hidden: false,
    })
}

impl Session {
    pub fn legend_overrides(&self, art_id: &str) -> Result<LegendOverridesRecord, SessionError> {
        let record = self.art_get(art_id)?;
        let list = carto_render::page::legend::override_list(
            &self.project,
            &record.node,
            self.page_items_of(record.node.id),
        )
        .map_err(|e| problem("/art_id", "type", e.0))?;
        Ok(LegendOverridesRecord {
            revision: self.revision(),
            list,
        })
    }

    pub fn edit_legend_override(
        &mut self,
        art_id: &str,
        expected_revision: u64,
        action: LegendOverrideAction,
    ) -> Result<bool, SessionError> {
        if expected_revision != self.revision() {
            return Err(problem(
                "/expected_revision",
                "stale",
                "the map changed; inspect the current legend before editing",
            ));
        }
        let record = self.art_get(art_id)?;
        let id = record.node.id;
        self.check_art_unlocked(id)?;
        let list = self.legend_overrides(art_id)?.list;
        let ArtKind::Legend {
            overrides: previous,
            ..
        } = &record.node.kind
        else {
            unreachable!("checked by legend_overrides")
        };
        let mut edits = previous.clone();
        match action {
            LegendOverrideAction::Set {
                entry_id,
                label,
                hidden,
            } => {
                let entry = row(&list.entries, &entry_id)?;
                let edit = entry_mut(&mut edits, entry);
                if let Some(label) = label {
                    edit.label = label;
                }
                if let Some(hidden) = hidden {
                    edit.hidden = hidden;
                }
            }
            LegendOverrideAction::Reorder { entry_ids } => {
                let rows: std::collections::BTreeMap<_, _> =
                    list.entries.iter().map(|r| (&r.entry_id, r)).collect();
                let unique: std::collections::BTreeSet<_> = entry_ids.iter().collect();
                if unique.len() != entry_ids.len()
                    || !unique.iter().copied().eq(rows.keys().copied())
                {
                    return Err(problem(
                        "/entry_ids",
                        "range",
                        "include every configured entry exactly once",
                    ));
                }
                if entry_ids
                    .iter()
                    .eq(list.entries.iter().map(|r| &r.entry_id))
                {
                    return Ok(false);
                }
                for (position, key) in entry_ids.iter().enumerate() {
                    let order = u32::try_from(position)
                        .map_err(|_| problem("/entry_ids", "range", "too many legend entries"))?;
                    entry_mut(&mut edits, rows[key]).order = Some(order);
                }
            }
            LegendOverrideAction::Reconcile {
                override_id,
                entry_id,
            } => {
                if !list.orphans.contains_key(&override_id) {
                    return Err(problem(
                        "/override_id",
                        "range",
                        "only an orphaned override can be reconciled",
                    ));
                }
                if let Some(target) = entry_id {
                    if row(&list.entries, &target)?.override_id.is_some() {
                        return Err(problem(
                            "/entry_id",
                            "conflict",
                            "the chosen entry already has an override",
                        ));
                    }
                    let edit = edits.get_mut(&override_id).expect("listed orphan");
                    edit.entry = target;
                    edit.detached = false;
                } else {
                    edits.remove(&override_id);
                }
            }
        }
        edits.retain(|_, v| v.label.is_some() || v.hidden || v.order.is_some());
        if edits == *previous {
            return Ok(false);
        }
        let patch = ArtPatch {
            legend: Some(LegendChange {
                overrides: Some(edits),
                ..Default::default()
            }),
            ..Default::default()
        };
        patch
            .apply_to(&record.node, &self.project.swatches)
            .map_err(|e| refused("", e))?;
        self.execute_art_command(Box::new(SetArt::new(id, patch)))?;
        Ok(true)
    }
}
