//! Original editable page illustration for the fire-lookout reference map.
//! The plate cites the 1955 USDA Forest Service Fireman's Guide and the
//! USGS description of true, grid and magnetic north. It uses original
//! schematic geometry and contains no geographic station or fire positions.
use super::*;
use crate::ValidationProblem;
use carto_core::art::PT_PER_MM;

/// Place the panel from its top-left trim-relative corner. Width in points
/// scales the whole composition, including its text and strokes.
#[derive(
    Debug,
    Default,
    Clone,
    Copy,
    PartialEq,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct FireFinderPlacement {
    pub at_pt: Option<[f64; 2]>,
    pub width_pt: Option<f64>,
}

fn refuse(field: &str, why: &str) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: format!("/{field}"),
        code: "range".into(),
        message: why.into(),
    }])
}

impl Session {
    /// Insert the original plate as one ordinary group and one undo step.
    /// Every descendant is fresh; the document contains all artwork offline.
    pub fn add_fire_finder(
        &mut self,
        page_id: &str,
        placement: FireFinderPlacement,
    ) -> Result<ArtRecord, SessionError> {
        self.terrain_writable()?;
        let page_id = self.existing_page(page_id)?;
        let page = self.project.page(page_id).expect("existing page");
        let [w, h] = page.size_pt;
        let template: Page = serde_json::from_str(include_str!("osborne-page.json"))?;
        let [tw, th] = template.size_pt;
        let gap = (12. * PT_PER_MM).min(w.min(h) * 0.04);
        let fit = 1.0_f64.min((w - 2. * gap) / tw).min((h - 2. * gap) / th);
        let width = placement.width_pt.unwrap_or(tw * fit);
        let scale = width / tw;
        let height = th * scale;
        if !width.is_finite() || width <= 0. || width > w || height > h {
            return Err(refuse(
                "width_pt",
                "Choose a positive panel width that fits this page at its original proportions.",
            ));
        }
        let [x, y] = placement.at_pt.unwrap_or([
            (w - width - gap).max(0.),
            (46. * PT_PER_MM).min((h - height - gap).max(0.)),
        ]);
        if !(x.is_finite()
            && y.is_finite()
            && x >= 0.
            && y >= 0.
            && x + width <= w + 1e-8
            && y + height <= h + 1e-8)
        {
            return Err(refuse(
                "at_pt",
                "Place the whole panel inside the page trim or choose a smaller width.",
            ));
        }
        let transform = [scale, 0., 0., scale, x, y];
        if carto_core::art::transform::invert(&transform).is_none() {
            return Err(refuse(
                "width_pt",
                "Choose a larger width to keep the panel editable.",
            ));
        }
        let (mut copy, _) = template
            .duplicate_with_links(template.name.clone())
            .map_err(SessionError::Other)?;
        let mut node = copy.items.pop().expect("one built-in plate");
        node.transform = transform;
        let id = node.id;
        self.execute_art_command(Box::new(AddArt {
            page: page_id,
            node,
            index: None,
        }))?;
        self.art_record(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carto_core::art::group::all_nodes;
    use carto_core::art::path_edit::NodePart;
    use std::collections::BTreeSet;

    fn poster() -> (Session, String) {
        let mut s = Session::new("Lookouts");
        let page = s
            .add_page(PageSpec {
                name: Some("Montana".into()),
                size_pt: PageSize::A2.size_pt(true),
                margins_pt: None,
                bleed_pt: None,
                index: None,
            })
            .unwrap();
        (s, page.id.to_string())
    }

    #[test]
    fn fire_finder_is_editable_and_independent_after_reopen() {
        let (mut s, page) = poster();
        let declared = crate::VisibilityAssumptions {
            observer_height_m: Some(7.),
            target_height_m: 0.,
            max_distance_m: 80000.,
            curvature_coefficient: 0.85714,
        };
        s.set_visibility_settings(declared, s.revision()).unwrap();
        let settings = s.project.visibility.clone();
        let before = s.project.pages.clone();
        let first = s
            .add_fire_finder(&page, FireFinderPlacement::default())
            .unwrap();
        let original = s.project.pages.clone();
        assert_eq!(
            s.project.schema_version, 15,
            "semantic arrows need the detailed-stroke reader"
        );
        s.undo().unwrap();
        assert_eq!(s.project.pages, before);
        s.redo().unwrap();
        assert_eq!(s.project.pages, original);
        let second = s
            .add_fire_finder(
                &page,
                FireFinderPlacement {
                    at_pt: Some([0., 0.]),
                    width_pt: Some(150.),
                },
            )
            .unwrap();
        let ids = |n: &ArtNode| {
            all_nodes(std::slice::from_ref(n))
                .into_iter()
                .map(|n| n.id)
                .collect::<BTreeSet<_>>()
        };
        assert_eq!(ids(&first.node).len(), 61);
        assert!(ids(&first.node).is_disjoint(&ids(&second.node)));
        s.undo().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("Fire Finder.bcarto");
        s.save_package(&file).unwrap();
        let mut reopened = Session::open_package(&file).unwrap();
        assert_eq!(reopened.project.pages, original);
        let nodes = all_nodes(std::slice::from_ref(&first.node));
        let named = |name: &str| {
            nodes
                .iter()
                .find(|n| n.name == name)
                .unwrap()
                .id
                .to_string()
        };
        assert_eq!(
            nodes
                .iter()
                .filter(|n| matches!(n.kind, ArtKind::Text { .. }))
                .count(),
            27
        );
        assert!(reopened.project.layers.is_empty());
        assert_eq!(reopened.project.visibility, settings);
        let ray_id = named("Station A · bearing 045");
        let a = reopened.path_get(&ray_id).unwrap().page_nodes;
        let b = reopened
            .path_get(&named("Station B · bearing 315"))
            .unwrap()
            .page_nodes;
        let close = |actual: f64, expected: f64| {
            assert!((actual - expected).abs() < 1e-6, "{actual} vs {expected}")
        };
        let mm = |xy: [f64; 2]| xy.map(|x| x / PT_PER_MM);
        // 58 mm between stations; the two 45-degree diagonals cross halfway across and 29 mm up.
        for (ray, x, bearing) in [(&a, 430., 45.), (&b, 488., 315.)] {
            let [x0, y0] = mm(ray[0].p);
            let [x1, y1] = mm(ray[1].p);
            close(x0, x);
            close(y0, 223.);
            close(
                (x1 - x0).atan2(y0 - y1).to_degrees().rem_euclid(360.),
                bearing,
            );
            let t = (194. - y0) / (y1 - y0);
            assert!((0.0..1.0).contains(&t));
            close(x0 + t * (x1 - x0), 459.);
        }
        let ticks = reopened
            .path_get(&named("Azimuth graduations · 5 degree illustration"))
            .unwrap();
        assert_eq!(ticks.page_nodes.len(), 144);
        let ring = reopened.path_get(&named("Graduated brass ring")).unwrap();
        assert_eq!(ring.page_nodes.len(), 4);
        for n in ring.page_nodes {
            let [x, y] = mm(n.p);
            close((x - 455.).hypot(y - 119.), 34.);
        }
        assert!(
            reopened
                .path_node_move(
                    &ray_id,
                    a[1].id,
                    NodePart::Anchor,
                    Some(482.26 * PT_PER_MM),
                    None
                )
                .unwrap()
        );
        reopened.undo().unwrap();
        assert_eq!(reopened.project.pages, original);

        let caption = named("Paired ray intersection caption");
        assert!(
            reopened
                .set_text(
                    &caption,
                    TextPatch {
                        content: Some("Illustrative smoke".into()),
                        ..TextPatch::default()
                    }
                )
                .unwrap()
        );
        assert!(matches!(
            reopened.text_get(&caption).unwrap().record.node.kind,
            ArtKind::Text { content, .. } if content == "Illustrative smoke"
        ));
        reopened.undo().unwrap();
        assert_eq!(reopened.project.pages, original);
        assert_eq!(reopened.project.visibility, settings);
    }

    #[test]
    fn fire_finder_refuses_uneditable_or_nonfitting_placement_without_changes() {
        let (mut s, page) = poster();
        let rev = s.revision();
        for width_pt in [f64::NAN, f64::INFINITY, 0., -1., f64::MIN_POSITIVE, 1e9] {
            assert!(
                s.add_fire_finder(
                    &page,
                    FireFinderPlacement {
                        width_pt: Some(width_pt),
                        at_pt: None
                    }
                )
                .is_err()
            );
        }
        for at_pt in [[-1., 0.], [0., -1.], [f64::INFINITY, 0.], [1000., 1100.]] {
            assert!(
                s.add_fire_finder(
                    &page,
                    FireFinderPlacement {
                        at_pt: Some(at_pt),
                        width_pt: None
                    }
                )
                .is_err()
            );
        }
        s.set_terrain_edit_permission(false);
        assert!(
            s.add_fire_finder(&page, FireFinderPlacement::default())
                .is_err()
        );
        assert!(s.project.pages[0].items.is_empty());
        assert_eq!(s.revision(), rev);
    }
}
