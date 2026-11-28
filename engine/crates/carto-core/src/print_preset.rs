//! Portable, document-owned settings for a reviewed page export.
use crate::command::{ChangeFacet, ChangeSet, Command, CommandError};
use crate::{Project, art::PageId, color_profile::ProfileRef};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// What a page is exported as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PageExportFormat {
    Png,
    Svg,
    Pdf,
}

impl PageExportFormat {
    /// The format a file name's extension names (`.png`, `.svg`, `.pdf`,
    /// any case).
    pub fn from_path(path: &Path) -> Option<PageExportFormat> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        match ext.as_str() {
            "png" => Some(PageExportFormat::Png),
            "svg" => Some(PageExportFormat::Svg),
            "pdf" => Some(PageExportFormat::Pdf),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            PageExportFormat::Png => "png",
            PageExportFormat::Svg => "svg",
            PageExportFormat::Pdf => "pdf",
        }
    }
}

/// What a PDF does with text's fonts.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum FontPolicy {
    /// Embed subsets of the fonts, the text searchable and copyable.
    #[default]
    Embed,
    /// Fill the glyphs' outlines as paths: no font in the file.
    OutlineAll,
    /// Refuse text that is not set as asked: a substituted family, a
    /// character no installed font has, or a font that cannot be embedded.
    Refuse,
}

impl FontPolicy {
    /// `embed`, `outline_all` or `refuse`.
    pub fn name(self) -> &'static str {
        match self {
            FontPolicy::Embed => "embed",
            FontPolicy::OutlineAll => "outline_all",
            FontPolicy::Refuse => "refuse",
        }
    }
}

/// The PDF/X standard a PDF is written to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PdfxStandard {
    /// ISO 15930-7:2010 PDF/X-4, the output profile embedded.
    X4,
}
/// Highest resolution accepted for a PNG page or a localized PDF effect.
pub const MAX_PAGE_EXPORT_DPI: f64 = 2400.;
/// Nominal sampling resolution of terrain in a PDF, subject to a frame pixel bound.
pub const PAGE_TERRAIN_DPI: f64 = 300.;
/// Default sampling resolution of localized PDF effects.
pub const DEFAULT_EFFECT_DPI: f64 = 300.;

/// A concrete package ICC, the document press profile, or the document press
/// profile with an explicit FOGRA39 output-condition requirement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PresetProfile {
    DocumentCmyk,
    Fogra39,
    Named { reference: ProfileRef },
}

