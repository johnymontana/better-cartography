//! Document swatches (#854): list, add, edit and remove the named sRGB,
//! CMYK and spot colours artwork is painted from. Each edit is one undo
//! step through a `carto_core::command` swatch command; the CLI (`carto
//! color swatch`), the FFI (`Engine.swatch_*`) and the `color.swatch.*`
//! capability rows all call these methods.
//!
//! A profile is an opaque reference and the display colour of CMYK and spot
//! inks is a naive placeholder (`carto_core::color`): nothing here is
//! colour-managed. ICC is #860; PDF prints CMYK as process colour and spot
//! inks as Separations (#868).

use carto_core::art::is_valid_name;
use carto_core::color::{ColorError, ColorValue, Swatch, SwatchId};
use carto_core::command::{AddSwatch, RemoveSwatch, SetSwatch, SwatchPatch};
use serde::{Deserialize, Serialize};

use crate::{Session, SessionError, ValidationProblem};

fn yes() -> bool {
    true
}

/// A new swatch: its name, its colour and whether paints applied from it
/// stay linked to it (`global`, the default; a spot swatch is always
/// global).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SwatchSpec {
    pub name: String,
    pub value: ColorValue,
    #[serde(default = "yes")]
    pub global: bool,
}

fn problem(path: impl Into<String>, message: impl Into<String>) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: path.into(),
        code: "range".into(),
        message: message.into(),
    }])
}

/// A refused colour at `/value/<field>`.
fn color_problem(error: ColorError) -> SessionError {
    problem(format!("/value/{}", error.field), error.message)
}

fn parse_swatch_id(id: &str) -> Result<SwatchId, SessionError> {
    id.trim()
        .parse()
        .map_err(|_| SessionError::SwatchNotFound(id.to_string()))
}

impl Session {
    /// The document's swatches, in order.
    pub fn swatch_list(&self) -> Vec<Swatch> {
        self.project.swatches.clone()
    }

    fn existing_swatch(&self, id: &str) -> Result<SwatchId, SessionError> {
        let swatch = parse_swatch_id(id)?;
        match self.project.swatch(swatch) {
            Some(_) => Ok(swatch),
            None => Err(SessionError::SwatchNotFound(id.to_string())),
        }
    }

    /// Refuse `next` (the swatch `except` becomes, or a new one) with the
    /// argument that holds the problem: its name at `/name`, its colour at
    /// `/value/<field>`, a local spot ink at `/global` and a spot ink
    /// another swatch already defines at `/value/name`.
    fn check_swatch(&self, next: &Swatch, except: Option<SwatchId>) -> Result<(), SessionError> {
        if !is_valid_name(&next.name) {
            return Err(problem(
                "/name",
                format!(
                    "swatch name {:?} must be 1–{} bytes of printable text",
                    next.name,
                    carto_core::art::MAX_NAME_BYTES
                ),
            ));
        }
        next.value.validate().map_err(color_problem)?;
        if let Some(ink) = next.value.spot_name() {
            if !next.global {
                return Err(problem(
                    "/global",
                    format!("spot ink “{ink}” is always a global swatch"),
                ));
            }
            if let Some(other) = self
                .project
                .swatches
                .iter()
                .find(|s| Some(s.id) != except && s.value.spot_name() == Some(ink))
            {
                return Err(problem(
                    "/value/name",
                    format!(
                        "spot ink “{ink}” is already swatch “{}” ({}); one ink has one swatch",
                        other.name, other.id
                    ),
                ));
            }
        }
        Ok(())
    }

    // A single global color can expand thousands of stored paints.
    // Check the actual rewritten project before committing history.
    fn commit_swatch(
        &mut self,
        build: impl Fn() -> Box<dyn carto_core::command::Command>,
    ) -> Result<(), SessionError> {
        let mut candidate = self.project.clone();
        build().apply(&mut candidate)?;
        candidate.refresh_schema_version();
        if !crate::package_io::fits_after_import(candidate)? {
            return Err(SessionError::Other(
                "This swatch edit would exceed the document metadata limit.".into(),
            ));
        }
        self.history.execute(&mut self.project, build())?;
        Ok(())
    }

    /// Add a swatch as one undo step ("Add swatch") and return it. The name
    /// is trimmed.
    pub fn swatch_add(&mut self, spec: SwatchSpec) -> Result<Swatch, SessionError> {
        let swatch = Swatch {
            id: SwatchId::new(),
            name: spec.name.trim().to_string(),
            value: spec.value,
            global: spec.global,
        };
        self.check_swatch(&swatch, None)?;
        self.commit_swatch(|| {
            Box::new(AddSwatch {
                swatch: swatch.clone(),
            })
        })?;
        Ok(swatch)
    }

