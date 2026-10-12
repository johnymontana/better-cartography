//! Command/undo system. Every mutation of a [`Project`] goes through a
//! [`Command`] so the UI, the agent and the CLI share one undo stack.
//! Commands are grouped into transactions; an agent turn is one transaction.

use std::collections::BTreeMap;

use thiserror::Error;

use crate::display_list::BlendMode;
use crate::project::{LabelOverride, Layer, LayerId, LayerKind, Project, View};
use crate::style::{RasterStyle, VectorStyle};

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
    /// Whether the command changes the project database (a table's columns
    /// or values) rather than only the [`Project`]: a renderer that caches
    /// what it read must read again after it runs, is undone or is redone
    /// ([`History::last_touched_data`]).
    fn touches_data(&self) -> bool {
        false
    }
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
    /// See [`last_touched_data`](Self::last_touched_data).
    touched_data: bool,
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

    /// Revert and drop the commands of the open transaction, if any, so a
    /// transaction that failed part way leaves neither the project nor the
    /// undo stack changed.
    pub fn abort(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.touched_data = false;
        if let Some(mut t) = self.open.take() {
            self.touched_data = touches_data(&t);
            for cmd in t.commands.iter_mut().rev() {
                cmd.revert(project)?;
            }
        }
        Ok(())
    }

    /// Whether a transaction is open.
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Run `f` as one undo step labelled `label`: its commands are recorded
    /// together when it succeeds, and reverted and dropped when it fails, so
    /// an error never leaves a transaction open or a half-applied step on the
    /// undo stack. When a transaction is already open (an agent turn), `f`'s
    /// commands join it and the error is left to that transaction's owner.
    ///
    /// The error returned is `f`'s; the transaction is closed even when
    /// reverting one of its commands fails.
    pub fn transaction<T, E>(
        &mut self,
        project: &mut Project,
        label: impl Into<String>,
        f: impl FnOnce(&mut History, &mut Project) -> Result<T, E>,
    ) -> Result<T, E> {
        if self.is_open() {
            return f(self, project);
        }
        self.begin(label);
        match f(self, project) {
            Ok(value) => {
                self.end();
                Ok(value)
            }
            Err(error) => {
                // `abort` takes the transaction before reverting, so it is
                // closed even when a revert fails; `f`'s error is the cause.
                let _ = self.abort(project);
                Err(error)
            }
        }
    }

    /// Apply a command and record it. Outside a transaction it becomes its
    /// own undo step.
    pub fn execute(
        &mut self,
        project: &mut Project,
        mut cmd: Box<dyn Command>,
    ) -> Result<(), CommandError> {
        self.touched_data = cmd.touches_data();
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
        self.touched_data = false;
        let Some(mut t) = self.undo.pop() else {
            return Ok(None);
        };
        self.touched_data = touches_data(&t);
        for cmd in t.commands.iter_mut().rev() {
            cmd.revert(project)?;
        }
        let label = t.label.clone();
        self.redo.push(t);
        Ok(Some(label))
    }

    pub fn redo(&mut self, project: &mut Project) -> Result<Option<String>, CommandError> {
        self.touched_data = false;
        let Some(mut t) = self.redo.pop() else {
            return Ok(None);
        };
        self.touched_data = touches_data(&t);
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

    /// Whether the last [`execute`](Self::execute), [`undo`](Self::undo),
    /// [`redo`](Self::redo) or [`abort`](Self::abort) ran a command that
    /// [touches data](Command::touches_data), whether or not it succeeded:
    /// the caller then drops what it cached from the database. `false`
    /// before any of them, and after one that found nothing to do.
    pub fn last_touched_data(&self) -> bool {
        self.touched_data
    }
}

/// Whether any command of `t` touches data.
fn touches_data(t: &Transaction) -> bool {
    t.commands.iter().any(|c| c.touches_data())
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
        self.layer
            .validate_terrain_storage()
            .map_err(CommandError::Other)?;
        let index = self
            .index
            .unwrap_or(project.layers.len())
            .min(project.layers.len());
        project.layers.insert(index, self.layer.clone());
        self.index = Some(index);
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        project
            .detach(self.layer.id)
            .ok_or(CommandError::LayerNotFound(self.layer.id))?;
        Ok(())
    }
}

/// Remove a layer, at any depth; a group goes with its children.
#[derive(Debug)]
pub struct RemoveLayer {
    pub id: LayerId,
    /// Where the layer was (parent, index) and the layer itself.
    removed: Option<(Option<LayerId>, usize, Layer)>,
}

impl RemoveLayer {
    pub fn new(id: LayerId) -> Self {
        RemoveLayer { id, removed: None }
    }
}

