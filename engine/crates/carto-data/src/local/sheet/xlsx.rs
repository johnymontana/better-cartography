//! Read only workbook metadata, strings, styles and one worksheet from the
//! ZIP. Resolve internal worksheet relationships in memory. No XML DTD,
//! formula evaluation, external references, image loads or extraction paths.
use super::*;
use quick_xml::{Reader, events::Event};
use std::{fs::File, io::Read};

fn failed(e: impl std::fmt::Display) -> DataError {
    invalid(format!(
        "Cannot read XLSX package. Use an unencrypted workbook. {e}"
    ))
}

struct Workbook {
    zip: zip::ZipArchive<File>,
    remaining: usize,
}

impl Workbook {
    fn xml(&mut self, name: &str) -> Result<String> {
        let entry = self.zip.by_name(name).map_err(failed)?;
        if !entry.is_file() || entry.is_symlink() || entry.size() > self.remaining as u64 {
            return Err(invalid(
                "Invalid workbook member or more than 32 MiB of selected XML",
            ));
        }
        let mut text = String::new();
        entry
            .take(self.remaining as u64 + 1)
            .read_to_string(&mut text)
            .map_err(failed)?;
        self.remaining = self
            .remaining
            .checked_sub(text.len())
            .ok_or_else(|| invalid("Workbook XML budget exceeded"))?;
        Ok(text)
    }
    fn has(&self, name: &str) -> bool {
        self.zip.index_for_name(name).is_some()
    }
}

pub(super) enum Xml {
    Start(String, HashMap<String, String>),
    End(String),
    Text(String),
}
pub(super) fn parse(
    text: &str,
    stop: &AtomicBool,
    mut visit: impl FnMut(Xml) -> Result<()>,
) -> Result<()> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().expand_empty_elements = true;
    let mut depth = 0_usize;
    let mut root = false;
    loop {
        check(stop)?;
        let event = match reader.read_event().map_err(failed)? {
            Event::Start(tag) => {
                if depth >= 64 || depth == 0 && root {
                    return Err(invalid("Invalid workbook XML nesting"));
                }
                root = true;
                depth += 1;
                let mut attrs = HashMap::new();
                for a in tag.attributes() {
                    let a = a.map_err(failed)?;
                    if attrs.len() >= 128 {
                        return Err(invalid("Excessive XML attributes"));
                    }
                    let key = String::from_utf8_lossy(a.key.local_name().as_ref()).into_owned();
                    let value = a
                        .decode_and_unescape_value(reader.decoder())
                        .map_err(failed)?
                        .into_owned();
                    attrs.insert(key, value);
                }
                Xml::Start(
                    String::from_utf8_lossy(tag.local_name().as_ref()).into_owned(),
                    attrs,
                )
            }
            Event::End(tag) => {
                depth = depth
                    .checked_sub(1)
                    .ok_or_else(|| invalid("Unbalanced workbook XML"))?;
                Xml::End(String::from_utf8_lossy(tag.local_name().as_ref()).into_owned())
            }
            Event::DocType(_) => {
                return Err(invalid("XML document types are unsupported in workbooks"));
            }
            Event::Text(value) => Xml::Text(value.decode().map_err(failed)?.into_owned()),
            Event::CData(value) => Xml::Text(value.decode().map_err(failed)?.into_owned()),
            Event::GeneralRef(value) => {
                let name = value.decode().map_err(failed)?;
                Xml::Text(
                    quick_xml::escape::unescape(&format!("&{name};"))
                        .map_err(failed)?
                        .into_owned(),
                )
            }
            Event::Eof if depth == 0 && root => return Ok(()),
            Event::Eof => return Err(invalid("Incomplete workbook XML")),
            _ => continue,
        };
        visit(event)?;
    }
}

fn attr<'a>(a: &'a HashMap<String, String>, key: &str) -> Result<&'a str> {
    a.get(key)
        .map(String::as_str)
        .ok_or_else(|| invalid(format!("Missing {key} in workbook")))
}
fn number(s: &str) -> Result<usize> {
    s.parse().map_err(|_| invalid("Invalid workbook index"))
}

