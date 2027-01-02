//! Check the actual layer set of each view and page frame. In particular a page's
//! visible attribution cannot grant rights to a view or to a different page.
use std::collections::HashSet;

use carto_core::{
    ArtKind, Layer, LayerId, LayerKind, RasterSource, VectorSource,
    art::{AttributionScope, group::visible_nodes},
    published::{
        manifest::{
            Finding,
            FindingKind::{self, Blocked, Omitted, Retained, Transformed},
        },
        profile::{PublishQuality, PublishSheet, ReaderMapSettings},
        schema::RELEASED_READER,
    },
};

use super::credits::credits_fit;
use crate::{Session, art::attribution::framed_projects, catalog_rights::CatalogUse};

#[derive(Clone, Copy)]
enum Surface {
    View,
    Page,
    ReprojectedFrame,
}

pub(super) struct Review<'a> {
    session: &'a Session,
    settings: &'a ReaderMapSettings,
    findings: &'a mut Vec<Finding>,
    seen: HashSet<LayerId>,
    active: HashSet<LayerId>,
}

impl<'a> Review<'a> {
    pub(super) fn new(
        session: &'a Session,
        settings: &'a ReaderMapSettings,
        findings: &'a mut Vec<Finding>,
    ) -> Self {
        Self {
            session,
            settings,
            findings,
            seen: HashSet::new(),
            active: HashSet::new(),
        }
    }

    fn add(&mut self, kind: FindingKind, code: &str, subject: &str, message: impl Into<String>) {
        self.findings.push(Finding {
            kind,
            code: code.into(),
            subject: subject.into(),
            message: message.into(),
        });
    }

    pub(super) fn block_size(
        &mut self,
        sheet: u32,
        groups: usize,
        choices: &[super::SheetEstimate],
    ) {
        let subject = format!("Sheet {sheet}");
        if groups > 8 {
            self.add(
                Blocked,
                "toggle_limit",
                &subject,
                format!("{groups} active toggle groups would exceed the limit of 8 alpha planes. Combine groups or choose fewer layers."),
            );
            return;
        }
        let finest = choices.iter().filter(|v| v.fits).map(|v| v.density).max();
        let message = match finest {
            Some(density) => format!(
                "The finest available density that fits this sheet is {density} pixels per point."
            ),
            None => "No available density fits this sheet. Change the sheet dimensions.".into(),
        };
        self.add(Blocked, "level_limit", &subject, message);
    }

