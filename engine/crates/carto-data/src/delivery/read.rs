use super::*;
use crate::{Database, quote_ident};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Budget {
    rows: u64,
    cells: u64,
    bytes: u64,
}

pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.trim() == name
        && !name.chars().any(char::is_control)
}
fn columns(db: &Database, table: &str, source: &ExportSource) -> Result<BTreeMap<String, String>> {
    let mut stmt = db
        .conn()
        .prepare("SELECT name,type,dflt_value FROM system.main.pragma_table_info(?) LIMIT 259")?;
    let mut rows = stmt.query([table])?;
    let mut cols = BTreeMap::new();
    let mut geometry = false;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let kind: String = row.get(1)?;
        if row.get::<_, Option<String>>(2)?.is_some()
            || name.len() > 256
            || name.chars().any(char::is_control)
        {
            return Err(invalid(
                "Use physical fields with short names and no generated or default expressions",
            ));
        }
        if name.eq_ignore_ascii_case("rowid") {
            if !source.derived || kind != "BIGINT" {
                return Err(invalid("A source attribute shadows the feature ID"));
            }
        } else if name == source.geometry {
            geometry = kind.starts_with("GEOMETRY")
        } else {
            cols.insert(name, kind);
        }
    }
    if !geometry || cols.len() > 256 {
        return Err(invalid(
            "Expected a local table with geometry and at most 256 attributes",
        ));
    }
    Ok(cols)
}

impl ExportColumn {
    fn new(field: &ExportField, source_type: String, format: DataFormat) -> Result<Self> {
        let kind = match source_type.as_str() {
            "TINYINT" | "SMALLINT" | "INTEGER" | "BIGINT" | "UTINYINT" | "USMALLINT"
            | "UINTEGER" => "integer",
            "FLOAT" | "DOUBLE" => "real",
            "BOOLEAN" if format == DataFormat::Geopackage => "integer",
            "BOOLEAN" => "boolean",
            "VARCHAR" => "text",
            _ => {
                return Err(invalid(format!(
                    "{} ({source_type}) cannot be exported without conversion. Omit it or create a scalar field first.",
                    field.source
                )));
            }
        };
        Ok(Self {
            source: field.source.clone(),
            name: field.name.clone(),
            source_type,
            output_type: if format == DataFormat::Csv {
                "text".into()
            } else {
                kind.into()
            },
            nulls: 0,
        })
    }
    fn expression(&self) -> String {
        let ty = match self.source_type.as_str() {
            "FLOAT" | "DOUBLE" => "DOUBLE",
            "BOOLEAN" => "BOOLEAN",
            "VARCHAR" => "VARCHAR",
            _ => "BIGINT",
        };
        format!("CAST({} AS {ty})", quote_ident(&self.source))
    }
    fn read(&mut self, row: &duckdb::Row<'_>, index: usize, format: DataFormat) -> Result<Value> {
        let value = match self.source_type.as_str() {
            "VARCHAR" => row.get::<_, Option<String>>(index)?.map(Value::String),
            "BOOLEAN" => row.get::<_, Option<bool>>(index)?.map(|v| {
                if format == DataFormat::Geopackage {
                    Value::from(i64::from(v))
                } else {
                    Value::Bool(v)
                }
            }),
            "FLOAT" | "DOUBLE" => {
                let n = row.get::<_, Option<f64>>(index)?;
                if n.is_some_and(|n| !n.is_finite()) {
                    return Err(invalid("Cannot export non-finite numbers"));
                }
                n.map(Value::from)
            }
            _ => {
                let n = row.get::<_, Option<i64>>(index)?;
                if format == DataFormat::Geojson
                    && n.is_some_and(|n| n.unsigned_abs() > 9_007_199_254_740_991)
                {
                    return Err(invalid(format!(
                        "{} exceeds exact GeoJSON integer precision. Convert it to text first.",
                        self.name
                    )));
                }
                n.map(Value::from)
            }
        };
        if let Some(Value::String(s)) = &value
            && (s.contains('\0') || format == DataFormat::Csv && s == "\\N")
        {
            return Err(invalid(
                "Text contains NUL or the reserved CSV null marker (\\N)",
            ));
        }
        if value.is_none() {
            self.nulls += 1;
        }
        Ok(value.unwrap_or(Value::Null))
    }
}

