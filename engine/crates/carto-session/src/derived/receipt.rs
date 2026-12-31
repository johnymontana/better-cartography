//! Deterministic review of a private generation. The candidate table name
//! and freshly allocated layer id are deliberately absent from the receipt.
use std::collections::BTreeSet;

use carto_core::LayerSource;
use carto_core::derived::DerivedLineage;
use carto_data::derived_vector::extract::ExtractSnapshot;
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::*;

pub(super) fn digest(input: impl Serialize) -> Result<String, SessionError> {
    let mut canonical = serde_json::to_value(input)?;
    canonical.sort_all_objects();
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&canonical)?)
    ))
}

pub(super) fn operation_id(report: &DerivedReport) -> Result<String, SessionError> {
    let mut content = report.clone();
    content.operation_id.clear();
    digest(("extract-operation-v1", content))
}

pub(super) fn source_snapshot(
    source: &Layer,
    data: &ExtractSnapshot,
) -> Result<String, SessionError> {
    let LayerKind::Vector { source: table, .. } = &source.kind else {
        return Err(invalid("Expected a source vector table"));
    };
    digest((
        "extract-source-v1",
        source.id,
        table,
        &source.source,
        &data.fingerprint,
    ))
}

fn compare_edits(
    report: &mut DerivedReport,
    layer: &Layer,
    prior: &ExtractSnapshot,
    next: &ExtractSnapshot,
    lineage: &DerivedLineage,
) -> Result<(), SessionError> {
    let saved = layer
        .derived_result
        .as_ref()
        .ok_or_else(|| invalid("Missing prior recipe"))?;
    let compatible = saved.lineage.permits_key_transfer(lineage);
    if !compatible
        && (!layer.feature_overrides.is_empty()
            || layer
                .kind
                .label_overrides()
                .is_some_and(|items| !items.is_empty()))
    {
        report.conflicts.push(
            "Ambiguous lineage. Review split or merged features as a separate result.".into(),
        );
    }
    if saved.content_snapshot != prior.fingerprint {
        report
            .conflicts
            .push("The previous result table no longer matches its saved snapshot.".into());
    }
    report.schema_changed = prior.columns != next.columns || saved.schema != next.columns;
    if report.schema_changed || saved.crs != report.crs {
        report
            .conflicts
            .push("The fields or CRS changed. Create a separate result to review styling.".into());
    }

    let mut retained = BTreeSet::new();
    let mut retained_ids = BTreeSet::new();
    for (key, old) in &prior.features {
        match next.features.get(key) {
            None => report.removed += 1,
            Some(new) => {
                report.added -= 1;
                if old.signature != new.signature || old.id != new.id {
                    report.changed += 1;
                } else if compatible {
                    retained.insert(key);
                    retained_ids.insert(old.id);
                }
            }
        }
    }
    // Check both identity spaces. Labels are indexed by stable render id.
    // Representation edits (including frame-local ones) use the original key.
    report.affected_labels = layer.kind.label_overrides().map_or(0, |labels| {
        labels
            .keys()
            .filter(|id| !retained_ids.contains(*id))
            .count() as u64
    });
    let edits = &layer.feature_overrides;
    report.affected_overrides = edits
        .active()
        .filter(|(_, key, _)| !retained.contains(*key))
        .count() as u64
        + edits.conflicts.len() as u64;
    if report.affected_labels > 0 || report.affected_overrides > 0 {
        report.conflicts.push("Changed or missing features have manual edits. Keep the previous result or create a separate extract.".into());
    }
    Ok(())
}

