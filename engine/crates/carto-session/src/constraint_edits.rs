//! Automated edit constraints. Native manual setters/Undo remain explicit
//! human actions; neither history origin nor a run token grants an exemption.
use crate::{ConstraintKind, ConstraintRecord, LabelOverride, Session, SessionError};
use carto_core::{Bbox, Layer, LayerId};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditIntent {
    Manual,
    Capability,
}

fn contains(outer: Bbox, inner: Bbox) -> bool {
    outer.min_x <= inner.min_x
        && outer.min_y <= inner.min_y
        && outer.max_x >= inner.max_x
        && outer.max_y >= inner.max_y
}
fn intersects(a: Bbox, b: Bbox) -> bool {
    a.min_x <= b.max_x && a.max_x >= b.min_x && a.min_y <= b.max_y && a.max_y >= b.min_y
}
fn point(p: [f64; 2]) -> Bbox {
    Bbox::new(p[0], p[1], p[0], p[1])
}

impl Session {
    fn constraint_covers(&self, record: &ConstraintRecord, target: LayerId) -> bool {
        if record.scope.document_id != self.document_id().to_string()
            || !record.is_live(self.revision())
        {
            return false;
        }
        let ids = &record.scope.layer_ids;
        let stale = &record.scope.stale_layer_ids;
        if ids.is_empty() && stale.is_empty() {
            return true;
        }
        fn walk(
            layers: &[Layer],
            target: LayerId,
            ids: &[String],
            stale: &[String],
            parent: bool,
        ) -> Option<bool> {
            for layer in layers {
                let id = layer.id.to_string();
                let covered = parent || ids.contains(&id) || stale.contains(&id);
                if layer.id == target {
                    return Some(covered);
                }
                if let Some(children) = layer.children()
                    && let Some(found) = walk(children, target, ids, stale, covered)
                {
                    return Some(found);
                }
            }
            None
        }
        walk(&self.project.layers, target, ids, stale, false).unwrap_or(false)
    }

    fn constraint_refusal(record: &ConstraintRecord, layer: &str, cause: &str) -> SessionError {
        // IDs/causes, never user wording, paths, attributes or geometry payloads.
        SessionError::Constraint(format!(
            "Constraint {} on layer {}: {}. Inspect agent.constraint.list; ask the user to explicitly revise, rebind or revoke it before retrying.",
            record.id.chars().take(128).collect::<String>(), layer.chars().take(128).collect::<String>(), cause
        ).chars().take(768).collect())
    }

    fn constraint_region(
        &self,
        record: &ConstraintRecord,
        layer: &str,
    ) -> Result<Option<Bbox>, SessionError> {
        let Some(region) = record.region() else {
            return Ok(None);
        };
        let crs = self.project.crs.to_auth_string();
        if record.region_crs.as_deref() != Some(crs.as_str()) {
            return Err(Self::constraint_refusal(
                record,
                layer,
                "the region's captured CRS is missing or differs from the current map CRS; explicit region rebind is required",
            ));
        }
        if ![region.min_x, region.min_y, region.max_x, region.max_y]
            .iter()
            .all(|v| v.is_finite())
            || region.min_x > region.max_x
            || region.min_y > region.max_y
        {
            return Err(Self::constraint_refusal(
                record,
                layer,
                "the region bounds are unverifiable",
            ));
        }
        Ok(Some(region))
    }

    pub(crate) fn check_style_constraints(
        &self,
        id: &str,
        intent: EditIntent,
    ) -> Result<(), SessionError> {
        if intent == EditIntent::Manual {
            return Ok(());
        }
        let target = Self::parse_id(id)?;
        for record in self.constraints() {
            if record.kind == ConstraintKind::RestrictRegion
                && self.constraint_covers(record, target)
            {
                self.constraint_region(record, id)?;
                return Err(Self::constraint_refusal(
                    record,
                    id,
                    "a layer-wide style edit cannot be restricted to a region",
                ));
            }
        }
        Ok(())
    }

    /// An automated feature override (#876) is one feature's, but its
    /// region is not checked yet: a live `restrict_region` constraint on
    /// the layer refuses it, as it refuses a layer-wide style edit.
    pub(crate) fn check_feature_override_constraints(
        &self,
        id: &str,
        intent: EditIntent,
    ) -> Result<(), SessionError> {
        if intent == EditIntent::Manual {
            return Ok(());
        }
        let target = Self::parse_id(id)?;
        for record in self.constraints() {
            if record.kind == ConstraintKind::RestrictRegion
                && self.constraint_covers(record, target)
            {
                self.constraint_region(record, id)?;
                return Err(Self::constraint_refusal(
                    record,
                    id,
                    "a feature override is not checked against a region",
                ));
            }
        }
        Ok(())
    }

