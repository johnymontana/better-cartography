//! A layer group with its children added as one Undo step (#361): the
//! grouped add of a basemap recipe is one `AddLayer` of the whole tree,
//! so no new command is needed.

use super::*;

fn child(name: &str, table: &str) -> Layer {
    Layer::vector(
        name,
        crate::project::VectorSource::Table {
            table: table.into(),
            geometry_column: "geom".into(),
            crs: crate::Crs::WGS84,
            derived: None,
        },
        VectorStyle::default_polygon(),
    )
}

fn child_ids(project: &Project, group: LayerId) -> Vec<LayerId> {
    project
        .layer(group)
        .and_then(Layer::children)
        .map(|c| c.iter().map(|l| l.id).collect())
        .unwrap_or_default()
}

#[test]
fn group_add_is_one_step_and_undo_removes_the_group_with_every_child() {
    let mut project = Project::new("Group add");
    let mut history = History::new();
    let existing = child("Existing", "existing");
    let existing_id = existing.id;
    project.layers.push(existing);

    let children = vec![child("Places", "places"), child("Landmarks", "landmarks")];
    let ids: Vec<LayerId> = children.iter().map(|l| l.id).collect();
    let group = Layer::group("Fixture basemap", children);
    let group_id = group.id;
    history
        .transaction(&mut project, "Add “Fixture basemap”", |h, p| {
            h.execute(
                p,
                Box::new(AddLayer {
                    layer: group,
                    index: None,
                }),
            )
        })
        .unwrap();
    assert_eq!(history.undo_label(), Some("Add “Fixture basemap”"));
    assert_eq!(project.layers.len(), 2);
    assert_eq!(child_ids(&project, group_id), ids, "children in role order");
    for id in &ids {
        assert_eq!(project.locate(*id).map(|(p, _)| p), Some(Some(group_id)));
    }
    // The step's ChangeSet names the group and every child.
    let mut expected = ChangeSet::default();
    expected.add_layer_tree(project.layer(group_id).unwrap(), ChangeFacet::Tree);
    assert_eq!(history.undo_changes(), Some(&expected));

    history.undo(&mut project).unwrap();
    assert!(project.layer(group_id).is_none());
    for id in &ids {
        assert!(project.layer(*id).is_none());
    }
    assert_eq!(project.layers.len(), 1);
    assert_eq!(project.layers[0].id, existing_id);
    assert!(!history.can_undo());

    history.redo(&mut project).unwrap();
    assert_eq!(
        child_ids(&project, group_id),
        ids,
        "redo restores the same ids"
    );
    assert_eq!(history.undo_label(), Some("Add “Fixture basemap”"));
    assert_eq!(project.layers.last().map(|l| l.id), Some(group_id));
}