    /// Edit a swatch as one undo step ("Edit swatch"): every paint linked
    /// to it takes its new value in the same step, or is unlinked, keeping
    /// the value, when it stops being global. `false`, and no step, when
    /// nothing changes. The name is trimmed.
    pub fn swatch_set(
        &mut self,
        swatch_id: &str,
        patch: SwatchPatch,
    ) -> Result<bool, SessionError> {
        let id = self.existing_swatch(swatch_id)?;
        let patch = SwatchPatch {
            name: patch.name.map(|n| n.trim().to_string()),
            ..patch
        };
        let current = self.project.swatch(id).expect("checked above");
        let next = patch.apply_to(current);
        if next == *current {
            return Ok(false);
        }
        self.check_swatch(&next, Some(id))?;
        self.commit_swatch(|| Box::new(SetSwatch::new(id, patch.clone())))?;
        Ok(true)
    }

    /// Replace the uses of a swatch and remove it in one history step.
    pub fn swatch_replace(
        &mut self,
        swatch_id: &str,
        replacement: &str,
    ) -> Result<(), SessionError> {
        let id = self.existing_swatch(swatch_id)?;
        let next = self.existing_swatch(replacement)?;
        self.commit_swatch(|| Box::new(RemoveSwatch::replacing(id, next)))?;
        Ok(())
    }

    /// Remove a swatch as one undo step ("Remove swatch"). The paints
    /// linked to it keep their colour and are unlinked; Undo relinks them.
    pub fn swatch_remove(&mut self, swatch_id: &str) -> Result<(), SessionError> {
        let id = self.existing_swatch(swatch_id)?;
        self.history
            .execute(&mut self.project, Box::new(RemoveSwatch::new(id)))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ArtPatch, PageSize, PageSpec, RectSpec};
    use carto_core::Color;
    use carto_core::art::{PT_PER_MM, Paint};
    use carto_core::color::PaintRef;
    use carto_core::command::ChangeFacet;

    fn reflex_blue() -> ColorValue {
        ColorValue::spot(
            "Reflex Blue",
            100.0,
            ColorValue::rgb(Color::rgb(0, 0x14, 0x89)),
        )
    }

    fn navy() -> ColorValue {
        ColorValue::cmyk(100.0, 72.0, 0.0, 6.0)
    }

    fn spec(name: &str, value: ColorValue) -> SwatchSpec {
        SwatchSpec {
            name: name.into(),
            value,
            global: true,
        }
    }

    fn session() -> (Session, String) {
        let mut s = Session::new("Colour");
        let page = s
            .add_page(PageSpec {
                name: None,
                size_pt: PageSize::A4.size_pt(false),
                margins_pt: None,
                bleed_pt: None,
                index: None,
            })
            .unwrap();
        (s, page.id.to_string())
    }

    fn rect(fill: Option<PaintRef>) -> RectSpec {
        RectSpec {
            name: None,
            at_pt: [20.0 * PT_PER_MM, 20.0 * PT_PER_MM],
            size_pt: [50.0 * PT_PER_MM, 30.0 * PT_PER_MM],
            corner_pt: None,
            fill,
            stroke: None,
            stroke_width_pt: None,
            index: None,
        }
    }

    /// `project.json` without the revision, to compare content.
    fn content(s: &Session) -> serde_json::Value {
        crate::revision::content_json(&s.project_json().unwrap())
    }

    fn refused_at(error: SessionError) -> (String, String) {
        match error {
            SessionError::Validation(problems) => {
                (problems[0].path.clone(), problems[0].code.clone())
            }
            other => panic!("not a validation error: {other:?}"),
        }
    }

    #[test]
    fn invalid_swatches_are_refused_at_their_field() {
        let (mut s, _) = session();
        let before = s.project().clone();
        let e = s
            .swatch_add(spec("Bad", ColorValue::cmyk(101.0, 0.0, 0.0, 0.0)))
            .unwrap_err();
        assert_eq!(refused_at(e), ("/value/c".into(), "range".into()));
        let e = s.swatch_add(spec("  ", navy())).unwrap_err();
        assert_eq!(refused_at(e).0, "/name");
        let e = s
            .swatch_add(SwatchSpec {
                global: false,
                ..spec("Blue", reflex_blue())
            })
            .unwrap_err();
        assert_eq!(refused_at(e).0, "/global");
        assert_eq!(*s.project(), before, "nothing was added");
        s.swatch_add(spec("Reflex Blue", reflex_blue())).unwrap();
        let e = s.swatch_add(spec("Blue again", reflex_blue())).unwrap_err();
        assert_eq!(refused_at(e), ("/value/name".into(), "range".into()));
        assert_eq!(s.swatch_list().len(), 1);
        assert!(matches!(
            s.swatch_remove("not-an-id"),
            Err(SessionError::SwatchNotFound(_))
        ));
    }