/// Page numbers are resolved to persistent ids when a custom range is saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum PresetPages {
    All,
    First,
    Selected { page_ids: Vec<PageId> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PresetSvgUnit {
    Mm,
    Pt,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportPreset {
    pub format: PageExportFormat,
    pub pdfx: Option<PdfxStandard>,
    pub profile: Option<PresetProfile>,
    pub dpi: Option<f64>,
    pub fonts: Option<FontPolicy>,
    pub bleed: bool,
    pub pages: PresetPages,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub svg_unit: Option<PresetSvgUnit>,
}

impl ExportPreset {
    pub fn validate(&self) -> Result<(), String> {
        if self.format != PageExportFormat::Svg && self.svg_unit.is_some() {
            return Err("SVG size units apply only to SVG.".into());
        }
        if let PresetPages::Selected { page_ids } = &self.pages
            && (page_ids.is_empty()
                || page_ids.len() > 4096
                || page_ids.iter().collect::<BTreeSet<_>>().len() != page_ids.len())
        {
            return Err("Choose between 1 and 4096 distinct page ids.".into());
        }
        let single = match &self.pages {
            PresetPages::First => true,
            PresetPages::All => false,
            PresetPages::Selected { page_ids } => page_ids.len() == 1,
        };
        if self.format != PageExportFormat::Pdf && !single {
            return Err("A single-file PNG or SVG proof requires one page.".into());
        }
        if self.pdfx.is_some() != self.profile.is_some() {
            return Err("A PDF/X preset requires an output intent profile.".into());
        }
        let valid_dpi = self
            .dpi
            .is_some_and(|v| v.is_finite() && v > 0. && v <= MAX_PAGE_EXPORT_DPI);
        match self.format {
            PageExportFormat::Pdf if !valid_dpi || self.fonts.is_none() => Err(
                "Choose a PDF font policy and an effect resolution above zero and at most 2400 dpi."
                    .into(),
            ),
            PageExportFormat::Png | PageExportFormat::Svg
                if self.fonts.is_some() || self.pdfx.is_some() =>
            {
                Err("PDF/X and PDF font policies apply only to PDF presets.".into())
            }
            PageExportFormat::Png if !valid_dpi => {
                Err("Choose a PNG resolution above zero and at most 2400 dpi.".into())
            }
            PageExportFormat::Svg if self.dpi.is_some() => {
                Err("SVG uses physical page units and has no raster DPI.".into())
            }
            _ => Ok(()),
        }
    }

    pub fn templates() -> BTreeMap<String, Self> {
        let pdf = Self {
            format: PageExportFormat::Pdf,
            pdfx: None,
            profile: None,
            dpi: Some(DEFAULT_EFFECT_DPI),
            fonts: Some(FontPolicy::Embed),
            bleed: false,
            pages: PresetPages::All,
            svg_unit: None,
        };
        BTreeMap::from([
            (
                "A2 Poster".into(),
                Self {
                    pdfx: Some(PdfxStandard::X4),
                    profile: Some(PresetProfile::Fogra39),
                    bleed: true,
                    ..pdf.clone()
                },
            ),
            ("Multipage PDF".into(), pdf),
            (
                "PNG proof".into(),
                Self {
                    format: PageExportFormat::Png,
                    pdfx: None,
                    profile: None,
                    dpi: Some(150.),
                    fonts: None,
                    bleed: false,
                    pages: PresetPages::First,
                    svg_unit: None,
                },
            ),
        ])
    }
}

pub fn validate_presets(presets: &BTreeMap<String, ExportPreset>) -> Result<(), String> {
    if presets.len() > 128 {
        return Err("A document can hold at most 128 export presets.".into());
    }
    for (name, preset) in presets {
        if name.is_empty()
            || name.trim() != name
            || name.len() > 128
            || name.chars().any(char::is_control)
        {
            return Err("Use a nonempty preset name of at most 128 bytes without surrounding whitespace or control characters.".into());
        }
        preset
            .validate()
            .map_err(|e| format!("Preset “{name}”. {e}"))?;
    }
    Ok(())
}

/// A saved preset is a document setting. Removing the last one restores
/// the earlier reader requirement while preserving every other feature gate.
#[derive(Debug)]
pub struct SetExportPreset {
    pub name: String,
    pub after: Option<ExportPreset>,
    pub before: Option<ExportPreset>,
}
impl SetExportPreset {
    fn replace(
        &self,
        project: &mut Project,
        expected: &Option<ExportPreset>,
        value: &Option<ExportPreset>,
    ) -> Result<(), CommandError> {
        if project.export_presets.get(&self.name) != expected.as_ref() {
            return Err(CommandError::Other(
                "The stored export preset changed.".into(),
            ));
        }
        let mut next = project.export_presets.clone();
        match value {
            Some(preset) => {
                next.insert(self.name.clone(), preset.clone());
            }
            None => {
                next.remove(&self.name);
            }
        }
        validate_presets(&next).map_err(CommandError::Other)?;
        project.export_presets = next;
        project.refresh_schema_version();
        Ok(())
    }
}
impl Command for SetExportPreset {
    fn label(&self) -> String {
        format!(
            "{} export preset “{}”",
            if self.after.is_some() {
                "Save"
            } else {
                "Remove"
            },
            self.name
        )
    }
    fn changes(&self) -> ChangeSet {
        ChangeSet::document(ChangeFacet::Document)
    }
    fn apply(&mut self, p: &mut Project) -> Result<(), CommandError> {
        self.replace(p, &self.before, &self.after)
    }
    fn revert(&mut self, p: &mut Project) -> Result<(), CommandError> {
        self.replace(p, &self.after, &self.before)
    }
}
