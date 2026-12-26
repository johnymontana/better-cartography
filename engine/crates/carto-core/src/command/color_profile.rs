//! Assign and convert the document's colour profiles (#860), each one undo
//! step (`crate::color_profile` explains the two).
//!
//! [`AssignProfile`] changes [`Project::color`] only: every value keeps its
//! numbers. [`ConvertProfile`] also rewrites each value read in the working
//! CMYK profile, from the list of rewrites the caller computed with Little
//! CMS (`carto_render::color_profile`, which this crate does not link):
//! where, the exact value before and the value after. `apply` checks that
//! every place still holds its "before" value, so a stale list never
//! overwrites an edit made since; `revert` puts back the exact `f64`s.
//!
//! Both report [`ChangeFacet::Document`], plus [`ChangeFacet::Page`] when a
//! page draws differently: an assignment that changes how page artwork's
//! CMYK reads, or a conversion that rewrote a fill or stroke.

use super::{ChangeFacet, ChangeSet, Command, CommandError};
use crate::color::ColorValue;
use crate::color::{validate_links, validate_swatches};
use crate::color_profile::{
    ColorLocation, DocumentColor, cmyk_values, reads_working_cmyk, set_value_at, value_at,
};
use crate::project::Project;

fn changes(pages: bool) -> ChangeSet {
    let mut changes = ChangeSet::document(ChangeFacet::Document);
    if pages {
        changes.document.insert(ChangeFacet::Page);
    }
    changes
}

fn nothing_to_restore() -> CommandError {
    CommandError::Other("nothing to restore".into())
}

/// Whether page artwork has CMYK read in the working CMYK profile, which an
/// assignment draws differently.
fn pages_read_working_cmyk(project: &Project) -> bool {
    cmyk_values(project).into_iter().any(|(location, value)| {
        !matches!(
            location,
            ColorLocation::Swatch { .. } | ColorLocation::TextStyle { .. }
        ) && reads_working_cmyk(value)
    })
}

/// Set the document's colour settings and keep every value ("Assign colour
/// profile").
#[derive(Debug)]
pub struct AssignProfile {
    pub next: DocumentColor,
    previous: Option<DocumentColor>,
    repaints: bool,
}

impl AssignProfile {
    pub fn new(next: DocumentColor) -> Self {
        AssignProfile {
            next,
            previous: None,
            repaints: false,
        }
    }
}

impl Command for AssignProfile {
    fn changes(&self) -> ChangeSet {
        changes(self.repaints)
    }

    fn label(&self) -> String {
        "Assign colour profile".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.next.validate().map_err(CommandError::Other)?;
        let current = &project.color;
        self.repaints = (current.working_cmyk != self.next.working_cmyk
            || current.intent != self.next.intent)
            && pages_read_working_cmyk(project);
        self.previous = Some(std::mem::replace(&mut project.color, self.next.clone()));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        project.color = self.previous.take().ok_or_else(nothing_to_restore)?;
        Ok(())
    }
}

/// One value a conversion rewrites: where, the exact value before and the
/// value after.
#[derive(Debug, Clone, PartialEq)]
pub struct ColorRewrite {
    pub location: ColorLocation,
    pub before: ColorValue,
    pub after: ColorValue,
}

/// Set the document's colour settings and rewrite the values read in the
/// working CMYK profile ("Convert to colour profile").
#[derive(Debug)]
pub struct ConvertProfile {
    pub next: DocumentColor,
    pub rewrites: Vec<ColorRewrite>,
    previous: Option<DocumentColor>,
}

impl ConvertProfile {
    pub fn new(next: DocumentColor, rewrites: Vec<ColorRewrite>) -> Self {
        ConvertProfile {
            next,
            rewrites,
            previous: None,
        }
    }
}

