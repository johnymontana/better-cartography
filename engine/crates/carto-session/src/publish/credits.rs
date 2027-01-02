//! PM-17, RD-21. Reserve a conservative 320 pt phone viewport. The Reader
//! board (`design/ios-v1/Reader/Map.swift`) has 14 pt margins and 8 pt inset
//! per side, with a medium caption2. Measure at 11 pt in the engine's system
//! font. The Reader must still verify the line in its own text layout.
use carto_core::display_list::TextItem;

const WIDTH_PT: f32 = 320.0 - 2.0 * (14.0 + 8.0);
const MAX_LINES: usize = 3;
// Bound input before joining or shaping, including zero-width characters.
const MAX_BYTES: usize = 4096;
const SEPARATOR: &str = " · ";

fn fits_line(text: &str) -> bool {
    let mut item = TextItem {
        text: text.into(),
        size: 11.0,
        ..TextItem::default()
    };
    item.font.weight = 500;
    let mut left = 0.0_f32;
    let mut right = 0.0_f32;
    for [x, _] in carto_render::text_quads(&item).into_iter().flatten() {
        if !x.is_finite() {
            return false;
        }
        left = left.min(x);
        right = right.max(x);
    }
    right > left && right - left <= WIDTH_PT
}

pub(super) fn credits_fit(credits: &[String]) -> bool {
    if credits.is_empty() {
        return true;
    }
    let mut bytes = (credits.len() - 1).saturating_mul(SEPARATOR.len());
    for credit in credits {
        bytes = bytes.saturating_add(credit.len());
        if bytes > MAX_BYTES
            || credit.trim().is_empty()
            || credit.chars().any(|c| {
                (c.is_control() && c != '\n')
                    || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
        {
            return false;
        }
    }

    // Respect explicit line breaks. Only break at ordinary spaces, never
    // inside a URL, a cluster or a phrase joined by a nonbreaking space.
    let mut lines = 0;
    for paragraph in credits.join(SEPARATOR).split('\n') {
        lines += 1;
        if lines > MAX_LINES {
            return false;
        }
        if paragraph.is_empty() || fits_line(paragraph) {
            continue;
        }
        if lines == MAX_LINES {
            return false;
        }
        let mut line = String::new();
        for word in paragraph.split(' ') {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
            if word.is_empty() || fits_line(&line) {
                continue;
            }
            lines += 1;
            if lines > MAX_LINES || !fits_line(word) {
                return false;
            }
            line.clear();
            line.push_str(word);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_profile_credits_share_the_three_line_budget() {
        assert!(credits_fit(&[]));
        assert!(credits_fit(&[
            "Juniper Field Office · Landforms\nTrails © Ridge Society\nWater © Alder Survey".into()
        ]));
        assert!(!credits_fit(&[
            "First\nSecond".into(),
            "Third\nFourth\nFifth".into()
        ]));
        let word = "W".repeat(18);
        assert!(credits_fit(&[word.clone(), word.clone(), word.clone()]));
        assert!(!credits_fit(&[
            word.clone(),
            word.clone(),
            word.clone(),
            word
        ]));
    }

    #[test]
    fn publish_profile_credits_reject_unbreakable_or_invalid_text() {
        assert!(credits_fit(&["i".repeat(36)]));
        assert!(!credits_fit(&["W".repeat(36)]));
        assert!(!credits_fit(&[
            ["W".repeat(18), "W".repeat(18)].join("\u{a0}")
        ]));
        assert!(!credits_fit(&["\u{200b}".repeat(MAX_BYTES)]));
        for invalid in ["   ", "A\tB", "A\rB", "A\0B", "A\u{2028}B", "A\u{202e}B"] {
            assert!(!credits_fit(&[invalid.into()]), "{invalid:?}");
        }
    }
}
