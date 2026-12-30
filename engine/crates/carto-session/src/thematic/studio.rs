//! Native inspection details. These never become part of the saved style,
//! the portable replay token, an assistant response or a selection command.
use super::*;
use carto_core::thematic::Observation;
use serde::Serialize;

#[derive(Default, Serialize)]
pub(super) struct Details {
    members: Option<Vec<Vec<i64>>>,
    legends: Vec<Destination>,
}

#[derive(Serialize)]
struct Destination {
    id: carto_core::ArtId,
    page: String,
    name: String,
    entries: Vec<Entry>,
    orphans: usize,
    error: Option<String>,
}

#[derive(Serialize)]
struct Entry {
    rule: usize,
    source: String,
    label: String,
    hidden: bool,
}

pub(super) fn details(
    project: &Project,
    layer: LayerId,
    binding: &Binding,
    rows: &[Observation],
    ids: Option<Vec<i64>>,
    cancel: &AtomicBool,
) -> Result<Details, SessionError> {
    let members = if let Some(ids) = ids {
        let mut members = vec![Vec::new(); binding.classes.len()];
        for (row, id) in rows.iter().zip(ids) {
            if cancel.load(Ordering::Acquire) {
                return Err(SessionError::Cancelled);
            }
            let key = binding.class_id(row);
            if let Some(index) = binding.classes.iter().position(|class| class.id == key) {
                members[index].push(id);
            }
        }
        for values in &mut members {
            values.sort_unstable();
        }
        if members
            .iter()
            .map(Vec::len)
            .ne(binding.summary.counts.iter().copied())
        {
            return Err(invalid(
                "Feature membership changed. Preview the classification again.",
            ));
        }

        Some(members)
    } else {
        None
    };
    let mut legends = Vec::new();
    for (index, page) in project.pages.iter().enumerate() {
        for node in carto_core::art::group::all_nodes(&page.items) {
            if !matches!(node.kind, ArtKind::Legend { .. }) {
                continue;
            }
            if cancel.load(Ordering::Acquire) {
                return Err(SessionError::Cancelled);
            }
            let mut target = Destination {
                id: node.id,
                page: if page.name.trim().is_empty() {
                    format!("Page {}", index + 1)
                } else {
                    page.name.clone()
                },
                name: if node.name.trim().is_empty() {
                    "Legend".into()
                } else {
                    node.name.clone()
                },
                entries: Vec::new(),
                orphans: 0,
                error: None,
            };
            // Use the same resolver as the Layout editor on the candidate AFTER
            // SetStyle, including entry order, manual label edits and orphans.
            match carto_render::page::legend::override_list(project, node, &page.items) {
                Ok(list) => {
                    target.orphans = list
                        .orphans
                        .values()
                        .filter(|edit| edit.entry.layer_id == layer)
                        .count();
                    target.entries = list
                        .entries
                        .into_iter()
                        .filter(|entry| entry.entry_id.layer_id == layer)
                        .map(|entry| Entry {
                            rule: entry.entry_id.rule_index,
                            source: entry.source_label,
                            label: entry.label,
                            hidden: entry.hidden,
                        })
                        .collect();
                }
                Err(error) => target.error = Some(error.0),
            }
            legends.push(target);
        }
    }
    Ok(Details { members, legends })
}
