//! Check the installed edition at the boundary that actually creates the copy.
//! Ordinary Save preserves the original working document. Making it portable
//! is a different use and checks every layer, including hidden dependencies.
use crate::{Session, SessionError, ValidationProblem};
use carto_catalog::{SourceSnapshot, UseDecision};
use carto_core::art::{ArtKind, AttributionScope, Page, group::visible_nodes};
use carto_core::{Layer, Project, derived::DerivedRecipe};

#[derive(Clone, Copy)]
pub(crate) enum CatalogUse<'a> {
    Viewing,
    Caching,
    Printing(&'a [&'a str]),
    Embedding,
    Redistribution,
}

/// Intersection of the retrieval windows of the sources used for this
/// output. A deferred export needs only these bounds, never the detections.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct HazardWindow(Option<(i64, i64)>);

impl HazardWindow {
    pub(crate) fn include(&mut self, other: Self) {
        if let Some((start, end)) = other.0 {
            self.0 = Some(match self.0 {
                Some((a, b)) => (a.max(start), b.min(end)),
                None => (start, end),
            });
        }
    }

    fn check(self, at: i64) -> Result<(), String> {
        use carto_catalog::firms::{Freshness, freshness, utc};
        if let Some((retrieved, expires)) = self.0
            && freshness(retrieved, expires, at) != Freshness::Fresh
        {
            return Err(format!(
                "FIRMS snapshot stale or clock uncertain. Cutoff {}. Review a new Add in Catalog before exporting. Thermal points cannot establish route safety.",
                utc(expires).unwrap_or_default()
            ));
        }
        Ok(())
    }

    /// Called under the publication lock after rendering, syncing and
    /// destination checks, immediately before issuing the whole file set.
    pub(crate) fn before_issue(self) -> std::io::Result<()> {
        if self.0.is_some() {
            self.check(now()).map_err(std::io::Error::other)?;
        }
        Ok(())
    }
}

fn now() -> i64 {
    #[cfg(test)]
    if let Some(at) = tests::CLOCK.get() {
        return at;
    }
    carto_catalog::firms::now()
}

pub(crate) fn check_hazard(source: &SourceSnapshot, at: i64) -> Result<HazardWindow, SessionError> {
    #[cfg(feature = "mac-smoke")]
    let at = Session::firms_smoke_time(source, at);
    let window = HazardWindow(
        source
            .firms
            .as_ref()
            .map(|feed| (feed.retrieved_at, feed.expires_at)),
    );
    window.check(at).map_err(SessionError::Other)?;
    Ok(window)
}

impl Session {
    pub(crate) fn require_snapshot_use(
        &self,
        source: &SourceSnapshot,
        intended: CatalogUse<'_>,
    ) -> Result<HazardWindow, SessionError> {
        let window = match intended {
            CatalogUse::Printing(_) | CatalogUse::Embedding | CatalogUse::Redistribution => {
                check_hazard(source, now())?
            }
            CatalogUse::Viewing | CatalogUse::Caching => HazardWindow::default(),
        };
        let rights = source.edition_rights(self.catalog());
        let (usage, decision) = match intended {
            CatalogUse::Viewing => ("viewing", rights.viewing),
            CatalogUse::Caching => ("caching", rights.caching),
            CatalogUse::Printing(credits) => {
                if rights.printing == UseDecision::Conditional
                    && source.licence.attribution.as_deref().is_some_and(|credit| {
                        !credit.trim().is_empty() && credits.contains(&credit.trim())
                    })
                {
                    return Ok(window);
                }
                ("printing", rights.printing)
            }
            CatalogUse::Embedding => ("embedding", rights.embedding),
            CatalogUse::Redistribution => ("redistribution", rights.redistribution),
        };
        if decision == UseDecision::Allowed {
            return Ok(window);
        }
        let remedy = if decision == UseDecision::Conditional
            && matches!(intended, CatalogUse::Printing(_))
        {
            "Add or regenerate the page’s visible attribution block and export the page."
        } else {
            rights
                .notice
                .as_deref()
                .unwrap_or("Review the terms in Catalog or remove this source.")
        };
        Err(SessionError::Validation(vec![ValidationProblem {
            path: "/catalog/rights".into(),
            code: "catalog_use_restricted".into(),
            message: format!(
                "{} · {} — {usage} is {}. {remedy}",
                source.dataset_id,
                source.release.id,
                decision.as_str()
            ),
        }]))
    }

