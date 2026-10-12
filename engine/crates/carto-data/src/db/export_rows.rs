//! Export-specific application-row admission. Borrow native values and admit
//! their sizes before copying strings/geometry into Rust. DuckDB's own query
//! engine memory is not a Rust row/IR allocation and is reported separately.
use super::*;
use carto_terrain::TerrainReadControl;
use std::cell::Cell;

pub(super) struct ExportRows {
    control: TerrainReadControl,
    limit: u64,
    used: Cell<u64>,
    multiplier: Cell<u64>,
}
impl Database {
    pub fn set_export_row_limit(&mut self, control: TerrainReadControl, limit: u64) {
        self.export_rows = Some(ExportRows {
            control,
            limit,
            used: Cell::new(0),
            multiplier: Cell::new(64),
        });
    }
    /// Covers simultaneous parsed geometry and repeated symbol output. Export
    /// callers enforce finite symbol/asset complexity before setting this.
    pub fn set_export_symbol_multiplier(&self, symbols: usize) -> Result<(), DataError> {
        if let Some(limit) = &self.export_rows {
            if symbols > 32 {
                return Err(DataError::Other(
                    "export supports at most32 symbol layers per rule".into(),
                ));
            }
            limit.multiplier.set((symbols as u64 + 1) * 64);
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
        limit
            .control
            .check_cancelled()
            .map_err(|e| DataError::Other(e.to_string()))?;
        let mut bytes = 256u64 + columns as u64 * 64;
        for column in 1..columns {
            let length = match row.get_ref(column)? {
                duckdb::types::ValueRef::Text(value) | duckdb::types::ValueRef::Blob(value) => {
                    value.len()
                }
                _ => 0,
            };
            let max = if column == 1 { 1 << 20 } else { 4096 };
            if length > max {
                return Err(DataError::Other(format!(
                    "export row value exceeds{max} bytes; simplify geometry or shorten label/style text"
                )));
            }
            bytes = bytes
                .checked_add(length as u64 * limit.multiplier.get())
                .ok_or_else(|| DataError::Other("export row size overflow".into()))?;
        }
        let used = limit
            .used
            .get()
            .checked_add(bytes)
            .filter(|v| *v <= limit.limit)
            .ok_or_else(|| {
                DataError::Other(
                    "export vector geometry/style result exceeds its admitted row/IR budget".into(),
                )
            })?;
        limit.used.set(used);
        Ok(())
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
            values
                .try_reserve_exact(query.slots.len())
                .map_err(|e| DataError::Other(e.to_string()))?;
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
                rows.try_reserve_exact(256)
                    .map_err(|e| DataError::Other(e.to_string()))?;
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
}
