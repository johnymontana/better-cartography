//! The area and path text options of `carto art add text`, `art set` and
//! `art get` (#851), through `Session::add_text`, `set_text_frame` and
//! `text_layout`. A box is `--box W,H` (page lengths) with `--inset` and
//! `--valign`; path text is `--on-path <art id>` with `--offset`; `--point`
//! makes a text point text again. `art get --layout` prints the layout:
//! `--json` the engine's `TextLayout` exactly, as `Engine.art_text_layout_get`
//! and the `art.text_layout.get` row return it.

use anyhow::{Context, Result, bail};
use carto_core::art::{ArtId, ArtKind, TextFrame, VAlign};
use carto_session::{Session, TextLayout};
use clap::Args;

use crate::page::{mm, parse_length, parse_length_pair};

/// `carto art add text`'s and `art set`'s frame options.
#[derive(Args, Debug, Default, Clone)]
pub(crate) struct FrameArgs {
    /// Area text: wrap in a box `w,h` whose top-left corner is the text's
    /// anchor (`--at`).
    #[arg(long = "box", value_parser = parse_length_pair, conflicts_with_all = ["on_path", "point"])]
    pub area: Option<[f64; 2]>,
    /// The space between the box and its lines on every side; 0 when
    /// omitted.
    #[arg(long, value_parser = parse_length)]
    pub inset: Option<f64>,
    /// Where the lines sit in the box: `top` (when omitted), `center` or
    /// `bottom`.
    #[arg(long, value_parser = parse_valign)]
    pub valign: Option<VAlign>,
    /// Path text: set along this path artwork (its id) on the same page.
    #[arg(long, conflicts_with = "point")]
    pub on_path: Option<String>,
    /// How far along the path the text's anchor is; 0 when omitted.
    #[arg(long, value_parser = parse_length, allow_hyphen_values = true)]
    pub offset: Option<f64>,
    /// Make the text point text again (`art set` only).
    #[arg(long)]
    pub point: bool,
}

fn parse_valign(text: &str) -> Result<VAlign, String> {
    text.parse()
}

impl FrameArgs {
    fn is_empty(&self) -> bool {
        self.area.is_none()
            && self.inset.is_none()
            && self.valign.is_none()
            && self.on_path.is_none()
            && self.offset.is_none()
            && !self.point
    }

    /// The frame these options ask for, the options not given taken from
    /// `current` when it is the same type; `None` when none is given.
    pub(crate) fn frame(&self, current: Option<&TextFrame>) -> Result<Option<TextFrame>> {
        if self.is_empty() {
            return Ok(None);
        }
        if self.point {
            return Ok(Some(TextFrame::Point));
        }
        let area_options = self.inset.is_some() || self.valign.is_some();
        if let Some(id) = &self.on_path {
            if area_options {
                bail!("--inset and --valign are a box's; --on-path sets text along a path");
            }
            let path: ArtId = id
                .trim()
                .parse()
                .with_context(|| format!("--on-path {id:?} is not an artwork id"))?;
            let offset = match (self.offset, current) {
                (Some(offset), _) => offset,
                (None, Some(TextFrame::OnPath { offset, .. })) => *offset,
                (None, _) => 0.0,
            };
            return Ok(Some(TextFrame::OnPath { path, offset }));
        }
        if self.offset.is_some() {
            if let (Some(TextFrame::OnPath { path, .. }), None) = (current, self.area) {
                return Ok(Some(TextFrame::OnPath {
                    path: *path,
                    offset: self.offset.unwrap_or(0.0),
                }));
            }
            bail!("--offset is a path text's; give --on-path");
        }
        let (old_size, old_inset, old_valign) = match current {
            Some(TextFrame::Area {
                w,
                h,
                inset,
                valign,
            }) => (Some([*w, *h]), *inset, *valign),
            _ => (None, 0.0, VAlign::Top),
        };
        let Some([w, h]) = self.area.or(old_size) else {
            bail!("--inset and --valign need a box: give --box W,H");
        };
        Ok(Some(TextFrame::Area {
            w,
            h,
            inset: self.inset.unwrap_or(old_inset),
            valign: self.valign.unwrap_or(old_valign),
        }))
    }
}

/// Apply `args` to text `art_id` as one undo step; whether it changed.
pub(crate) fn set(s: &mut Session, art_id: &str, args: &FrameArgs) -> Result<bool> {
    if args.is_empty() {
        return Ok(false);
    }
    let current = match s.art_get(art_id).context("reading the artwork")?.node.kind {
        ArtKind::Text { frame, .. } => Some(frame),
        _ => None,
    };
    let Some(frame) = args.frame(current.as_ref())? else {
        return Ok(false);
    };
    s.set_text_frame(art_id, frame)
        .context("setting the text's frame")
}