fn shared(book: &mut Workbook, stop: &AtomicBool) -> Result<Vec<String>> {
    let mut strings = vec![];
    if !book.has("xl/sharedStrings.xml") {
        return Ok(strings);
    }
    let mut value = None;
    let mut inside = false;
    parse(&book.xml("xl/sharedStrings.xml")?, stop, |event| {
        match event {
            Xml::Start(n, _) if n == "si" => value = Some(String::new()),
            Xml::Start(n, _) if n == "t" => inside = true,
            Xml::End(n) if n == "t" => inside = false,
            Xml::Text(s) if inside => {
                if let Some(v) = &mut value {
                    v.push_str(&s)
                }
            }
            Xml::End(n) if n == "si" => {
                let text = value
                    .take()
                    .ok_or_else(|| invalid("Invalid shared string"))?;
                if text.len() > MAX_CELL || strings.len() >= MAX_CELLS {
                    return Err(invalid("Excessive shared strings"));
                }
                strings.push(text);
            }
            _ => (),
        }
        Ok(())
    })?;
    Ok(strings)
}

#[derive(Clone, Copy, Default)]
struct Format {
    date: bool,
    zeros: usize,
}

fn styles(book: &mut Workbook, stop: &AtomicBool) -> Result<Vec<Format>> {
    let mut styles = vec![];
    if !book.has("xl/styles.xml") {
        return Ok(styles);
    }
    let mut custom = HashMap::new();
    let mut inside = false;
    parse(&book.xml("xl/styles.xml")?, stop, |event| {
        match event {
            Xml::Start(n, _) if n == "cellXfs" => inside = true,
            Xml::End(n) if n == "cellXfs" => inside = false,
            Xml::Start(n, a) if n == "numFmt" => {
                let code = attr(&a, "formatCode")?.to_ascii_lowercase();
                let zeros = if code.len() <= 64 && code.bytes().all(|c| c == b'0') {
                    code.len()
                } else {
                    0
                };
                let date = code.contains(['y', 'd', 'h', 's']);
                custom.insert(number(attr(&a, "numFmtId")?)?, Format { date, zeros });
            }
            Xml::Start(n, a) if inside && n == "xf" => {
                let id = a
                    .get("numFmtId")
                    .map(|v| number(v))
                    .transpose()?
                    .unwrap_or_default();
                if styles.len() >= 65536 {
                    return Err(invalid("Excessive workbook styles"));
                }
                styles.push(custom.get(&id).copied().unwrap_or(Format {
                    date: matches!(id,14..=22|27..=36|45..=47|50..=58),
                    zeros: 0,
                }));
            }
            _ => (),
        }
        Ok(())
    })?;
    Ok(styles)
}

#[derive(Default)]
struct Raw {
    pos: (usize, usize),
    kind: String,
    format: Format,
    formula: bool,
    text: String,
}

impl Raw {
    fn finish(self, strings: &[String]) -> Result<Cell> {
        let mut value = self.text;
        let mut error = false;
        if !value.is_empty() {
            match self.kind.as_str() {
                "s" => {
                    value = strings
                        .get(number(&value)?)
                        .ok_or_else(|| invalid("Unknown shared string"))?
                        .clone()
                }
                "b" => {
                    value = match value.as_str() {
                        "1" => "true",
                        "0" => "false",
                        _ => return Err(invalid("Invalid Boolean cell")),
                    }
                    .into()
                }
                "e" => {
                    value.clear();
                    error = true
                }
                "n" | "" => {
                    if !value.parse::<f64>().is_ok_and(f64::is_finite) {
                        return Err(invalid("Invalid workbook numeric value"));
                    }
                    if self.format.zeros > value.len() && value.bytes().all(|b| b.is_ascii_digit())
                    {
                        value = format!("{value:0>width$}", width = self.format.zeros)
                    }
                }
                "str" | "inlineStr" | "d" => (),
                _ => return Err(invalid(format!("Unsupported XLSX cell type {}", self.kind))),
            }
        }
        Ok(Cell {
            value: (!value.is_empty()).then_some(value),
            date: self.format.date || self.kind == "d",
            formula: self.formula,
            error,
        })
    }
}

