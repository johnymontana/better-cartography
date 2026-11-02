//! Insert, edit and expand native parametric artwork in one history step.
use super::*;
use carto_core::art::shape::ShapeEdit;
pub use carto_core::art::shape::ShapeGeometry;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ShapeSpec {
    #[serde(default)]
    pub name: Option<String>,
    /// Top-left for area shapes or the first endpoint of a line.
    pub at_pt: [f64; 2],
    pub geometry: ShapeGeometry,
    #[serde(default)]
    pub fill: Option<PaintRef>,
    #[serde(default)]
    pub stroke: Option<PaintRef>,
    #[serde(default)]
    pub stroke_width_pt: Option<f64>,
    #[serde(default)]
    pub index: Option<usize>,
}

impl Session {
    pub fn add_shape(&mut self, page_id: &str, spec: ShapeSpec) -> Result<ArtRecord, SessionError> {
        let command = self.prepare_add_shape(page_id, spec)?;
        let id = command.node.id;
        self.execute_art_command(Box::new(command))?;
        self.art_record(id)
    }

    pub(crate) fn prepare_add_shape(
        &self,
        page_id: &str,
        mut spec: ShapeSpec,
    ) -> Result<AddArt, SessionError> {
        self.terrain_writable()?;
        if spec.fill.is_none() && spec.stroke.is_none() && spec.stroke_width_pt.is_none() {
            if matches!(spec.geometry, ShapeGeometry::Line { .. }) {
                spec.stroke = Some(carto_core::Color::BLACK.into());
            } else {
                spec.fill = Some(carto_core::Color::BLACK.into());
            }
        }
        self.shape_command(page_id, spec, "/shape")
    }

    pub(super) fn shape_command(
        &self,
        page_id: &str,
        spec: ShapeSpec,
        prefix: &str,
    ) -> Result<AddArt, SessionError> {
        let page = self.existing_page(page_id)?;
        if spec.stroke.is_none() && spec.stroke_width_pt.is_some() {
            return Err(invalid(
                "/stroke_width_pt",
                "a stroke width needs a stroke colour",
            ));
        }
        let kind = ArtKind::from(spec.geometry);
        let name = spec.name.map_or_else(
            || {
                let noun = kind.noun();
                let count = self
                    .project
                    .pages
                    .iter()
                    .flat_map(|page| carto_core::art::group::all_nodes(&page.items))
                    .filter(|node| node.kind.kind_name() == kind.kind_name())
                    .count();
                format!(
                    "{}{} {}",
                    noun[..1].to_ascii_uppercase(),
                    &noun[1..],
                    count + 1
                )
            },
            |name| name.trim().to_owned(),
        );
        let mut node = ArtNode::new(name, kind);
        [node.transform[4], node.transform[5]] = spec.at_pt;
        node.appearance = Appearance::none()
            .with_fill(self.resolve_paint(spec.fill.as_ref(), ArtField::Fill)?)
            .with_stroke(
                self.resolve_paint(spec.stroke.as_ref(), ArtField::Stroke)?
                    .map(|paint| {
                        Stroke::new(
                            paint,
                            spec.stroke_width_pt.unwrap_or(DEFAULT_STROKE_WIDTH_PT),
                        )
                    }),
            );
        node.validate().map_err(|error| refused(prefix, error))?;
        Ok(AddArt {
            page,
            node,
            index: spec.index,
        })
    }

    pub(crate) fn prepare_set_shape(
        &self,
        art_id: &str,
        geometry: ShapeGeometry,
    ) -> Result<Option<SetArt>, SessionError> {
        let command = self.shape_edit(art_id, ShapeEdit::Set(geometry))?;
        let node = self
            .project
            .art(command.id)
            .ok_or_else(|| invalid("/art_id", "artwork was removed"))?;
        Ok((node.kind.shape_geometry() != Some(geometry)).then_some(command))
    }

    pub fn set_shape(
        &mut self,
        art_id: &str,
        geometry: ShapeGeometry,
    ) -> Result<bool, SessionError> {
        let Some(command) = self.prepare_set_shape(art_id, geometry)? else {
            return Ok(false);
        };
        self.execute_art_command(Box::new(command))?;
        Ok(true)
    }

    fn shape_edit(&self, art_id: &str, edit: ShapeEdit) -> Result<SetArt, SessionError> {
        self.terrain_writable()?;
        let id = self.existing_art(art_id)?;
        self.check_art_unlocked(id)?;
        let patch = ArtPatch {
            shape_edit: Some(edit),
            ..ArtPatch::default()
        };
        let node = self
            .project
            .art(id)
            .ok_or_else(|| invalid("/art_id", "artwork was removed"))?;
        patch
            .apply_to(node, &self.project.swatches)
            .map_err(|error| refused("", error))?;
        Ok(SetArt::new(id, patch))
    }

    pub(crate) fn prepare_expand_shape(&self, art_id: &str) -> Result<SetArt, SessionError> {
        self.shape_edit(art_id, ShapeEdit::Expand)
    }