    pub(super) fn sheet(&mut self, index: u32, spec: &PublishSheet) -> (usize, usize) {
        let subject = format!("Sheet {index}");
        self.active.clear();
        let session = self.session;
        let project = session.project();
        let settings = self.settings;
        match *spec {
            PublishSheet::View {
                width_pt,
                height_pt,
                extent,
                ref crs,
            } => {
                if crs != &project.crs {
                    self.add(
                        Blocked,
                        "view_crs_changed",
                        &subject,
                        "The map projection differs from this saved view. Select its extent again in the new projection.",
                    );
                    return (0, 0);
                }
                if !credits_fit(&settings.credits) {
                    self.add(
                        Blocked,
                        "credit_overflow",
                        &subject,
                        "The permanent credit line must fit in three lines on the smallest phone.",
                    );
                }
                let credits: Vec<_> = settings.credits.iter().map(String::as_str).collect();
                // Use exactly the map export layout, including fractional
                // sheet points, to evaluate scale cutoffs and source rights.
                let size = crate::ExportSize::Page {
                    width_mm: width_pt * 25.4 / 72.,
                    height_mm: height_pt * 25.4 / 72.,
                    dpi: f64::from(settings.density) * 72.,
                };
                let Ok(layout) = crate::map_export::ExportLayout::new(size, extent) else {
                    self.add(
                        Blocked,
                        "view_layout",
                        &subject,
                        "The saved extent or sheet size cannot be rendered.",
                    );
                    return (0, 0);
                };
                let scale = carto_render::map_scale_denominator(project, &layout.viewport());
                self.add(
                    Retained,
                    "export_limit",
                    &subject,
                    "View limit of 65,536 pixels per side and 1,000,000,000 pixels total.",
                );
                self.layers(&project.layers, scale, &subject, &credits, Surface::View);
            }
            PublishSheet::Page { page_id } => {
                let Some(page) = project.page(page_id) else {
                    self.add(
                        Blocked,
                        "page_missing",
                        &subject,
                        format!("Page {page_id} is missing. Select another page."),
                    );
                    return (0, 0);
                };
                self.add(
                    Retained,
                    "export_limit",
                    &subject,
                    "Page limit of 65,535 pixels per side.",
                );
                let credits = session.visible_print_credits(project, page);
                self.add(
                    Transformed,
                    "page_preparation",
                    &subject,
                    "Preparing the page cannot be stopped until compilation finishes.",
                );
                let mut frames = framed_projects(project, page, AttributionScope::Page)
                    .0
                    .into_iter();
                for node in visible_nodes(&page.items) {
                    if let ArtKind::Frame { view, .. } = &node.kind
                        && let Some((frame, scale)) = frames.next()
                    {
                        let name = format!("{subject} · frame {}", node.id);
                        let surface = if view.crs.as_ref().is_some_and(|crs| *crs != project.crs) {
                            Surface::ReprojectedFrame
                        } else {
                            Surface::Page
                        };
                        self.layers(&frame.layers, scale, &name, &credits, surface);
                    }
                    if let Some(source) = &node.provenance
                        && let Some(layer) = project.layer(source.layer)
                    {
                        self.rights(
                            layer,
                            &format!("{subject} · {} (artwork)", layer.name),
                            &credits,
                            false,
                        );
                    }
                }
            }
        }
        self.seen.extend(&self.active);
        if !settings.position {
            self.add(
                Omitted,
                "position_disabled",
                &subject,
                "This sheet will not show a GPS position.",
            );
        }
        if settings.quality == PublishQuality::High {
            self.add(
                Transformed,
                "jpeg",
                &subject,
                "High quality may use JPEG for opaque tiles. Levels below 40 dB are encoded losslessly.",
            );
        }
        let groups = settings
            .groups
            .iter()
            .filter(|g| g.layers.iter().any(|id| self.active.contains(id)))
            .count();
        let picks = settings
            .picks
            .iter()
            .filter(|p| self.active.contains(&p.layer_id))
            .count();
        (groups, picks)
    }

    fn layers(
        &mut self,
        layers: &[Layer],
        scale: f64,
        scope: &str,
        credits: &[&str],
        surface: Surface,
    ) {
        for layer in layers {
            let name = format!("{scope} · {}", layer.name);
            if !layer.visible || !layer.shows_at_scale(scale) {
                let reason = if layer.visible {
                    "Outside the design scale range."
                } else {
                    "Hidden in the document."
                };
                self.add(Omitted, "layer_hidden", &name, reason);
                continue;
            }
            if matches!(
                &layer.kind,
                LayerKind::Vector {
                    source: VectorSource::File { .. },
                    ..
                }
            ) {
                self.add(
                    Omitted,
                    "file_vector",
                    &name,
                    "Import the vector file before publishing its features.",
                );
                continue;
            }
            if matches!(surface, Surface::ReprojectedFrame)
                && matches!(layer.kind, LayerKind::Terrain { .. })
            {
                self.add(
                    Omitted,
                    "frame_crs_terrain",
                    &name,
                    "Frames in another coordinate system omit terrain.",
                );
                continue;
            }
            self.active.insert(layer.id);
            let start = self.findings.len();
            self.rights(
                layer,
                &name,
                credits,
                self.settings.picks.iter().any(|p| p.layer_id == layer.id),
            );
            if self.findings.len() == start {
                self.add(Retained, "layer", &name, "Included at the design scale.");
            }
            match &layer.kind {
                LayerKind::Terrain { .. } => {
                    let message = if matches!(surface, Surface::Page) {
                        "Page terrain is rendered at 300 dpi, capped at 16,777,216 pixels per frame."
                    } else {
                        "Terrain detail is limited by the elevation source."
                    };
                    self.add(Transformed, "terrain_resolution", &name, message);
                }
                LayerKind::Group { children } => {
                    self.layers(children, scale, scope, credits, surface)
                }
                _ => {}
            }
        }
    }

