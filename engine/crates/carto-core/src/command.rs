//! Command/undo system. Every mutation of a [`Project`] goes through a
//! [`Command`] so the UI, the agent and the CLI share one undo stack.
//! Commands are grouped into transactions; an agent turn is one transaction.

use thiserror::Error;

use crate::project::{Layer, LayerId, LayerKind, Project, View};
use crate::style::VectorStyle;

#[derive(Debug, Error)]
pub enum CommandError {
    #[error("layer not found: {0}")]
    LayerNotFound(LayerId),
    #[error("{0}")]
    Other(String),
}

pub trait Command: std::fmt::Debug + Send {
    fn label(&self) -> String;
    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError>;
    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError>;
}

#[derive(Debug)]
struct Transaction {
    label: String,
    commands: Vec<Box<dyn Command>>,
}

#[derive(Debug, Default)]
pub struct History {
    undo: Vec<Transaction>,
    redo: Vec<Transaction>,
    open: Option<Transaction>,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// Start grouping subsequent commands into one undo step.
    pub fn begin(&mut self, label: impl Into<String>) {
        if self.open.is_none() {
            self.open = Some(Transaction {
                label: label.into(),
                commands: Vec::new(),
            });
        }
    }

    /// Close the open transaction, if any. Empty transactions are dropped.
    pub fn end(&mut self) {
        if let Some(t) = self.open.take()
            && !t.commands.is_empty()
        {
            self.undo.push(t);
            self.redo.clear();
        }
    }

    /// Apply a command and record it. Outside a transaction it becomes its
    /// own undo step.
    pub fn execute(
        &mut self,
        project: &mut Project,
        mut cmd: Box<dyn Command>,
    ) -> Result<(), CommandError> {
        cmd.apply(project)?;
        match &mut self.open {
            Some(t) => t.commands.push(cmd),
            None => {
                self.undo.push(Transaction {
                    label: cmd.label(),
                    commands: vec![cmd],
                });
                self.redo.clear();
            }
        }
        Ok(())
    }

    /// Revert the most recent transaction. Returns its label.
    pub fn undo(&mut self, project: &mut Project) -> Result<Option<String>, CommandError> {
        let Some(mut t) = self.undo.pop() else {
            return Ok(None);
        };
        for cmd in t.commands.iter_mut().rev() {
            cmd.revert(project)?;
        }
        let label = t.label.clone();
        self.redo.push(t);
        Ok(Some(label))
    }

    pub fn redo(&mut self, project: &mut Project) -> Result<Option<String>, CommandError> {
        let Some(mut t) = self.redo.pop() else {
            return Ok(None);
        };
        for cmd in t.commands.iter_mut() {
            cmd.apply(project)?;
        }
        let label = t.label.clone();
        self.undo.push(t);
        Ok(Some(label))
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|t| t.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|t| t.label.as_str())
    }
}

/// Insert a top-level layer at `index` (or append).
#[derive(Debug)]
pub struct AddLayer {
    pub layer: Layer,
    pub index: Option<usize>,
}

impl Command for AddLayer {
    fn label(&self) -> String {
        format!("Add layer “{}”", self.layer.name)
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let index = self
            .index
            .unwrap_or(project.layers.len())
            .min(project.layers.len());
        project.layers.insert(index, self.layer.clone());
        self.index = Some(index);
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let index = project
            .layer_index(self.layer.id)
            .ok_or(CommandError::LayerNotFound(self.layer.id))?;
        project.layers.remove(index);
        Ok(())
    }
}

/// Remove a top-level layer.
#[derive(Debug)]
pub struct RemoveLayer {
    pub id: LayerId,
    removed: Option<(usize, Layer)>,
}

impl RemoveLayer {
    pub fn new(id: LayerId) -> Self {
        RemoveLayer { id, removed: None }
    }
}

