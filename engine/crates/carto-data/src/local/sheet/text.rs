//! Strict quoted delimited text. Keep original lexical values including long
//! IDs. A ragged row fails inspection with its record number.
use super::*;

pub(super) fn read(path: &Path, options: &TableRead, stop: &AtomicBool) -> Result<Grid> {
    if options.worksheet.is_some() {
        return Err(invalid("A delimited file has no worksheet names"));
    }
    if path.metadata().map_err(|e| invalid(e.to_string()))?.len() > MAX_BUFFER as u64 {
        return Err(invalid("Delimited input exceeds 32 MiB"));
    }
    let bytes = std::fs::read(path).map_err(|e| invalid(e.to_string()))?;
    let text = match options.encoding.unwrap_or_default() {
        Encoding::Utf8 => String::from_utf8(bytes)
            .map_err(|_| invalid("Text is not UTF-8. Choose its actual encoding."))?,
        Encoding::Latin1 => bytes.into_iter().map(char::from).collect(),
        encoding => {
            if bytes.len() % 2 != 0 {
                return Err(invalid("Truncated UTF-16 code unit"));
            }
            let units = bytes.chunks_exact(2).map(|p| {
                if encoding == Encoding::Utf16Le {
                    u16::from_le_bytes([p[0], p[1]])
                } else {
                    u16::from_be_bytes([p[0], p[1]])
                }
            });
            char::decode_utf16(units)
                .collect::<std::result::Result<String, _>>()
                .map_err(|_| invalid("Invalid UTF-16 text"))?
        }
    };
    if text.contains(['\0', '\u{fffe}']) {
        return Err(invalid("NUL or wrong byte order. Check the encoding."));
    }
    let delim = match options.delimiter.as_deref() {
        None if extension(path) == "tsv" => '\t',
        None | Some(",") => ',',
        Some("\t") => '\t',
        Some(";") => ';',
        Some("|") => '|',
        _ => return Err(invalid("Use a comma, tab, semicolon or pipe separator")),
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut it = text.chars().peekable();
    let mut grid = Grid::default();
    let mut row = 1;
    let mut width = None;
    while it.peek().is_some() {
        check(stop)?;
        let mut col = 1;
        loop {
            let mut value = String::new();
            let quoted = it.next_if_eq(&'"').is_some();
            if quoted {
                loop {
                    match it.next() {
                        Some('"') if it.next_if_eq(&'"').is_none() => break,
                        Some(c) => value.push(c),
                        None => {
                            return Err(invalid(format!("Unclosed quoted cell at record {row}")));
                        }
                    }
                }
            } else {
                while let Some(c) = it.next_if(|c| *c != delim && !matches!(*c, '\r' | '\n')) {
                    if c == '"' {
                        return Err(invalid(format!("Unexpected quote at record {row}")));
                    }
                    value.push(c)
                }
            }
            grid.insert(
                (row, col),
                Cell {
                    value: (!value.is_empty()).then_some(value),
                    ..Default::default()
                },
            )?;
            match it.next() {
                Some(c) if c == delim => col += 1,
                Some('\r') => {
                    it.next_if_eq(&'\n');
                    break;
                }
                Some('\n') | None => break,
                _ => {
                    return Err(invalid(format!(
                        "Unexpected text after quoted cell at record {row}"
                    )));
                }
            }
        }
        if row == options.header_row.unwrap_or(1) as usize {
            width = Some(col)
        }
        if width.is_some_and(|n| n != col) && options.range.is_none() {
            return Err(invalid(format!(
                "Record {row} has {col} fields. Check the delimiter and header."
            )));
        }
        row += 1;
    }
    Ok(grid)
}
