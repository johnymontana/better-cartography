//! Vector soft-mask forms are evaluated in the parent's user space. The
//! content and mask receive the same local transform, including nested forms.
use carto_core::display_list::{IDENTITY_TRANSFORM, Mask, MaskKind};
use carto_core::style::Color;
use pdf_writer::{Content, Filter, Rect, Ref};

use super::{FORM_EXTENT, Res, Writer, color::first_blend, matrix_bits};

/// Skia's luminance mask uses BT.709. PDF's DeviceRGB luminosity weights
/// differ, so give the vector mask neutral RGB with the desired luma.
const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum MaskColor {
    Rgb,
    Luminance,
    Channel(usize),
}

impl MaskColor {
    pub(super) fn rgb(self, rgb: [u8; 3]) -> [u8; 3] {
        let gray = match self {
            Self::Rgb => return rgb,
            Self::Channel(index) => rgb[index],
            Self::Luminance => {
                let [r, g, b] = rgb.map(f32::from);
                (LUMA[0] * r + LUMA[1] * g + LUMA[2] * b).round() as u8
            }
        };
        [gray; 3]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct SoftMaskKey {
    pub form: i32,
    pub alpha: bool,
    pub invert: bool,
}

impl SoftMaskKey {
    pub fn luminosity(form: Ref) -> Self {
        Self {
            form: form.get(),
            alpha: false,
            invert: false,
        }
    }
}

impl Writer<'_> {
    pub(super) fn mask_color(&self, color: Color) -> Color {
        let [r, g, b] = self.mask_colors.rgb([color.r, color.g, color.b]);
        Color::rgba(r, g, b, color.a)
    }

    pub(super) fn inverse_transfer(&mut self) -> Ref {
        if let Some(r) = self.inverse_transfer {
            return r;
        }
        let r = self.alloc();
        self.pdf
            .exponential_function(r)
            .domain([0., 1.])
            .c0([1.])
            .c1([0.])
            .n(1.);
        self.inverse_transfer = Some(r);
        r
    }

    pub(super) fn art_mask(&mut self, mask: &Mask, transform: [f32; 6]) -> SoftMaskKey {
        let key = (mask as *const Mask, matrix_bits(transform));
        if let Some(mask) = self.art_masks.get(&key) {
            return *mask;
        }
        let alpha = mask.kind == MaskKind::Alpha;
        let form = if alpha {
            self.mask_form(mask, transform, MaskColor::Rgb)
        } else if mask
            .items
            .iter()
            .any(|item| matches!(item, Item::Group(g) if first_blend(g).is_some()))
        {
            self.blended_luminance_form(mask, transform)
        } else {
            self.mask_form(mask, transform, MaskColor::Luminance)
        };
        let soft_mask = SoftMaskKey {
            form: form.get(),
            alpha,
            invert: mask.invert,
        };
        self.art_masks.insert(key, soft_mask);
        soft_mask
    }

    fn mask_form(&mut self, mask: &Mask, transform: [f32; 6], colors: MaskColor) -> Ref {
        let mut content = Content::new();
        let mut res = Res::default();
        if !mask.clip {
            mask_backdrop(&mut content, 1.);
        }
        let outer = self.ctm;
        self.ctm = transform;
        if transform != IDENTITY_TRANSFORM {
            content.transform(transform);
        }
        let outer_mask = std::mem::replace(&mut self.mask_colors, colors);
        self.write_items(&mask.items, &mut content, &mut res);
        self.mask_colors = outer_mask;
        self.ctm = outer;
        self.transparency_form(content, res, true)
    }

    /// Normal source-over commutes with luma conversion. Other supported
    /// blends operate per RGB channel, so combine the three rendered channels
    /// using their BT.709 weights after blending.
    fn blended_luminance_form(&mut self, mask: &Mask, transform: [f32; 6]) -> Ref {
        let mut content = Content::new();
        let mut res = Res::default();
        let mut sum = 0.;
        for (index, weight) in LUMA.into_iter().enumerate() {
            let isolated = self.mask_form(mask, transform, MaskColor::Channel(index));
            // Make the channel opaque on black so stacking channels averages
            // their premultiplied results, even outside the drawn mask shapes.
            let mut channel = Content::new();
            let mut channel_res = Res::default();
            mask_backdrop(&mut channel, 0.);
            let name = channel_res.xobject(isolated);
            channel.x_object(Name(name.as_bytes()));
            let opaque = self.transparency_form(channel, channel_res, true);
            sum += weight;
            let opacity = (weight / sum).to_bits();
            let gs = self.gstate(GsKey {
                fill_alpha: Some(opacity),
                stroke_alpha: Some(opacity),
                ..GsKey::default()
            });
            let state = res.gstate(gs);
            let name = res.xobject(opaque);
            content.save_state();
            content.set_parameters(Name(state.as_bytes()));
            content.x_object(Name(name.as_bytes()));
            content.restore_state();
        }
        self.transparency_form(content, res, true)
    }

    /// Mask colors are interpreted in RGB even when the painted artwork uses
    /// process or spot plates. In a PDF/X file the mask's RGB space is tagged.
    fn transparency_form(&mut self, content: Content, res: Res, mask: bool) -> Ref {
        let r = self.alloc();
        let bytes = self.encode(&content.finish());
        let rgb = if mask { self.srgb_stream() } else { None };
        let blend = self.blend_space();
        let mut form = self.pdf.form_xobject(r, &bytes);
        form.bbox(Rect::new(
            -FORM_EXTENT,
            -FORM_EXTENT,
            FORM_EXTENT,
            FORM_EXTENT,
        ));
        if self.compress {
            form.filter(Filter::FlateDecode);
        }
        {
            let mut group = form.group();
            let cs = group.transparency().isolated(true).color_space();
            if mask {
                match rgb {
                    Some(profile) => cs.icc_based(profile),
                    None => cs.device_rgb(),
                }
            } else {
                blend.write(cs);
            }
        }
        res.write(form.resources());
        r
    }
}

fn mask_backdrop(content: &mut Content, gray: f32) {
    content.set_fill_gray(gray);
    content.rect(
        -FORM_EXTENT,
        -FORM_EXTENT,
        2. * FORM_EXTENT,
        2. * FORM_EXTENT,
    );
    content.fill_nonzero();
}

use super::{GsKey, PdfError, then};
use carto_core::display_list::{Group, Item};
use pdf_writer::Name;

/// Walk through transform-only groups. Isolation boundaries are painted as
/// units, so an eraser in a frame cannot clear a previously drawn page title.
fn units<'a>(
    items: &'a [Item],
    scope: &mut Vec<&'a Group>,
    emit: &mut impl FnMut(&'a Item, &[&'a Group]),
) {
    for item in items {
        if let Item::Group(g) = item
            && !g.knockout
            && g.erases_backdrop()
        {
            scope.push(g);
            units(&g.items, scope, emit);
            scope.pop();
        } else {
            emit(item, scope);
        }
    }
}

