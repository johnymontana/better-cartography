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

pub(crate) fn check_hazard(source: &SourceSnapshot, at: i64) -> Result<(), SessionError> {
    use carto_catalog::firms::{Freshness, freshness, utc};
    if let Some(feed) = &source.firms
        && freshness(feed.retrieved_at, feed.expires_at, at) != Freshness::Fresh
    {
        return Err(SessionError::Other(format!(
            "FIRMS snapshot stale or clock uncertain. Cutoff {}. Review a new Add in Catalog before exporting. Thermal points cannot establish route safety.",
            utc(feed.expires_at).unwrap_or_default()
        )));
    }
    Ok(())
}

impl Session {
    pub(crate) fn require_snapshot_use(
        &self,
        source: &SourceSnapshot,
        intended: CatalogUse<'_>,
    ) -> Result<(), SessionError> {
        if matches!(
            intended,
            CatalogUse::Printing(_) | CatalogUse::Embedding | CatalogUse::Redistribution
        ) {
            check_hazard(source, carto_catalog::firms::now())?;
        }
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
                    return Ok(());
                }
                ("printing", rights.printing)
            }
            CatalogUse::Embedding => ("embedding", rights.embedding),
            CatalogUse::Redistribution => ("redistribution", rights.redistribution),
        };
        if decision == UseDecision::Allowed {
            return Ok(());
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
    ) -> Result<(), SessionError> {
        let unreadable = |_| {
            SessionError::Other(format!(
                "Cannot verify the source rights of layer {}. Open the document in a compatible build before exporting.",
                layer.id
            ))
        };
        if let Some(snapshot) = crate::layer_source::parse_snapshot(layer).map_err(unreadable)? {
            self.require_snapshot_use(&snapshot, intended)?;
        }
        // An extract and both operands of a spatial operation retain their
        // own evidence even when the original layer has since been removed.
        if let Some(derived) = &layer.derived_result {
            if let Some(saved) = &derived.catalog_snapshot {
                self.require_snapshot_use(
                    &SourceSnapshot::from_stored(saved).map_err(unreadable)?,
                    intended,
                )?;
            }
            if let DerivedRecipe::ProcessV1 {
                other_catalog_snapshot: Some(saved),
                ..
            } = &derived.recipe
            {
                self.require_snapshot_use(
                    &SourceSnapshot::from_stored(saved).map_err(unreadable)?,
                    intended,
                )?;
            }
        }
        Ok(())
    }

    pub(crate) fn require_layer_uses(
        &self,
        layers: &[Layer],
        scale: Option<f64>,
        intended: CatalogUse<'_>,
    ) -> Result<(), SessionError> {
        for layer in layers {
            if scale.is_some_and(|s| !layer.visible || !layer.shows_at_scale(s)) {
                continue;
            }
            self.require_layer_use(layer, intended)?;
            if let Some(children) = layer.children() {
                self.require_layer_uses(children, scale, intended)?;
            }
        }
        Ok(())
    }

    pub(crate) fn require_print_rights(
        &self,
        project: &Project,
        page: &Page,
    ) -> Result<(), SessionError> {
        let nodes = visible_nodes(&page.items);
        let mut visible = Vec::new();
        for node in &nodes {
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
        let intended = CatalogUse::Printing(&visible);
        for (frame, scale) in
            crate::art::attribution::framed_projects(project, page, AttributionScope::Page).0
        {
            self.require_layer_uses(&frame.layers, Some(scale), intended)?;
        }
        for node in nodes {
            if let Some(source) = &node.provenance
                && let Some(layer) = project.layer(source.layer)
            {
                self.require_layer_use(layer, intended)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::art::attribution_tests::{catalog_layer, session, spec};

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
