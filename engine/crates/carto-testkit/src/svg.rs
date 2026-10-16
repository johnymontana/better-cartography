//! Normalized SVG snapshots: compare an SVG writer's output with a committed
//! `<name>.svg` after putting both in a canonical form.

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use crate::{diff_dir, remove_stale, update_requested, write_file};

const DIFF_SUFFIXES: &[&str] = &[".actual.svg"];

/// Canonical form of SVG (or any XML) text, for snapshot comparison.
///
/// - Whitespace between tags is dropped; every start tag, end tag, comment,
///   declaration and text run goes on its own line, indented two spaces per
///   level of nesting.
/// - Text runs and attribute values have whitespace runs collapsed to one
///   space and are trimmed.
/// - Attributes are sorted by name (stable for duplicates) and written with
///   double quotes.
/// - Every decimal number in an attribute value (`0.6`, `-12.345`, `.5`,
///   `1.5e-3`) is rounded to two decimals, without trailing zeros and with
///   `-0` written `0`. Numbers without a decimal point, and digits inside
///   words, ids and colours (`layer2`, `roads.0`, `#1e5aff`), are left
///   alone; only in path data (`d`) does a number start right after a
///   letter, the path command (`l.5`).
///
/// The output is still SVG and draws the same picture up to that rounding.
/// Input is not validated; malformed markup comes through as well as it
/// can. Normalizing twice gives the same text as normalizing once.
pub fn normalize(svg: &str) -> String {
    normalize_with_cyclic_fills(svg, false)
}

fn normalize_with_cyclic_fills(svg: &str, cyclic_fills: bool) -> String {
    let mut out = String::with_capacity(svg.len());
    let mut depth = 0usize;
    let mut rest = svg;
    while !rest.is_empty() {
        let (len, node, nesting) = if rest.starts_with("<!--") {
            let len = end_after(rest, 4, "-->");
            (len, collapse(&rest[..len]), Nesting::Same)
        } else if rest.starts_with("<![CDATA[") {
            let len = end_after(rest, 9, "]]>");
            (len, rest[..len].to_string(), Nesting::Same)
        } else if rest.starts_with("<?") || rest.starts_with("<!") {
            let len = tag_len(rest);
            (len, collapse(&rest[..len]), Nesting::Same)
        } else if let Some(end_tag) = rest.strip_prefix("</") {
            let len = tag_len(rest);
            let name = end_tag[..len - 2].trim_end_matches('>').trim();
            (len, format!("</{name}>"), Nesting::Close)
        } else if rest.starts_with('<') {
            let len = tag_len(rest);
            let (node, self_closing) = start_tag(&rest[..len], cyclic_fills);
            let nesting = if self_closing {
                Nesting::Same
            } else {
                Nesting::Open
            };
            (len, node, nesting)
        } else {
            let len = rest.find('<').unwrap_or(rest.len());
            (len, collapse(&rest[..len]), Nesting::Same)
        };
        rest = &rest[len..];
        if nesting == Nesting::Close {
            depth = depth.saturating_sub(1);
        }
        if !node.is_empty() {
            for _ in 0..depth {
                out.push_str("  ");
            }
            out.push_str(&node);
            out.push('\n');
        }
        if nesting == Nesting::Open {
            depth += 1;
        }
    }
    out
}

/// Assert that `svg`, normalized, equals the snapshot `<dir>/<name>.svg`
/// (normalized too, so a hand-edited snapshot still compares).
///
/// A missing snapshot fails. On failure the normalized output is written to
/// [`diff_dir`](crate::diff_dir) as `<name>.actual.svg`, ready for
/// `diff -u`. With `UPDATE_GOLDEN=1` the normalized output becomes the
/// snapshot instead and the assertion passes.
#[track_caller]
pub fn assert_snapshot(dir: &Path, name: &str, svg: &str) {
    if let Err(message) = check(dir, &diff_dir(), name, svg, update_requested()) {
        panic!("{message}");
    }
}

/// Compare a polygon fixture whose filled rings may start at any vertex.
///
/// This opt-in is for generated fixtures with no inherited stroke, markers,
/// animation or references to the polygon paths. Only explicit solid, even-odd
/// fills made of closed absolute M/L rings are rotated. Ring order, direction,
/// coordinates, other attributes and all other paths remain significant.
#[track_caller]
pub fn assert_snapshot_cyclic_fills(dir: &Path, name: &str, svg: &str) {
    if let Err(message) =
        check_with_cyclic_fills(dir, &diff_dir(), name, svg, update_requested(), true)
    {
        panic!("{message}");
    }
}

