//! The rectangle kind: `(0, 0)–(w, h)` in the node's own space.

use super::appearance::{AppearanceSlot, layer_items_with};
use super::{Appearance, ArtError, ArtField, MAX_ART_EXTENT_PT};
use crate::display_list::{Item, Path, PathItem};

/// Width, height and corner radius finite, 0 to [`MAX_ART_EXTENT_PT`]. A
/// zero-sized rectangle is allowed (it draws nothing).
pub(super) fn validate(w: f64, h: f64, corner: f64) -> Result<(), ArtError> {
    let in_range = |v: f64| v.is_finite() && (0.0..=MAX_ART_EXTENT_PT).contains(&v);
    if !(in_range(w) && in_range(h)) {
        return Err(ArtError::new(
            ArtField::SizePt,
            format!("rectangle width and height must be 0 to {MAX_ART_EXTENT_PT} pt, not {w}×{h}"),
        ));
    }
    if !in_range(corner) {
        return Err(ArtError::new(
            ArtField::CornerPt,
            format!("rectangle corner radius must be 0 to {MAX_ART_EXTENT_PT} pt, not {corner}"),
        ));
    }
    Ok(())
}

pub(super) fn bounds(w: f64, h: f64) -> [f64; 4] {
    [0.0, 0.0, w, h]
}

/// The rectangle as path items: `(0, 0)–(w, h)`, its corners rounded by
/// `corner` (at most half the shorter side, as SVG's `rx` is) with the
/// four-cubic quarter circles of `Path::circle`, filled and stroked as
/// `appearance`'s slots say, one after another
/// ([`layer_items`](super::appearance::layer_items), #866): one item for a
/// plain fill under a plain stroke. A stroke is centred on the outline with
/// the slot's caps and joins (miter joins and butt caps, SVG's defaults,
/// unless it says). Nothing when the rectangle has no area or nothing
/// paints it.
pub(super) fn to_items(w: f64, h: f64, corner: f64, appearance: &Appearance) -> Vec<Item> {
    to_items_with(w, h, corner, appearance, &mut AppearanceSlot::ir_paint)
}

pub(super) fn to_items_with(
    w: f64,
    h: f64,
    corner: f64,
    appearance: &Appearance,
    paint: &mut dyn FnMut(&AppearanceSlot) -> crate::display_list::Paint,
) -> Vec<Item> {
    if w <= 0.0 || h <= 0.0 {
        return Vec::new();
    }
    let path = outline(w as f32, h as f32, corner.min(w.min(h) / 2.0) as f32);
    layer_items_with(
        appearance,
        paint,
        |fill, stroke| {
            vec![Item::Path(PathItem {
                path: path.clone(),
                fill,
                stroke,
                feature: None,
            })]
        },
        |slot, ink| {
            super::stroke_detail::items(
                &[super::boolean::rect_subpath(w, h, corner)],
                super::FillRule::Nonzero,
                slot,
                ink,
            )
        },
    )
}

/// Clockwise from the top-left corner (y down), closed.
pub(super) fn outline(w: f32, h: f32, r: f32) -> Path {
    let mut p = Path::new();
    if r <= 0.0 {
        p.move_to([0.0, 0.0])
            .line_to([w, 0.0])
            .line_to([w, h])
            .line_to([0.0, h])
            .close();
        return p;
    }
    // The control-point distance of a quarter circle, as `Path::circle`.
    let k = 0.552_284_8 * r;
    p.move_to([r, 0.0])
        .line_to([w - r, 0.0])
        .cubic_to([w - r + k, 0.0], [w, r - k], [w, r])
        .line_to([w, h - r])
        .cubic_to([w, h - r + k], [w - r + k, h], [w - r, h])
        .line_to([r, h])
        .cubic_to([r - k, h], [0.0, h - r + k], [0.0, h - r])
        .line_to([0.0, r])
        .cubic_to([0.0, r - k], [r - k, 0.0], [r, 0.0])
        .close();
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{Paint, Stroke as ArtStroke};
    use crate::display_list::{LineCap, LineJoin, PathCmd};
    use crate::style::Color;

    #[test]
    fn a_filled_and_stroked_rectangle_is_one_closed_path_in_its_own_space() {
        let red = Color::rgb(0xcc, 0x33, 0x33);
        let look = Appearance::fill(Paint::solid(red))
            .with_stroke(Some(ArtStroke::solid(Color::BLACK, 0.5)));
        let items = to_items(10.0, 20.0, 0.0, &look);
        let [Item::Path(item)] = items.as_slice() else {
            panic!("{items:?}");
        };
        assert_eq!(item.fill.as_ref().unwrap().color, red);
        let stroke = item.stroke.as_ref().unwrap();
        assert_eq!(
            (stroke.width, stroke.cap, stroke.join),
            (0.5, LineCap::Butt, LineJoin::Miter)
        );
        assert_eq!(item.path.bounds(), Some([0.0, 0.0, 10.0, 20.0]));
        assert_eq!(
            item.path.commands.first(),
            Some(&PathCmd::MoveTo([0.0, 0.0]))
        );
        assert_eq!(item.path.commands.last(), Some(&PathCmd::Close));
    }

    #[test]
    fn corners_round_to_at_most_half_the_shorter_side_and_empty_rects_draw_nothing() {
        let look = Appearance::fill(Paint::solid(Color::BLACK));
        let items = to_items(10.0, 4.0, 9.0, &look);
        let [Item::Path(item)] = items.as_slice() else {
            panic!("{items:?}");
        };
        // r = 2: the top edge runs from x = 2 to x = 8.
        assert_eq!(item.path.commands[0], PathCmd::MoveTo([2.0, 0.0]));
        assert_eq!(item.path.commands[1], PathCmd::LineTo([8.0, 0.0]));
        assert_eq!(item.path.bounds(), Some([0.0, 0.0, 10.0, 4.0]));
        assert!(to_items(0.0, 4.0, 0.0, &look).is_empty());
        assert!(to_items(4.0, 4.0, 0.0, &Appearance::none()).is_empty());
        // A zero-width stroke draws nothing, so a stroke-only rect is empty.
        let hairline = Appearance::none().with_stroke(Some(ArtStroke::solid(Color::BLACK, 0.0)));
        assert!(to_items(4.0, 4.0, 0.0, &hairline).is_empty());
    }
}