impl Command for RemoveLayer {
    fn label(&self) -> String {
        match &self.removed {
            Some((_, layer)) => format!("Remove layer “{}”", layer.name),
            None => "Remove layer".to_string(),
        }
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let index = project
            .layer_index(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        self.removed = Some((index, project.layers.remove(index)));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let (index, layer) = self
            .removed
            .take()
            .ok_or_else(|| CommandError::Other("nothing to restore".into()))?;
        project
            .layers
            .insert(index.min(project.layers.len()), layer);
        Ok(())
    }
}

#[derive(Debug)]
pub struct SetLayerVisibility {
    pub id: LayerId,
    pub visible: bool,
    previous: Option<bool>,
}

impl SetLayerVisibility {
    pub fn new(id: LayerId, visible: bool) -> Self {
        SetLayerVisibility {
            id,
            visible,
            previous: None,
        }
    }
}

impl Command for SetLayerVisibility {
    fn label(&self) -> String {
        if self.visible {
            "Show layer".into()
        } else {
            "Hide layer".into()
        }
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let layer = project
            .layer_mut(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        self.previous = Some(layer.visible);
        layer.visible = self.visible;
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let layer = project
            .layer_mut(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        layer.visible = self.previous.unwrap_or(!self.visible);
        Ok(())
    }
}

#[derive(Debug)]
pub struct RenameLayer {
    pub id: LayerId,
    pub name: String,
    previous: Option<String>,
}

impl RenameLayer {
    pub fn new(id: LayerId, name: impl Into<String>) -> Self {
        RenameLayer {
            id,
            name: name.into(),
            previous: None,
        }
    }
}

impl Command for RenameLayer {
    fn label(&self) -> String {
        "Rename layer".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let layer = project
            .layer_mut(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        self.previous = Some(std::mem::replace(&mut layer.name, self.name.clone()));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let layer = project
            .layer_mut(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        if let Some(prev) = self.previous.take() {
            layer.name = prev;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct SetView {
    pub view: View,
    previous: Option<View>,
}

impl SetView {
    pub fn new(view: View) -> Self {
        SetView {
            view,
            previous: None,
        }
    }
}

impl Command for SetView {
    fn label(&self) -> String {
        "Change view".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.previous = Some(std::mem::replace(&mut project.view, self.view.clone()));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        if let Some(prev) = self.previous.take() {
            project.view = prev;
        }
        Ok(())
    }
}

/// Change the map CRS. Layers are reprojected on the fly, so this only
/// swaps the project's CRS; callers validate the definition first.
#[derive(Debug)]
pub struct SetCrs {
    pub crs: crate::geo::Crs,
    previous: Option<crate::geo::Crs>,
}

impl SetCrs {
    pub fn new(crs: crate::geo::Crs) -> Self {
        SetCrs {
            crs,
            previous: None,
        }
    }
}

impl Command for SetCrs {
    fn label(&self) -> String {
        "Change projection".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.previous = Some(std::mem::replace(&mut project.crs, self.crs.clone()));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        if let Some(prev) = self.previous.take() {
            project.crs = prev;
        }
        Ok(())
    }
}

/// Replace the style of a vector layer.
#[derive(Debug)]
pub struct SetStyle {
    pub id: LayerId,
    pub style: VectorStyle,
    previous: Option<VectorStyle>,
}

impl SetStyle {
    pub fn new(id: LayerId, style: VectorStyle) -> Self {
        SetStyle {
            id,
            style,
            previous: None,
        }
    }

    fn style_mut(project: &mut Project, id: LayerId) -> Result<&mut VectorStyle, CommandError> {
        let layer = project
            .layer_mut(id)
            .ok_or(CommandError::LayerNotFound(id))?;
        match &mut layer.kind {
            LayerKind::Vector { style, .. } => Ok(style),
            _ => Err(CommandError::Other(format!(
                "layer “{}” is not a vector layer",
                layer.name
            ))),
        }
    }
}

impl Command for SetStyle {
    fn label(&self) -> String {
        "Change style".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let style = Self::style_mut(project, self.id)?;
        self.previous = Some(std::mem::replace(style, self.style.clone()));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let style = Self::style_mut(project, self.id)?;
        if let Some(prev) = self.previous.take() {
            *style = prev;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo::Crs;
    use crate::project::VectorSource;
    use crate::style::VectorStyle;

    fn layer(name: &str) -> Layer {
        Layer::vector(
            name,
            VectorSource::Table {
                table: name.to_lowercase(),
                geometry_column: "geom".into(),
                crs: Crs::WGS84,
            },
            VectorStyle::default_polygon(),
        )
    }

    #[test]
    fn add_undo_redo() {
        let mut p = Project::new("t");
        let mut h = History::new();
        let l = layer("A");
        let id = l.id;
        h.execute(
            &mut p,
            Box::new(AddLayer {
                layer: l,
                index: None,
            }),
        )
        .unwrap();
        assert_eq!(p.layers.len(), 1);
        assert_eq!(h.undo(&mut p).unwrap().as_deref(), Some("Add layer “A”"));
        assert!(p.layers.is_empty());
        h.redo(&mut p).unwrap();
        assert_eq!(p.layers[0].id, id);
        assert!(!h.can_redo());
    }

    #[test]
    fn set_crs_undo_redo() {
        let mut p = Project::new("t");
        let mut h = History::new();
        assert_eq!(p.crs, Crs::WEB_MERCATOR);
        let equal_earth = Crs::Epsg { code: 8857 };
        h.execute(&mut p, Box::new(SetCrs::new(equal_earth.clone())))
            .unwrap();
        assert_eq!(p.crs, equal_earth);
        assert_eq!(
            h.undo(&mut p).unwrap().as_deref(),
            Some("Change projection")
        );
        assert_eq!(p.crs, Crs::WEB_MERCATOR);
        h.redo(&mut p).unwrap();
        assert_eq!(p.crs, equal_earth);
        h.undo(&mut p).unwrap();
        assert_eq!(p.crs, Crs::WEB_MERCATOR);
    }

    #[test]
    fn transaction_groups_commands() {
        let mut p = Project::new("t");
        let mut h = History::new();
        h.begin("Agent turn");
        let a = layer("A");
        let a_id = a.id;
        h.execute(
            &mut p,
            Box::new(AddLayer {
                layer: a,
                index: None,
            }),
        )
        .unwrap();
        h.execute(&mut p, Box::new(RenameLayer::new(a_id, "Renamed")))
            .unwrap();
        h.execute(&mut p, Box::new(SetLayerVisibility::new(a_id, false)))
            .unwrap();
        h.end();
        assert_eq!(p.layers[0].name, "Renamed");
        assert!(!p.layers[0].visible);
        assert_eq!(h.undo_label(), Some("Agent turn"));
        h.undo(&mut p).unwrap();
        assert!(p.layers.is_empty());
        h.redo(&mut p).unwrap();
        assert_eq!(p.layers[0].name, "Renamed");
    }

    #[test]
    fn remove_restores_position() {
        let mut p = Project::new("t");
        let mut h = History::new();
        for n in ["A", "B", "C"] {
            h.execute(
                &mut p,
                Box::new(AddLayer {
                    layer: layer(n),
                    index: None,
                }),
            )
            .unwrap();
        }
        let b = p.layers[1].id;
        h.execute(&mut p, Box::new(RemoveLayer::new(b))).unwrap();
        assert_eq!(
            p.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
            ["A", "C"]
        );
        h.undo(&mut p).unwrap();
        assert_eq!(p.layers[1].id, b);
    }

    #[test]
    fn set_style_undo_redo() {
        fn style_of(p: &Project) -> &VectorStyle {
            match &p.layers[0].kind {
                LayerKind::Vector { style, .. } => style,
                _ => unreachable!(),
            }
        }
        let mut p = Project::new("t");
        let mut h = History::new();
        let a = layer("A");
        let id = a.id;
        p.layers.push(a);
        let red = VectorStyle::simple(crate::style::Symbol {
            layers: vec![crate::style::SymbolLayer::Fill(crate::style::FillSymbol {
                color: crate::style::Color::rgb(255, 0, 0).into(),
            })],
        });
        h.execute(&mut p, Box::new(SetStyle::new(id, red.clone())))
            .unwrap();
        assert_eq!(style_of(&p), &red);
        assert_eq!(h.undo(&mut p).unwrap().as_deref(), Some("Change style"));
        assert_eq!(style_of(&p), &VectorStyle::default_polygon());
        h.redo(&mut p).unwrap();
        assert_eq!(style_of(&p), &red);
        h.undo(&mut p).unwrap();
        assert_eq!(style_of(&p), &VectorStyle::default_polygon());

        let group = Layer::group("G", Vec::new());
        let group_id = group.id;
        p.layers.push(group);
        let err = h
            .execute(&mut p, Box::new(SetStyle::new(group_id, red.clone())))
            .unwrap_err();
        assert_eq!(err.to_string(), "layer “G” is not a vector layer");
        assert!(matches!(
            h.execute(&mut p, Box::new(SetStyle::new(LayerId::new(), red))),
            Err(CommandError::LayerNotFound(_))
        ));
        assert!(h.can_redo(), "failed commands are not recorded");
    }
}
