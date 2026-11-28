//! Which fonts text is set in (#862): for one text, the family it asks for,
//! the faces its glyphs are actually set in, and the characters no
//! installed face has. Read from the one shaper ([`crate::text::shape`]),
//! so it reports exactly what the canvas, the PNG, the SVG and the PDF
//! draw.
//!
//! Three cases are told apart:
//!
//! - **Substituted**: the requested family is not installed, so the whole
//!   text is set in the system's fallback face instead (the
//!   [`FaceRole::Substitute`] face). This is what #845's page-export
//!   warning names.
//! - **Fallback run**: the requested face is installed but lacks some
//!   characters (Japanese in Helvetica), which the shaper draws from
//!   another installed face ([`FaceRole::Fallback`]). Not a substitution
//!   (#845): the family asked for sets everything it can.
//! - **Missing glyph**: no installed face has the character. It is drawn as
//!   the face's `.notdef` (glyph 0) or in the system's last-resort face
//!   ([`FaceRole::LastResort`]), a placeholder box, and counted in
//!   [`TextFonts::missing_glyphs`].
//!
//! Each face also says whether a PDF can embed it ([`Embeddability`], the
//! PDF writer's own test).

use carto_core::art::text::text_item;
use carto_core::art::{ArtKind, ArtNode, TextAlign};
use carto_core::display_list::TextItem;
use carto_core::style::Color;
use serde::Serialize;
use skia_safe::Typeface;

use crate::pdf::FontRefusalReason;
use crate::text;

/// The most distinct characters a face's or a text's sample keeps.
pub const MAX_SAMPLE_CHARS: usize = 24;

/// Whether a PDF can embed a face (#857's test, `pdf::text::classify`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Embeddability {
    Embeddable,
    /// Its licence (OS/2 `fsType`) forbids embedding: export with the
    /// fonts outlined, or outline the text.
    Restricted,
    /// Its glyphs are colour images (emoji) or it has no outlines.
    NoOutlines,
}

impl Embeddability {
    fn of(typeface: &Typeface) -> Embeddability {
        match crate::pdf::embeddability(typeface) {
            Ok(()) => Embeddability::Embeddable,
            Err(FontRefusalReason::Restricted) => Embeddability::Restricted,
            Err(FontRefusalReason::NoOutlines) => Embeddability::NoOutlines,
        }
    }
}

/// What a face does for a text (see the module documentation).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FaceRole {
    /// The requested family, installed.
    Requested,
    /// The face set instead of a requested family that is not installed.
    Substitute,
    /// A face characters the main face lacks are drawn from.
    Fallback,
    /// The system's last-resort face: characters no installed face has,
    /// drawn as placeholders.
    LastResort,
}

/// One face a text's glyphs are set in.
#[derive(Debug, Clone, PartialEq, Serialize, schemars::JsonSchema)]
pub struct FaceUse {
    /// The face's family name, as the system names it.
    pub family: String,
    /// Its PostScript name (the face within the family); empty when it has
    /// none.
    pub postscript_name: String,
    pub role: FaceRole,
    pub embeddable: Embeddability,
    /// How many glyphs are set in it.
    pub glyphs: usize,
    /// The distinct characters it sets, in order of first use, at most
    /// [`MAX_SAMPLE_CHARS`], whitespace left out.
    pub characters: String,
}

/// The fonts one text is set in.
#[derive(Debug, Clone, PartialEq)]
pub struct TextFonts {
    /// The family asked for; `None` for a map label in the system face.
    pub requested_family: Option<String>,
    pub weight: u16,
    pub italic: bool,
    /// The family the text is set in: the requested one when installed,
    /// otherwise the system's fallback. `None` when no face is found.
    pub resolved_family: Option<String>,
    /// Whether the requested family is not installed and another is used.
    pub substituted: bool,
    /// The faces glyphs are set in, in order of first use.
    pub faces: Vec<FaceUse>,
    /// Glyphs no installed face has: `.notdef` glyphs and glyphs in the
    /// last-resort face.
    pub missing_glyphs: usize,
    /// Their distinct characters, as [`FaceUse::characters`].
    pub missing_characters: String,
}

/// Whether `family` is the system's last-resort face (macOS's
/// `LastResort`, whose glyphs are placeholder boxes).
fn is_last_resort(family: &str) -> bool {
    family
        .trim_start_matches('.')
        .eq_ignore_ascii_case("LastResort")
}