    pub(crate) fn require_layer_use(
        &self,
        layer: &Layer,
        intended: CatalogUse<'_>,
    ) -> Result<HazardWindow, SessionError> {
        let mut window = HazardWindow::default();
        let unreadable = |_| {
            SessionError::Other(format!(
                "Cannot verify the source rights of layer {}. Open the document in a compatible build before exporting.",
                layer.id
            ))
        };
        if let Some(snapshot) = crate::layer_source::parse_snapshot(layer).map_err(unreadable)? {
            window.include(self.require_snapshot_use(&snapshot, intended)?);
        }
        // An extract and both operands of a spatial operation retain their
        // own evidence even when the original layer has since been removed.
        if let Some(derived) = &layer.derived_result {
            if let Some(saved) = &derived.catalog_snapshot {
                window.include(self.require_snapshot_use(
                    &SourceSnapshot::from_stored(saved).map_err(unreadable)?,
                    intended,
                )?);
            }
            if let DerivedRecipe::ProcessV1 {
                other_catalog_snapshot: Some(saved),
                ..
            } = &derived.recipe
            {
                window.include(self.require_snapshot_use(
                    &SourceSnapshot::from_stored(saved).map_err(unreadable)?,
                    intended,
                )?);
            }
        }
        Ok(window)
    }

    pub(crate) fn require_layer_uses(
        &self,
        layers: &[Layer],
        scale: Option<f64>,
        intended: CatalogUse<'_>,
    ) -> Result<HazardWindow, SessionError> {
        let mut window = HazardWindow::default();
        for layer in layers {
            if scale.is_some_and(|s| !layer.visible || !layer.shows_at_scale(s)) {
                continue;
            }
            window.include(self.require_layer_use(layer, intended)?);
            if let Some(children) = layer.children() {
                window.include(self.require_layer_uses(children, scale, intended)?);
            }
        }
        Ok(window)
    }

    /// Page exports and Reader maps use the same visible, unclipped credit text.
    pub(crate) fn visible_print_credits<'a>(
        &self,
        project: &Project,
        page: &'a Page,
    ) -> Vec<&'a str> {
        let mut visible = Vec::new();
        for node in visible_nodes(&page.items) {
            if let ArtKind::Attribution { credits, .. } = &node.kind
                && node.appearance.slots().iter().any(|slot| {
                    slot.kind.is_fill() && carto_render::artwork_slot_has_ink(slot, &self.assets)
                })
                && let Some(text) = carto_core::art::attribution::as_point_text(node)
                && let Some(world) = project.world_transform(node.id)
                && let Some(layout) = carto_render::art_text::layout(
                    &crate::art::with_transform(&text, world),
                    &page.items,
                )
                && !layout.overset
                && let Some(bounds) = layout.ink_bounds_pt
                && crate::preflight::credit_ink_on_page(project, page, node.id, bounds)
            {
                visible.extend(credits.iter().map(String::as_str));
            }
        }
        visible
    }

    pub(crate) fn require_print_rights(
        &self,
        project: &Project,
        page: &Page,
    ) -> Result<HazardWindow, SessionError> {
        let mut window = HazardWindow::default();
        let visible = self.visible_print_credits(project, page);
        let intended = CatalogUse::Printing(&visible);
        for (frame, scale) in
            crate::art::attribution::framed_projects(project, page, AttributionScope::Page).0
        {
            window.include(self.require_layer_uses(&frame.layers, Some(scale), intended)?);
        }
        for node in visible_nodes(&page.items) {
            if let Some(source) = &node.provenance
                && let Some(layer) = project.layer(source.layer)
            {
                window.include(self.require_layer_use(layer, intended)?);
            }
        }
        Ok(window)
    }
}