    fn rights(&mut self, layer: &Layer, name: &str, credits: &[&str], text: bool) {
        let session = self.session;
        if let Err(err) = session.require_layer_use(layer, CatalogUse::Printing(credits)) {
            self.add(
                Blocked,
                "catalog_use_restricted",
                name,
                format!("{} cannot be printed. {err}", layer.name),
            );
        }
        let tile_pixels = match &layer.kind {
            LayerKind::Raster { source, .. } => match source {
                RasterSource::Xyz { .. } | RasterSource::OgcService { .. } => true,
                RasterSource::Pmtiles { path_or_url, .. } => {
                    path_or_url.starts_with("https://") || path_or_url.starts_with("http://")
                }
                RasterSource::File { .. } => false,
            },
            _ => false,
        };
        // A hand-entered URL can have an attribution string but no record
        // granting permission to redistribute the service's rendered tiles.
        if tile_pixels && matches!(crate::layer_source::parse_snapshot(layer), Ok(None)) {
            self.add(
                Blocked,
                "catalog_use_restricted",
                name,
                format!("{} has no catalog record of permission to print and redistribute the service's pixels.", layer.name),
            );
            return;
        }
        if (text || tile_pixels)
            && let Err(err) = session.require_layer_use(layer, CatalogUse::Redistribution)
        {
            self.add(
                Blocked,
                "catalog_use_restricted",
                name,
                format!("{} cannot be redistributed. {err}", layer.name),
            );
        }
    }

    pub(super) fn finish(mut self) {
        let project = self.session.project();
        for group in &self.settings.groups {
            for id in &group.layers {
                match project.layer(*id) {
                    None => self.add(
                        Blocked,
                        "layer_missing",
                        &group.name,
                        format!("Toggle layer {id} is missing."),
                    ),
                    Some(layer) if !self.seen.contains(id) => self.add(
                        Omitted,
                        "toggle_hidden",
                        &layer.name,
                        "No selected sheet draws this toggle layer.",
                    ),
                    Some(layer) if !layer.blend.is_normal() => self.add(
                        Blocked,
                        "toggle_blend",
                        &layer.name,
                        "A layer that blends with its backdrop cannot be toggled independently.",
                    ),
                    Some(layer) => self.add(
                        Retained,
                        "toggle_requested",
                        &layer.name,
                        format!(
                            "Requested group “{}”. The build must verify every visibility state.",
                            group.name
                        ),
                    ),
                }
            }
        }
        for pick in &self.settings.picks {
            let Some(layer) = project.layer(pick.layer_id) else {
                self.add(
                    Blocked,
                    "layer_missing",
                    &pick.layer_id.to_string(),
                    "A selectable layer is missing.",
                );
                continue;
            };
            if !self.seen.contains(&layer.id) {
                self.add(
                    Omitted,
                    "pick_hidden",
                    &layer.name,
                    "No selected sheet draws this layer. Its attributes are left out.",
                );
                continue;
            }
            let Some(fields) = super::picks::pick_fields(self.session, layer) else {
                self.add(
                    Blocked,
                    "pick_schema",
                    &layer.name,
                    "Select a readable vector layer with named fields.",
                );
                continue;
            };
            for field in std::iter::once(&pick.title_field)
                .chain(&pick.fields)
                .chain(&pick.label_field)
            {
                if !fields.contains(field) {
                    self.add(
                        Blocked,
                        "pick_field",
                        &layer.name,
                        format!("Field “{field}” is missing or is geometry."),
                    );
                }
            }
        }
        self.add(
            Transformed, "baked_pixels", &project.name,
            "The Reader displays sRGB pixels. Label positions are fixed. Detail softens beyond native zoom.",
        );
        if !self.settings.return_hint.is_empty() {
            self.add(
                Transformed,
                "return_hint",
                &project.name,
                format!(
                    "Anyone with the file can read these return instructions: {}",
                    self.settings.return_hint
                ),
            );
        }
        if RELEASED_READER.is_none() {
            self.add(
                Retained,
                "reader_unreleased",
                &project.name,
                "This map needs Reader 1.0. No supporting Reader has shipped.",
            );
        }
    }
}
