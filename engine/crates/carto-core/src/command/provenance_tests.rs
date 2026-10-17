use super::*;

fn fixture() -> (History, Project, LayerId) {
    let mut project = Project::new("Provenance");
    let layer = Layer::vector(
        "Trail",
        crate::project::VectorSource::Table {
            table: "trail".into(),
            geometry_column: "geom".into(),
            crs: crate::Crs::WGS84,
            derived: None,
        },
        VectorStyle::default_polygon(),
    );
    let id = layer.id;
    project.layers.push(layer);
    (History::new(), project, id)
}
#[test]
fn journal_captures_net_zero_apply_undo_redo_and_survives_event_drains() {
    let (mut history, mut project, id) = fixture();
    history
        .transaction(&mut project, "ABA", |h, p| {
            h.execute(p, Box::new(SetLayerOpacity::new(id, 0.5)))?;
            h.execute(p, Box::new(SetLayerOpacity::new(id, 1.0)))
        })
        .unwrap();
    let expected = vec![WriteTarget {
        layer_id: Some(id),
        path: "/opacity".into(),
    }];
    assert_eq!(project.layer(id).unwrap().opacity, 1.0);
    assert_eq!(history.writes_since(0), Some(expected.clone()));
    assert_eq!(history.take_committed().len(), 1);
    assert_eq!(history.writes_since(0), Some(expected.clone()));
    history.undo(&mut project).unwrap();
    assert_eq!(history.writes_since(1), Some(expected.clone()));
    history.redo(&mut project).unwrap();
    assert_eq!(history.writes_since(2), Some(expected));
    history.note_external_change(
        &mut project,
        "Unknown external write",
        ChangeSet::whole_document(),
    );
    assert!(
        history
            .writes_since(3)
            .unwrap()
            .iter()
            .any(|write| write.layer_id.is_none() && write.path == "/")
    );
}
#[test]
fn journal_truncation_and_refused_publication_are_conservative_without_losing_coverage() {
    let (mut history, mut project, id) = fixture();
    for i in 0..WRITE_JOURNAL_LIMIT {
        history
            .execute(
                &mut project,
                Box::new(RenameLayer::new(id, format!("Trail {i}"))),
            )
            .unwrap();
    }
    assert!(history.writes_since(0).is_some());
    let control = CommitControl::default();
    history.set_commit_control(Some(control.clone()));
    #[derive(Debug)]
    struct StopAfterApply {
        command: SetLayerOpacity,
        control: CommitControl,
    }
    impl Command for StopAfterApply {
        fn label(&self) -> String {
            self.command.label()
        }
        fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
            self.command.apply(project)?;
            self.control.stop();
            Ok(())
        }
        fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
            self.command.revert(project)
        }
        fn changes(&self) -> ChangeSet {
            self.command.changes()
        }
        fn write_targets(&self) -> Vec<WriteTarget> {
            self.command.write_targets()
        }
    }
    assert!(
        history
            .execute(
                &mut project,
                Box::new(StopAfterApply {
                    command: SetLayerOpacity::new(id, 0.5),
                    control
                })
            )
            .is_err()
    );
    assert_eq!(project.layer(id).unwrap().opacity, 1.0);
    assert!(history.writes_since(0).is_some());
    history.set_commit_control(None);
    history
        .execute(&mut project, Box::new(SetLayerOpacity::new(id, 0.5)))
        .unwrap();
    assert!(history.writes_since(0).is_none());
    assert!(history.writes_since(1).is_some());
    assert_eq!(history.write_journal.len(), WRITE_JOURNAL_LIMIT);
}
