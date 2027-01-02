use super::*;
use crate::{
    page_export::MAX_FRAME_TERRAIN_PIXELS,
    scene_compare::{check_frame_clip, preflight::required_visibility},
    scene_labels::{capture_label_context, review_labels},
    scene_routes::{ROUTE_CASING_PT, supported},
    scene_surface::route,
    scene_transfer::disposition,
};
use FindingSeverity::{Error, Warning};
use carto_core::{
    art::image::{effective_ppi, page_size},
    scene_feature::SceneRole,
    scene_profile::TransferMode,
};
use std::collections::BTreeSet;

impl Frame<'_> {
    pub(super) fn inspect(&self, s: &Session, review: &mut Review<'_>) -> Result<(), SessionError> {
        self.control.check_cancelled()?;
        let missing = self.grid.width * self.grid.height - self.grid.valid_count;
        if missing > 0 || self.grid.datum.is_none() {
            let mut message = if missing > 0 {
                format!(
                    "{missing} elevation samples are missing from the draft grid. Review coverage around the subject."
                )
            } else {
                String::new()
            };
            if self.grid.datum.is_none() {
                if !message.is_empty() {
                    message.push(' ');
                }
                message.push_str(
                    "The vertical datum is unknown. Verify the source before combining heights.",
                );
            }
            review.emit(
                if self.grid.valid_count == 0 {
                    Error
                } else {
                    Warning
                },
                Issue::Source {
                    layer_id: Some(self.scene.surface.layer),
                    missing_samples: Some(missing),
                },
                message,
            )?;
        }
        self.resolution(s, review)?;
        self.layers(s, review)?;
        for f in required_visibility(&s.project, self.node.id, self.pose, self.grid, self.control)?
        {
            let status = match f.status {
                Visibility::Occluded => "behind the terrain",
                Visibility::Outside => "outside this view",
                Visibility::Borderline => "on an uncertain edge",
                Visibility::Unknown => "unverified",
                Visibility::Clear => continue,
            };
            review.emit(
                Error,
                Issue::Visibility {
                    layer_id: f.layer_id,
                    feature_id: f.feature_id,
                    label_id: f.label_id,
                    status: f.status,
                },
                format!(
                    "Required feature “{}” is {status}. Check its scene link or compare cameras.",
                    f.key
                ),
            )?;
        }
        self.labels(s, review)?;
        self.routes(s, review)?;
        self.control.check_cancelled()?;
        Ok(())
    }

    fn resolution(&self, s: &Session, review: &mut Review<'_>) -> Result<(), SessionError> {
        let Some(world) = s.project.world_transform(self.node.id) else {
            return review.emit(
                Error,
                Issue::Effect { layer_id: None },
                "Repair the terrain placement before estimating detail.",
            );
        };
        let [w, h] = self.size;
        let physical = page_size(&world, w, h);
        let effective_ppi = effective_ppi(
            &world,
            [0., 0., self.film[0].into(), self.film[1].into()],
            w,
            h,
        );
        // Only horizontal density is invariant under orthographic pitch.
        // Vertical resolution changes with slope and occlusion.
        let source_ppi = self.pose.camera.width_m / self.grid.resolution_m * 72. / physical[0];
        let required_ppi = super::super::artwork::PRINT_IMAGE_PPI;
        let requested_pixels = physical.map(|pt| (pt * required_ppi / 72.).ceil() as u64);
        let over =
            requested_pixels[0].saturating_mul(requested_pixels[1]) > MAX_FRAME_TERRAIN_PIXELS;
        let low = effective_ppi.iter().any(|p| *p < required_ppi) || source_ppi < required_ppi;
        if over || low {
            let tiled = review.report.request.profile == crate::PreflightProfile::Proof;
            let message = if over && tiled {
                format!(
                    "This frame needs tiled PNG at {required_ppi:.0} ppi. The source supplies {source_ppi:.0} samples/in horizontally. Review detail at actual size."
                )
            } else if over {
                format!(
                    "At {required_ppi:.0} ppi this frame exceeds the single-image budget for Final. Use the tiled proof to check detail at print size. The proof remains a draft."
                )
            } else {
                format!(
                    "Draft raster {:.0} × {:.0} ppi, source detail {source_ppi:.0} samples/in horizontally. Check against {required_ppi:.0} ppi at print size.",
                    effective_ppi[0], effective_ppi[1]
                )
            };
            review.emit(
                if over && !tiled { Error } else { Warning },
                Issue::Resolution {
                    effective_ppi,
                    source_ppi,
                    required_ppi,
                    requested_pixels,
                },
                message,
            )?;
        }
        Ok(())
    }

    fn layers(&self, s: &Session, review: &mut Review<'_>) -> Result<(), SessionError> {
        let terrain = self.scene.surface.layer;
        let water = self
            .scene
            .appearance
            .filter(|a| a.water_visible)
            .and_then(|a| a.water_layer);
        let mut layers = BTreeSet::from([terrain]);
        layers.extend(water);
        let active = |f: &&carto_core::scene_feature::SceneFeature| f.visible && !f.suppressed;
        layers.extend(self.scene.features.iter().filter(active).map(|f| f.layer));
        if let ArtKind::TerrainFrame { labels, .. } = &self.node.kind {
            layers.extend(labels.iter().filter(|l| !l.suppressed).map(|l| l.layer_id));
        }
        let mut credits = BTreeSet::new();
        for layer_id in layers {
            self.control.check_cancelled()?;
            let water_only = Some(layer_id) == water
                && !self
                    .scene
                    .features
                    .iter()
                    .filter(active)
                    .any(|f| f.layer == layer_id);
            let mode = if water_only {
                TransferMode::Bake
            } else {
                TransferMode::Preserve
            };
            match disposition(s, layer_id, layer_id != terrain, mode) {
                Ok(Some(credit)) => {
                    credits.insert(credit);
                }
                other => {
                    let reason = other.err().unwrap_or_else(|| {
                        "A local vector has no verified distribution rights. Use a cleared catalog edition with public attribution or remove this layer."
                            .into()
                    });
                    review.emit(
                        Error,
                        Issue::Rights {
                            layer_id,
                            credits: Vec::new(),
                        },
                        match s.project.layer(layer_id) {
                            Some(layer) => format!("“{}” · {reason}", layer.name),
                            None => reason,
                        },
                    )?;
                }
            }
            if s.project
                .layer(layer_id)
                .is_some_and(|l| l.effects.iter().any(|e| e.enabled()))
            {
                review.emit(
                    Error,
                    Issue::Effect { layer_id: Some(layer_id) },
                    "The terrain scene cannot reproduce this layer’s effects. Check its appearance.",
                )?;
            }
        }
        if !credits.is_empty() {
            review.emit(
                Warning,
                Issue::Rights {
                    layer_id: terrain,
                    credits: credits.into_iter().collect(),
                },
                "Check the terrain credits on the printed page and review disclosure of the site.",
            )?;
        }
        if s.project.art_chain(self.node.id).is_some_and(|chain| {
            chain
                .iter()
                .any(|n| n.appearance.effects().iter().any(|e| e.enabled()))
        }) {
            review.emit(
                Warning,
                Issue::Effect { layer_id: None },
                "A frame or group effect may rasterize lettering and routes. Check at print size.",
            )?;
        }
        Ok(())
    }

    fn labels(&self, s: &Session, review: &mut Review<'_>) -> Result<(), SessionError> {
        let ArtKind::TerrainFrame {
            labels,
            required_features,
            ..
        } = &self.node.kind
        else {
            return Ok(());
        };
        if !labels.iter().any(|l| !l.suppressed) {
            return Ok(());
        }
        let rows = capture_label_context(&s.project, self.node.id)
            .and_then(|ctx| review_labels(self.grid, self.pose, self.size, &ctx, self.control));
        let rows = match rows {
            Ok(rows) => rows,
            Err(e) => {
                self.control.check_cancelled()?;
                if matches!(e, SessionError::Cancelled) {
                    return Err(e);
                }
                return review.emit(
                    Error,
                    Issue::Effect { layer_id: None },
                    "Check artwork overlaps and masks. Terrain lettering could not be verified.",
                );
            }
        };
        let mut optional = Vec::new();
        for row in &rows {
            let Some(id) = &row.id else { continue };
            if row.suppressed || (row.problem.is_none() && (!row.leader || row.approved)) {
                continue;
            }
            if required_features
                .iter()
                .any(|r| r.feature_id.to_string() == row.feature_id)
            {
                review.emit(
                    Error,
                    Issue::Label {
                        label_id: id.clone(),
                        feature_id: row.feature_id.clone(),
                        status: row.visibility,
                        related_label_ids: Vec::new(),
                    },
                    format!(
                        "Review the required lettering “{}”. {}",
                        row.text,
                        row.problem
                            .as_deref()
                            .unwrap_or("Approve its current leader endpoint.")
                    ),
                )?;
            } else {
                optional.push((id, row));
            }
        }
        // Traditional warning receipts identify one code and artwork pair.
        // Group optional labels once and include every affected identity.
        if let Some((id, row)) = optional.first().copied() {
            let lead = if optional.len() == 1 {
                format!("Review the optional label “{}”.", row.text)
            } else {
                format!(
                    "Review {} optional labels, starting with “{}”.",
                    optional.len(),
                    row.text
                )
            };
            let related_label_ids = optional.iter().map(|(id, _)| (*id).clone()).collect();
            review.emit(
                Warning,
                Issue::Label {
                    label_id: id.clone(),
                    feature_id: row.feature_id.clone(),
                    status: row.visibility,
                    related_label_ids,
                },
                format!(
                    "{lead} {}",
                    row.problem
                        .as_deref()
                        .unwrap_or("Its leader will stay hidden until approved.")
                ),
            )?;
        }
        Ok(())
    }

    fn routes(&self, s: &Session, review: &mut Review<'_>) -> Result<(), SessionError> {
        let mut routes = self
            .scene
            .features
            .iter()
            .filter(|f| f.visible && !f.suppressed && f.role == SceneRole::Route)
            .peekable();
        if routes.peek().is_none() {
            return Ok(());
        }
        // The route solver sees the frame's film, before page and group clipping.
        let [w, h] = self.size;
        let clipped = check_frame_clip(&s.project, self.node.id, w, h).is_err();
        for f in routes {
            self.control.check_cancelled()?;
            let issue = Issue::Route {
                feature_id: f.id,
                layer_id: f.layer,
            };
            if clipped {
                review.emit(
                    Error,
                    issue,
                    format!(
                        "Route “{}” may be cropped. Keep the entire frame on the page and remove any group clip or mask.",
                        f.key
                    ),
                )?;
                continue;
            }
            let Some(line) = self
                .grid
                .features
                .iter()
                .find(|o| o.feature_id == f.id && supported(o))
            else {
                review.emit(
                    Error,
                    issue,
                    format!("Route “{}” has an unsupported height or style. Check its ground stroke and source.", f.key),
                )?;
                continue;
            };
            // The page solver checks the complete casing and visibility.
            // Only classify gaps here. Route Review computes policy metres.
            let result = route::solve(
                self.grid,
                self.pose,
                self.film,
                self.size,
                line,
                ROUTE_CASING_PT,
                None,
                self.control,
            );
            let message = match result {
                Ok(r)
                    if r.hidden_m == 0.
                        && r.clipped_m == 0.
                        && r.unknown_m == 0.
                        && r.visible_m > 0. =>
                {
                    continue;
                }
                Ok(_) => {
                    "has hidden, clipped or unresolved sections. Review route gaps before Final."
                }
                Err(SessionError::Cancelled) => return Err(SessionError::Cancelled),
                Err(_) => "could not be resolved. Check geometry and the terrain coverage.",
            };
            review.emit(Error, issue, format!("Route “{}” {message}", f.key))?;
        }
        Ok(())
    }
}