/// Add the characters of `shown` not yet in `sample`, up to the cap.
fn sample(into: &mut String, shown: &str) {
    for c in shown
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control())
    {
        if into.chars().count() >= MAX_SAMPLE_CHARS {
            return;
        }
        if !into.contains(c) {
            into.push(c);
        }
    }
}

/// Whether `requested` is substituted when the text resolves to `resolved`
/// (the rule of [`crate::art_text::layout`]: names compared ignoring ASCII
/// case and the request's surrounding whitespace).
fn is_substituted(requested: Option<&str>, resolved: Option<&str>) -> bool {
    requested.is_some_and(|r| resolved.is_none_or(|f| !f.eq_ignore_ascii_case(r.trim())))
}

/// Hash the SFNT tables of the actual shaped faces, including fallbacks and
/// faces used only by a rich-text range. A face is read once per review.
/// File paths and font bytes never enter an export manifest.
#[derive(Default)]
pub struct PrintFontPrograms {
    seen: std::collections::HashSet<u32>,
    pub programs: std::collections::BTreeSet<(String, String)>,
}

impl PrintFontPrograms {
    pub fn inspect(&mut self, item: &TextItem) -> Result<(), String> {
        use sha2::{Digest, Sha256};
        for run in text::shape(item) {
            let face = run.font.typeface();
            if !self.seen.insert(face.unique_id()) {
                continue;
            }
            let name = face
                .post_script_name()
                .unwrap_or_else(|| face.family_name());
            let mut tags = face
                .read_table_tags()
                .filter(|t| !t.is_empty())
                .ok_or_else(|| format!("Cannot fingerprint the font {name}."))?;
            tags.sort_unstable();
            let mut digest = Sha256::new();
            for tag in tags {
                let data = face
                    .copy_table_data(tag)
                    .ok_or_else(|| format!("Cannot read an SFNT table of font {name}."))?;
                digest.update(tag.to_be_bytes());
                digest.update((data.len() as u64).to_be_bytes());
                digest.update(data.as_bytes());
            }
            self.programs
                .insert((name, format!("{:x}", digest.finalize())));
        }
        Ok(())
    }
}

/// The fonts `t` is set in (see the module documentation).
pub fn item_fonts(t: &TextItem) -> TextFonts {
    let resolved = text::family(t);
    let requested = t.font.family.clone();
    let substituted = is_substituted(requested.as_deref(), resolved.as_deref());
    let mut fonts = TextFonts {
        requested_family: requested,
        weight: t.font.weight,
        italic: t.font.italic,
        resolved_family: resolved,
        substituted,
        faces: Vec::new(),
        missing_glyphs: 0,
        missing_characters: String::new(),
    };
    add_runs(&mut fonts, t);
    fonts
}

/// Add the glyph runs `t` is shaped into to `fonts`.
fn add_runs(fonts: &mut TextFonts, t: &TextItem) {
    for run in text::shape(t) {
        let typeface = run.font.typeface();
        let family = typeface.family_name();
        let last_resort = is_last_resort(&family);
        let main =
            (fonts.resolved_family.as_deref()).is_some_and(|r| r.eq_ignore_ascii_case(&family));
        let role = match (last_resort, main, fonts.substituted) {
            (true, _, _) => FaceRole::LastResort,
            (false, true, false) => FaceRole::Requested,
            (false, true, true) => FaceRole::Substitute,
            (false, false, _) => FaceRole::Fallback,
        };
        let postscript_name = typeface.post_script_name().unwrap_or_default();
        let at = match (fonts.faces.iter()).position(|f| {
            f.postscript_name == postscript_name && f.family == family && f.role == role
        }) {
            Some(i) => i,
            None => {
                fonts.faces.push(FaceUse {
                    embeddable: Embeddability::of(&typeface),
                    family,
                    postscript_name,
                    role,
                    glyphs: 0,
                    characters: String::new(),
                });
                fonts.faces.len() - 1
            }
        };
        for (&glyph, cluster) in run.glyphs.iter().zip(&run.clusters) {
            let shown = t.text.get(cluster.clone()).unwrap_or("");
            let face = &mut fonts.faces[at];
            face.glyphs += 1;
            sample(&mut face.characters, shown);
            // A glyph of a later position in a cluster shows nothing; a
            // blank cluster (a tab, a space) is never a missing character.
            let visible = shown.chars().any(|c| !c.is_whitespace() && !c.is_control());
            if visible && (glyph == 0 || last_resort) {
                fonts.missing_glyphs += 1;
                sample(&mut fonts.missing_characters, shown);
            }
        }
    }
}

