//! Export-specific application-row admission. Borrow native values and admit
//! their sizes before copying strings/geometry into Rust. DuckDB's own query
//! engine memory is not a Rust row/IR allocation and is reported separately.
use super::*;
use carto_terrain::TerrainReadControl;
use std::cell::Cell;
use std::fmt::Write;

mod geometry;
#[cfg(test)]
mod tests;

pub(super) struct ExportRows {
    control: TerrainReadControl,
    limit: u64,
    retained: Cell<u64>,
    scratch: Cell<u64>,
}

fn overflow() -> DataError {
    DataError::Other("export row size overflow".into())
}
fn refused() -> DataError {
    DataError::Other(
        "export vector geometry/style result exceeds its admitted row/IR budget".into(),
    )
}
impl ExportRows {
    fn check(&self, additional: u64, scratch: u64) -> Result<(u64, u64), DataError> {
        self.control
            .check_cancelled()
            .map_err(|e| DataError::Other(e.to_string()))?;
        let retained = self
            .retained
            .get()
            .checked_add(additional)
            .ok_or_else(overflow)?;
        let scratch = self.scratch.get().max(scratch);
        retained
            .checked_add(scratch)
            .filter(|total| *total <= self.limit)
            .ok_or_else(refused)?;
        Ok((retained, scratch))
    }
    fn admit(&self, additional: u64, scratch: u64) -> Result<(), DataError> {
        let (retained, scratch) = self.check(additional, scratch)?;
        self.retained.set(retained);
        self.scratch.set(scratch);
        Ok(())
    }

    fn geometry(&self, value: &[u8], pending: u64) -> Result<(u64, u64), DataError> {
        let original = (value.len() as u64).checked_mul(64).ok_or_else(overflow)?;
        // The counting visitor also uses serde's numeric parser. Admit its
        // entire original parser allowance BEFORE it runs. Do not persist this
        // provisional high water for generic rows: they retain the same 64×
        // cumulative allowance as before, including their parser workspace.
        self.check(pending, original)?;
        let Some(counts) = geometry::count(value, &self.control)? else {
            return Ok((original, 0));
        };
        let retained = (value.len() as u64)
            .checked_add(counts.retained()?)
            .ok_or_else(overflow)?;
        Ok((retained, counts.workspace(original)?))
    }
}
impl Database {
    pub fn set_export_row_limit(&mut self, control: TerrainReadControl, limit: u64) {
        self.export_rows = Some(ExportRows {
            control,
            limit,
            retained: Cell::new(0),
            scratch: Cell::new(0),
        });
    }
    /// Whether this connection enforces bounded application-row storage.
    pub fn export_row_limit_enabled(&self) -> bool {
        self.export_rows.is_some()
    }
    /// Bound style complexity independently of row storage. Each query row creates
    /// one retained geometry; per-symbol paths and label copies are admitted separately
    /// by the renderer's scene-expansion allowance before they are allocated.
    pub fn validate_export_symbol_count(&self, symbols: usize) -> Result<(), DataError> {
        if self.export_rows.is_some() && symbols > 32 {
            return Err(DataError::Other(
                "export supports at most 32 symbol layers per rule".into(),
            ));
        }
        Ok(())
    }
    pub(crate) fn admit_feature_keys(
        &self,
        count: usize,
        bytes_per_key: usize,
    ) -> Result<(), DataError> {
        if let Some(limit) = &self.export_rows {
            let bytes = count
                .checked_mul(bytes_per_key)
                .and_then(|n| u64::try_from(n).ok())
                .ok_or_else(overflow)?;
            limit.admit(bytes, 0)?;
        }
        Ok(())
    }
    /// Reserve the edited-path SQL workspace before serializing any nodes.
    /// A pair of decimal f64s, separators and part/ring boundaries fit in
    /// 64 bytes per node. Per-row metadata includes the hash, id and type.
    /// Construction, the style guard and the normal/repair SQL can hold
    /// several copies of the encoded path at once. Reserve that layer cost
    /// alongside the row parser workspace that is live while SQL executes.
    pub(crate) fn admit_representation_sql(
        &self,
        vertices: usize,
        paths: usize,
    ) -> Result<(), DataError> {
        if let Some(limit) = &self.export_rows {
            let headers = paths.checked_mul(256).ok_or_else(overflow)?;
            let bytes = vertices
                .checked_mul(64)
                .and_then(|v| v.checked_add(headers))
                .and_then(|v| v.checked_mul(12))
                .and_then(|v| u64::try_from(v).ok())
                .ok_or_else(overflow)?;
            limit.admit(bytes, 0)?;
        }
        Ok(())
    }
    /// Admit explicit application Vec backing storage under the row allowance.
    /// A no-refund counter safely covers prior rules, the consumed StyledRow
    /// backing, and the separate ReadFeature output simultaneously. Callers that
    /// grow repeatedly use geometric targets; charge includes old+new buffers.
    /// Ordinary canvas callers retain their existing allocation path.
    pub fn reserve_export_row_storage<T>(
        &self,
        values: &mut Vec<T>,
        additional: usize,
    ) -> Result<(), DataError> {
        let Some(limit) = &self.export_rows else {
            return Ok(());
        };
        let required = values.len().checked_add(additional).ok_or_else(overflow)?;
        if required <= values.capacity() {
            limit.check(0, 0)?;
            return Ok(());
        }
        let capacity = required
            .checked_mul(2)
            .and_then(|v| v.checked_add(8))
            .ok_or_else(overflow)?;
        let bytes = capacity
            .checked_add(values.capacity())
            .and_then(|v| v.checked_mul(size_of::<T>()))
            .and_then(|v| u64::try_from(v).ok())
            .ok_or_else(overflow)?;
        limit.admit(bytes, 0)?;
        values
            .try_reserve_exact(additional)
            .map_err(|e| DataError::Other(e.to_string()))?;
        if values.capacity() > capacity {
            return Err(refused());
        }
        Ok(())
    }

