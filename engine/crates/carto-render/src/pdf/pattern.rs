//! Patterns (#875): a [`Pattern`] paint as a coloured tiling pattern
//! (`/PatternType 1`, `/PaintType 1`, `/TilingType 1`) of its image, drawn
//! where and as `raster::set_paint` draws it.
//!
//! The raster backend repeats the image from the origin of the space the
//! item is in, `scale` points a pixel, sampled nearest. Here one cell is
//! the image at its pixel size (`/BBox [0 0 W H]`, `/XStep W`, `/YStep H`),
//! drawn y down as an image item is (`[W 0 0 −H 0 H] cm`), from a tile
//! image XObject with `/Interpolate false` ([`images`](super::images)). A
//! pattern's space is the page's, or the form's inside a form XObject,
//! whatever the current transform, so its `/Matrix` is the transform to
//! the item's space (the writer's `ctm`) after `scale`: one cell a pixel,
//! anchored where the raster backend anchors it ([`PatternOrigin::Page`]).
//!
//! The paint's colour is white with the pattern layer's opacity as its
//! alpha (`scene`'s pattern layer); Skia multiplies the image by that
//! alpha, as `/ca` (`/CA` for a stroke) does here.
//!
//! A tile whose pixels do not form an image falls back as the raster
//! backend does, to the gradient or colour; a scale that is zero or not
//! finite has no inverse, and Skia draws nothing with it, so neither does
//! the PDF.
//!
//! [`PatternOrigin::Page`]: carto_core::display_list::PatternOrigin::Page

use carto_core::display_list::Pattern;
use carto_core::style::Color;
use pdf_writer::types::{PaintType, TilingType};
use pdf_writer::{Content, Filter, Finish, Name, Rect};

use super::{Ink, PatternKey, Res, Writer, matrix_bits, then};

impl Writer<'_> {
    /// The ink of `pattern` painted with `color`'s alpha; `None` when its
    /// tile's pixels do not form an image, and the paint falls back.
    pub(super) fn tiling_ink(&mut self, pattern: &Pattern, color: Color) -> Option<Ink> {
        let tile = &pattern.image;
        let needed = (tile.width as usize)
            .checked_mul(tile.height as usize)
            .and_then(|n| n.checked_mul(4));
        if tile.width == 0 || tile.height == 0 || needed.is_none_or(|n| tile.rgba.len() < n) {
            return None;
        }
        let s = pattern.scale;
        if !(s.is_finite() && s != 0.0) {
            return Some(Ink::Nothing);
        }
        let image = self.tile_image(tile)?;
        let placement = then(pattern.origin.matrix(), self.ctm);
        let matrix = then([s, 0.0, 0.0, s, 0.0, 0.0], placement);
        let key = PatternKey::Tiling(image.get(), matrix_bits(matrix));
        let pattern_ref = match self.patterns.get(&key) {
            Some(r) => *r,
            None => {
                let (w, h) = (pattern.image.width as f32, pattern.image.height as f32);
                let r = self.alloc();
                let mut res = Res::default();
                let name = res.image(image);
                let mut cell = Content::new();
                cell.save_state();
                cell.transform([w, 0.0, 0.0, -h, 0.0, h]);
                cell.x_object(Name(name.as_bytes()));
                cell.restore_state();
                let bytes = self.encode(&cell.finish());
                let mut tiling = self.pdf.tiling_pattern(r, &bytes);
                tiling
                    .paint_type(PaintType::Colored)
                    .tiling_type(TilingType::ConstantSpacing)
                    .bbox(Rect::new(0.0, 0.0, w, h))
                    .x_step(w)
                    .y_step(h)
                    .matrix(matrix);
                if self.compress {
                    tiling.filter(Filter::FlateDecode);
                }
                res.write(tiling.resources());
                tiling.finish();
                self.patterns.insert(key, r);
                r
            }
        };
        Some(Ink::Pattern {
            pattern: pattern_ref,
            alpha: (color.a < 255).then_some(color.a),
            mask: None,
        })
    }
}

#[cfg(test)]
mod tests;
