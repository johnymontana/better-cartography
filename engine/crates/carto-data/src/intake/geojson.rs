//! OGR infers one type from all values of a GeoJSON property. An integer can
//! become Real if another feature has a fraction. Check the frozen source
//! lexemes before that promotion, where the exact digits are still available.
use super::problem;
use crate::DataError;
use std::{fs::File, io::Read, path::Path};

fn check_token(bytes: &[u8]) -> Result<(), DataError> {
    let literal = std::str::from_utf8(bytes).map_err(problem)?;
    let exact = if literal.contains(['.', 'e', 'E']) {
        literal
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .is_some_and(|value| crate::numeric::same_decimal_value(literal, &value.to_string()))
    } else {
        literal.parse::<i64>().is_ok_and(|integer| {
            // Do the comparison in i128 to avoid saturating a rounded i64::MAX.
            integer as f64 as i128 == i128::from(integer) && literal != "-0"
        })
    };
    if exact {
        Ok(())
    } else {
        Err(problem(format!(
            "GeoJSON number {literal} cannot be qualified without risking a change of precision. Encode exact identifiers or high-precision values as text, or use a typed GeoPackage column."
        )))
    }
}

/// GDAL validates the GeoJSON structure. This bounded lexical pass inspects only
/// bare numbers, skipping quoted and escaped content across read boundaries.
pub(super) fn check_numbers(
    path: &Path,
    keep_going: &mut dyn FnMut() -> bool,
) -> Result<(), DataError> {
    let mut file = File::open(path).map_err(problem)?;
    let mut buffer = [0_u8; 64 * 1024];
    let mut token = Vec::with_capacity(32);
    let (mut quoted, mut escaped) = (false, false);
    loop {
        if !keep_going() {
            return Err(problem("Local intake cancelled"));
        }
        let count = file.read(&mut buffer).map_err(problem)?;
        if count == 0 {
            break;
        }
        for &byte in &buffer[..count] {
            if quoted {
                if escaped {
                    escaped = false;
                } else if byte == b'\\' {
                    escaped = true;
                } else if byte == b'"' {
                    quoted = false;
                }
                continue;
            }
            if byte.is_ascii_digit()
                || byte == b'-'
                || (!token.is_empty() && matches!(byte, b'.' | b'e' | b'E' | b'+'))
            {
                if token.len() == 128 {
                    return Err(problem(
                        "GeoJSON numeric literal exceeds the 128-byte precision budget. Encode exact values as text.",
                    ));
                }
                token.push(byte);
                continue;
            }
            if !token.is_empty() {
                check_token(&token)?;
                token.clear();
            }
            quoted = byte == b'"';
        }
    }
    if !token.is_empty() {
        check_token(&token)?;
    }
    Ok(())
}