/// `project` with each rewrite's `from` value replaced by its `to` value, all
/// or nothing: refused, changing nothing, when a place is gone or holds
/// another value than `from`, or when the result is not a valid document.
fn rewrite(
    project: &mut Project,
    rewrites: &[ColorRewrite],
    from: impl Fn(&ColorRewrite) -> &ColorValue,
    to: impl Fn(&ColorRewrite) -> &ColorValue,
) -> Result<(), CommandError> {
    for r in rewrites {
        if value_at(project, r.location) != Some(from(r)) {
            return Err(CommandError::Other(format!(
                "the colour at {:?} changed since the conversion was prepared",
                r.location
            )));
        }
    }
    let mut next = Project {
        swatches: project.swatches.clone(),
        pages: project.pages.clone(),
        symbols: project.symbols.clone(),
        graphic_styles: project.graphic_styles.clone(),
        // Text style fills are converted too (#867).
        text_styles: project.text_styles.clone(),
        ..Project::new("")
    };
    for r in rewrites {
        set_value_at(&mut next, r.location, to(r).clone());
    }
    validate_swatches(&next.swatches).map_err(CommandError::Other)?;
    validate_links(&next.pages, &next.swatches).map_err(CommandError::Other)?;
    project.swatches = next.swatches;
    project.pages = next.pages;
    project.symbols = next.symbols;
    project.graphic_styles = next.graphic_styles;
    project.text_styles = next.text_styles;
    Ok(())
}

impl Command for ConvertProfile {
    fn changes(&self) -> ChangeSet {
        changes(self.rewrites.iter().any(|r| {
            !matches!(
                r.location,
                ColorLocation::Swatch { .. } | ColorLocation::TextStyle { .. }
            )
        }))
    }

    fn label(&self) -> String {
        "Convert to colour profile".into()
    }

    fn apply(&mut self, project: &mut Project) -> Result<(), CommandError> {
        self.next.validate().map_err(CommandError::Other)?;
        rewrite(project, &self.rewrites, |r| &r.before, |r| &r.after)?;
        self.previous = Some(std::mem::replace(&mut project.color, self.next.clone()));
        Ok(())
    }

