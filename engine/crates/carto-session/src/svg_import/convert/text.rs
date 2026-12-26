//! usvg resolves CSS, lengths and whitespace. Read the original chunks and
//! UTF-8 spans, never the flattened glyph outlines. Missing families remain
//! editable even when usvg needs a different face to measure the element.
use carto_core::art::{CharProps, FontSpec, TextAlign, TextFrame, TextRun, text::text_item};
use carto_core::color::ColorValue;

use super::{
    Appearance, ArtKind, ArtNode, Color, Converter, FillRule, Paint, SvgStatus, art_name,
    subpaths_of, usvg_color,
};

pub(super) fn enable(options: &mut usvg::Options<'_>) {
    options.fontdb = carto_render::svg_symbol::system_fonts();
    options.font_family = "Helvetica".into();
    let select = usvg::FontResolver::default_font_selector();
    options.font_resolver.select_font = Box::new(move |font, db| {
        select(font, db).or_else(|| {
            db.query(&usvg::fontdb::Query {
                families: &["Helvetica", "Arial", "DejaVu Sans"].map(usvg::fontdb::Family::Name),
                ..Default::default()
            })
            .or_else(|| db.faces().next().map(|face| face.id))
        })
    });
}

#[derive(PartialEq)]
struct Style {
    font: FontSpec,
    tracking: f64,
    fill: Color,
}

impl Style {
    fn read(span: &usvg::TextSpan, approximate: &mut bool) -> Self {
        let font = span.font();
        let family = match &font.families()[0] {
            usvg::FontFamily::Named(name) => name.clone(),
            other => {
                *approximate = true;
                match other {
                    usvg::FontFamily::Serif => "Times",
                    usvg::FontFamily::Monospace => "Courier",
                    _ => "Helvetica",
                }
                .to_owned()
            }
        };
        let fill = match span.fill() {
            Some(f) if span.is_visible() => match f.paint() {
                usvg::Paint::Color(c) => usvg_color(*c, f.opacity().get()),
                _ => {
                    *approximate = true;
                    Color::BLACK
                }
            },
            _ => Color::TRANSPARENT,
        };
        *approximate |= span.stroke().is_some() || span.word_spacing() != 0.
            || span.text_length().is_some() || span.small_caps()
            || span.decoration().underline().is_some()
            || span.decoration().overline().is_some()
            || span.decoration().line_through().is_some()
            || font.stretch() != usvg::FontStretch::Normal
            // usvg adds these two standard axes for ordinary weight and
            // italic declarations. They are represented by FontSpec.
            || font.variations().iter().any(|v| !matches!(&v.tag,
                b"wght" if v.value == f32::from(font.weight()))
                && !(&v.tag == b"ital" && font.style() == usvg::FontStyle::Italic && v.value == 1.));
        Self {
            font: FontSpec {
                family,
                size_pt: f64::from(span.font_size().get()),
                weight: font.weight(),
                italic: font.style() != usvg::FontStyle::Normal,
            },
            tracking: f64::from(span.letter_spacing()),
            fill,
        }
    }

    fn difference(&self, base: &Self) -> CharProps {
        CharProps {
            font: (self.font.family != base.font.family).then(|| self.font.family.clone()),
            weight: (self.font.weight != base.font.weight).then_some(self.font.weight),
            size_pt: (self.font.size_pt != base.font.size_pt).then_some(self.font.size_pt),
            italic: (self.font.italic != base.font.italic).then_some(self.font.italic),
            tracking_pt: (self.tracking != base.tracking).then_some(self.tracking),
            fill: (self.fill != base.fill).then_some(ColorValue::rgb(self.fill)),
        }
    }
}