impl Command for RemoveLayer {
    fn label(&self) -> String {
        match &self.removed {
            Some((_, _, layer)) => format!("Remove layer “{}”", layer.name),
            None => "Remove layer".to_string(),
        }
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let (parent, index) = project
            .locate(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        let layer = project
            .detach(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        self.removed = Some((parent, index, layer));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let (parent, index, layer) = self
            .removed
            .take()
            .ok_or_else(|| CommandError::Other("nothing to restore".into()))?;
        attach(project, parent, index, layer)
    }
}

/// [`Project::attach`], failing with the missing parent. Commands check the
/// parent before they take anything out of the tree, and revert in the
/// reverse order of apply, so this does not fail in practice.
fn attach(
    project: &mut Project,
    parent: Option<LayerId>,
    index: usize,
    layer: Layer,
) -> Result<(), CommandError> {
    project.attach(parent, index, layer).map_err(|layer| {
        CommandError::Other(format!(
            "cannot put “{}” back: its group is gone",
            layer.name
        ))
    })
}

/// Check that `parent` can take `id` as a child: it is the top level or a
/// group that is neither `id` itself nor inside it.
fn check_parent(
    project: &Project,
    id: LayerId,
    parent: Option<LayerId>,
) -> Result<(), CommandError> {
    let Some(parent_id) = parent else {
        return Ok(());
    };
    let target = project
        .layer(parent_id)
        .ok_or(CommandError::LayerNotFound(parent_id))?;
    if !target.is_group() {
        return Err(CommandError::Other(format!(
            "layer “{}” is not a group",
            target.name
        )));
    }
    if let Some(layer) = project.layer(id)
        && layer.find(parent_id).is_some()
    {
        return Err(CommandError::Other(format!(
            "cannot move group “{}” into itself or a group inside it",
            layer.name
        )));
    }
    Ok(())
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

/// Replace a raster layer's style (#212); the raster counterpart of
/// [`SetStyle`], with the same label.
#[derive(Debug)]
pub struct SetRasterStyle {
    pub id: LayerId,
    pub style: RasterStyle,
    previous: Option<RasterStyle>,
}

impl SetRasterStyle {
    pub fn new(id: LayerId, style: RasterStyle) -> Self {
        SetRasterStyle {
            id,
            style,
            previous: None,
        }
    }

    fn style_mut(project: &mut Project, id: LayerId) -> Result<&mut RasterStyle, CommandError> {
        let layer = project
            .layer_mut(id)
            .ok_or(CommandError::LayerNotFound(id))?;
        match &mut layer.kind {
            LayerKind::Raster { style, .. } => Ok(style),
            _ => Err(CommandError::Other(format!(
                "layer “{}” is not a raster layer",
                layer.name
            ))),
        }
    }
}

impl Command for SetRasterStyle {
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

/// A vector layer's label overrides, for the label override commands.
fn label_overrides_mut(
    project: &mut Project,
    id: LayerId,
) -> Result<&mut BTreeMap<i64, LabelOverride>, CommandError> {
    let layer = project
        .layer_mut(id)
        .ok_or(CommandError::LayerNotFound(id))?;
    match &mut layer.kind {
        LayerKind::Vector {
            label_overrides, ..
        } => Ok(label_overrides),
        _ => Err(CommandError::Other(format!(
            "layer “{}” is not a vector layer",
            layer.name
        ))),
    }
}

/// Set or replace one feature's label override (PLAN §3.3), or remove it
/// (`label_override` `None`).
#[derive(Debug)]
pub struct SetLabelOverride {
    pub layer: LayerId,
    pub feature_id: i64,
    pub label_override: Option<LabelOverride>,
    /// The feature's override before `apply`, once applied.
    previous: Option<Option<LabelOverride>>,
}

impl SetLabelOverride {
    pub fn new(layer: LayerId, feature_id: i64, label_override: Option<LabelOverride>) -> Self {
        SetLabelOverride {
            layer,
            feature_id,
            label_override,
            previous: None,
        }
    }
}

impl Command for SetLabelOverride {
    fn label(&self) -> String {
        match self.label_override {
            Some(_) => "Edit label".into(),
            None => "Reset label".into(),
        }
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let overrides = label_overrides_mut(project, self.layer)?;
        self.previous = Some(match &self.label_override {
            Some(o) => overrides.insert(self.feature_id, o.clone()),
            None => overrides.remove(&self.feature_id),
        });
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let overrides = label_overrides_mut(project, self.layer)?;
        if let Some(previous) = self.previous.take() {
            match previous {
                Some(o) => overrides.insert(self.feature_id, o),
                None => overrides.remove(&self.feature_id),
            };
        }
        Ok(())
    }
}

/// Remove every label override of a vector layer.
#[derive(Debug)]
pub struct ClearLabelOverrides {
    pub layer: LayerId,
    previous: BTreeMap<i64, LabelOverride>,
}

impl ClearLabelOverrides {
    pub fn new(layer: LayerId) -> Self {
        ClearLabelOverrides {
            layer,
            previous: BTreeMap::new(),
        }
    }
}

impl Command for ClearLabelOverrides {
    fn label(&self) -> String {
        "Reset labels".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.previous = std::mem::take(label_overrides_mut(project, self.layer)?);
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        *label_overrides_mut(project, self.layer)? = std::mem::take(&mut self.previous);
        Ok(())
    }
}

/// Move a layer, at any depth, to `index` among the children of `parent`
/// (`None`: the top level). `index` is where the layer ends up, counting
/// its new siblings without it, and is clamped to the end. A group cannot
/// move into itself or a group inside it.
#[derive(Debug)]
pub struct MoveLayer {
    pub id: LayerId,
    pub parent: Option<LayerId>,
    pub index: usize,
    /// Where the layer was: parent and index.
    previous: Option<(Option<LayerId>, usize)>,
}

impl MoveLayer {
    pub fn new(id: LayerId, parent: Option<LayerId>, index: usize) -> Self {
        MoveLayer {
            id,
            parent,
            index,
            previous: None,
        }
    }
}

impl Command for MoveLayer {
    fn label(&self) -> String {
        "Move layer".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let from = project
            .locate(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        check_parent(project, self.id, self.parent)?;
        let layer = project
            .detach(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        attach(project, self.parent, self.index, layer)?;
        self.previous = Some(from);
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let (parent, index) = self
            .previous
            .take()
            .ok_or_else(|| CommandError::Other("nothing to restore".into()))?;
        let layer = project
            .detach(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        attach(project, parent, index, layer)
    }
}

/// Put layers from anywhere in the tree into a new group. The group takes
/// the place of the first of them in drawing order (a depth-first walk of
/// the tree), and they keep their drawing order inside it. A layer inside a
/// group that is grouped too goes along with its group.
#[derive(Debug)]
pub struct GroupLayers {
    pub ids: Vec<LayerId>,
    pub name: String,
    /// The new group's id; a redo recreates the group with it.
    pub group_id: LayerId,
    /// Each grouped layer and where it was (parent, index), in drawing order.
    previous: Vec<(LayerId, Option<LayerId>, usize)>,
}

impl GroupLayers {
    pub fn new(ids: Vec<LayerId>, name: impl Into<String>) -> Self {
        GroupLayers {
            ids,
            name: name.into(),
            group_id: LayerId::new(),
            previous: Vec::new(),
        }
    }
}

impl Command for GroupLayers {
    fn label(&self) -> String {
        "Group layers".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        fn in_drawing_order(layers: &[Layer], wanted: &[LayerId], out: &mut Vec<LayerId>) {
            for l in layers {
                if wanted.contains(&l.id) {
                    out.push(l.id);
                } else if let Some(children) = l.children() {
                    in_drawing_order(children, wanted, out);
                }
            }
        }
        if let Some(missing) = self.ids.iter().find(|id| project.layer(**id).is_none()) {
            return Err(CommandError::LayerNotFound(*missing));
        }
        let mut grouped = Vec::new();
        in_drawing_order(&project.layers, &self.ids, &mut grouped);
        let mut previous = Vec::with_capacity(grouped.len());
        for id in grouped {
            let (parent, index) = project.locate(id).ok_or(CommandError::LayerNotFound(id))?;
            previous.push((id, parent, index));
        }
        // The first layer's siblings before it are neither grouped nor
        // removed (they come earlier in drawing order), so its index still
        // holds once the layers are taken out.
        let &(_, parent, index) = previous
            .first()
            .ok_or_else(|| CommandError::Other("no layers to group".into()))?;
        let mut children = Vec::with_capacity(previous.len());
        for (id, ..) in &previous {
            children.push(
                project
                    .detach(*id)
                    .ok_or(CommandError::LayerNotFound(*id))?,
            );
        }
        let mut group = Layer::group(self.name.clone(), children);
        group.id = self.group_id;
        attach(project, parent, index, group)?;
        self.previous = previous;
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let mut group = project
            .detach(self.group_id)
            .ok_or(CommandError::LayerNotFound(self.group_id))?;
        let children = group.children_mut().map(std::mem::take).unwrap_or_default();
        // In drawing order, so siblings go back in increasing index order.
        for ((id, parent, index), child) in
            std::mem::take(&mut self.previous).into_iter().zip(children)
        {
            debug_assert_eq!(id, child.id);
            attach(project, parent, index, child)?;
        }
        Ok(())
    }
}

/// Replace a group by its children, in its place.
#[derive(Debug)]
pub struct UngroupLayers {
    pub id: LayerId,
    /// The group without its children, where it was (parent, index) and its
    /// children's ids.
    removed: Option<(Layer, Option<LayerId>, usize, Vec<LayerId>)>,
}

impl UngroupLayers {
    pub fn new(id: LayerId) -> Self {
        UngroupLayers { id, removed: None }
    }
}

impl Command for UngroupLayers {
    fn label(&self) -> String {
        "Ungroup layers".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let group = project
            .layer(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        if !group.is_group() {
            return Err(CommandError::Other(format!(
                "layer “{}” is not a group",
                group.name
            )));
        }
        let (parent, index) = project
            .locate(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        let mut group = project
            .detach(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        let children = group.children_mut().map(std::mem::take).unwrap_or_default();
        let ids = children.iter().map(|c| c.id).collect();
        for (i, child) in children.into_iter().enumerate() {
            attach(project, parent, index + i, child)?;
        }
        self.removed = Some((group, parent, index, ids));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let (mut group, parent, index, ids) = self
            .removed
            .take()
            .ok_or_else(|| CommandError::Other("nothing to restore".into()))?;
        if let Some(children) = group.children_mut() {
            for id in ids {
                children.push(project.detach(id).ok_or(CommandError::LayerNotFound(id))?);
            }
        }
        attach(project, parent, index, group)
    }
}

/// A command that sets one field of a layer and puts the old value back on
/// revert, shaped like [`SetLayerVisibility`].
macro_rules! layer_field_command {
    (
        $(#[$meta:meta])*
        $name:ident { $field:ident: $ty:ty }, |$value:ident| $label:expr
    ) => {
        $(#[$meta])*
        #[derive(Debug)]
        pub struct $name {
            pub id: LayerId,
            pub $field: $ty,
            previous: Option<$ty>,
        }

        impl $name {
            pub fn new(id: LayerId, $field: $ty) -> Self {
                $name {
                    id,
                    $field,
                    previous: None,
                }
            }
        }

        impl Command for $name {
            fn label(&self) -> String {
                let $value = &self.$field;
                $label
            }

            fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
                let layer = project
                    .layer_mut(self.id)
                    .ok_or(CommandError::LayerNotFound(self.id))?;
                self.previous = Some(std::mem::replace(&mut layer.$field, self.$field.clone()));
                Ok(())
            }

            fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
                let layer = project
                    .layer_mut(self.id)
                    .ok_or(CommandError::LayerNotFound(self.id))?;
                if let Some(previous) = self.previous.take() {
                    layer.$field = previous;
                }
                Ok(())
            }
        }
    };
}

layer_field_command! {
    /// Set a layer's opacity, 0 (transparent) to 1. Callers validate it.
    SetLayerOpacity { opacity: f32 }, |_opacity| "Change opacity".into()
}

layer_field_command! {
    /// Set how a layer composites onto what is drawn below it.
    SetLayerBlend { blend: BlendMode }, |_blend| "Change blend mode".into()
}

layer_field_command! {
    /// Lock or unlock a layer (see [`Layer::locked`]).
    SetLayerLocked { locked: bool }, |locked| {
        if *locked { "Lock layer".into() } else { "Unlock layer".into() }
    }
}

/// Set a layer's scale range (see [`Layer::min_scale`]). Callers validate it.
#[derive(Debug)]
pub struct SetLayerScaleRange {
    pub id: LayerId,
    pub min_scale: Option<f64>,
    pub max_scale: Option<f64>,
    previous: Option<(Option<f64>, Option<f64>)>,
}

impl SetLayerScaleRange {
    pub fn new(id: LayerId, min_scale: Option<f64>, max_scale: Option<f64>) -> Self {
        SetLayerScaleRange {
            id,
            min_scale,
            max_scale,
            previous: None,
        }
    }
}

impl Command for SetLayerScaleRange {
    fn label(&self) -> String {
        "Change scale range".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let layer = project
            .layer_mut(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        self.previous = Some((layer.min_scale, layer.max_scale));
        layer.min_scale = self.min_scale;
        layer.max_scale = self.max_scale;
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let layer = project
            .layer_mut(self.id)
            .ok_or(CommandError::LayerNotFound(self.id))?;
        if let Some((min, max)) = self.previous.take() {
            layer.min_scale = min;
            layer.max_scale = max;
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
                derived: None,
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

    /// A command that stands for one changing the database.
    #[derive(Debug)]
    struct DataChange;

    impl Command for DataChange {
        fn label(&self) -> String {
            "Change data".into()
        }
        fn apply(&mut self, _: &mut Project) -> Result<(), CommandError> {
            Ok(())
        }
        fn revert(&mut self, _: &mut Project) -> Result<(), CommandError> {
            Ok(())
        }
        fn touches_data(&self) -> bool {
            true
        }
    }

    #[test]
    fn history_reports_whether_data_was_touched() {
        let mut p = Project::new("t");
        let mut h = History::new();
        assert!(!h.last_touched_data());
        let add = |h: &mut History, p: &mut Project| {
            h.execute(
                p,
                Box::new(AddLayer {
                    layer: layer("A"),
                    index: None,
                }),
            )
            .unwrap();
        };
        add(&mut h, &mut p);
        assert!(!h.last_touched_data());
        h.execute(&mut p, Box::new(DataChange)).unwrap();
        assert!(h.last_touched_data());
        h.undo(&mut p).unwrap();
        assert!(h.last_touched_data());
        h.redo(&mut p).unwrap();
        assert!(h.last_touched_data());
        add(&mut h, &mut p);
        assert!(!h.last_touched_data());
        h.undo(&mut p).unwrap();
        assert!(!h.last_touched_data());
        h.redo(&mut p).unwrap();
        assert!(!h.last_touched_data());
        // Nothing to redo: nothing touched.
        h.undo(&mut p).unwrap();
        h.undo(&mut p).unwrap();
        assert!(h.last_touched_data());
        assert_eq!(h.redo(&mut p).unwrap().as_deref(), Some("Change data"));
        h.redo(&mut p).unwrap();
        assert!(h.redo(&mut p).unwrap().is_none());
        assert!(!h.last_touched_data());

        // A transaction touches data when any of its commands does.
        h.transaction(&mut p, "Both", |h, p| {
            h.execute(p, Box::new(DataChange))?;
            h.execute(
                p,
                Box::new(AddLayer {
                    layer: layer("B"),
                    index: None,
                }),
            )
        })
        .unwrap();
        h.undo(&mut p).unwrap();
        assert!(h.last_touched_data());
        h.redo(&mut p).unwrap();
        assert!(h.last_touched_data());
        // And a failed one, whose data commands were reverted.
        let failed = h.transaction(&mut p, "Fails", |h, p| {
            h.execute(p, Box::new(DataChange))?;
            Err::<(), _>(CommandError::Other("no".into()))
        });
        assert!(failed.is_err());
        assert!(h.last_touched_data());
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
    fn abort_reverts_the_open_transaction() {
        let mut p = Project::new("t");
        let mut h = History::new();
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
        h.begin("Several");
        h.execute(&mut p, Box::new(RenameLayer::new(a_id, "Renamed")))
            .unwrap();
        h.execute(&mut p, Box::new(RemoveLayer::new(a_id))).unwrap();
        h.abort(&mut p).unwrap();
        assert_eq!(p.layers[0].name, "A");
        assert_eq!(h.undo_label(), Some("Add layer “A”"));
        // Nothing is open any more: the next command is its own step.
        h.execute(&mut p, Box::new(RemoveLayer::new(a_id))).unwrap();
        assert_eq!(h.undo_label(), Some("Remove layer “A”"));
    }

    /// A command whose `apply` always fails.
    #[derive(Debug)]
    struct Fails;

    impl Command for Fails {
        fn label(&self) -> String {
            "Fail".into()
        }
        fn apply(&mut self, _: &mut Project) -> Result<(), CommandError> {
            Err(CommandError::Other("refused".into()))
        }
        fn revert(&mut self, _: &mut Project) -> Result<(), CommandError> {
            Ok(())
        }
    }

    #[test]
    fn transaction_records_one_step_on_success() {
        let mut p = Project::new("t");
        let mut h = History::new();
        let a = layer("A");
        let a_id = a.id;
        let n = h
            .transaction(&mut p, "Both", |h, p| {
                h.execute(
                    p,
                    Box::new(AddLayer {
                        layer: a,
                        index: None,
                    }),
                )?;
                h.execute(p, Box::new(RenameLayer::new(a_id, "B")))?;
                Ok::<_, CommandError>(2)
            })
            .unwrap();
        assert_eq!(n, 2);
        assert!(!h.is_open());
        assert_eq!(h.undo_label(), Some("Both"));
        h.undo(&mut p).unwrap();
        assert!(p.layers.is_empty());
        assert!(!h.can_undo());
    }

    #[test]
    fn transaction_reverts_and_closes_on_error() {
        let mut p = Project::new("t");
        let mut h = History::new();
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
        let result = h.transaction(&mut p, "Half", |h, p| {
            h.execute(p, Box::new(RenameLayer::new(a_id, "Renamed")))?;
            h.execute(p, Box::new(Fails))
        });
        assert!(matches!(result, Err(CommandError::Other(m)) if m == "refused"));
        assert!(!h.is_open());
        assert_eq!(p.layers[0].name, "A");
        assert_eq!(h.undo_label(), Some("Add layer “A”"));
        // The next command is its own step, not folded into "Half".
        h.execute(&mut p, Box::new(RenameLayer::new(a_id, "Next")))
            .unwrap();
        assert_eq!(h.undo_label(), Some("Rename layer"));
        h.undo(&mut p).unwrap();
        assert_eq!(p.layers[0].name, "A");
        assert_eq!(h.undo_label(), Some("Add layer “A”"));
    }

    #[test]
    fn nested_transaction_joins_the_open_one() {
        let mut p = Project::new("t");
        let mut h = History::new();
        let a = layer("A");
        let a_id = a.id;
        h.begin("Agent turn");
        h.execute(
            &mut p,
            Box::new(AddLayer {
                layer: a,
                index: None,
            }),
        )
        .unwrap();
        h.transaction(&mut p, "Inner", |h, p| {
            h.execute(p, Box::new(RenameLayer::new(a_id, "B")))
        })
        .unwrap();
        // The inner error is left to the outer transaction's owner.
        assert!(
            h.transaction(&mut p, "Inner", |h, p| h.execute(p, Box::new(Fails)))
                .is_err()
        );
        assert!(h.is_open());
        h.end();
        assert_eq!(h.undo_label(), Some("Agent turn"));
        h.undo(&mut p).unwrap();
        assert!(p.layers.is_empty());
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
    fn set_raster_style_apply_and_revert() {
        use crate::project::RasterSource;
        use crate::style::{BandStyle, RasterStyle, Resampling};
        fn style_of(p: &Project) -> &RasterStyle {
            match &p.layers[0].kind {
                LayerKind::Raster { style, .. } => style,
                _ => unreachable!(),
            }
        }
        let mut p = Project::new("t");
        let mut h = History::new();
        let dem = Layer::raster(
            "dem",
            RasterSource::File {
                path: "dem.tif".into(),
            },
            RasterStyle::default(),
        );
        let id = dem.id;
        p.layers.push(dem);
        let stepped = RasterStyle {
            bands: BandStyle::SingleBand {
                band: 1,
                ramp: crate::style::RampSpec::Named("magma".into()),
                min: Some(0.0),
                max: Some(10.0),
                interpolate: false,
            },
            resampling: Resampling::Nearest,
            nodata_transparent: false,
        };
        h.execute(&mut p, Box::new(SetRasterStyle::new(id, stepped.clone())))
            .unwrap();
        assert_eq!(style_of(&p), &stepped);
        assert_eq!(h.undo(&mut p).unwrap().as_deref(), Some("Change style"));
        assert_eq!(style_of(&p), &RasterStyle::default());
        h.redo(&mut p).unwrap();
        assert_eq!(style_of(&p), &stepped);

        let a = layer("A");
        let a_id = a.id;
        p.layers.push(a);
        let err = h
            .execute(&mut p, Box::new(SetRasterStyle::new(a_id, stepped)))
            .unwrap_err();
        assert_eq!(err.to_string(), "layer “A” is not a raster layer");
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
                gradient: None,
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

    #[test]
    fn label_override_commands_apply_and_revert() {
        fn overrides(p: &Project) -> Vec<(i64, LabelOverride)> {
            p.layers[0]
                .kind
                .label_overrides()
                .unwrap()
                .iter()
                .map(|(k, v)| (*k, v.clone()))
                .collect()
        }
        let mut p = Project::new("t");
        let mut h = History::new();
        let a = layer("A");
        let id = a.id;
        p.layers.push(a);
        let moved = LabelOverride {
            position: Some([-5.0, 45.5]),
            ..Default::default()
        };
        let hidden = LabelOverride {
            hidden: true,
            ..Default::default()
        };

        // Set, then replace, then remove; each reverts to what was there.
        h.execute(
            &mut p,
            Box::new(SetLabelOverride::new(id, 3, Some(moved.clone()))),
        )
        .unwrap();
        assert_eq!(overrides(&p), [(3, moved.clone())]);
        h.execute(
            &mut p,
            Box::new(SetLabelOverride::new(id, 3, Some(hidden.clone()))),
        )
        .unwrap();
        assert_eq!(overrides(&p), [(3, hidden.clone())]);
        h.execute(&mut p, Box::new(SetLabelOverride::new(id, 3, None)))
            .unwrap();
        assert!(overrides(&p).is_empty());
        assert_eq!(h.undo(&mut p).unwrap().as_deref(), Some("Reset label"));
        assert_eq!(overrides(&p), [(3, hidden.clone())]);
        assert_eq!(h.undo(&mut p).unwrap().as_deref(), Some("Edit label"));
        assert_eq!(overrides(&p), [(3, moved.clone())]);
        h.undo(&mut p).unwrap();
        assert!(overrides(&p).is_empty());
        h.redo(&mut p).unwrap();
        assert_eq!(overrides(&p), [(3, moved.clone())]);

        // Clear takes every override and gives them back.
        h.execute(
            &mut p,
            Box::new(SetLabelOverride::new(id, 1, Some(hidden.clone()))),
        )
        .unwrap();
        h.execute(&mut p, Box::new(ClearLabelOverrides::new(id)))
            .unwrap();
        assert!(overrides(&p).is_empty());
        assert_eq!(h.undo(&mut p).unwrap().as_deref(), Some("Reset labels"));
        assert_eq!(overrides(&p), [(1, hidden.clone()), (3, moved)]);
        h.redo(&mut p).unwrap();
        assert!(overrides(&p).is_empty());

        // Not on a group, nor a missing layer.
        let group = Layer::group("G", Vec::new());
        let group_id = group.id;
        p.layers.push(group);
        let err = h
            .execute(&mut p, Box::new(ClearLabelOverrides::new(group_id)))
            .unwrap_err();
        assert_eq!(err.to_string(), "layer “G” is not a vector layer");
        assert!(matches!(
            h.execute(
                &mut p,
                Box::new(SetLabelOverride::new(LayerId::new(), 1, None))
            ),
            Err(CommandError::LayerNotFound(_))
        ));
    }

    // The layer tree

    /// The tree as text: names in drawing order, a group's children in
    /// parentheses.
    fn tree(p: &Project) -> String {
        fn walk(layers: &[Layer]) -> String {
            layers
                .iter()
                .map(|l| match l.children() {
                    Some(c) => format!("{}({})", l.name, walk(c)),
                    None => l.name.clone(),
                })
                .collect::<Vec<_>>()
                .join(" ")
        }
        walk(&p.layers)
    }

    fn id(p: &Project, name: &str) -> LayerId {
        fn walk(layers: &[Layer], name: &str) -> Option<LayerId> {
            layers.iter().find_map(|l| {
                if l.name == name {
                    Some(l.id)
                } else {
                    walk(l.children()?, name)
                }
            })
        }
        walk(&p.layers, name).unwrap_or_else(|| panic!("no layer {name}"))
    }

    const NESTED: &str = "A G(B H(C D)) E";

    /// `A G(B H(C D)) E`: vector layers A to E, groups G and H.
    fn nested() -> Project {
        let mut p = Project::new("t");
        let h = Layer::group("H", vec![layer("C"), layer("D")]);
        p.layers = vec![
            layer("A"),
            Layer::group("G", vec![layer("B"), h]),
            layer("E"),
        ];
        assert_eq!(tree(&p), NESTED);
        p
    }

    /// Run `cmd`, check the tree, then undo, redo and undo again.
    fn round_trip(p: &mut Project, cmd: Box<dyn Command>, expected: &str) {
        let before = p.clone();
        let mut h = History::new();
        h.execute(p, cmd).unwrap();
        assert_eq!(tree(p), expected);
        let after = p.clone();
        h.undo(p).unwrap();
        assert_eq!(*p, before, "undo restores the tree");
        h.redo(p).unwrap();
        assert_eq!(*p, after, "redo gives the same tree, ids included");
        h.undo(p).unwrap();
        assert_eq!(*p, before);
    }

    #[test]
    fn move_layer_within_and_across_groups() {
        let mut p = nested();
        let (e, c, d, g, h) = (
            id(&p, "E"),
            id(&p, "C"),
            id(&p, "D"),
            id(&p, "G"),
            id(&p, "H"),
        );
        let cases = [
            (e, Some(h), 0, "A G(B H(E C D))"),
            (c, None, 0, "C A G(B H(D)) E"),
            (c, Some(h), 1, "A G(B H(D C)) E"),
            (d, Some(h), 0, "A G(B H(D C)) E"),
            (h, None, 99, "A G(B) E H(C D)"),
            (g, None, 2, "A E G(B H(C D))"),
            (id(&p, "A"), Some(g), 1, "G(B A H(C D)) E"),
        ];
        for (layer, parent, index, expected) in cases {
            round_trip(
                &mut p,
                Box::new(MoveLayer::new(layer, parent, index)),
                expected,
            );
            assert_eq!(tree(&p), NESTED);
        }
    }

    #[test]
    fn move_layer_refuses_impossible_moves() {
        let mut p = nested();
        let mut h = History::new();
        let (b, g) = (id(&p, "B"), id(&p, "G"));
        for (layer, parent, message) in [
            (
                g,
                Some(g),
                "cannot move group “G” into itself or a group inside it",
            ),
            (
                g,
                Some(id(&p, "H")),
                "cannot move group “G” into itself or a group inside it",
            ),
            (id(&p, "A"), Some(b), "layer “B” is not a group"),
        ] {
            let err = h
                .execute(&mut p, Box::new(MoveLayer::new(layer, parent, 0)))
                .unwrap_err();
            assert_eq!(err.to_string(), message);
        }
        assert!(matches!(
            h.execute(&mut p, Box::new(MoveLayer::new(LayerId::new(), None, 0))),
            Err(CommandError::LayerNotFound(_))
        ));
        assert!(matches!(
            h.execute(&mut p, Box::new(MoveLayer::new(b, Some(LayerId::new()), 0))),
            Err(CommandError::LayerNotFound(_))
        ));
        assert_eq!(tree(&p), NESTED);
        assert!(!h.can_undo(), "failed moves are not recorded");
    }

    #[test]
    fn group_layers_at_the_first_in_drawing_order() {
        let mut p = nested();
        let (a, b, c, d, e, g) = (
            id(&p, "A"),
            id(&p, "B"),
            id(&p, "C"),
            id(&p, "D"),
            id(&p, "E"),
            id(&p, "G"),
        );
        let cases = [
            (vec![d, b], "A G(N(B D) H(C)) E"),
            (vec![e, a], "N(A E) G(B H(C D))"),
            (vec![c], "A G(B H(N(C) D)) E"),
            // C is in G, so it goes along with it.
            (vec![e, c, g, c], "A N(G(B H(C D)) E)"),
            (vec![a, d], "N(A D) G(B H(C)) E"),
        ];
        for (ids, expected) in cases {
            let cmd = GroupLayers::new(ids, "N");
            let group = cmd.group_id;
            round_trip(&mut p, Box::new(cmd), expected);
            assert!(p.layer(group).is_none());
        }

        let mut h = History::new();
        let cmd = GroupLayers::new(vec![b, d], "N");
        let group = cmd.group_id;
        h.execute(&mut p, Box::new(cmd)).unwrap();
        assert_eq!(p.layer(group).unwrap().name, "N");
        h.undo(&mut p).unwrap();
        h.redo(&mut p).unwrap();
        assert_eq!(p.locate(group), Some((Some(g), 0)), "redo keeps the id");

        let err = h
            .execute(&mut p, Box::new(GroupLayers::new(Vec::new(), "N")))
            .unwrap_err();
        assert_eq!(err.to_string(), "no layers to group");
        assert!(matches!(
            h.execute(
                &mut p,
                Box::new(GroupLayers::new(vec![a, LayerId::new()], "N"))
            ),
            Err(CommandError::LayerNotFound(_))
        ));
        assert_eq!(h.undo_label(), Some("Group layers"));
    }

    #[test]
    fn ungroup_layers_in_place() {
        let mut p = nested();
        let (b, g, h) = (id(&p, "B"), id(&p, "G"), id(&p, "H"));
        round_trip(&mut p, Box::new(UngroupLayers::new(h)), "A G(B C D) E");
        round_trip(&mut p, Box::new(UngroupLayers::new(g)), "A B H(C D) E");
        let empty = Layer::group("Empty", Vec::new());
        let empty_id = empty.id;
        p.layers.insert(1, empty);
        round_trip(&mut p, Box::new(UngroupLayers::new(empty_id)), NESTED);

        let mut history = History::new();
        let err = history
            .execute(&mut p, Box::new(UngroupLayers::new(b)))
            .unwrap_err();
        assert_eq!(err.to_string(), "layer “B” is not a group");
        assert!(!history.can_undo());
    }

    #[test]
    fn remove_nested_layer_restores_position() {
        let mut p = nested();
        let (c, h) = (id(&p, "C"), id(&p, "H"));
        round_trip(&mut p, Box::new(RemoveLayer::new(c)), "A G(B H(D)) E");
        round_trip(&mut p, Box::new(RemoveLayer::new(h)), "A G(B) E");
    }

    #[test]
    fn layer_properties_undo_redo() {
        let mut p = nested();
        let mut h = History::new();
        let c = id(&p, "C");
        let before = p.clone();
        h.execute(&mut p, Box::new(SetLayerOpacity::new(c, 0.25)))
            .unwrap();
        h.execute(&mut p, Box::new(SetLayerBlend::new(c, BlendMode::Multiply)))
            .unwrap();
        h.execute(&mut p, Box::new(SetLayerLocked::new(c, true)))
            .unwrap();
        h.execute(
            &mut p,
            Box::new(SetLayerScaleRange::new(c, Some(1e6), Some(5e7))),
        )
        .unwrap();
        let after = p.clone();
        let layer = p.layer(c).unwrap();
        assert_eq!(layer.opacity, 0.25);
        assert_eq!(layer.blend, BlendMode::Multiply);
        assert!(layer.locked);
        assert_eq!((layer.min_scale, layer.max_scale), (Some(1e6), Some(5e7)));

        let labels: Vec<_> = (0..4).map(|_| h.undo(&mut p).unwrap().unwrap()).collect();
        assert_eq!(
            labels,
            [
                "Change scale range",
                "Lock layer",
                "Change blend mode",
                "Change opacity"
            ]
        );
        assert_eq!(p, before);
        for _ in 0..4 {
            h.redo(&mut p).unwrap();
        }
        assert_eq!(p, after);
        assert_eq!(SetLayerLocked::new(c, false).label(), "Unlock layer");
        assert!(matches!(
            h.execute(&mut p, Box::new(SetLayerOpacity::new(LayerId::new(), 0.5))),
            Err(CommandError::LayerNotFound(_))
        ));
    }

    /// The issue's acceptance case at the model level: 20 layers reordered,
    /// grouped, nested and ungrouped by a long deterministic sequence of
    /// commands; undoing every step walks back through the same trees, and
    /// redoing them all arrives at the same final tree, ids included.
    #[test]
    fn twenty_layer_reorder_round_trip() {
        let mut p = Project::new("t");
        p.layers = (0..20).map(|i| layer(&format!("L{i}"))).collect();
        let mut h = History::new();
        let mut states = vec![p.clone()];
        // A small LCG, so the sequence is the same on every run.
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = |n: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((seed >> 33) as usize) % n.max(1)
        };
        let all_ids = |p: &Project| {
            fn walk(layers: &[Layer], out: &mut Vec<LayerId>) {
                for l in layers {
                    out.push(l.id);
                    if let Some(c) = l.children() {
                        walk(c, out);
                    }
                }
            }
            let mut out = Vec::new();
            walk(&p.layers, &mut out);
            out
        };
        let mut groups = 0;
        let mut refused = 0;
        for step in 0..200 {
            let ids = all_ids(&p);
            let target = ids[next(ids.len())];
            let cmd: Box<dyn Command> = match step % 10 {
                0 | 5 => {
                    let others = [target, ids[next(ids.len())], ids[next(ids.len())]];
                    groups += 1;
                    Box::new(GroupLayers::new(others.to_vec(), format!("G{groups}")))
                }
                7 => Box::new(UngroupLayers::new(target)),
                _ => {
                    let group_ids: Vec<LayerId> = ids
                        .iter()
                        .copied()
                        .filter(|i| p.layer(*i).unwrap().is_group())
                        .collect();
                    let parent = match next(group_ids.len() + 1) {
                        0 => None,
                        i => Some(group_ids[i - 1]),
                    };
                    let len = p.children_of(parent).map_or(0, Vec::len);
                    Box::new(MoveLayer::new(target, parent, next(len + 1)))
                }
            };
            match h.execute(&mut p, cmd) {
                Ok(()) => states.push(p.clone()),
                Err(_) => refused += 1,
            }
        }
        let leaves = |p: &Project| {
            all_ids(p)
                .into_iter()
                .filter(|i| !p.layer(*i).unwrap().is_group())
                .count()
        };
        assert_eq!(leaves(&p), 20, "no layer lost or duplicated");
        assert!(states.len() > 150, "{} steps applied", states.len() - 1);
        assert!(refused > 0, "some moves into a group's own subtree");
        assert!(
            p.layers
                .iter()
                .any(|l| l.children().is_some_and(|c| c.iter().any(Layer::is_group))),
            "the sequence nests groups: {}",
            tree(&p)
        );

        let last = states.pop().unwrap();
        while let Some(expected) = states.pop() {
            h.undo(&mut p).unwrap();
            assert_eq!(p, expected);
        }
        assert!(!h.can_undo());
        while h.can_redo() {
            h.redo(&mut p).unwrap();
        }
        assert_eq!(p, last);
    }
}

mod terrain;
pub use terrain::{ApplyTerrainEdit, SetTerrainPreset};