    #[test]
    fn a_rect_from_a_global_swatch_is_linked_and_follows_it() {
        let (mut s, page) = session();
        let blue = s.swatch_add(spec(" Reflex Blue ", reflex_blue())).unwrap();
        assert_eq!(blue.name, "Reflex Blue");
        assert_eq!(s.undo_label(), Some("Add swatch"));
        let events = s.take_change_events();
        assert_eq!(events.last().unwrap().document, [ChangeFacet::Document]);
        let added = s
            .add_rect(&page, rect(Some(PaintRef::Swatch { swatch: blue.id })))
            .unwrap();
        let fill = added.node.appearance.fill_paint().unwrap();
        assert_eq!(*fill, Paint::linked(reflex_blue(), blue.id));
        let id = added.node.id.to_string();
        let linked = content(&s);
        // Edit the swatch: the rect takes the new tint in the same step.
        let lighter = ColorValue::spot(
            "Reflex Blue",
            40.0,
            ColorValue::rgb(Color::rgb(0, 0x14, 0x89)),
        );
        assert!(
            s.swatch_set(
                &blue.id.to_string(),
                SwatchPatch {
                    value: Some(lighter.clone()),
                    ..SwatchPatch::default()
                }
            )
            .unwrap()
        );
        assert_eq!(s.undo_label(), Some("Edit swatch"));
        let events = s.take_change_events();
        assert_eq!(
            events.last().unwrap().document,
            [ChangeFacet::Document, ChangeFacet::Page]
        );
        let fill = s
            .art_get(&id)
            .unwrap()
            .node
            .appearance
            .fill_paint()
            .cloned();
        assert_eq!(fill, Some(Paint::linked(lighter, blue.id)));
        // Undo restores the rect and the swatch exactly.
        s.undo().unwrap();
        assert_eq!(content(&s), linked);
        // Nothing to change records nothing.
        assert!(
            !s.swatch_set(
                &blue.id.to_string(),
                SwatchPatch {
                    name: Some("Reflex Blue".into()),
                    ..SwatchPatch::default()
                }
            )
            .unwrap()
        );
        // Removing it unlinks the rect, which keeps its colour.
        s.swatch_remove(&blue.id.to_string()).unwrap();
        let fill = s
            .art_get(&id)
            .unwrap()
            .node
            .appearance
            .fill_paint()
            .cloned();
        assert_eq!(fill, Some(Paint::from_value(reflex_blue())));
        s.undo().unwrap();
        assert_eq!(content(&s), linked);
    }

    #[test]
    fn set_art_takes_cmyk_and_refuses_a_bad_one_at_the_fill() {
        let (mut s, page) = session();
        let added = s
            .add_rect(&page, rect(Some(Color::rgb(0xcc, 0x33, 0x33).into())))
            .unwrap();
        let id = added.node.id.to_string();
        let e = s
            .set_art(
                &id,
                ArtPatch {
                    fill: Some(Some(ColorValue::cmyk(0.0, 0.0, 0.0, 101.0).into())),
                    ..ArtPatch::default()
                },
            )
            .unwrap_err();
        assert_eq!(refused_at(e), ("/fill".into(), "range".into()));
        let e = s
            .set_art(
                &id,
                ArtPatch {
                    stroke: Some(Some(PaintRef::Swatch {
                        swatch: SwatchId::new(),
                    })),
                    ..ArtPatch::default()
                },
            )
            .unwrap_err();
        assert_eq!(refused_at(e).0, "/stroke");
        let e = s
            .add_rect(
                &page,
                rect(Some(ColorValue::cmyk(-1.0, 0.0, 0.0, 0.0).into())),
            )
            .unwrap_err();
        assert_eq!(refused_at(e).0, "/fill");
        assert!(
            s.set_art(
                &id,
                ArtPatch {
                    fill: Some(Some(navy().into())),
                    ..ArtPatch::default()
                },
            )
            .unwrap()
        );
        let fill = s
            .art_get(&id)
            .unwrap()
            .node
            .appearance
            .fill_paint()
            .cloned();
        assert_eq!(fill, Some(Paint::from_value(navy())));
    }