    pub(super) fn admit_export_row(
        &self,
        row: &duckdb::Row<'_>,
        columns: usize,
    ) -> Result<(), DataError> {
        let Some(limit) = &self.export_rows else {
            return Ok(());
        };
        limit.check(0, 0)?;
        // Retain the existing fixed allowance too: 256 bytes covers the
        // layer's at-most-three diagnostic i64 sets (<=64 bytes per inserted
        // ID including old/new hash-table growth) and per-row fixed metadata.
        // StyledRow/ReadFeature/slot Vec backing is now admitted explicitly.
        let mut retained = (columns as u64)
            .checked_mul(64)
            .and_then(|v| v.checked_add(256))
            .ok_or_else(overflow)?;
        let mut scratch = 0;
        for column in 1..columns {
            let value = row.get_ref(column)?;
            let bytes = match value {
                duckdb::types::ValueRef::Text(value) | duckdb::types::ValueRef::Blob(value) => {
                    value
                }
                _ => &[],
            };
            let max = if column == 1 { 1 << 20 } else { 4096 };
            if bytes.len() > max {
                return Err(DataError::Other(format!(
                    "export row value exceeds {max} bytes; simplify geometry or shorten label/style text"
                )));
            }
            let (storage, workspace) = if column == 1 {
                limit.geometry(bytes, retained)?
            } else {
                (
                    (bytes.len() as u64).checked_mul(64).ok_or_else(overflow)?,
                    0,
                )
            };
            retained = retained.checked_add(storage).ok_or_else(overflow)?;
            scratch = scratch.max(workspace);
        }
        // Raw strings, slot data and final recognized geometry stay charged
        // cumulatively even after consumption. Only parser/geojson temporary
        // allocations use a single-row high water: conversion is serial and
        // no DOM or geojson Position survives into ReadFeature.
        limit.admit(retained, scratch)
    }

