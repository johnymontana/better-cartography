//! Parametric shape tools (#871). The native palette and the capability
//! adapter use these same constructors, defaults, validation and history.
use super::*;
use carto_core::Color;

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShapeType {
    Rect,
    Ellipse,
    Polygon,
    Star,
    Line,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShapeSpec {
    pub kind: ShapeType,
    pub at_pt: [f64; 2],
    pub size_pt: [f64; 2],
    pub corner_pt: Option<f64>,
    pub sides: Option<u16>,
    pub points: Option<u16>,
    pub inner: Option<f64>,
}

impl Session {
    pub fn add_shape(&mut self, page_id: &str, spec: ShapeSpec) -> Result<ArtRecord, SessionError> {
        let page = self.existing_page(page_id)?;
        let [w, h] = spec.size_pt;
        let (name, kind) = match spec.kind {
            ShapeType::Rect => ("Rectangle", ArtKind::Rect { w, h, corner: 0. }),
            ShapeType::Ellipse => ("Ellipse", ArtKind::Ellipse { w, h }),
            ShapeType::Polygon => ("Polygon", ArtKind::Polygon { w, h, sides: 6 }),
            ShapeType::Star => (
                "Star",
                ArtKind::Star {
                    w,
                    h,
                    points: 5,
                    inner: 0.5,
                },
            ),
            ShapeType::Line => ("Line", ArtKind::Line { w, h }),
        };
        let mut node = ArtNode::new(name, kind);
        node.transform[4] = spec.at_pt[0];
        node.transform[5] = spec.at_pt[1];
        node.appearance = Appearance::none()
            .with_fill(
                (!matches!(spec.kind, ShapeType::Line))
                    .then(|| Paint::solid(Color::rgb(0x8e, 0x8e, 0x93))),
            )
            .with_stroke(Some(Stroke::solid(Color::BLACK, 1.)));
        let patch = ArtPatch {
            corner_pt: spec.corner_pt,
            sides: spec.sides,
            points: spec.points,
            inner: spec.inner,
            ..Default::default()
        };
        let node = patch
            .apply_to(&node, &self.project.swatches)
            .map_err(|e| refused("/shape", e))?;
        let id = node.id;
        let mut candidate = self.project.clone();
        AddArt {
            page,
            node: node.clone(),
            index: None,
        }
        .apply(&mut candidate)?;
        if !crate::package_io::fits_after_import(candidate)? {
            return Err(invalid(
                "/page_id",
                "Adding this shape exceeds the project metadata limit.",
            ));
        }
        self.execute_art_command(Box::new(AddArt {
            page,
            node,
            index: None,
        }))?;
        self.art_record(id)
    }

    pub fn expand_shape(&mut self, art_id: &str) -> Result<ArtRecord, SessionError> {
        let id = self.existing_art(art_id)?;
        self.check_art_unlocked(id)?;
        let node = self.project.art(id).expect("checked above");
        if !node.kind.is_parametric_shape() {
            return Err(invalid(
                "/art_id",
                "Choose a rectangle, ellipse, polygon, star or line.",
            ));
        }
        // Expanding a tiny star record can create hundreds of path nodes.
        // Refuse it before history if the new document could not be saved.
        let mut candidate = self.project.clone();
        SetArt::expand_shape(id).apply(&mut candidate)?;
        if !crate::package_io::fits_after_import(candidate)? {
            return Err(invalid(
                "/art_id",
                "Expanding this shape exceeds the project metadata limit.",
            ));
        }
        self.execute_art_command(Box::new(SetArt::expand_shape(id)))?;
        self.art_record(id)
    }
}