    #[test]
    fn cmyk_and_spot_fills_survive_saving_and_reopening_exactly() {
        let dir = tempfile::tempdir().unwrap();
        let package = dir.path().join("c.bcarto");
        let (mut s, page) = session();
        let blue = s.swatch_add(spec("Reflex Blue", reflex_blue())).unwrap();
        let spot = s
            .add_rect(&page, rect(Some(PaintRef::Swatch { swatch: blue.id })))
            .unwrap();
        let odd = ColorValue::cmyk(100.0, 72.0, 0.1 + 0.2, 6.0);
        let cmyk = s.add_rect(&page, rect(Some(odd.clone().into()))).unwrap();
        s.save_package(&package).unwrap();
        let reopened = Session::open_package(&package).unwrap();
        assert_eq!(reopened.swatch_list(), std::slice::from_ref(&blue));
        let spot_fill = reopened
            .art_get(&spot.node.id.to_string())
            .unwrap()
            .node
            .appearance
            .fill_paint()
            .cloned()
            .unwrap();
        assert_eq!(spot_fill.value().spot_name(), Some("Reflex Blue"));
        assert_eq!(spot_fill.swatch(), Some(blue.id));
        assert_eq!(spot_fill.color(), Color::rgb(0, 0x14, 0x89));
        let cmyk_fill = reopened
            .art_get(&cmyk.node.id.to_string())
            .unwrap()
            .node
            .appearance
            .fill_paint()
            .cloned()
            .unwrap();
        let ColorValue::Cmyk { c, m, y, k, .. } = cmyk_fill.value() else {
            panic!("not CMYK: {cmyk_fill:?}");
        };
        assert_eq!((*c, *m, *y, *k), (100.0, 72.0, 0.1 + 0.2, 6.0));
        assert_eq!(reopened.art_list(None).unwrap(), s.art_list(None).unwrap());
    }

    /// A page with a Reflex Blue rect exports to PNG in the alternate
    /// colour, and to PDF as a Separation of the ink (#868).
    #[test]
    fn a_spot_rect_exports_its_alternate_to_png_and_a_separation_to_pdf() {
        use crate::{JobRequest, PageExportFormat, PageExportOptions};
        let (mut s, page) = session();
        let blue = s.swatch_add(spec("Reflex Blue", reflex_blue())).unwrap();
        let added = s
            .add_rect(&page, rect(Some(PaintRef::Swatch { swatch: blue.id })))
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let options = |format| PageExportOptions {
            format,
            dpi: 72.0,
            ..PageExportOptions::default()
        };
        let pdf = dir.path().join("p.pdf");
        s.export_page(
            &page,
            &pdf,
            &options(PageExportFormat::Pdf),
            JobRequest::default(),
            &mut |_| true,
        )
        .unwrap();
        let bytes = std::fs::read(&pdf).unwrap();
        let has = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
        assert!(
            has(b"/Separation /Reflex#20Blue"),
            "no Separation of the ink"
        );
        assert!(
            has(b"/Group") && has(b"/DeviceCMYK"),
            "the page blends in CMYK"
        );
        // PNG draws the alternate: #001489 at the rectangle's centre.
        let png = dir.path().join("p.png");
        s.export_page(
            &page,
            &png,
            &options(PageExportFormat::Png),
            JobRequest::default(),
            &mut |_| true,
        )
        .unwrap();
        let decoder =
            png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&png).unwrap()));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        let channels = info.color_type.samples();
        // The centre of 50 × 30 mm at (20 mm, 20 mm), at 72 dpi (1 px = 1 pt).
        let [x, y] = [45.0 * PT_PER_MM, 35.0 * PT_PER_MM].map(|v| v.round() as usize);
        let at = (y * info.width as usize + x) * channels;
        assert_eq!(&buf[at..at + 3], [0x00, 0x14, 0x89]);
        // A hidden tagged node does not block PDF.
        s.set_art(
            &added.node.id.to_string(),
            ArtPatch {
                visible: Some(false),
                ..ArtPatch::default()
            },
        )
        .unwrap();
        s.prepare_page_export(&page, &options(PageExportFormat::Pdf))
            .unwrap();
    }

    #[test]
    fn a_document_without_swatches_writes_no_swatches_key() {
        let (mut s, page) = session();
        s.add_rect(&page, rect(Some(Color::rgb(0xcc, 0x33, 0x33).into())))
            .unwrap();
        let json = s.project_json().unwrap();
        assert!(!json.contains("swatches"), "{json}");
        assert!(json.contains(r##""color": "#cc3333""##), "{json}");
    }
}