    /// Automated Terrain v1 import/generation cannot currently prove regional
    /// confinement. Relevant source, replacement and destination-group scopes
    /// all apply; a new root layer is still covered by document-wide scope.
    pub(crate) fn check_terrain_write_constraints(
        &self,
        targets: &[LayerId],
        intent: EditIntent,
    ) -> Result<(), SessionError> {
        if intent == EditIntent::Manual {
            return Ok(());
        }
        for record in self.constraints() {
            if record.kind != ConstraintKind::RestrictRegion
                || record.scope.document_id != self.document_id().to_string()
                || !record.is_live(self.revision())
            {
                continue;
            }
            let document_wide =
                record.scope.layer_ids.is_empty() && record.scope.stale_layer_ids.is_empty();
            let covered = targets
                .iter()
                .find(|target| self.constraint_covers(record, **target));
            if document_wide || covered.is_some() {
                let target = covered
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "new terrain layer".into());
                self.constraint_region(record, &target)?;
                return Err(Self::constraint_refusal(
                    record,
                    &target,
                    "terrain import or generation cannot be proven confined to the captured region",
                ));
            }
        }
        Ok(())
    }

    fn strict_constraint_extent(
        &self,
        id: &str,
        feature: i64,
    ) -> Result<Option<Bbox>, SessionError> {
        self.require_imported_attributes(id)?;
        let (table, geometry, crs) = self.layer_table(id)?;
        let db = self.db.as_ref().ok_or(SessionError::NoDatabase)?;
        Ok(db.strict_feature_extent(
            table,
            geometry,
            feature,
            &crs.to_auth_string(),
            &self.project.crs.to_auth_string(),
        )?)
    }

    pub(crate) fn check_label_constraints(
        &self,
        id: &str,
        feature: i64,
        before: Option<&LabelOverride>,
        after: Option<&LabelOverride>,
        intent: EditIntent,
    ) -> Result<(), SessionError> {
        if intent == EditIntent::Manual || before == after {
            return Ok(());
        }
        let target = Self::parse_id(id)?;
        // Read local table geometry only when a relevant regional rule needs it.
        // No canvas frame, invented representative anchor, source fetch or query
        // authority is inferred from a constraint.
        let mut geometry: Option<Option<Bbox>> = None;
        let mut positions: Option<Vec<[f64; 2]>> = None;
        for record in self.constraints() {
            if !self.constraint_covers(record, target) {
                continue;
            }
            let preserve = record.kind == ConstraintKind::PreserveManualLabels && before.is_some();
            if record.kind != ConstraintKind::RestrictRegion && !preserve {
                continue;
            }
            let Some(region) = self.constraint_region(record, id)? else {
                if preserve {
                    return Err(Self::constraint_refusal(
                        record,
                        id,
                        "an existing manual label override is protected",
                    ));
                }
                return Err(Self::constraint_refusal(
                    record,
                    id,
                    "the required region is missing",
                ));
            };
            let extent = match geometry {
                Some(value) => value,
                None => {
                    let value = self.strict_constraint_extent(id, feature).ok().flatten();
                    geometry = Some(value);
                    value
                }
            }
            .ok_or_else(|| {
                Self::constraint_refusal(record, id, "feature geometry cannot be proven locally from stored project-table columns with complete finite bounds")
            })?;
            if positions.is_none() {
                let raw: Vec<_> = before
                    .into_iter()
                    .chain(after)
                    .filter_map(|o| o.position)
                    .collect();
                let (_, _, source_crs) = self.layer_table(id).map_err(|_| {
                    Self::constraint_refusal(
                        record,
                        id,
                        "the label source cannot be proven locally",
                    )
                })?;
                let mapped = carto_data::transform_points(
                    &raw,
                    &source_crs.to_auth_string(),
                    &self.project.crs.to_auth_string(),
                );
                let mapped: Option<Vec<_>> = mapped.into_iter().collect();
                positions = Some(
                    mapped
                        .filter(|points| points.iter().flatten().all(|v| v.is_finite()))
                        .ok_or_else(|| {
                            Self::constraint_refusal(
                                record,
                                id,
                                "an existing or proposed label position cannot be transformed",
                            )
                        })?,
                );
            }
            let points = positions.as_ref().expect("prepared above");
            if preserve
                && (intersects(region, extent)
                    || points.iter().any(|p| contains(region, point(*p))))
            {
                return Err(Self::constraint_refusal(
                    record,
                    id,
                    "the existing override's feature or old/proposed position intersects its protected region",
                ));
            }
            if record.kind == ConstraintKind::RestrictRegion
                && (!contains(region, extent)
                    || points.iter().any(|p| !contains(region, point(*p))))
            {
                return Err(Self::constraint_refusal(
                    record,
                    id,
                    "the whole feature and old/proposed label positions must be inside the allowed region",
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