fn check(dir: &Path, diffs: &Path, name: &str, svg: &str, update: bool) -> Result<(), String> {
    check_with_cyclic_fills(dir, diffs, name, svg, update, false)
}

fn check_with_cyclic_fills(
    dir: &Path,
    diffs: &Path,
    name: &str,
    svg: &str,
    update: bool,
    cyclic_fills: bool,
) -> Result<(), String> {
    let actual = normalize_with_cyclic_fills(svg, cyclic_fills);
    let path = dir.join(format!("{name}.svg"));
    let stored = fs::read_to_string(&path);
    remove_stale(diffs, name, DIFF_SUFFIXES);

    if update {
        // An unreadable snapshot is replaced too.
        if stored.as_deref().ok() != Some(actual.as_str()) {
            write_file(&path, actual.as_bytes())?;
            eprintln!("{name}: wrote {}", path.display());
        }
        return Ok(());
    }

    let actual_path = diffs.join(format!("{name}.actual.svg"));
    let stored = match stored {
        Ok(text) => Some(text),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(format!("reading {}: {e}", path.display())),
    };
    let Some(stored) = stored else {
        write_file(&actual_path, actual.as_bytes())?;
        return Err(format!(
            "{name}: no SVG snapshot at {}\n  actual: {}\n\
             Run with UPDATE_GOLDEN=1 to create it, read it and commit it.",
            path.display(),
            actual_path.display()
        ));
    };
    let expected = normalize_with_cyclic_fills(&stored, cyclic_fills);
    if expected == actual {
        return Ok(());
    }
    write_file(&actual_path, actual.as_bytes())?;
    Err(format!(
        "{name}: the SVG differs from the snapshot\n  snapshot: {}\n  actual:   {}\n{}\
         Compare with `diff -u` on the two files. If the change is intended, rerun with \
         UPDATE_GOLDEN=1 and commit the new snapshot.",
        path.display(),
        actual_path.display(),
        first_difference(&expected, &actual)
    ))
}

/// The first differing line and a few after it, from each side.
fn first_difference(expected: &str, actual: &str) -> String {
    let e: Vec<&str> = expected.lines().collect();
    let a: Vec<&str> = actual.lines().collect();
    let first = e
        .iter()
        .zip(&a)
        .position(|(x, y)| x != y)
        .unwrap_or(e.len().min(a.len()));
    let mut message = format!(
        "  first difference at line {} ({} lines expected, {} found):\n",
        first + 1,
        e.len(),
        a.len()
    );
    for line in e.iter().skip(first).take(4) {
        message.push_str(&format!("  - {line}\n"));
    }
    for line in a.iter().skip(first).take(4) {
        message.push_str(&format!("  + {line}\n"));
    }
    message
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Nesting {
    Open,
    Close,
    Same,
}

/// Length up to and including `terminator`, searched from `from`.
fn end_after(s: &str, from: usize, terminator: &str) -> usize {
    s.get(from..)
        .and_then(|tail| tail.find(terminator))
        .map_or(s.len(), |i| from + i + terminator.len())
}

/// Length of the tag starting at `s[0] == '<'`, up to and including the
/// first `>` outside a quoted attribute value.
fn tag_len(s: &str) -> usize {
    let mut quote = None;
    for (i, c) in s.char_indices().skip(1) {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), _) if c == q => quote = None,
            (None, '>') => return i + 1,
            _ => {}
        }
    }
    s.len()
}