/// The fonts a text node is set in among its page's `items` (a path text
/// finds its path there), from what is drawn: an area text's overset lines
/// and a path text's glyphs off its path are left out, as every output
/// leaves them out. The substitution is the node's family whether or not
/// anything is drawn. `None` for another kind.
pub fn node_fonts(node: &ArtNode, items: &[ArtNode]) -> Option<TextFonts> {
    let ArtKind::Text { font, .. } = &node.kind else {
        return None;
    };
    // The face depends on the font alone, not on the content.
    let probe = text_item("x", font, TextAlign::Left, 0.0, [0.0, 0.0], Color::BLACK);
    let mut fonts = item_fonts(&TextItem {
        text: String::new(),
        ..probe
    });
    if let Some(drawn) = crate::art_text::drawn_text(node, items) {
        add_runs(&mut fonts, &drawn);
    }
    Some(fonts)
}

/// The requests that produced a text's drawn glyphs. Styled text can use
/// several different requested faces, including substitutions on a single run.
pub fn node_font_uses(node: &ArtNode, items: &[ArtNode]) -> Vec<TextFonts> {
    if matches!(&node.kind, ArtKind::Text { runs, .. } if !runs.is_empty()) {
        crate::art_text::text_items_on_page(node, items)
            .iter()
            .map(item_fonts)
            .collect()
    } else {
        node_fonts(node, items).into_iter().collect()
    }
}

/// What a PDF exported with [`crate::pdf::FontPolicy::Refuse`] refuses
/// (#862): text not set as asked, and where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontIssue {
    pub problem: FontProblem,
    /// `Some` when the text is a map frame's (its labels), whose font is
    /// the layer's label style, not an artwork text's font: the remedy
    /// differs.
    pub map_text: Option<MapText>,
}

/// How a text is not set as asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontProblem {
    /// A requested family is not installed; the text would be set in
    /// `resolved` instead.
    Substituted {
        requested: String,
        resolved: Option<String>,
    },
    /// Characters no installed face has would be drawn as placeholders.
    MissingGlyphs {
        family: Option<String>,
        count: usize,
        characters: String,
    },
}

/// Text drawn in a map frame: the frame's name and the labelled layer's id,
/// each when the display list says it (`page::frame` names the frame's
/// group, `labels` gives each layer's labels the id `"<layer id>-labels"`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MapText {
    pub frame: Option<String>,
    pub layer_id: Option<String>,
}

impl MapText {
    /// "map labels of layer “roads” in map frame “Main map”".
    fn describe(&self) -> String {
        let mut s = String::from("map labels");
        if let Some(layer) = &self.layer_id {
            s.push_str(&format!(" of layer “{layer}”"));
        }
        if let Some(frame) = &self.frame {
            s.push_str(&format!(" in map frame “{frame}”"));
        }
        s
    }
}

impl FontIssue {
    /// An artwork text's first issue: its substitution, then its missing
    /// glyphs.
    pub fn of(fonts: &TextFonts) -> Option<FontIssue> {
        let problem = if fonts.substituted {
            FontProblem::Substituted {
                requested: fonts.requested_family.clone().unwrap_or_default(),
                resolved: fonts.resolved_family.clone(),
            }
        } else if fonts.missing_glyphs > 0 {
            FontProblem::MissingGlyphs {
                family: fonts.requested_family.clone(),
                count: fonts.missing_glyphs,
                characters: fonts.missing_characters.clone(),
            }
        } else {
            return None;
        };
        Some(FontIssue {
            problem,
            map_text: None,
        })
    }