pub(super) fn review(
    mut project: Project,
    request: DerivedRequest,
    generation: &PreparedDerivedVector<ExtractComparison>,
) -> Result<(DerivedReport, Layer), SessionError> {
    let data = generation.descriptor();
    let source = source_layer(&project, request.source)?;
    let crs = match &request.process {
        Some(p) => p.crs().to_auth_string(),
        None => source_crs(source)?,
    };
    let credit = |layer: &Layer| match &layer.source {
        Some(LayerSource::Catalog { snapshot }) => Some(snapshot.clone()),
        _ => layer
            .derived_result
            .as_ref()
            .and_then(|d| d.catalog_snapshot.clone()),
    };
    let (other_snapshot, other_catalog_snapshot) =
        if let Some(other) = request.process.as_ref().and_then(|p| p.operation.other()) {
            let right = source_layer(&project, other.layer)?;
            let data = data
                .process
                .as_ref()
                .and_then(|p| p.other.as_ref())
                .ok_or_else(|| invalid("Missing secondary snapshot"))?;
            (Some(source_snapshot(right, data)?), credit(right))
        } else {
            (None, None)
        };
    let input = source_snapshot(source, &data.input)?;
    let snapshot = digest((
        "extract-review-v1",
        &project,
        &input,
        &data.output.fingerprint,
        data.previous.as_ref().map(|previous| &previous.fingerprint),
    ))?;
    let snapshot = if let Some(second) = &other_snapshot {
        digest(("paired-snapshot-v1", snapshot, second))?
    } else {
        snapshot
    };
    let rows = data.output.features.len() as u64;
    let mut report = DerivedReport {
        request,
        document_id: project.document_id,
        revision: project.revision,
        operation_id: String::new(),
        snapshot,
        crs,
        source_rows: data.input.features.len() as u64,
        rows,
        estimated_bytes: data.output.bytes,
        added: rows,
        removed: 0,
        changed: 0,
        schema_changed: false,
        affected_labels: 0,
        affected_overrides: 0,
        warnings: vec![],
        conflicts: vec![],
        repair: data.repair.clone(),
        process: data.process.as_ref().map(|p| p.review.clone()),
        sample: data.sample.clone(),
    };
    if let Some(review) = &report.sample {
        let recipe = &review.recipe;
        let b = &recipe.input.bands[recipe.options.band as usize - 1];
        let units = if b.unit.is_empty() {
            "unspecified"
        } else {
            b.unit.as_str()
        };
        report.warnings.push(format!("{} of {} points valid. Band units {units}, scale {}, offset {}. Vertical datum unknown. No vertical conversion or use of point Z.",review.valid,review.rows.len(),b.scale,b.offset));
        if recipe.options.scaling == carto_core::raster_preparation::RasterScaling::Preserve {
            report.warnings.push("Values are raw band numbers. Apply scale and offset before interpreting physical units.".into());
        }
        if review.valid == 0 {
            report.conflicts.push(
                "No valid measurements. Review the raster coverage and selected band.".into(),
            );
        }
    }
    if let Some(review) = &report.process {
        report.warnings.extend(review.warnings.iter().cloned());
    }
    if let Some(review) = &report.repair {
        report.warnings.push("Each result row inherits the source attributes and all returned pieces. Geometry type or dimension can change. Area and path length are planar in source coordinates, with no conservation guarantee.".into());
        if review.changed == 0 && report.request.replace.is_none() {
            report.conflicts.push("No invalid geometry to repair. Nulls and empty geometries cannot be reconstructed.".into());
        }
        if review.empty_or_missing != 0 {
            report.warnings.push(format!(
                "{} null or empty geometries remain unchanged.",
                review.empty_or_missing
            ));
        }
        if review.collapsed != 0 {
            report.warnings.push(format!("{} repairs contain lower-dimensional pieces. Check their visibility with the inherited style.", review.collapsed));
        }
    }
    let count = report
        .request
        .keys
        .iter()
        .flatten()
        .filter(|key| !data.input.features.contains_key(*key))
        .count();
    if count > 0 {
        let message = format!("{count} selected keys are absent from the source.");
        if report.request.replace.is_some() {
            report.warnings.push(message);
        } else {
            report.conflicts.push(message);
        }
    }
    if rows == 0 {
        report
            .warnings
            .push("This selection has no current features.".into());
    }
    let LayerKind::Vector {
        source: base,
        style,
        ..
    } = &source.kind
    else {
        return Err(invalid("Expected a vector source"));
    };
    let mut target = base.clone();
    let VectorSource::Table {
        table,
        crs,
        geometry_column,
        ..
    } = &mut target
    else {
        return Err(invalid("Expected a source table"));
    };
    *table = generation.table().to_owned();
    let lineage = if let Some(process) = &report.request.process {
        *crs = process.crs();
        *geometry_column = carto_core::derived::process::RESULT_GEOMETRY.into();
        process.operation.lineage()
    } else {
        DerivedLineage::OneToOne {
            key_column: report.request.key_column.clone(),
        }
    };
    let mut result = if let Some(id) = report.request.replace {
        let mut layer = project
            .layer(id)
            .ok_or_else(|| SessionError::LayerNotFound(id.to_string()))?
            .clone();
        let prior = data
            .previous
            .as_ref()
            .ok_or_else(|| invalid("Missing previous generation"))?;
        compare_edits(&mut report, &layer, prior, &data.output, &lineage)?;
        let LayerKind::Vector { source, .. } = &mut layer.kind else {
            return Err(invalid("Expected a materialized vector result"));
        };
        *source = target;
        layer
    } else {
        if !source.feature_overrides.is_empty()
            || source
                .kind
                .label_overrides()
                .is_some_and(|labels| !labels.is_empty())
        {
            report
                .warnings
                .push("Source feature and label edits remain on the original layer.".into());
        }
        // A reduction can drop any input field used by the original style.
        let style = if matches!(
            report.request.process.as_ref().map(|p| &p.operation),
            Some(SpatialOperation::Buffer { .. } | SpatialOperation::Dissolve { .. })
        ) {
            match report.process.as_ref().and_then(|p| p.dimension) {
                Some(0) => carto_core::VectorStyle::default_point(),
                Some(1) => carto_core::VectorStyle::default_line(),
                _ => carto_core::VectorStyle::default_polygon(),
            }
        } else {
            style.clone()
        };
        Layer::vector(&report.request.name, target, style)
    };
    report.operation_id = operation_id(&report)?;
    let catalog_snapshot = credit(source);
    result.derived_result = Some(Box::new(DerivedDescriptor {
        version: 1,
        result_id: result.id,
        recipe: if let Some(sample) = &report.sample {
            DerivedRecipe::RasterSampleV1 {
                source: report.request.source,
                key_column: report.request.key_column.clone(),
                keys: report.request.keys.clone(),
                sample: Box::new(sample.recipe.clone()),
            }
        } else if let Some(spec) = &report.request.process {
            DerivedRecipe::ProcessV1 {
                source: report.request.source,
                key_column: report.request.key_column.clone(),
                keys: report.request.keys.clone(),
                process: Box::new(spec.clone()),
                other_snapshot,
                other_catalog_snapshot,
            }
        } else if report.request.repair {
            DerivedRecipe::MakeValidV1 {
                source: report.request.source,
                key_column: report.request.key_column.clone(),
                keys: report.request.keys.clone(),
            }
        } else {
            DerivedRecipe::ExtractV1 {
                source: report.request.source,
                key_column: report.request.key_column.clone(),
                keys: report.request.keys.clone(),
            }
        },
        lineage,
        source_snapshot: input,
        catalog_snapshot,
        crs: report.crs.clone(),
        measurement_policy: report
            .process
            .as_ref()
            .and_then(|p| p.distance.as_ref())
            .map(|details| carto_core::measurement::MeasurementPolicy {
                method: details.method,
                processing_crs: details.projection.as_ref().map(|p| p.target_crs.clone()),
                ..Default::default()
            })
            .or_else(|| project.measurement_policy.clone()),
        schema: data.output.columns.clone(),
        rows,
        content_snapshot: data.output.fingerprint.clone(),
        operation_id: report.operation_id.clone(),
        warnings: report.warnings.clone(),
    }));
    if report.conflicts.is_empty() {
        if let Some(id) = report.request.replace {
            *project
                .layer_mut(id)
                .ok_or_else(|| SessionError::LayerNotFound(id.to_string()))? = result.clone();
        } else {
            project
                .attach(None, usize::MAX, result.clone())
                .map_err(|_| invalid("Missing result destination"))?;
        }
        project.validate_terrain_storage().map_err(invalid)?;
        if !crate::package_io::fits_after_import(project)? {
            return Err(invalid(
                "The result would exceed the document metadata limit",
            ));
        }
    }
    Ok((report, result))
}