/// Whitespace runs collapsed to one space, trimmed.
fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `<name b='2' a="1"/>` → (`<name a="1" b="2"/>`, true).
fn start_tag(raw: &str, cyclic_fills: bool) -> (String, bool) {
    let inner = raw.strip_prefix('<').unwrap_or(raw);
    let inner = inner.strip_suffix('>').unwrap_or(inner).trim_end();
    let (inner, self_closing) = match inner.strip_suffix('/') {
        Some(rest) => (rest, true),
        None => (inner, false),
    };
    let name_len = inner
        .find(|c: char| c.is_whitespace() || c == '/')
        .unwrap_or(inner.len());
    let (name, mut rest) = inner.split_at(name_len);

    let mut attributes: Vec<(&str, Option<String>)> = Vec::new();
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        let key_len = rest
            .find(|c: char| c.is_whitespace() || c == '=')
            .unwrap_or(rest.len())
            .max(1);
        let (key, after) = rest.split_at(key_len);
        rest = after.trim_start();
        let Some(after_eq) = rest.strip_prefix('=') else {
            attributes.push((key, None));
            continue;
        };
        rest = after_eq.trim_start();
        let raw_value = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => {
                let body = &rest[1..];
                let end = body.find(q).unwrap_or(body.len());
                rest = body.get(end + 1..).unwrap_or("");
                &body[..end]
            }
            _ => {
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                let (value, after) = rest.split_at(end);
                rest = after;
                value
            }
        };
        // Path data is the one value where a letter (a command) runs straight
        // into a number.
        let path_data = matches!(key, "d" | "path");
        let value = round_numbers(&collapse(raw_value), path_data).replace('"', "&quot;");
        attributes.push((key, Some(value)));
    }
    attributes.sort_by(|a, b| a.0.cmp(b.0));

    let value = |key| {
        attributes
            .iter()
            .find(|(k, _)| *k == key)
            .and_then(|(_, v)| v.as_deref())
    };
    if cyclic_fills
        && name == "path"
        && value("fill-rule") == Some("evenodd")
        && value("fill").is_some_and(|fill| fill.starts_with('#'))
        && attributes
            .iter()
            .all(|(key, _)| matches!(*key, "d" | "fill" | "fill-rule" | "data-id" | "id"))
        && let Some((_, Some(path))) = attributes.iter_mut().find(|(key, _)| *key == "d")
        && let Some(canonical) = cyclic_ring_starts(path)
    {
        *path = canonical;
    }

    let mut tag = format!("<{name}");
    for (key, value) in attributes {
        match value {
            Some(v) => tag.push_str(&format!(" {key}=\"{v}\"")),
            None => tag.push_str(&format!(" {key}")),
        }
    }
    tag.push_str(if self_closing { "/>" } else { ">" });
    (tag, self_closing)
}

/// Choose a cyclic start without reversing or sorting a ring's vertices.
/// Unknown path syntax stays strict rather than being partly normalized.
fn cyclic_ring_starts(path: &str) -> Option<String> {
    let rings = path.strip_prefix('M')?;
    let mut out = String::with_capacity(path.len());
    for ring in rings.split('M') {
        let mut points: Vec<_> = ring.strip_suffix('Z')?.split('L').collect();
        for point in &points {
            let coordinates: Vec<_> = point.split_whitespace().collect();
            if coordinates.len() != 2
                || coordinates
                    .iter()
                    .any(|coordinate| coordinate.parse::<f64>().map_or(true, |n| !n.is_finite()))
            {
                return None;
            }
        }
        if points.first() == points.last() {
            points.pop();
        }
        if points.len() < 3 {
            return None;
        }
        let n = points.len();
        let start = (0..n).min_by(|&a, &b| {
            (0..n)
                .map(|i| points[(a + i) % n])
                .cmp((0..n).map(|i| points[(b + i) % n]))
        })?;
        out.push('M');
        out.push_str(points[start]);
        for i in 1..n {
            out.push('L');
            out.push_str(points[(start + i) % n]);
        }
        out.push('L');
        out.push_str(points[start]);
        out.push('Z');
    }
    Some(out)
}

/// Round every decimal number in an attribute value to two decimals. In
/// `path_data` (a `d` attribute) a number may follow a command letter
/// directly (`l.5`); anywhere else a letter makes it part of a word (the
/// `.0` of an id `roads.0`).
fn round_numbers(value: &str, path_data: bool) -> String {
    let bytes = value.as_bytes();
    let mut out = String::with_capacity(value.len());
    let mut copied = 0;
    let mut after_number = false;
    let mut i = 0;
    while i < bytes.len() {
        let at_boundary = i == 0
            || after_number
            || !is_word_byte(bytes[i - 1])
            || (path_data && is_path_command(bytes[i - 1]));
        if at_boundary && let Some(len) = number_len(&bytes[i..]) {
            let token = &value[i..i + len];
            if token.contains('.')
                && let Ok(v) = token.parse::<f64>()
            {
                out.push_str(&value[copied..i]);
                // `1.5.5` and `2+1.5` are two numbers; keep them apart once
                // the second one is rewritten (`.5` → `0.5`, `+1.5` → `1.5`).
                if after_number {
                    out.push(' ');
                }
                out.push_str(&format_rounded(v));
                copied = i + len;
            }
            i += len;
            after_number = true;
            continue;
        }
        after_number = false;
        i += 1;
    }
    out.push_str(&value[copied..]);
    out
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'#'
}

/// SVG path commands, after which a number starts without a separator.
fn is_path_command(b: u8) -> bool {
    b"MmZzLlHhVvCcSsQqTtAa".contains(&b)
}

