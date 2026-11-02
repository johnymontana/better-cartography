//! One bounded interpretation feeds range inspection and private table staging.
use super::{
    FieldPolicy, FieldPreview, FrozenIntake, GeometrySelection, IntakeFormat, TablePreview,
    TableSelection, problem,
    workbook::{CellKind, StoredCell, Workbook, WorksheetData, WorksheetSelection},
};
use crate::DataError;
use carto_core::intake::{Delimiter, TableEncoding, TableReadPolicy};
use gdal::{
    Dataset, DriverManager,
    vector::{Feature, FieldDefn, LayerAccess, LayerOptions, OGRFieldType, OGRwkbGeometryType},
};
use schemars::JsonSchema;
use serde::Serialize;
use std::{collections::BTreeSet, fs::File, io::Read, path::Path};
type Result<T> = std::result::Result<T, DataError>;
#[derive(Debug, Serialize, JsonSchema)]
pub struct RangePreview {
    pub table: TablePreview,
    /// Stored values are untrusted source data. Samples are bounded even for very wide strings.
    pub sample: Vec<SampleRow>,
    pub columns: Vec<ColumnCounts>,
    pub skipped_empty_rows: u32,
}
#[derive(Debug, Serialize, JsonSchema)]
pub struct SampleRow {
    pub source_row: u32,
    pub values: Vec<Option<String>>,
}
#[derive(Debug, Default, Serialize, JsonSchema)]
pub struct ColumnCounts {
    pub empty: u32,
    pub cached_formulas: u32,
    pub missing_formula_values: u32,
    pub errors: u32,
    pub dates: u32,
    pub first_unsaved_row: Option<u32>,
}
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
enum Storage {
    Text,
    Integer,
    Real,
}
impl Storage {
    fn ogr(self) -> OGRFieldType::Type {
        match self {
            Self::Integer => OGRFieldType::OFTInteger64,
            Self::Real => OGRFieldType::OFTReal,
            Self::Text => OGRFieldType::OFTString,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Integer => "Integer64",
            Self::Real => "Real",
            Self::Text => "String",
        }
    }
}
pub(super) fn read(
    path: &Path,
    format: IntakeFormat,
    layer: &str,
    policy: &TableReadPolicy,
    keep: &mut dyn FnMut() -> bool,
) -> Result<WorksheetData> {
    match (format, policy) {
        (IntakeFormat::Xlsx, TableReadPolicy::Worksheet { range, header_row }) => {
            Workbook::open(path, keep)?.read(
                &WorksheetSelection {
                    sheet: layer.to_string(),
                    range: range.clone(),
                    header_row: *header_row,
                },
                keep,
            )
        }
        (
            IntakeFormat::Csv | IntakeFormat::Tsv,
            TableReadPolicy::Delimited {
                delimiter,
                encoding,
                header_row,
            },
        ) => read_delimited(path, *delimiter, *encoding, *header_row, keep),
        _ => Err(problem(
            "The selected reading policy does not match this source format",
        )),
    }
}
fn read_delimited(
    path: &Path,
    delimiter: Delimiter,
    encoding: TableEncoding,
    header_row: Option<u32>,
    keep: &mut dyn FnMut() -> bool,
) -> Result<WorksheetData> {
    const LIMIT: u64 = 16 << 20;
    if !keep() {
        return Err(problem("Table inspection cancelled"));
    }
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(problem)?
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(problem)?;
    if bytes.len() as u64 > LIMIT {
        return Err(problem("Explicit delimited preview is limited to 16 MiB"));
    }
    let text = match encoding {
        TableEncoding::Utf8 => String::from_utf8(bytes)
            .map_err(|_| problem("Input is not UTF-8. Choose the source encoding."))?,
        TableEncoding::Latin1 => bytes.into_iter().map(char::from).collect(),
    };
    let delimiter = match delimiter {
        Delimiter::Comma => b',',
        Delimiter::Tab => b'\t',
        Delimiter::Pipe => b'|',
        Delimiter::Semicolon => b';',
    };
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delimiter)
        .from_reader(text.trim_start_matches('\u{feff}').as_bytes());
    let mut headers = Vec::new();
    let mut rows = Vec::new();
    let mut cells = 0;
    let mut skipped = 0;
    for (index, r) in reader.records().enumerate() {
        if !keep() {
            return Err(problem("Table inspection cancelled"));
        }
        if index >= 50_000 {
            return Err(problem("Delimited table exceeds 50,000 records"));
        }
        let row = index as u32 + 1;
        let rec = r.map_err(problem)?;
        let count = rec.len();
        cells += count;
        if count > 256 || cells > 150_000 || rec.iter().any(|v| v.len() > 65536 || v.contains('\0'))
        {
            return Err(problem(
                "Delimited table exceeds field/value budgets or contains a NUL",
            ));
        }
        if header_row.is_some_and(|h| row < h) {
            continue;
        }
        if header_row == Some(row) {
            headers = rec.iter().map(str::to_owned).collect();
            let mut seen = BTreeSet::new();
            if headers.iter().any(|s| {
                s.trim().is_empty()
                    || s.len() > 256
                    || s.chars().any(char::is_control)
                    || !seen.insert(s.to_lowercase())
            }) {
                return Err(problem(format!(
                    "Empty, invalid or duplicate column name at record {row}"
                )));
            }
            continue;
        }
        if headers.is_empty() {
            if header_row.is_some() {
                return Err(problem("Header row is outside the delimited data"));
            }
            headers = (1..=count).map(|c| format!("Column {c}")).collect();
        }
        if count != headers.len() {
            return Err(problem(format!(
                "Record {row} has {count} fields. Expected {}.",
                headers.len()
            )));
        }
        if rec.iter().all(str::is_empty) {
            skipped += 1;
            continue;
        }
        rows.push((
            row,
            rec.iter()
                .map(|s| {
                    (!s.is_empty()).then(|| StoredCell {
                        kind: CellKind::Text,
                        value: Some(s.into()),
                        formula: false,
                        display_zero_width: None,
                    })
                })
                .collect(),
        ));
    }
    if headers.is_empty() {
        return Err(problem("No fields found for this delimiter and header"));
    }
    Ok(WorksheetData {
        headers,
        rows,
        epoch_1904: false,
        skipped_empty_rows: skipped,
    })
}
impl FrozenIntake {
    pub fn inspect_tabular_range(
        &self,
        member: &str,
        layer: &str,
        policy: &TableReadPolicy,
        keep: &mut dyn FnMut() -> bool,
    ) -> Result<RangePreview> {
        let path = self.dataset_path(member)?;
        let format = IntakeFormat::of(&path).ok_or_else(|| problem("Unsupported table format"))?;
        let data = read(&path, format, layer, policy, keep)?;
        Ok(data.preview(layer, policy))
    }
}
impl WorksheetData {
    fn storage(&self, index: usize) -> Storage {
        let mut fractional = false;
        let mut large = false;
        let mut numeric = false;
        for (_, row) in &self.rows {
            let Some(cell) = &row[index] else { continue };
            let Some(raw) = cell.value.as_deref() else {
                continue;
            };
            if cell.kind != CellKind::Number {
                return Storage::Text;
            }
            numeric = true;
            if let Ok(n) = raw.parse::<i64>() {
                large |= n.unsigned_abs() > (1_u64 << 53)
            } else if raw
                .trim_start_matches(['+', '-'])
                .bytes()
                .all(|b| b.is_ascii_digit())
                || !raw.parse::<f64>().is_ok_and(f64::is_finite)
            {
                return Storage::Text;
            } else {
                fractional = true
            }
        }
        if !numeric || fractional && large {
            Storage::Text
        } else if fractional {
            Storage::Real
        } else {
            Storage::Integer
        }
    }
    fn preview(&self, name: &str, policy: &TableReadPolicy) -> RangePreview {
        let mut columns: Vec<_> = self
            .headers
            .iter()
            .map(|_| ColumnCounts::default())
            .collect();
        for (r, row) in &self.rows {
            for (i, cell) in row.iter().enumerate() {
                let stats = &mut columns[i];
                let Some(cell) = cell else {
                    stats.empty += 1;
                    continue;
                };
                if cell.formula {
                    if cell.value.is_some() {
                        stats.cached_formulas += 1
                    } else {
                        stats.missing_formula_values += 1;
                        stats.first_unsaved_row.get_or_insert(*r);
                    }
                }
                if cell.kind == CellKind::Error {
                    stats.errors += 1;
                    stats.first_unsaved_row.get_or_insert(*r);
                }
                if matches!(cell.kind, CellKind::ExcelDateSerial | CellKind::IsoDate) {
                    stats.dates += 1;
                }
            }
        }
        let fields = self
            .headers
            .iter()
            .enumerate()
            .map(|(i, n)| FieldPreview {
                name: n.clone(),
                data_type: self.storage(i).label().into(),
                nullable: true,
                primary_identifier: false,
                declared_width: 0,
                declared_precision: 0,
            })
            .collect();
        let encoding = match policy {
            TableReadPolicy::Worksheet { .. } => "SpreadsheetML UTF-8",
            TableReadPolicy::Delimited {
                encoding: TableEncoding::Utf8,
                ..
            } => "UTF-8",
            TableReadPolicy::Delimited {
                encoding: TableEncoding::Latin1,
                ..
            } => "ISO-8859-1",
        };
        let mut warnings = vec![];
        if matches!(policy, TableReadPolicy::Worksheet { .. }) {
            warnings.push(format!("Dates retain their stored ISO text or exact Excel serial ({} epoch). Serial times are local with no assigned time zone. Formulas use only the workbook’s cached result.", if self.epoch_1904 {"1904"} else {"1900"}));
        }
        let sample = self
            .rows
            .iter()
            .take(8)
            .map(|(r, v)| SampleRow {
                source_row: *r,
                values: v
                    .iter()
                    .map(|cell| {
                        cell.as_ref()
                            .and_then(StoredCell::as_text)
                            .map(|v| v.chars().take(96).collect())
                    })
                    .collect(),
            })
            .collect();
        RangePreview {
            table: TablePreview {
                name: name.into(),
                fields,
                feature_count: Some(self.rows.len() as u64),
                geometries: vec![],
                encoding: Some(encoding.into()),
                warnings,
            },
            sample,
            columns,
            skipped_empty_rows: self.skipped_empty_rows,
        }
    }
    pub(super) fn into_dataset(
        self,
        selection: &TableSelection,
        keep: &mut dyn FnMut() -> bool,
    ) -> Result<Dataset> {
        let mut ds = DriverManager::get_driver_by_name("MEM")?.create_vector_only("")?;
        let layer = ds.create_layer(LayerOptions {
            name: &selection.layer,
            ty: OGRwkbGeometryType::wkbNone,
            ..Default::default()
        })?;
        let mut projection = Vec::new();
        for (i, name) in self.headers.iter().enumerate() {
            let selected = selection
                .fields
                .as_ref()
                .and_then(|fields| fields.iter().find(|f| &f.name == name));
            let xy = matches!(&selection.geometry,GeometrySelection::Xy{x,y} if x==name || y==name);
            if selection.fields.is_some() && selected.is_none() && !xy {
                continue;
            }
            let ty = if selected.is_some_and(|f| f.policy == FieldPolicy::Text) {
                Storage::Text
            } else {
                self.storage(i)
            };
            FieldDefn::new(name, ty.ogr())?.add_to_layer(&layer)?;
            projection.push((i, ty));
        }
        for (r, row) in &self.rows {
            if !keep() {
                return Err(problem("Table preparation cancelled"));
            }
            let mut feature = Feature::new(layer.defn())?;
            for (target, (i, ty)) in projection.iter().enumerate() {
                let Some(cell) = &row[*i] else { continue };
                let name = &self.headers[*i];
                if cell.formula && cell.value.is_none() {
                    return Err(problem(format!(
                        "Row {r}, {name}: formula has no cached result. Omit this column or save the workbook with evaluated values."
                    )));
                }
                if cell.kind == CellKind::Error {
                    return Err(problem(format!(
                        "Row {r}, {name}: stored spreadsheet error {}",
                        cell.value.as_deref().unwrap_or("(unknown)")
                    )));
                }
                let Some(raw) = &cell.value else { continue };
                match ty {
                    Storage::Text => {
                        feature.set_field_string(target, &cell.as_text().unwrap_or_default())?
                    }
                    Storage::Integer => {
                        feature.set_field_integer64(target, raw.parse().map_err(problem)?)?
                    }
                    Storage::Real => {
                        feature.set_field_double(target, raw.parse().map_err(problem)?)?
                    }
                }
            }
            feature.create(&layer)?;
        }
        Ok(ds)
    }
}