    fn revert(&mut self, project: &mut Project) -> Result<(), CommandError> {
        let previous = self.previous.take().ok_or_else(nothing_to_restore)?;
        if let Err(e) = rewrite(project, &self.rewrites, |r| &r.after, |r| &r.before) {
            self.previous = Some(previous);
            return Err(e);
        }
        project.color = previous;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::art::{Appearance, ArtKind, ArtNode, Page, Paint, Stroke};
    use crate::color::{Swatch, SwatchId};
    use crate::color_profile::{ProfileRef, RenderingIntent};
    use crate::command::History;
    use crate::style::Color;

    fn content(p: &Project) -> Project {
        Project {
            revision: 0,
            ..p.clone()
        }
    }

    fn press(name: &str) -> DocumentColor {
        DocumentColor {
            working_cmyk: Some(ProfileRef::Asset(name.into())),
            ..DocumentColor::default()
        }
    }

    /// A swatch of navy CMYK, a rect filled from it (linked) and stroked in
    /// a CMYK of its own profile, and an sRGB rect.
    fn sample() -> (Project, SwatchId, crate::art::ArtId) {
        let navy = ColorValue::cmyk(100.0, 72.0, 0.0, 6.0);
        let swatch = Swatch {
            id: SwatchId::new(),
            name: "Navy".into(),
            value: navy.clone(),
            global: true,
        };
        let mut p = Project::new("Convert");
        p.swatches = vec![swatch.clone()];
        let mut a = ArtNode::new(
            "A",
            ArtKind::Rect {
                w: 10.0,
                h: 10.0,
                corner: 0.0,
            },
        );
        a.appearance =
            Appearance::fill(Paint::linked(navy, swatch.id)).with_stroke(Some(Stroke::new(
                Paint::from_value(ColorValue::Cmyk {
                    c: 0.0,
                    m: 0.0,
                    y: 0.0,
                    k: 100.0,
                    profile: Some("asset:other.icc".into()),
                }),
                1.0,
            )));
        let mut b = a.clone();
        b.id = crate::art::ArtId::new();
        b.appearance = Appearance::fill(Paint::solid(Color::rgb(1, 2, 3)));
        let id = a.id;
        let mut page = Page::new("P", [100.0, 100.0]);
        page.items = vec![a, b];
        p.pages = vec![page];
        p.validate_terrain_storage().unwrap();
        (p, swatch.id, id)
    }

    #[test]
    fn assign_keeps_every_value_and_undoes_to_the_default() {
        let (mut p, _, _) = sample();
        let before = content(&p);
        let mut h = History::new();
        h.execute(&mut p, Box::new(AssignProfile::new(press("press.icc"))))
            .unwrap();
        let committed = h.take_committed();
        assert_eq!(
            committed[0].changes.document,
            [ChangeFacet::Document, ChangeFacet::Page]
                .into_iter()
                .collect()
        );
        assert_eq!(p.color, press("press.icc"));
        assert_eq!(
            (p.swatches.clone(), p.pages.clone()),
            (before.swatches.clone(), before.pages.clone())
        );
        h.undo(&mut p).unwrap();
        assert_eq!(content(&p), before);
        assert!(p.color.is_default());
        h.redo(&mut p).unwrap();
        assert_eq!(p.color, press("press.icc"));
        // sRGB as the working CMYK profile is refused and changes nothing.
        let snapshot = p.clone();
        let mut bad = AssignProfile::new(DocumentColor {
            working_cmyk: Some(ProfileRef::Srgb),
            ..DocumentColor::default()
        });
        assert!(bad.apply(&mut p).is_err());
        assert_eq!(p, snapshot);
        // Only the intent, on a document whose pages have no CMYK: the
        // document facet only.
        let mut q = Project::new("Empty");
        let mut h = History::new();
        h.execute(
            &mut q,
            Box::new(AssignProfile::new(DocumentColor {
                intent: RenderingIntent::Perceptual,
                ..DocumentColor::default()
            })),
        )
        .unwrap();
        assert_eq!(h.take_committed()[0].changes.document.len(), 1);
    }

    #[test]
    fn convert_rewrites_values_and_one_undo_restores_the_exact_f64s() {
        let (mut p, swatch, art) = sample();
        p.color = press("a.icc");
        let before = content(&p);
        let after = ColorValue::cmyk(0.1 + 0.2, 70.123_456_789, 0.0, 9.999_999_999);
        let rewrites = vec![
            ColorRewrite {
                location: ColorLocation::Swatch { swatch },
                before: ColorValue::cmyk(100.0, 72.0, 0.0, 6.0),
                after: after.clone(),
            },
            ColorRewrite {
                location: ColorLocation::Paint {
                    art,
                    slot: crate::art::SlotId::LEGACY_FILL,
                },
                before: ColorValue::cmyk(100.0, 72.0, 0.0, 6.0),
                after: after.clone(),
            },
        ];
        let mut h = History::new();
        h.execute(
            &mut p,
            Box::new(ConvertProfile::new(press("b.icc"), rewrites.clone())),
        )
        .unwrap();
        assert_eq!(
            h.take_committed()[0].changes.document,
            [ChangeFacet::Document, ChangeFacet::Page]
                .into_iter()
                .collect()
        );
        let converted = content(&p);
        assert_eq!(p.color, press("b.icc"));
        assert_eq!(p.swatches[0].value, after);
        let fill = p.art(art).unwrap().appearance.fill_paint().unwrap().clone();
        assert_eq!(fill, Paint::linked(after.clone(), swatch), "still linked");
        h.undo(&mut p).unwrap();
        assert_eq!(content(&p), before);
        let ColorValue::Cmyk { c, m, y, k, .. } = p.swatches[0].value else {
            panic!()
        };
        assert_eq!([c, m, y, k], [100.0, 72.0, 0.0, 6.0]);
        h.redo(&mut p).unwrap();
        assert_eq!(content(&p), converted);
        h.undo(&mut p).unwrap();
        assert_eq!(content(&p), before);
        // A stale rewrite (the swatch was edited since) is refused whole.
        p.swatches[0].value = ColorValue::cmyk(1.0, 1.0, 1.0, 1.0);
        let snapshot = p.clone();
        let mut stale = ConvertProfile::new(press("b.icc"), rewrites);
        let error = stale.apply(&mut p).unwrap_err().to_string();
        assert!(error.contains("changed since"), "{error}");
        assert_eq!(p, snapshot);
        // Swatches only: the document facet only.
        let mut only = ConvertProfile::new(
            press("b.icc"),
            vec![ColorRewrite {
                location: ColorLocation::Swatch { swatch },
                before: ColorValue::cmyk(1.0, 1.0, 1.0, 1.0),
                after,
            }],
        );
        only.apply(&mut p).unwrap();
        assert_eq!(only.changes().document.len(), 1);
        assert_eq!(only.label(), "Convert to colour profile");
    }
}