fn index(path: &Path, stop: &AtomicBool) -> Result<(Workbook, Grid, Vec<String>)> {
    let file = File::open(path).map_err(failed)?;
    if file.metadata().map_err(failed)?.len() > MAX_BUFFER as u64 {
        return Err(invalid("XLSX exceeds 32 MiB"));
    }
    let zip = zip::ZipArchive::new(file).map_err(failed)?;
    let mut book = Workbook {
        zip,
        remaining: MAX_BUFFER,
    };
    if book.zip.len() > 1024 || book.zip.has_overlapping_files().map_err(failed)? {
        return Err(invalid("Overlapping or excessive workbook members"));
    }
    let mut grid = Grid::default();
    let mut ids = vec![];
    let mut epoch = "1900";
    parse(&book.xml("xl/workbook.xml")?, stop, |event| {
        match event {
            Xml::Start(n, a) if n == "sheet" => {
                let name = attr(&a, "name")?.to_owned();
                if grid.worksheets.contains(&name) || grid.worksheets.len() >= 128 {
                    return Err(invalid("Ambiguous or excessive worksheets"));
                }
                grid.worksheets.push(name);
                ids.push(attr(&a, "id")?.to_owned());
            }
            Xml::Start(n, a)
                if n == "workbookPr"
                    && matches!(a.get("date1904").map(String::as_str), Some("1" | "true")) =>
            {
                epoch = "1904"
            }
            _ => (),
        }
        Ok(())
    })?;
    grid.date_system = Some(epoch.into());
    Ok((book, grid, ids))
}

pub(super) fn names(path: &Path, stop: &AtomicBool) -> Result<Vec<String>> {
    Ok(index(path, stop)?.1.worksheets)
}

pub(super) fn read(path: &Path, options: &mut TableRead, stop: &AtomicBool) -> Result<Grid> {
    if options.encoding.is_some() || options.delimiter.is_some() {
        return Err(invalid(
            "Choose a delimiter or encoding only for delimited text",
        ));
    }
    let (mut book, mut grid, ids) = index(path, stop)?;
    let index = if let Some(name) = &options.worksheet {
        grid.worksheets
            .iter()
            .position(|s| s == name)
            .ok_or_else(|| invalid("The selected worksheet is missing"))?
    } else {
        0
    };
    let id = ids
        .get(index)
        .ok_or_else(|| invalid("Workbook contains no sheets"))?;
    options.worksheet = Some(grid.worksheets[index].clone());
    let mut target = None;
    parse(&book.xml("xl/_rels/workbook.xml.rels")?, stop, |event| {
        if let Xml::Start(n, a) = event
            && n == "Relationship"
            && a.get("Id") == Some(id)
        {
            if target.is_some()
                || !attr(&a, "Type")?.ends_with("/worksheet")
                || a.get("TargetMode").is_some_and(|v| v != "Internal")
            {
                return Err(invalid("Select a unique internal worksheet"));
            }
            let raw = attr(&a, "Target")?;
            let member = raw.strip_prefix("/xl/").unwrap_or(raw);
            if !member.starts_with("worksheets/")
                || member.contains("..")
                || member.contains([':', '\\'])
                || !member.ends_with(".xml")
            {
                return Err(invalid("Invalid worksheet path"));
            }
            target = Some(format!("xl/{member}"));
        }
        Ok(())
    })?;
    let target = target.ok_or_else(|| invalid("Missing internal worksheet relationship"))?;
    let strings = shared(&mut book, stop)?;
    let styles = styles(&mut book, stop)?;
    let mut current = None;
    let mut inside = false;
    parse(&book.xml(&target)?, stop, |event| {
        match event {
            Xml::Start(n, a) if n == "c" => {
                if current.is_some() {
                    return Err(invalid("Nested worksheet cells"));
                }
                let format = match a.get("s") {
                    Some(s) => *styles
                        .get(number(s)?)
                        .ok_or_else(|| invalid("Missing worksheet style"))?,
                    None => Format::default(),
                };
                current = Some(Raw {
                    pos: address(attr(&a, "r")?)?,
                    kind: a.get("t").cloned().unwrap_or_default(),
                    format,
                    ..Default::default()
                });
            }
            Xml::Start(n, _) if n == "f" => {
                if let Some(c) = &mut current {
                    c.formula = true
                }
            }
            Xml::Start(n, _) if n == "v" || n == "t" => inside = true,
            Xml::End(n) if n == "v" || n == "t" => inside = false,
            Xml::Text(s) if inside => {
                if let Some(c) = &mut current {
                    c.text.push_str(&s)
                }
            }
            Xml::End(n) if n == "c" => {
                let cell = current
                    .take()
                    .ok_or_else(|| invalid("Missing workbook cell"))?;
                grid.insert(cell.pos, cell.finish(&strings)?)?;
            }
            _ => (),
        }
        Ok(())
    })?;
    Ok(grid)
}