#[cfg(test)]
mod tests {
    thread_local! {
        pub(super) static CLOCK: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
    }
    use crate::art::attribution_tests::{catalog_layer, session, spec};

    #[test]
    fn gpx_checks_catalog_rights_at_capture_and_before_writing() {
        use crate::{SessionError, art::attribution_tests::snapshot};
        use carto_catalog::firms::{THREE_DAYS, TTL};
        use carto_core::LayerSource;
        use carto_data::local::gpx::{GpxKind, GpxMapping, GpxPolicy};
        const AT: i64 = 1_798_502_400;
        const CSV: &[u8] = b"latitude,longitude,acq_date,acq_time,satellite,confidence,version\n50,10,2026-12-28,1200,N20,n,2.0NRT\n";
        let _offline = carto_data::http::NetworkDenied::enter();
        let (mut s, dir, _, _) = session();
        let path = dir.path().join("point.geojson");
        std::fs::write(&path, r#"{"type":"FeatureCollection","features":[{"type":"Feature","geometry":{"type":"Point","coordinates":[10,50]},"properties":{"n":1}}]}"#).unwrap();
        let id = s.import_vector(&path, None).unwrap().id.parse().unwrap();
        let mapping = || GpxMapping {
            kind: GpxKind::Waypoint,
            name: None,
            order: None,
            elevation: None,
            time: None,
            row_ids: None,
            vertices: None,
            z_metres: false,
            extensions: GpxPolicy::Reject,
        };
        let ready = s.prepare_gpx(id, mapping()).unwrap();
        let review = ready.report().review.clone();
        let out = dir.path().join("points.gpx");
        // Simulate new rights evidence without changing the reviewed geometry
        // or the document revision. A prepared output cannot skip the check.
        let mut source = snapshot(THREE_DAYS);
        let feed = carto_catalog::firms::parse(THREE_DAYS, &source.requested_area.bounds, CSV, AT)
            .unwrap();
        source.retrieved_on = carto_catalog::firms::retrieval_date(&feed).unwrap();
        source.firms = Some(feed);
        source.delivered_count = Some(1);
        s.project.layer_mut(id).unwrap().source = Some(LayerSource::Catalog {
            snapshot: serde_json::to_value(source).unwrap(),
        });
        CLOCK.set(Some(AT));
        let capture = s.capture_gpx(id, mapping()).err();
        let write = s.publish_gpx(ready, &review, &out).err();
        CLOCK.set(Some(AT + TTL));
        let expired = s.capture_gpx(id, mapping()).err();
        CLOCK.set(None);
        for result in [capture, write] {
            let Some(SessionError::Validation(problems)) = result else {
                panic!("a fresh FIRMS layer does not permit GPX redistribution")
            };
            assert!(problems.iter().any(
                |p| p.code == "catalog_use_restricted" && p.message.contains("redistribution")
            ));
        }
        assert!(
            expired
                .unwrap()
                .to_string()
                .contains("FIRMS snapshot stale")
        );
        assert!(!out.exists());
    }

    #[test]
    fn firms_deferred_page_exports_recheck_each_contributing_window_before_issue() {
        use crate::{
            FrameRasterFormat, FrameRasterOptions, PageExportFormat, PageExportOptions, PageSpec,
        };
        use carto_catalog::firms::{THREE_DAYS, TTL};
        const AT: i64 = 1_798_502_400;
        const CSV: &[u8] = b"latitude,longitude,acq_date,acq_time,satellite,confidence,version\n50,10,2026-12-28,1200,N20,n,2.0NRT\n";
        let _offline = carto_data::http::NetworkDenied::enter();
        let (mut s, dir, page, _) = session();
        let mut add = |name, at| {
            let id = catalog_layer(&mut s, dir.path(), name, THREE_DAYS);
            let mut source = crate::art::attribution_tests::snapshot(THREE_DAYS);
            let feed =
                carto_catalog::firms::parse(THREE_DAYS, &source.requested_area.bounds, CSV, at)
                    .unwrap();
            source.retrieved_on = carto_catalog::firms::retrieval_date(&feed).unwrap();
            source.firms = Some(feed);
            source.delivered_count = Some(1);
            s.project.layer_mut(id.parse().unwrap()).unwrap().source =
                Some(carto_core::LayerSource::Catalog {
                    snapshot: serde_json::to_value(source).unwrap(),
                });
            id
        };
        add("Early", AT);
        add("Late", AT + 60);
        let hidden = add("Hidden", AT - TTL);
        s.set_layer_visibility(&hidden, false).unwrap();
        s.add_attribution(&page, spec()).unwrap();
        // A second page without a frame must not clear the first page's cutoff.
        s.add_page(PageSpec {
            name: None,
            size_pt: [120., 120.],
            margins_pt: None,
            bleed_pt: None,
            index: None,
        })
        .unwrap();
        let fresh = || CLOCK.set(Some(AT + TTL - 1));
        fresh();
        let svg = s
            .prepare_page_export(
                &page,
                &PageExportOptions {
                    format: PageExportFormat::Svg,
                    ..Default::default()
                },
            )
            .unwrap();
        let pdf = s.prepare_pages_export(None, &Default::default()).unwrap();
        let raster = s
            .prepare_frame_raster(&FrameRasterOptions {
                basis: None,
                page_id: Some(page.parse().unwrap()),
                frame_id: None,
                format: FrameRasterFormat::Png,
                dpi: 36.,
                world_file: true,
                include_bleed: false,
            })
            .unwrap();
        let jobs = s.jobs();
        let path = dir.path().join("page.svg");
        svg.run_registered(&jobs, Default::default(), &path, &mut |_| true)
            .unwrap();
        std::fs::write(&path, b"previous").unwrap();
        // The later retrieval is still fresh at the earlier one's cutoff.
        let mut expire = |_| {
            CLOCK.set(Some(AT + TTL));
            true
        };
        let error = svg
            .run_registered(&jobs, Default::default(), &path, &mut expire)
            .err()
            .unwrap();
        assert!(
            error.to_string().contains("FIRMS snapshot stale"),
            "{error}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"previous");

        // Rolling back before *either* retrieval invalidates the complete job.
        CLOCK.set(Some(AT + 59));
        let path = dir.path().join("pages.pdf");
        let error = pdf
            .run_registered(&jobs, Default::default(), &path, &mut |_| true)
            .err()
            .unwrap();
        assert!(error.to_string().contains("clock uncertain"), "{error}");
        assert!(!path.exists());

        fresh();
        let path = dir.path().join("page.png");
        let error = raster
            .run(&jobs, Default::default(), &path, &mut expire, &|| false)
            .err()
            .unwrap();
        CLOCK.set(None);
        assert!(
            error.to_string().contains("FIRMS snapshot stale"),
            "{error}"
        );
        assert!(
            !path.exists()
                && !path.with_extension("prj").exists()
                && !path.with_extension("pgw").exists()
        );
    }

    #[test]
    fn prepared_class_map_retains_print_and_embedding_rules_after_removing_inputs() {
        use carto_core::raster_preparation::{RasterPrecision, RasterRequest, RasterScaling};
        use carto_core::{LayerId, LayerSource};
        let _offline = carto_data::http::NetworkDenied::enter();
        let (mut s, dir, page, _) = session();
        let path = dir.path().join("chip.tif");
        carto_data::raster_crop::write_worldcover(
            &path,
            [10., 50.],
            [2, 2],
            vec![111, 112, 243, 111],
        )
        .unwrap();
        let chip =
            crate::LocalCover::prepare(&path, "corine.clc-2018", s.revision(), Default::default())
                .unwrap()
                .confirm_print_terms()
                .unwrap();
        let original = s.add_local_cover(chip).unwrap().id;
        let receipt = s.layer_source(&original).unwrap().unwrap();
        let credit = receipt.attribution_text.unwrap();
        // Reproject the chip to Web Mercator, then crop the managed result.
        let prepare = |s: &mut crate::Session, source: LayerId, side| {
            let half = 111_319.490_793_273_57 / 24_000.;
            let request = RasterRequest {
                source,
                name: format!("Classes {side}"),
                bands: vec![1],
                target_epsg: 3857,
                origin: [1_113_194.907_932_735_7, 6_446_275.841_017_161],
                resolution: [half, half / 50_f64.to_radians().cos()],
                size: [side, side],
                polygon: None,
                categorical: true,
                resampling: None,
                datatype: RasterPrecision::Int16,
                scaling: RasterScaling::Preserve,
                nodata: 0.,
                write_mask: true,
            };
            let report = s.raster_preview(request, Default::default()).unwrap();
            s.raster_apply(report, Default::default()).unwrap()
        };
        let check = |s: &crate::Session| s.require_print_rights(s.project(), &s.project().pages[0]);
        let first = prepare(&mut s, original.parse().unwrap(), 4);
        s.set_layer_visibility(&original, false).unwrap();
        assert!(check(&s).is_err());
        let mut block = spec();
        block.font = carto_core::art::FontSpec::new("Helvetica", 6.);
        let block = s.add_attribution(&page, block).unwrap().node.id;
        let verify = |s: &crate::Session, id: LayerId| {
            let report = s.attribution_get(&block.to_string()).unwrap();
            assert_eq!(report.current, std::slice::from_ref(&credit));
            assert_eq!(report.sources.len(), 1);
            assert_eq!(report.sources[0].layer_id, id.to_string());
            assert_eq!(
                s.layer_source(&id.to_string()).unwrap().unwrap().snapshot,
                receipt.snapshot
            );
            check(s).unwrap();
        };
        verify(&s, first);
        s.remove_layer(&original).unwrap();
        let second = prepare(&mut s, first, 2);
        s.remove_layer(&first.to_string()).unwrap();
        let package = dir.path().join("prepared.bcarto");
        s.save_package(&package).unwrap();
        drop(s);
        let mut s = crate::Session::open_package(&package).unwrap();
        verify(&s, second);
        let Err(error) = s.snapshot_portable_package(&s.document_id().to_string(), s.revision())
        else {
            panic!("embedding needs its own permission");
        };
        assert!(error.to_string().contains("embedding"), "{error}");
        s.project.art_mut(block).unwrap().visible = false;
        assert!(check(&s).is_err());
        s.project.art_mut(block).unwrap().visible = true;
        // Legacy class recipes without their source are never permission to print.
        let Some(LayerSource::RasterPreparationV1 {
            catalog_snapshot, ..
        }) = &mut s.project.layer_mut(second).unwrap().source
        else {
            panic!("expected a prepared raster")
        };
        *catalog_snapshot = None;
        assert!(check(&s).is_err());
        assert_eq!(s.list_layer_sources().unreadable.len(), 1);
    }

    #[test]
    fn conditional_print_requires_ink_on_the_page() {
        let (mut s, dir, page, _) = session();
        catalog_layer(&mut s, dir.path(), "Roads", "overture.transportation");
        let check = |s: &crate::Session| s.require_print_rights(&s.project, &s.project.pages[0]);
        assert!(check(&s).is_err());
        s.add_attribution(&page, spec()).unwrap();
        assert!(check(&s).is_ok());
        let id = s.project.pages[0].items.last().unwrap().id;
        s.project.art_mut(id).unwrap().visible = false;
        assert!(check(&s).is_err());
        let block = s.project.art_mut(id).unwrap();
        block.visible = true;
        block.transform[4] = -2000.0;
        assert!(check(&s).is_err());
        let block = s.project.art_mut(id).unwrap();
        block.transform[4] = 40.0;
        block.appearance = carto_core::Appearance::from_slots(vec![]);
        assert!(check(&s).is_err());
    }
}