    pub fn expand_shape(&mut self, art_id: &str) -> Result<bool, SessionError> {
        let command = self.prepare_expand_shape(art_id)?;
        self.execute_art_command(Box::new(command))?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::revision::content_json;
    use serde_json::{Value, json};
    use std::fs;

    #[test]
    fn parametric_shape_read_only_refuses_all_writes_before_history() {
        let mut session = Session::new("Read-only shapes");
        let page = session
            .add_page(serde_json::from_value(json!({"size_pt":[300,400]})).unwrap())
            .unwrap()
            .id
            .to_string();
        let spec: ShapeSpec = serde_json::from_value(
            json!({"geometry":{"type":"ellipse","w":40,"h":24},"at_pt":[6,8]}),
        )
        .unwrap();
        let art = session
            .add_shape(&page, spec.clone())
            .unwrap()
            .node
            .id
            .to_string();
        let before = session.project_json().unwrap();
        let revision = session.revision();
        let undo = session.undo_label().map(str::to_owned);
        session.set_terrain_edit_permission(false);
        assert!(matches!(
            session.add_shape(&page, spec),
            Err(SessionError::TerrainReadOnly)
        ));
        assert!(matches!(
            session.set_shape(&art, ShapeGeometry::Ellipse { w: 48., h: 24. }),
            Err(SessionError::TerrainReadOnly)
        ));
        assert!(matches!(
            session.expand_shape(&art),
            Err(SessionError::TerrainReadOnly)
        ));
        assert_eq!(session.project_json().unwrap(), before);
        assert_eq!(session.revision(), revision);
        assert_eq!(session.undo_label(), undo.as_deref());
    }

    #[test]
    fn parametric_shape_preserves_group_placement_appearance_and_minimum_reader_through_history() {
        let mut s = Session::new("Shape proof");
        let page = s
            .add_page(serde_json::from_value(json!({"size_pt":[300,400]})).unwrap())
            .unwrap()
            .id
            .to_string();
        let rect = s
            .add_shape(
                &page,
                serde_json::from_value(
                    json!({"geometry":{"type":"rect","w":40,"h":24,"corner":8},"at_pt":[6,8]}),
                )
                .unwrap(),
            )
            .unwrap();
        assert_eq!(s.project.schema_version, 6);
        let spec=serde_json::from_value(json!({"geometry":{"type":"ellipse","w":28,"h":28},"at_pt":[48,22],"fill":"#228811","stroke":"#224488","stroke_width_pt":4})).unwrap();
        let shape = s.add_shape(&page, spec).unwrap().node.id.to_string();
        let group = s
            .art_group(&[shape.clone(), rect.node.id.to_string()], Some("Marks"))
            .unwrap()
            .node
            .id
            .to_string();
        s.set_art(
            &group,
            ArtPatch {
                transform: Some([1.2, 0.2, -0.3, 0.8, 40., 12.]),
                ..ArtPatch::default()
            },
        )
        .unwrap();
        let size = 40. * 72. / 25.4;
        let round = ShapeGeometry::Ellipse { w: size, h: size };
        assert!(s.set_shape(&shape, round).unwrap());
        let rev = s.revision();
        assert!(!s.set_shape(&shape, round).unwrap());
        assert!(
            s.set_shape(&shape, ShapeGeometry::Line { to: [4., 5.] })
                .is_err()
        );
        assert!(
            s.set_shape(&shape, ShapeGeometry::Ellipse { w: 0., h: size })
                .is_err()
        );
        assert_eq!(s.revision(), rev);
        s.set_art_locked(&group, true).unwrap();
        assert!(s.expand_shape(&shape).is_err());
        assert!(s.set_shape(&shape, round).is_err());
        s.set_art_locked(&group, false).unwrap();
        let before = s.art_get(&shape).unwrap();
        let doc = content_json(&s.project_json().unwrap());
        assert_eq!(doc["schema_version"], 17);
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("Shapes.bcarto");
        s.save_package(&package).unwrap();
        let manifest: Value =
            serde_json::from_slice(&fs::read(package.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["schema_version"], 17);
        assert_eq!(
            Session::open_package(&package)
                .unwrap()
                .art_get(&shape)
                .unwrap(),
            before
        );
        for bad in [6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 18] {
            let mut forged = doc.clone();
            forged["schema_version"] = json!(bad);
            assert!(
                serde_json::from_value::<carto_core::Project>(forged).is_err(),
                "{bad}"
            );
        }
        assert!(s.expand_shape(&shape).unwrap());
        let after = s.art_get(&shape).unwrap();
        assert_eq!(after.node.id, before.node.id);
        assert_eq!(after.node.transform, before.node.transform);
        assert_eq!(after.node.appearance, before.node.appearance);
        assert_eq!(after.parent_id, before.parent_id);
        assert_eq!(after.index, before.index);
        assert_eq!(after.node.name, before.node.name);
        assert_eq!(after.node.visible, before.node.visible);
        assert_eq!(s.path_get(&shape).unwrap().node_count, 4);
        assert_eq!(s.project.schema_version, 6);
        let mut old: Value = serde_json::from_str(&s.project_json().unwrap()).unwrap();
        old["schema_version"] = json!(17);
        assert!(serde_json::from_value::<carto_core::Project>(old).is_err());
        s.save_package(&package).unwrap();
        let manifest: Value =
            serde_json::from_slice(&fs::read(package.join("manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["schema_version"], 6);
        s.undo().unwrap();
        assert_eq!(content_json(&s.project_json().unwrap()), doc);
        s.redo().unwrap();
        assert_eq!(s.art_get(&shape).unwrap(), after);
        assert_eq!(s.project.schema_version, 6);
    }
}