/// Length of the number at the start of `s`: `[+-]? digits [. digits]
/// [e [+-] digits]`, or `.digits` without the integer part.
fn number_len(s: &[u8]) -> Option<usize> {
    let digits = |from: usize| {
        s[from.min(s.len())..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let mut i = usize::from(matches!(s.first(), Some(b'+' | b'-')));
    let int_digits = digits(i);
    i += int_digits;
    let mut frac_digits = 0;
    if s.get(i) == Some(&b'.') {
        frac_digits = digits(i + 1);
        if frac_digits > 0 {
            i += 1 + frac_digits;
        }
    }
    if int_digits == 0 && frac_digits == 0 {
        return None;
    }
    if matches!(s.get(i), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(s.get(i + 1), Some(b'+' | b'-')));
        let exp_digits = digits(i + 1 + sign);
        if exp_digits > 0 {
            i += 1 + sign + exp_digits;
        }
    }
    Some(i)
}

fn format_rounded(v: f64) -> String {
    let rounded = (v * 100.0).round() / 100.0;
    if rounded == 0.0 {
        "0".to_string()
    } else {
        format!("{rounded}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SVG: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<svg xmlns="http://www.w3.org/2000/svg" width="320" height="200" viewBox="0 0 320 200">
  <!-- generated -->
  <g id="layer-1" data-layer="Countries"   opacity='0.80000001'>
    <path data-id="7" fill="#cfd8dc" stroke="#455a64" stroke-width="0.6000000238418579"
          d="M10.123,20.456 L30.004 40.0Z"/>
    <text x="12.5" y="-0.0012" font-family="Helvetica Neue">  Hello
        world </text>
  </g>
</svg>
"##;

    #[test]
    fn normalizes_a_literal_svg() {
        let expected = r##"<?xml version="1.0" encoding="UTF-8"?>
<svg height="200" viewBox="0 0 320 200" width="320" xmlns="http://www.w3.org/2000/svg">
  <!-- generated -->
  <g data-layer="Countries" id="layer-1" opacity="0.8">
    <path d="M10.12,20.46 L30 40Z" data-id="7" fill="#cfd8dc" stroke="#455a64" stroke-width="0.6"/>
    <text font-family="Helvetica Neue" x="12.5" y="0">
      Hello world
    </text>
  </g>
</svg>
"##;
        assert_eq!(normalize(SVG), expected);
    }

    #[test]
    fn normalizing_is_idempotent() {
        let once = normalize(SVG);
        assert_eq!(normalize(&once), once);
    }

    #[test]
    fn cyclic_fill_comparison_keeps_geometry_and_winding_strict() {
        let svg = |path: &str| {
            format!(
                r##"<svg><path d="{path}" fill="#9cc7e6" fill-rule="evenodd" id="water.1"/></svg>"##
            )
        };
        let original = svg("M0 0L4 0L4 4L0 4L0 0ZM1 1L1 2L2 2L2 1L1 1Z");
        let rotated = svg("M4 4L0 4L0 0L4 0L4 4ZM2 1L1 1L1 2L2 2L2 1Z");
        let canonical = normalize_with_cyclic_fills(&original, true);
        assert_eq!(canonical, normalize_with_cyclic_fills(&rotated, true));
        assert_eq!(canonical, normalize_with_cyclic_fills(&canonical, true));
        assert_ne!(
            normalize(&original),
            normalize(&rotated),
            "ordinary snapshots stay strict"
        );
        for changed in [
            "M0 0L4.01 0L4 4L0 4L0 0ZM1 1L1 2L2 2L2 1L1 1Z",
            "M0 0L0 4L4 4L4 0L0 0ZM1 1L1 2L2 2L2 1L1 1Z",
            "M0 0L4 0L4 4L0 4L0 0Z",
            "M1 1L1 2L2 2L2 1L1 1ZM0 0L4 0L4 4L0 4L0 0Z",
        ] {
            assert_ne!(canonical, normalize_with_cyclic_fills(&svg(changed), true));
        }
        assert_ne!(
            canonical,
            normalize_with_cyclic_fills(&original.replace("#9cc7e6", "#ff0000"), true)
        );
    }

    #[test]
    fn cyclic_fill_comparison_does_not_rewrite_other_path_semantics() {
        let first = "M0 0L4 0L4 4L0 4L0 0Z";
        let rotated = "M4 4L0 4L0 0L4 0L4 4Z";
        for attributes in [
            r##"fill="#9cc7e6" fill-rule="evenodd" stroke="#123456" stroke-dasharray="2 3""##,
            r##"fill="#9cc7e6" fill-rule="evenodd" marker-start="url(#arrow)""##,
            r##"fill="none" fill-rule="evenodd""##,
            r##"fill="#9cc7e6" fill-rule="nonzero""##,
        ] {
            let svg = |path| format!(r#"<path d="{path}" {attributes}/>"#);
            assert_ne!(
                normalize_with_cyclic_fills(&svg(first), true),
                normalize_with_cyclic_fills(&svg(rotated), true)
            );
        }
        for untouched in [
            "M0 0L4 0L4 4",
            "m0 0l4 0l4 4z",
            "M0 0C1 2 3 4 4 4Z",
            "M0 0LNaN 2L4 4Z",
            "M0 0L1 1Z",
        ] {
            assert!(cyclic_ring_starts(untouched).is_none());
        }
    }

    #[test]
    fn formatting_noise_normalizes_away() {
        let a = r#"<svg><g id="a" opacity="0.5"><path d="M1.004 2L3 4"/></g></svg>"#;
        let b = "<svg>\n\t<g  opacity='0.50'\n id='a' >\n<path d='M1  2L3 4' /></g>\n</svg>\n";
        assert_eq!(normalize(a), normalize(b));
        let c = r#"<svg><g id="a" opacity="0.51"><path d="M1 2L3 4"/></g></svg>"#;
        assert_ne!(normalize(a), normalize(c), "a 0.01 change is kept");
    }

    #[test]
    fn rounds_only_decimal_numbers() {
        let r = |s: &str| round_numbers(s, false);
        assert_eq!(
            round_numbers("M10.126,-3.25.5l.333-1e2", true),
            "M10.13,-3.25 0.5l0.33-1e2"
        );
        assert_eq!(r("-0.001"), "0");
        assert_eq!(
            r("translate(1.005, 2) scale(0.999)"),
            "translate(1, 2) scale(1)"
        );
        assert_eq!(r("stroke-width:1.2500px"), "stroke-width:1.25px");
        assert_eq!(r("1.5e-3 2.5E2"), "0 250");
        assert_eq!(r("2+1.5"), "2 1.5");
        for untouched in [
            "#1e5aff",
            "layer2",
            "f0e1d2c3-0b4a",
            "12",
            "-7",
            "a10-5",
            "v1",
            // Ids of features, whose group ids end in a letter that is
            // also a path command.
            "roads.0",
            "polygons.12",
            "Rivers____lakes_.7-2",
        ] {
            assert_eq!(r(untouched), untouched);
        }
        // In path data a command letter still starts a number.
        assert_eq!(round_numbers("M0 0s.125 1 2 3", true), "M0 0s0.13 1 2 3");
        assert_eq!(
            normalize(r#"<path id="roads.0" d="M1 2s.125 1 2 3"/>"#),
            "<path d=\"M1 2s0.13 1 2 3\" id=\"roads.0\"/>\n"
        );
    }

    #[test]
    fn quotes_inside_single_quoted_values_are_escaped() {
        assert_eq!(
            normalize(r#"<text font-family='"Helvetica Neue", sans-serif'/>"#),
            "<text font-family=\"&quot;Helvetica Neue&quot;, sans-serif\"/>\n"
        );
    }

    #[test]
    fn snapshot_check_updates_passes_and_fails() {
        let (snaps, diffs) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (s, d) = (snaps.path(), diffs.path());

        let err = check(s, d, "map", SVG, false).unwrap_err();
        assert!(err.contains("UPDATE_GOLDEN=1"), "{err}");
        assert!(d.join("map.actual.svg").exists());

        check(s, d, "map", SVG, true).unwrap();
        assert_eq!(
            fs::read_to_string(s.join("map.svg")).unwrap(),
            normalize(SVG)
        );
        assert!(
            !d.join("map.actual.svg").exists(),
            "update clears stale diffs"
        );
        check(
            s,
            d,
            "map",
            &SVG.replace("0.6000000238418579", "0.6"),
            false,
        )
        .unwrap();

        let changed = SVG.replace("#cfd8dc", "#ffffff");
        let err = check(s, d, "map", &changed, false).unwrap_err();
        assert!(err.contains("line 5"), "{err}");
        assert!(err.contains("- ") && err.contains("#ffffff"), "{err}");
        assert_eq!(
            fs::read_to_string(d.join("map.actual.svg")).unwrap(),
            normalize(&changed)
        );
    }
}