impl Budget {
    pub(super) fn layer(
        &mut self,
        db: &Database,
        request: &DataExportRequest,
        choice: &ExportTable,
        source: &ExportSource,
        stop: &AtomicBool,
    ) -> Result<(ExportLayerReport, Vec<Row>)> {
        check(stop)?;
        let qualified = db
            .constraint_base_table(&source.table, &source.geometry)?
            .ok_or_else(|| invalid("Choose a local project table"))?;
        let mut available = columns(db, &qualified, source)?;
        let mut names = BTreeSet::new();
        let mut fields = Vec::new();
        let mut values = vec![
            "rowid AS ident".into(),
            format!(
                "system.main.ST_AsWKB({})::BLOB AS shape",
                quote_ident(&source.geometry)
            ),
        ];
        let mut bytes = vec!["coalesce(system.main.octet_length(shape),0)".to_owned()];
        for (i, mapping) in choice.fields.iter().enumerate() {
            let key = mapping.name.to_lowercase();
            let reserved = match request.csv {
                Some(CsvGeometry::Xy) => key == "x" || key == "y",
                Some(CsvGeometry::Wkt) => key == "wkt",
                _ => {
                    request.format == DataFormat::Geopackage
                        && matches!(key.as_str(), "geom" | "fid" | "rowid" | "_rowid_" | "oid")
                }
            };
            if !valid_name(&mapping.name) || reserved || !names.insert(key) {
                return Err(invalid(format!(
                    "Rename the duplicate, reserved or invalid field “{}”",
                    mapping.name
                )));
            }
            let kind = available.remove(&mapping.source).ok_or_else(|| {
                invalid(format!("Unknown or repeated field “{}”", mapping.source))
            })?;
            let field = ExportColumn::new(mapping, kind, request.format)?;
            values.push(format!("{} AS c{i}", field.expression()));
            if field.source_type == "VARCHAR" {
                bytes.push(format!(
                    "coalesce(system.main.octet_length(system.main.encode(c{i})),0)"
                ))
            }
            fields.push(field);
        }
        let filter = if let Some(ids) = &choice.row_ids {
            if ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
                return Err(invalid("Select each row ID once"));
            }
            let ids = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
            format!(" WHERE rowid IN ({ids})")
        } else {
            String::new()
        };
        let select = format!(
            "SELECT {} FROM {qualified}{filter} LIMIT 100001",
            values.join(",")
        );
        let stats = format!(
            "SELECT count(*),count(DISTINCT ident),coalesce(sum({}),0)::UBIGINT FROM ({select})",
            bytes.join("+")
        );
        let (count, unique, size): (u64, u64, u64) = db.conn().query_row(&stats, [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        self.rows += count;
        self.cells += count * (fields.len() as u64 + 1);
        self.bytes = self.bytes.saturating_add(size);
        if self.rows > 100_000 || self.cells > 1_000_000 || self.bytes > 32 << 20 {
            return Err(invalid(
                "Limit export to 100,000 rows, one million cells and 32 MiB of text and geometry",
            ));
        }
        if count == 0
            || count != unique
            || choice
                .row_ids
                .as_ref()
                .is_some_and(|ids| ids.len() as u64 != count)
        {
            return Err(invalid(
                "Missing, empty or ambiguous row selection. Refresh the feature selection.",
            ));
        }
        let mut report = ExportLayerReport {
            layer_id: choice.layer_id.clone(),
            name: choice.name.clone(),
            derived: source.derived,
            rows: count,
            fields,
            omitted: available
                .into_iter()
                .map(|(name, ty)| format!("{name} ({ty})"))
                .collect(),
            source_crs: None,
            target_crs: None,
            operation: None,
            families: BTreeSet::new(),
            null_geometry: 0,
            z_rows: 0,
            m_rows: 0,
            warnings: vec![],
        };
        let mut rows = vec![];
        let mut stmt = db
            .conn()
            .prepare(&format!("SELECT * FROM ({select}) ORDER BY ident"))?;
        let mut cursor = stmt.query([])?;
        while let Some(row) = cursor.next()? {
            check(stop)?;
            let items = report
                .fields
                .iter_mut()
                .enumerate()
                .map(|(i, f)| f.read(row, i + 2, request.format))
                .collect::<Result<_>>()?;
            rows.push(Row {
                id: row.get(0)?,
                geometry: row.get(1)?,
                fields: items,
            });
        }
        if rows.len() as u64 != count {
            return Err(invalid("The source changed during export"));
        }
        shape::process(request, source, &mut report, &mut rows, stop)?;
        if report.fields.is_empty()
            && (report.null_geometry == count || request.csv == Some(CsvGeometry::Attributes))
        {
            return Err(invalid("Include at least one field for an attribute table"));
        }
        Ok((report, rows))
    }
}
