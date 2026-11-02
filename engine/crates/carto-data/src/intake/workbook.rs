//! Bounded, read-only SpreadsheetML intake. Read stored values from the ZIP.
//! Neither external links nor workbook formula expressions are executed.
mod archive;
use super::problem;
use crate::DataError;
use roxmltree::{Document, Node, ParsingOptions};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    path::Path,
};
use zip::ZipArchive;

type Result<T> = std::result::Result<T, DataError>;
const PART_BYTES: u64 = 16 << 20;
const CELLS: usize = 150_000;
const COLUMNS: usize = 256;
const ROWS: usize = 50_000;
const XML_NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WorksheetSelection {
    pub sheet: String,
    /// An inclusive A1 rectangle. Omit to use the occupied cells in the sheet.
    pub range: Option<String>,
    /// Absolute one-based row inside the selected range, or use generated column names.
    pub header_row: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CellKind {
    Text,
    Number,
    Boolean,
    IsoDate,
    ExcelDateSerial,
    Error,
    Blank,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCell {
    pub kind: CellKind,
    /// Numbers retain the exact XML lexeme. No f64 intermediate for identifiers.
    pub value: Option<String>,
    pub formula: bool,
    pub display_zero_width: Option<usize>,
}
impl StoredCell {
    pub fn as_text(&self) -> Option<String> {
        let raw = self.value.as_ref()?;
        if self.kind == CellKind::Number
            && let Some(width) = self.display_zero_width
            && raw.bytes().all(|c| c.is_ascii_digit())
            && raw.len() < width
        {
            return Some(format!("{raw:0>width$}"));
        }
        Some(raw.clone())
    }
}
#[derive(Debug)]
pub struct WorksheetData {
    pub headers: Vec<String>,
    pub rows: Vec<(u32, Vec<Option<StoredCell>>)>,
    pub epoch_1904: bool,
    pub skipped_empty_rows: u32,
}
pub struct Workbook {
    archive: ZipArchive<File>,
    sheets: BTreeMap<String, String>,
    epoch_1904: bool,
    strings: Vec<String>,
    styles: Vec<Style>,
}
#[derive(Debug, Default, Clone, Copy)]
struct Style {
    date: bool,
    zero_width: Option<usize>,
}

fn xml(s: &str) -> Result<Document<'_>> {
    Document::parse_with_options(
        s,
        ParsingOptions {
            allow_dtd: false,
            nodes_limit: 500_000,
        },
    )
    .map_err(problem)
}
fn part(
    archive: &mut ZipArchive<File>,
    name: &str,
    stop: &mut dyn FnMut() -> bool,
) -> Result<String> {
    let mut f = archive
        .by_name(name)
        .map_err(|e| problem(format!("Cannot read workbook part {name}: {e}")))?;
    if f.encrypted() || f.size() > PART_BYTES {
        return Err(problem("Encrypted or oversized workbook XML part"));
    }
    let mut bytes = Vec::with_capacity(f.size() as usize);
    let mut buf = [0; 32 * 1024];
    loop {
        if !stop() {
            return Err(problem("Workbook inspection cancelled"));
        }
        let n = f.read(&mut buf).map_err(problem)?;
        if n == 0 {
            break;
        }
        if bytes.len() + n > PART_BYTES as usize {
            return Err(problem("Workbook XML part exceeds 16 MiB"));
        }
        bytes.extend_from_slice(&buf[..n]);
    }
    String::from_utf8(bytes).map_err(|_| problem("Worksheet XML must be UTF-8"))
}
fn nodes<'a, 'input>(
    root: Node<'a, 'input>,
    name: &'static str,
) -> impl Iterator<Item = Node<'a, 'input>> {
    root.children()
        .filter(move |n| n.has_tag_name((XML_NS, name)))
}
fn rich_text(root: Node<'_, '_>) -> String {
    // Exclude phonetic annotation runs (rPh), which do not display as cell contents.
    nodes(root, "t")
        .chain(nodes(root, "r").flat_map(|r| nodes(r, "t")))
        .filter_map(|t| t.text())
        .collect()
}
fn local_part(target: &str) -> Result<String> {
    let name = if let Some(s) = target.strip_prefix('/') {
        s.to_owned()
    } else {
        format!("xl/{target}")
    };
    if !name.starts_with("xl/")
        || name.contains([':', '\\', '?', '#', '%'])
        || name
            .split('/')
            .any(|p| p.is_empty() || p == "." || p == "..")
    {
        return Err(problem(
            "Unsupported external or indirect workbook relationship",
        ));
    }
    Ok(name)
}
impl Workbook {
    pub fn open(path: &Path, stop: &mut dyn FnMut() -> bool) -> Result<Self> {
        let mut file = File::open(path).map_err(problem)?;
        let mut sig = [0; 8];
        file.read_exact(&mut sig).map_err(problem)?;
        if sig == [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1] {
            return Err(problem(
                "Encrypted Office documents and legacy XLS workbooks cannot be imported. Save an unencrypted .xlsx copy.",
            ));
        }
        let entries = archive::validate(&mut file, stop)?;
        let mut archive = ZipArchive::new(file).map_err(problem)?;
        if archive.len() != entries {
            return Err(problem("Duplicate or ambiguous workbook part names"));
        }
        let workbook = part(&mut archive, "xl/workbook.xml", stop)?;
        let relationships = part(&mut archive, "xl/_rels/workbook.xml.rels", stop)?;
        let rels = xml(&relationships)?;
        let mut targets = BTreeMap::new();
        let mut shared = None;
        let mut styles = None;
        for rel in rels.root_element().children().filter(|n| {
            n.has_tag_name((
                "http://schemas.openxmlformats.org/package/2006/relationships",
                "Relationship",
            ))
        }) {
            let ty = rel.attribute("Type").unwrap_or("");
            if !matches!(
                ty.strip_prefix(REL_NS),
                Some("/worksheet" | "/sharedStrings" | "/styles")
            ) {
                continue;
            }
            if rel.attribute("TargetMode").is_some_and(|m| m != "Internal") {
                return Err(problem(
                    "External worksheet, shared strings or styles are unsupported",
                ));
            }
            let target = local_part(
                rel.attribute("Target")
                    .ok_or_else(|| problem("Missing workbook relationship target"))?,
            )?;
            if ty.ends_with("/worksheet") {
                let id = rel
                    .attribute("Id")
                    .ok_or_else(|| problem("Missing worksheet relationship ID"))?;
                if targets.insert(id, target).is_some() {
                    return Err(problem("Duplicate worksheet relationship"));
                }
            } else if ty.ends_with("/sharedStrings") {
                if shared.replace(target).is_some() {
                    return Err(problem("Ambiguous workbook shared strings"));
                }
            } else if styles.replace(target).is_some() {
                return Err(problem("Ambiguous workbook styles"));
            }
        }
        let doc = xml(&workbook)?;
        let root = doc.root_element();
        if !root.has_tag_name((XML_NS, "workbook")) {
            return Err(problem("Unsupported SpreadsheetML workbook vocabulary"));
        }
        let epoch_1904 = nodes(root, "workbookPr")
            .next()
            .and_then(|p| p.attribute("date1904"))
            .is_some_and(|v| v == "1" || v == "true");
        let mut sheets = BTreeMap::new();
        for node in nodes(root, "sheets").flat_map(|n| nodes(n, "sheet")) {
            let name = node
                .attribute("name")
                .ok_or_else(|| problem("Missing worksheet name"))?;
            let target = node
                .attribute((REL_NS, "id"))
                .and_then(|id| targets.get(id))
                .ok_or_else(|| problem("Sheet is not a local worksheet"))?;
            if sheets.len() >= 128 || sheets.insert(name.to_owned(), target.clone()).is_some() {
                return Err(problem("Workbook has too many or duplicate worksheets"));
            }
        }
        let strings = if let Some(path) = shared {
            let buf = part(&mut archive, &path, stop)?;
            let doc = xml(&buf)?;
            nodes(doc.root_element(), "si").map(rich_text).collect()
        } else {
            vec![]
        };
        let styles = if let Some(path) = styles {
            parse_styles(&part(&mut archive, &path, stop)?)?
        } else {
            vec![Style::default()]
        };
        Ok(Self {
            archive,
            sheets,
            epoch_1904,
            strings,
            styles,
        })
    }
    pub fn sheet_names(&self) -> impl Iterator<Item = &str> {
        self.sheets.keys().map(String::as_str)
    }
    pub fn read(
        &mut self,
        selection: &WorksheetSelection,
        stop: &mut dyn FnMut() -> bool,
    ) -> Result<WorksheetData> {
        let path = self
            .sheets
            .get(&selection.sheet)
            .ok_or_else(|| problem("Unknown workbook sheet"))?;
        let raw = part(&mut self.archive, path, stop)?;
        let doc = xml(&raw)?;
        let selected = selection.range.as_deref().map(rect).transpose()?;
        let mut used = BTreeMap::new();
        let mut text_bytes = 0usize;
        let mut min = (u32::MAX, u32::MAX);
        let mut max = (0, 0);
        for row in nodes(doc.root_element(), "sheetData").flat_map(|n| nodes(n, "row")) {
            if !stop() {
                return Err(problem("Workbook inspection cancelled"));
            }
            for cell in nodes(row, "c") {
                let addr = cell
                    .attribute("r")
                    .ok_or_else(|| problem("Worksheet cell has no A1 address"))?;
                let (r, c) = address(addr)?;
                if let Some((a, b)) = selected
                    && (r < a.0 || r > b.0 || c < a.1 || c > b.1)
                {
                    continue;
                }
                let value = self.decode(cell)?;
                text_bytes += value.value.as_ref().map_or(0, String::len);
                if text_bytes > 64 << 20 {
                    return Err(problem(
                        "Decoded cell values exceed 64 MiB. Select a smaller range.",
                    ));
                }
                if value.kind == CellKind::Blank && !value.formula {
                    continue;
                }
                min = (min.0.min(r), min.1.min(c));
                max = (max.0.max(r), max.1.max(c));
                if used.len() >= CELLS || used.insert((r, c), value).is_some() {
                    return Err(problem("Too many or duplicate cells in selected range"));
                }
            }
        }
        if used.is_empty() {
            return Err(problem("Selected worksheet range has no values"));
        }
        let (a, b) = selected.unwrap_or((min, max));
        check_size(a, b)?;
        let first = if let Some(header) = selection.header_row {
            if header < a.0 || header > b.0 {
                return Err(problem("Header row is outside the selected range"));
            }
            header + 1
        } else {
            a.0
        };
        let mut headers = vec![];
        let mut seen = BTreeSet::new();
        for c in a.1..=b.1 {
            let label = if let Some(h) = selection.header_row {
                used.get(&(h, c))
                    .filter(|v| !v.formula && v.kind != CellKind::Error)
                    .and_then(StoredCell::as_text)
                    .ok_or_else(|| {
                        problem(format!(
                            "Column {c} has an empty, formula or erroneous header"
                        ))
                    })?
            } else {
                format!("Column {c}")
            };
            if label.trim().is_empty()
                || label.len() > 256
                || label.chars().any(char::is_control)
                || !seen.insert(label.to_lowercase())
            {
                return Err(problem(format!(
                    "Empty, invalid or duplicate header in column {c}"
                )));
            }
            headers.push(label);
        }
        let mut rows = vec![];
        for r in first..=b.0 {
            if !stop() {
                return Err(problem("Workbook inspection cancelled"));
            }
            let values = (a.1..=b.1)
                .map(|c| used.remove(&(r, c)))
                .collect::<Vec<_>>();
            if values.iter().any(Option::is_some) {
                rows.push((r, values));
            }
        }
        Ok(WorksheetData {
            headers,
            skipped_empty_rows: (b.0 + 1 - first).saturating_sub(rows.len() as u32),
            rows,
            epoch_1904: self.epoch_1904,
        })
    }
    fn decode(&self, n: Node<'_, '_>) -> Result<StoredCell> {
        let formula = nodes(n, "f").next().is_some();
        let raw = nodes(n, "v").next().and_then(|v| v.text());
        let index = n
            .attribute("s")
            .unwrap_or("0")
            .parse::<usize>()
            .map_err(problem)?;
        let style = self
            .styles
            .get(index)
            .ok_or_else(|| problem("Unknown worksheet cell style"))?;
        let (kind, value) = match n.attribute("t").unwrap_or("n") {
            "inlineStr" if !formula => (CellKind::Text, nodes(n, "is").next().map(rich_text)),
            "s" => (
                CellKind::Text,
                raw.map(|s| {
                    s.parse::<usize>().map_err(problem).and_then(|i| {
                        self.strings
                            .get(i)
                            .cloned()
                            .ok_or_else(|| problem("Shared string index is out of range"))
                    })
                })
                .transpose()?,
            ),
            "str" => (CellKind::Text, raw.map(str::to_owned)),
            "b" => (
                CellKind::Boolean,
                raw.map(|b| match b {
                    "1" | "true" => Ok("true".into()),
                    "0" | "false" => Ok("false".into()),
                    _ => Err(problem("Invalid Boolean cell")),
                })
                .transpose()?,
            ),
            "n" if raw.is_none() && !formula => (CellKind::Blank, None),
            "n" => (
                if style.date {
                    CellKind::ExcelDateSerial
                } else {
                    CellKind::Number
                },
                raw.map(str::to_owned),
            ),
            "d" => (CellKind::IsoDate, raw.map(str::to_owned)),
            "e" => (CellKind::Error, raw.map(str::to_owned)),
            _ => return Err(problem("Unsupported worksheet cell type")),
        };
        if value.as_ref().is_some_and(|s| s.len() > 65536) {
            return Err(problem("Cell value exceeds 64 KiB"));
        }
        Ok(StoredCell {
            kind,
            value,
            formula,
            display_zero_width: style.zero_width,
        })
    }
}
type Address = (u32, u32);
fn address(addr: &str) -> Result<Address> {
    let bad = || problem(format!("Invalid worksheet address {addr}"));
    if addr.len() > 10 {
        return Err(bad());
    }
    let split = addr
        .bytes()
        .position(|b| b.is_ascii_digit())
        .ok_or_else(bad)?;
    let (col, row) = addr.split_at(split);
    if col.is_empty()
        || col.len() > 3
        || !col.bytes().all(|b| b.is_ascii_alphabetic())
        || !row.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(bad());
    }
    let c = col.bytes().fold(0u32, |acc, b| {
        acc * 26 + u32::from(b.to_ascii_uppercase() - b'A' + 1)
    });
    let r = row.parse::<u32>().map_err(|_| bad())?;
    if !(1..=1_048_576).contains(&r) || !(1..=16_384).contains(&c) {
        return Err(bad());
    }
    Ok((r, c))
}
fn rect(s: &str) -> Result<(Address, Address)> {
    let (min, max) = s.split_once(':').unwrap_or((s, s));
    let a = address(min.trim())?;
    let b = address(max.trim())?;
    check_size(a, b)?;
    Ok((a, b))
}
fn check_size(a: Address, b: Address) -> Result<()> {
    if b.0 < a.0 || b.1 < a.1 {
        return Err(problem("Worksheet range is inverted"));
    }
    let h = (b.0 - a.0 + 1) as usize;
    let w = (b.1 - a.1 + 1) as usize;
    if h > ROWS || w > COLUMNS || h * w > CELLS {
        return Err(problem(
            "Select at most 50,000 rows, 256 columns and 150,000 cells",
        ));
    }
    Ok(())
}
/// Excel date/time tokens can be a single character. Ignore quoted/escaped literals,
/// width/fill characters and color/locale/condition tags. Bracketed elapsed-time
/// units are temporal even without a calendar date.
fn temporal_format(format: &str) -> Result<bool> {
    let mut chars = format.chars();
    let mut date = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                if !chars.by_ref().any(|c| c == '"') {
                    return Err(problem("Unclosed workbook number format literal"));
                }
            }
            '\\' | '_' | '*' => {
                chars
                    .next()
                    .ok_or_else(|| problem("Incomplete workbook number format escape"))?;
            }
            '[' => {
                let mut tag = String::new();
                loop {
                    match chars.next() {
                        Some(']') => break,
                        Some(c) => tag.push(c.to_ascii_lowercase()),
                        None => return Err(problem("Unclosed workbook number format tag")),
                    }
                }
                date |= matches!(
                    tag.as_str(),
                    "h" | "hh"
                        | "m"
                        | "mm"
                        | "s"
                        | "ss"
                        | "$-f800"
                        | "$-f400"
                        | "$-sysdate"
                        | "$-systime"
                );
            }
            c => date |= matches!(c.to_ascii_lowercase(), 'y' | 'm' | 'd' | 'h' | 's'),
        }
    }
    Ok(date)
}
fn parse_styles(s: &str) -> Result<Vec<Style>> {
    let doc = xml(s)?;
    let root = doc.root_element();
    let mut custom = BTreeMap::new();
    for fmt in nodes(root, "numFmts").flat_map(|n| nodes(n, "numFmt")) {
        let id = fmt
            .attribute("numFmtId")
            .ok_or_else(|| problem("Missing number format identifier"))?
            .parse::<u32>()
            .map_err(problem)?;
        custom.insert(id, fmt.attribute("formatCode").unwrap_or(""));
    }
    let mut out = vec![];
    for xf in nodes(root, "cellXfs").flat_map(|n| nodes(n, "xf")) {
        let id = xf
            .attribute("numFmtId")
            .unwrap_or("0")
            .parse::<u32>()
            .map_err(problem)?;
        let format = custom.get(&id).copied().unwrap_or("");
        let zero_width =
            (!format.is_empty() && format.len() <= 64 && format.bytes().all(|c| c == b'0'))
                .then_some(format.len());
        let date = matches!(id,14..=22|27..=36|45..=47|50..=58) || temporal_format(format)?;
        out.push(Style { date, zero_width });
    }
    if out.is_empty() {
        out.push(Style::default())
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