/// `art list`'s frame suffix for a text: nothing for point text,
/// ` box <w>×<h> mm[ inset <i> mm][ <valign>]` or ` on path <id>[ +<offset> mm]`.
pub(crate) fn geometry(frame: &TextFrame) -> String {
    match frame {
        TextFrame::Point => String::new(),
        TextFrame::Area {
            w,
            h,
            inset,
            valign,
        } => {
            let mut g = format!(" box {}×{} mm", mm(*w), mm(*h));
            if *inset != 0.0 {
                g.push_str(&format!(" inset {} mm", mm(*inset)));
            }
            if *valign != VAlign::Top {
                g.push_str(&format!(" {valign}"));
            }
            g
        }
        TextFrame::OnPath { path, offset } => {
            let mut g = format!(" on path {path}");
            if *offset != 0.0 {
                g.push_str(&format!(" +{} mm", mm(*offset)));
            }
            g
        }
    }
}

/// `art get --layout`'s lines:
/// `layout <frame> lines <visible>/<total> glyphs <visible>/<total>[ overset]`
/// and one `line <n> “<text>”` per line drawn.
pub(crate) fn layout_lines(layout: &TextLayout) -> Vec<String> {
    let frame = match layout.frame {
        carto_session::LayoutFrame::Point => "point",
        carto_session::LayoutFrame::Area => "area",
        carto_session::LayoutFrame::OnPath => "on_path",
    };
    let mut out = vec![format!(
        "layout {frame} lines {}/{} glyphs {}/{}{}",
        layout.visible_line_count,
        layout.line_count,
        layout.visible_glyph_count,
        layout.glyph_count,
        if layout.overset { " overset" } else { "" }
    )];
    for (i, line) in layout.lines.iter().enumerate() {
        out.push(format!("line {} “{}”", i + 1, line.text));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(edit: impl FnOnce(&mut FrameArgs)) -> FrameArgs {
        let mut a = FrameArgs::default();
        edit(&mut a);
        a
    }

    #[test]
    fn frame_options_build_frames_and_keep_what_is_not_given() {
        assert_eq!(FrameArgs::default().frame(None).unwrap(), None);
        let area = args(|a| a.area = Some([200.0, 100.0]))
            .frame(None)
            .unwrap()
            .unwrap();
        assert_eq!(
            area,
            TextFrame::Area {
                w: 200.0,
                h: 100.0,
                inset: 0.0,
                valign: VAlign::Top
            }
        );
        // A new inset keeps the box; a new box keeps the inset.
        let current = TextFrame::Area {
            w: 200.0,
            h: 100.0,
            inset: 4.0,
            valign: VAlign::Bottom,
        };
        assert_eq!(
            args(|a| a.area = Some([300.0, 150.0]))
                .frame(Some(&current))
                .unwrap(),
            Some(TextFrame::Area {
                w: 300.0,
                h: 150.0,
                inset: 4.0,
                valign: VAlign::Bottom
            })
        );
        let id = ArtId::new();
        let on = args(|a| {
            a.on_path = Some(id.to_string());
            a.offset = Some(12.0);
        })
        .frame(None)
        .unwrap();
        assert_eq!(
            on,
            Some(TextFrame::OnPath {
                path: id,
                offset: 12.0
            })
        );
        assert_eq!(
            args(|a| a.offset = Some(3.0)).frame(on.as_ref()).unwrap(),
            Some(TextFrame::OnPath {
                path: id,
                offset: 3.0
            })
        );
        assert_eq!(
            args(|a| a.point = true).frame(on.as_ref()).unwrap(),
            Some(TextFrame::Point)
        );
        // Options of one frame are refused for another.
        assert!(args(|a| a.inset = Some(2.0)).frame(None).is_err());
        assert!(args(|a| a.offset = Some(2.0)).frame(None).is_err());
        assert!(
            args(|a| {
                a.on_path = Some(id.to_string());
                a.valign = Some(VAlign::Center);
            })
            .frame(None)
            .is_err()
        );
        assert!(
            args(|a| a.on_path = Some("nope".into()))
                .frame(None)
                .is_err()
        );
        assert_eq!(parse_valign("Middle"), Ok(VAlign::Center));
    }
}