impl Converter<'_> {
    fn check_face(&mut self, id: &str, font: &FontSpec) -> bool {
        let probe = text_item("", font, TextAlign::Left, 0., [0.; 2], Color::BLACK);
        let found = carto_render::font_report::item_fonts(&probe);
        if !found.substituted && found.resolved_family.is_some() {
            return true;
        }
        let key = format!("{id}\0{}", font.family);
        if self.reported.insert(("missing_font", key)) {
            let message = format!(
                "Requested family “{}” is unavailable. The request is kept. Install it or choose a replacement in Fonts.",
                font.family
            );
            self.unsupported.push(self.entry(
                id,
                "text",
                SvgStatus::Partial,
                "missing_font",
                message,
                None,
            ));
        }
        false
    }

    pub(super) fn text(&mut self, text: &usvg::Text) -> Option<ArtNode> {
        let id = text.id();
        let name = self
            .source(id)
            .and_then(|s| s.svg_id.as_deref())
            .map_or_else(|| "Text".to_owned(), |s| art_name(s, "Text"));
        let mut nodes = Vec::new();
        let mut character = 0;
        let mut cursor = [0., 0.];
        let mut approximate = text.writing_mode() != usvg::WritingMode::LeftToRight
            || text.rotate().iter().any(|v| *v != 0.);
        let mut missing = false;
        let mut path_style = false;
        for chunk in text.chunks() {
            let first = chunk.spans().first()?;
            let base = Style::read(first, &mut approximate);
            let mut runs = Vec::new();
            for span in chunk.spans() {
                let style = Style::read(span, &mut approximate);
                missing |= !self.check_face(id, &style.font);
                if style != base {
                    let mut run = TextRun::plain([span.start(), span.end()]);
                    run.props = style.difference(&base);
                    runs.push(run);
                }
            }
            let align = match chunk.anchor() {
                usvg::TextAnchor::Start => TextAlign::Left,
                usvg::TextAnchor::Middle => TextAlign::Center,
                usvg::TextAnchor::End => TextAlign::Right,
            };
            let end = character + chunk.text().chars().count();
            for (axis, (absolute, deltas)) in [(chunk.x(), text.dx()), (chunk.y(), text.dy())]
                .into_iter()
                .enumerate()
            {
                if let Some(value) = absolute {
                    cursor[axis] = f64::from(value);
                } else if axis == 0 && character > 0 {
                    // Without an absolute x, SVG uses the previous glyph's advance.
                    approximate = true;
                }
                cursor[axis] += f64::from(deltas.get(character).copied().unwrap_or_default());
                approximate |= deltas
                    .get(character + 1..end)
                    .is_some_and(|v| v.iter().any(|d| *d != 0.));
            }
            character = end;
            let frame = match chunk.text_flow() {
                usvg::TextFlow::Linear => TextFrame::Point,
                usvg::TextFlow::Path(flow) => {
                    // Each text owns a fresh, unpainted baseline in its own
                    // coordinate system. IDs in defs cannot alias existing art.
                    let (subpaths, dropped) = subpaths_of(flow.path()).ok()?;
                    if subpaths.is_empty() {
                        return None;
                    }
                    self.path_nodes += subpaths.iter().map(|p| p.nodes.len()).sum::<usize>();
                    approximate |= dropped != 0 || cursor[1] != 0.;
                    let path = ArtNode::new(
                        art_name(flow.id(), "Baseline"),
                        ArtKind::Path {
                            subpaths,
                            fill_rule: FillRule::Nonzero,
                        },
                    );
                    let frame = TextFrame::OnPath {
                        path: path.id,
                        offset: f64::from(flow.start_offset()) + cursor[0],
                    };
                    nodes.push(path);
                    // The native path shaper accepts one face (#731).
                    path_style |= !runs.is_empty();
                    runs.clear();
                    frame
                }
            };
            let mut node = ArtNode::new(
                &name,
                ArtKind::Text {
                    content: chunk.text().into(),
                    font: base.font,
                    tracking_pt: base.tracking,
                    align,
                    anchor: cursor,
                    frame,
                    runs,
                    paragraph_style: None,
                    overrides: vec![],
                    leading_pt: None,
                    space_before_pt: 0.,
                    space_after_pt: 0.,
                    indent_pt: 0.,
                },
            );
            node.appearance = Appearance::fill(Paint::solid(base.fill));
            nodes.push(node);
        }
        if nodes.is_empty() {
            return None;
        }
        self.seen.insert(id.to_owned());
        let mut message = format!("{} editable text chunk(s)", text.chunks().len());
        if path_style {
            message.push_str(
                ". Path text uses the first span's style. Mixed runs on a path are unsupported.",
            );
        }
        if approximate {
            message.push_str(". Some SVG text positioning, font features or paint are approximated. Check the result.");
        }
        let partial = path_style || approximate || missing;
        let status = if partial {
            SvgStatus::Partial
        } else {
            SvgStatus::Editable
        };
        let entry = self.entry(id, "text", status, "text", message, None);
        if path_style || approximate {
            self.unsupported.push(entry.clone());
        }
        self.supported.push(entry);
        if nodes.len() == 1 {
            nodes.pop()
        } else {
            Some(ArtNode::new(
                name,
                ArtKind::Group {
                    children: nodes,
                    clip: None,
                    mask: None,
                },
            ))
        }
    }
}