fn erases(item: &Item) -> bool {
    matches!(item, Item::Group(g) if g.knockout)
}

pub(super) fn check_knockout_depth(g: &Group, depth: usize) -> Result<(), PdfError> {
    // Each interleaving creates one more nested Form XObject. PDF consumers
    // limit nested execution; refuse the export instead of silently losing
    // the oldest artwork. Consecutive erasers share a single mask.
    for items in std::iter::once(&g.items).chain(g.mask.iter().map(|m| &m.items)) {
        let mut passes = 0;
        let mut prior = false;
        let mut children = Vec::new();
        units(items, &mut Vec::new(), &mut |item, _| {
            let erase = erases(item);
            if erase && !prior {
                passes += 1;
            }
            prior = erase;
            if let Item::Group(child) = item {
                children.push(child);
            }
        });
        if depth + passes > 64 {
            return Err(PdfError::KnockoutDepth);
        }
        for child in children {
            if child.contains_knockout() {
                check_knockout_depth(child, depth + passes)?;
            }
        }
    }
    Ok(())
}

impl Writer<'_> {
    /// The preceding accumulated composite is masked exactly once. Painting
    /// subsequent siblings into a fresh stream preserves their original order.
    pub(super) fn ordered_knockouts(
        &mut self,
        items: &[Item],
        out: &mut Content,
        out_res: &mut Res,
    ) {
        let outer = self.ctm;
        self.ctm = IDENTITY_TRANSFORM;
        let mut prefix = Content::new();
        let mut resources = Res::default();
        let mut band: Option<(Content, Res)> = None;
        units(items, &mut Vec::new(), &mut |item, scope| {
            if erases(item) {
                let (stream, res) = band.get_or_insert_with(|| (Content::new(), Res::default()));
                self.scoped_item(item, scope, stream, res);
            } else {
                if let Some(mask) = band.take() {
                    self.release_prefix(mask, &mut prefix, &mut resources);
                }
                self.scoped_item(item, scope, &mut prefix, &mut resources);
            }
        });
        if let Some(mask) = band {
            self.release_prefix(mask, &mut prefix, &mut resources);
        }
        let form = self.transparency_form(prefix, resources, false);
        self.ctm = outer;
        let name = out_res.xobject(form);
        out.x_object(Name(name.as_bytes()));
    }

    fn scoped_item(&mut self, item: &Item, scope: &[&Group], out: &mut Content, res: &mut Res) {
        let outer = self.ctm;
        let mut opened = 0;
        out.save_state();
        for g in scope {
            opened += self.begin_optional(g, out, res);
            if g.is_transformed() {
                out.transform(g.transform);
                self.ctm = then(g.transform, self.ctm);
            }
        }
        self.write_item(item, out, res);
        for _ in 0..opened {
            out.end_marked_content();
        }
        out.restore_state();
        self.ctm = outer;
    }

    fn release_prefix(&mut self, band: (Content, Res), prefix: &mut Content, resources: &mut Res) {
        // The eraser's coverage is its composite alpha, whatever the source
        // color. White under that alpha becomes an exact luminance silhouette.
        let alpha = self.transparency_form(band.0, band.1, true);
        let mut white = Content::new();
        let mut res = Res::default();
        let gs = self.gstate(GsKey {
            soft_mask: Some(SoftMaskKey {
                form: alpha.get(),
                alpha: true,
                invert: false,
            }),
            ..Default::default()
        });
        let name = res.gstate(gs);
        white
            .set_parameters(Name(name.as_bytes()))
            .set_fill_gray(1.);
        white.rect(
            -FORM_EXTENT,
            -FORM_EXTENT,
            FORM_EXTENT * 2.,
            FORM_EXTENT * 2.,
        );
        white.fill_nonzero();
        let silhouette = self.transparency_form(white, res, true);
        let gs = self.gstate(GsKey {
            soft_mask: Some(SoftMaskKey {
                invert: true,
                ..SoftMaskKey::luminosity(silhouette)
            }),
            ..Default::default()
        });
        let prior = self.transparency_form(
            std::mem::replace(prefix, Content::new()),
            std::mem::take(resources),
            false,
        );
        let state = resources.gstate(gs);
        let object = resources.xobject(prior);
        prefix.save_state().set_parameters(Name(state.as_bytes()));
        prefix.x_object(Name(object.as_bytes())).restore_state();
    }
}