    pub(super) fn query_styled_export(
        &self,
        query: &CompiledQuery,
    ) -> Result<Vec<StyledRow>, DataError> {
        let mut statement = prepare_style(&self.conn, query)?;
        let mut cursor = statement.query(duckdb::params_from_iter(&query.params))?;
        let mut rows = Vec::new();
        while let Some(row) = cursor.next()? {
            self.admit_export_row(row, query.slots.len() + 2)?;
            let mut values = Vec::new();
            self.reserve_export_row_storage(&mut values, query.slots.len())?;
            for (index, slot) in query.slots.iter().enumerate() {
                values.push(if slot.property.is_text() {
                    row.get::<_, Option<String>>(index + 2)?
                        .map(SlotValue::Text)
                } else {
                    row.get::<_, Option<f64>>(index + 2)?.map(SlotValue::Number)
                });
            }
            let geometry: Option<String> = row.get(1)?;
            if rows.len() == rows.capacity() {
                let target = rows.capacity().checked_mul(2).ok_or_else(overflow)?.max(4);
                let additional = target.checked_sub(rows.len()).ok_or_else(overflow)?;
                self.reserve_export_row_storage(&mut rows, additional)?;
            }
            rows.push(StyledRow {
                feature_id: row.get(0)?,
                repair: if geometry.is_none() && query.repair_sql.is_some() {
                    ClipRepair::Skipped
                } else {
                    ClipRepair::None
                },
                geojson: geometry.unwrap_or_default(),
                values,
            });
        }
        drop(cursor);
        drop(statement);
        self.repair_clipped(query, &mut rows)?;
        rows.sort_unstable_by_key(|r| r.feature_id);
        Ok(rows)
    }

    pub(super) fn repair_clipped_export(
        &self,
        query: &CompiledQuery,
        rows: &mut [StyledRow],
    ) -> Result<(), DataError> {
        let Some(limit) = &self.export_rows else {
            return Ok(());
        };
        let failed = rows
            .iter()
            .filter(|r| r.repair == ClipRepair::Skipped)
            .count();
        let Some(prefix) = query.repair_sql.as_deref().filter(|_| failed != 0) else {
            return Ok(());
        };
        // One SQL String, no per-ID Strings/Vec/join temporary. i64 needs at
        // most20 decimal characters, plus two separator bytes per ID and two
        // parentheses. Admit before reserve and retain the conservative charge.
        let length = failed
            .checked_mul(22)
            .and_then(|v| v.checked_add(prefix.len()))
            .and_then(|v| v.checked_add(2))
            .ok_or_else(overflow)?;
        let capacity = length
            .checked_mul(2)
            .and_then(|v| v.checked_add(8))
            .ok_or_else(overflow)?;
        limit.admit(u64::try_from(capacity).map_err(|_| overflow())?, 0)?;
        let mut sql = String::new();
        sql.try_reserve_exact(length)
            .map_err(|e| DataError::Other(e.to_string()))?;
        if sql.capacity() > capacity {
            return Err(refused());
        }
        sql.push_str(prefix);
        sql.push('(');
        let mut first = true;
        for row in rows.iter().filter(|r| r.repair == ClipRepair::Skipped) {
            limit.check(0, 0)?;
            if !first {
                sql.push_str(", ");
            }
            first = false;
            write!(sql, "{}", row.feature_id).map_err(|e| DataError::Other(e.to_string()))?;
        }
        sql.push(')');
        let mut statement = self.conn.prepare(&sql)?;
        let mut cursor = statement.query([])?;
        while let Some(value) = cursor.next()? {
            self.admit_export_row(value, 2)?;
            let id: i64 = value.get(0)?;
            if let Some(geometry) = value.get::<_, Option<String>>(1)?
                && let Some(row) = rows
                    .iter_mut()
                    .find(|row| row.feature_id == id && row.repair == ClipRepair::Skipped)
            {
                row.geojson = geometry;
                row.repair = ClipRepair::Repaired;
            }
        }
        Ok(())
    }
}