    /// The validation code: `font_substituted` or `missing_glyphs`.
    pub fn code(&self) -> &'static str {
        match self.problem {
            FontProblem::Substituted { .. } => "font_substituted",
            FontProblem::MissingGlyphs { .. } => "missing_glyphs",
        }
    }

    /// In words, with the remedy: an artwork text's font is replaced with
    /// `art.text.set_family`; a map label's is its layer's label style.
    pub fn message(&self) -> String {
        match (&self.problem, &self.map_text) {
            (
                FontProblem::Substituted {
                    requested,
                    resolved,
                },
                map,
            ) => {
                let instead = match resolved {
                    Some(family) => format!("it would be set in “{family}” instead"),
                    None => "no installed face can set it".into(),
                };
                match map {
                    None => format!(
                        "the font “{requested}” is not installed and the export refuses \
                         substitutions: {instead}; install it, replace it (art.text.set_family, \
                         carto fonts replace) or export with --fonts embed"
                    ),
                    Some(map) => format!(
                        "{} ask for the font “{requested}”, which is not installed, and the \
                         export refuses substitutions: {instead}; install it, change the layer's \
                         label font (layer.style.set_patch, carto style set --json) or export \
                         with --fonts embed",
                        map.describe()
                    ),
                }
            }
            (
                FontProblem::MissingGlyphs {
                    family,
                    count,
                    characters,
                },
                map,
            ) => {
                // Code points: the characters themselves may show nothing.
                let characters: Vec<String> = (characters.chars())
                    .map(|c| format!("U+{:04X}", u32::from(c)))
                    .collect();
                let characters = characters.join(" ");
                match map {
                    None => {
                        let font = match family {
                            Some(family) => format!("text in “{family}”"),
                            None => "text".into(),
                        };
                        format!(
                            "{font} has {count} character(s) no installed font can draw \
                             ({characters}), which would print as placeholder boxes; remove \
                             them or choose a font that has them"
                        )
                    }
                    Some(map) => format!(
                        "{} have {count} character(s) no installed font can draw \
                         ({characters}), which would print as placeholder boxes; reword those \
                         labels (label.override.set, carto label set --text) or give the layer \
                         a label font that has them (layer.style.set_patch, carto style set \
                         --json)",
                        map.describe()
                    ),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use carto_core::art::text::FontSpec;
    use carto_core::art::{Appearance, Paint, TextFrame, VAlign};

    use super::*;

    fn item(family: &str, content: &str) -> TextItem {
        let mut t = TextItem::new(content, [0.0, 40.0], 24.0, Color::BLACK);
        t.font.family = Some(family.into());
        t
    }

    fn installed(test: &str, family: &str) -> bool {
        let fonts = item_fonts(&item(family, "Ab"));
        if fonts.substituted {
            eprintln!("skipped {test}: {family} is not installed");
            return false;
        }
        true
    }

    #[test]
    fn an_installed_family_is_its_own_requested_face() {
        let test = "an_installed_family_is_its_own_requested_face";
        if !installed(test, "Helvetica") {
            return;
        }
        let fonts = item_fonts(&item("Helvetica", "Larkspur Range"));
        assert_eq!(fonts.requested_family.as_deref(), Some("Helvetica"));
        assert_eq!(fonts.resolved_family.as_deref(), Some("Helvetica"));
        assert!(!fonts.substituted);
        assert_eq!(fonts.missing_glyphs, 0);
        assert_eq!(fonts.faces.len(), 1, "{:?}", fonts.faces);
        let face = &fonts.faces[0];
        assert_eq!(
            (face.family.as_str(), face.role),
            ("Helvetica", FaceRole::Requested)
        );
        assert_eq!(face.postscript_name, "Helvetica");
        assert_eq!(face.embeddable, Embeddability::Embeddable);
        assert_eq!(face.glyphs, 14);
        assert_eq!(face.characters, "LarkspuRnge");
        assert_eq!(FontIssue::of(&fonts), None);
    }

    #[test]
    fn a_family_that_is_not_installed_is_substituted_as_a_whole() {
        let fonts = item_fonts(&item("Aventa Next", "Larkspur Range"));
        assert!(fonts.substituted);
        assert_eq!(fonts.requested_family.as_deref(), Some("Aventa Next"));
        let resolved = fonts.resolved_family.clone().expect("a fallback face");
        assert_ne!(resolved, "Aventa Next");
        assert!(
            (fonts.faces.iter()).all(|f| f.role == FaceRole::Substitute && f.family == resolved),
            "{:?}",
            fonts.faces
        );
        assert_eq!(fonts.missing_glyphs, 0);
        let issue = FontIssue::of(&fonts).unwrap();
        assert_eq!(issue.code(), "font_substituted");
        assert!(issue.message().contains("“Aventa Next” is not installed"));
    }

    #[test]
    fn characters_the_face_lacks_are_a_fallback_run_not_a_substitution() {
        let test = "characters_the_face_lacks_are_a_fallback_run_not_a_substitution";
        if !installed(test, "Helvetica") {
            return;
        }
        let fonts = item_fonts(&item("Helvetica", "Yari 槍ヶ岳"));
        assert!(!fonts.substituted);
        assert_eq!(fonts.missing_glyphs, 0, "{:?}", fonts.faces);
        // Helvetica sets the Latin; one or more CJK faces the rest.
        let (main, rest) = fonts.faces.split_first().unwrap();
        assert_eq!(
            (main.role, main.characters.as_str()),
            (FaceRole::Requested, "Yari")
        );
        assert!(!rest.is_empty(), "{:?}", fonts.faces);
        assert!(
            rest.iter()
                .all(|f| f.role == FaceRole::Fallback && f.family != "Helvetica"),
            "{:?}",
            fonts.faces
        );
        let mut cjk: Vec<char> = rest.iter().flat_map(|f| f.characters.chars()).collect();
        cjk.sort_unstable();
        let mut want: Vec<char> = "槍ヶ岳".chars().collect();
        want.sort_unstable();
        assert_eq!(cjk, want);
        assert_eq!(FontIssue::of(&fonts), None);
    }

    #[test]
    fn a_character_no_face_has_is_a_missing_glyph() {
        let test = "a_character_no_face_has_is_a_missing_glyph";
        if !installed(test, "Helvetica") {
            return;
        }
        // U+10FFFD: a private-use character no font is expected to have.
        let fonts = item_fonts(&item("Helvetica", "Peak \u{10FFFD}"));
        assert!(!fonts.substituted);
        assert_eq!(fonts.missing_glyphs, 1, "{:?}", fonts.faces);
        assert_eq!(fonts.missing_characters, "\u{10FFFD}");
        let issue = FontIssue::of(&fonts).unwrap();
        assert_eq!(issue.code(), "missing_glyphs");
        assert!(
            issue.message().contains("1 character(s)"),
            "{}",
            issue.message()
        );
    }

    #[test]
    fn a_restricted_face_is_reported_as_such() {
        let test = "a_restricted_face_is_reported_as_such";
        // Ayuthaya's fsType is 2, restricted licence embedding (#857).
        if !installed(test, "Ayuthaya") {
            return;
        }
        let fonts = item_fonts(&item("Ayuthaya", "Bangkok"));
        assert_eq!(fonts.faces[0].embeddable, Embeddability::Restricted);
    }

    #[test]
    fn a_node_reports_what_is_drawn_and_its_family_whatever_is_drawn() {
        let test = "a_node_reports_what_is_drawn_and_its_family_whatever_is_drawn";
        if !installed(test, "Helvetica") {
            return;
        }
        let mut node = ArtNode::new(
            "Box",
            ArtKind::Text {
                content: "Peak\n槍ヶ岳".into(),
                font: FontSpec::new("Helvetica", 12.0),
                align: TextAlign::Left,
                tracking_pt: 0.0,
                anchor: [0.0, 0.0],
                frame: TextFrame::Area {
                    w: 200.0,
                    h: 20.0,
                    inset: 0.0,
                    valign: VAlign::Top,
                },
                paragraph_style: None,
                overrides: Vec::new(),
                runs: Vec::new(),
                leading_pt: None,
                space_before_pt: 0.0,
                space_after_pt: 0.0,
                indent_pt: 0.0,
            },
        );
        node.appearance = Appearance::fill(Paint::solid(Color::BLACK));
        // One line fits: the Japanese line is overset, and not reported.
        let fonts = node_fonts(&node, &[]).unwrap();
        assert_eq!(fonts.faces.len(), 1, "{:?}", fonts.faces);
        assert_eq!(fonts.faces[0].characters, "Peak");
        // A substituted family is reported even when nothing is drawn.
        if let ArtKind::Text { font, frame, .. } = &mut node.kind {
            font.family = "Aventa Next".into();
            *frame = TextFrame::Area {
                w: 200.0,
                h: 1.0,
                inset: 0.0,
                valign: VAlign::Top,
            };
        }
        let fonts = node_fonts(&node, &[]).unwrap();
        assert!(fonts.substituted && fonts.faces.is_empty(), "{fonts:?}");
        assert!(
            node_fonts(
                &ArtNode::new(
                    "R",
                    ArtKind::Rect {
                        w: 1.0,
                        h: 1.0,
                        corner: 0.0
                    }
                ),
                &[]
            )
            .is_none()
        );
    }
}
