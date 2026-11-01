//! Export presets (#899): the validated options of a PDF/X-4 export,
//! resolved before any job or file (ADR 0016).
//!
//! A [`PdfxRequest`] names the standard (`x4`, ISO 15930-7:2010 PDF/X-4)
//! and, optionally, the output intent's profile (`asset:<name>.icc`); the
//! document's working CMYK profile (#860) when it names none.
//! [`Session::resolve_pdfx`] turns it into the render crate's
//! [`PdfxProfile`] or refuses it:
//!
//! - code `pdfx_output_intent` at `/pdfx`: no output intent (no working
//!   CMYK profile and none named), a reference that is not a profile
//!   reference, an asset the package does not have, bytes that are no ICC
//!   profile, or a profile that is not an output ('prtr') profile of CMYK
//!   or RGB — `builtin:srgb` is a display ('mntr') profile;
//! - code `pdfx_incompatible` at `/pdfx`: PDF/X asked of a PNG or an SVG,
//!   or, once the pages are compiled ([`refuse_incompatible`]), a spot ink
//!   or DeviceCMYK under an RGB output intent, naming the artwork (and the
//!   page, for several).
//!
//! These are validated options only: a stored, named preset is #903's.

use std::sync::Arc;

use carto_core::color_profile::ProfileRef;
use carto_core::display_list::DisplayList;
use carto_render::pdf::{
    IccProfiles, PDFX_VERSION, PdfxDate, PdfxProfile, PdfxRefusal, pdfx_content_refusal,
    read_output_profile, srgb_icc,
};
use serde::Serialize;

use crate::{Session, SessionError, ValidationProblem};

/// The PDF/X standard a PDF is written to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PdfxStandard {
    /// ISO 15930-7:2010 PDF/X-4, the output profile embedded.
    X4,
}

/// A request for a PDF/X export: the standard, and the output intent's
/// profile reference (`asset:<name>.icc`); the document's working CMYK
/// profile when `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfxRequest {
    pub standard: PdfxStandard,
    pub output_intent: Option<String>,
}

impl PdfxRequest {
    /// PDF/X-4 to the document's working CMYK profile.
    pub fn x4() -> PdfxRequest {
        PdfxRequest {
            standard: PdfxStandard::X4,
            output_intent: None,
        }
    }
}

/// What a PDF/X export was written to, in its result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub struct PdfxReport {
    pub standard: PdfxStandard,
    /// `PDF/X-4`: the file's `GTS_PDFXVersion`.
    pub version: String,
    /// The output intent's profile reference (`asset:press.icc`).
    pub output_intent: String,
    /// Its `/OutputConditionIdentifier`: the profile's description, or its
    /// asset name without one.
    pub output_condition: String,
    /// 4 for a CMYK output intent, 3 for an RGB one.
    pub components: u8,
}

/// A request resolved: what the writer embeds, and what the result says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedPdfx {
    pub profile: PdfxProfile,
    pub report: PdfxReport,
}

fn problem(code: &str, message: String) -> SessionError {
    SessionError::Validation(vec![ValidationProblem {
        path: "/pdfx".into(),
        code: code.into(),
        message,
    }])
}

/// PDF/X asked of a format that is not PDF.
pub(crate) fn not_pdf(format: &str) -> SessionError {
    problem(
        "pdfx_incompatible",
        format!("PDF/X is a kind of PDF: a {format} export cannot be PDF/X-4; export a .pdf"),
    )
}

impl Session {
    /// `request` resolved against the document's colour settings and
    /// assets (see the module documentation), dated now; nothing of the
    /// pages is read yet.
    pub(crate) fn resolve_pdfx(&self, request: &PdfxRequest) -> Result<ResolvedPdfx, SessionError> {
        let refuse = |message: String| problem("pdfx_output_intent", message);
        let reference = match request.output_intent.as_deref().map(str::trim) {
            Some(text) => text
                .parse::<ProfileRef>()
                .map_err(|e| refuse(format!("the output intent is no profile: {e}")))?,
            None => self.project.color.working_cmyk.clone().ok_or_else(|| {
                refuse(
                    "PDF/X-4 needs an output intent: assign the document a working CMYK \
                     profile (color.profile.set_assign, an ICC profile of the press among the \
                     package's assets) or name one with output_intent (asset:<name>.icc)"
                        .into(),
                )
            })?,
        };
        let bytes: Arc<[u8]> = match &reference {
            ProfileRef::Srgb => srgb_icc(),
            ProfileRef::Asset(name) => match self.assets.get(name) {
                Some(asset) => asset.bytes.clone(),
                None => {
                    return Err(refuse(format!(
                        "the output intent {reference} is not in the package's assets"
                    )));
                }
            },
        };
        let read = read_output_profile(&bytes).map_err(|e| match e {
            PdfxRefusal::OutputIntent(why) => {
                refuse(format!("the PDF/X-4 output intent {reference} {why}"))
            }
            other => refuse(other.message()),
        })?;
        let condition = read
            .description
            .clone()
            .unwrap_or_else(|| reference.asset().unwrap_or("Custom").to_string());
        let PdfxStandard::X4 = request.standard;
        Ok(ResolvedPdfx {
            profile: PdfxProfile {
                icc: bytes,
                components: read.components,
                output_condition_identifier: condition.clone(),
                info: condition.clone(),
                created: PdfxDate::now(),
            },
            report: PdfxReport {
                standard: request.standard,
                version: PDFX_VERSION.into(),
                output_intent: reference.to_string(),
                output_condition: condition,
                components: read.components,
            },
        })
    }
}

/// Refuse what `pdfx`'s output intent cannot carry on a compiled page `dl`
/// (a spot ink or DeviceCMYK under an RGB output intent), code
/// `pdfx_incompatible` at `/pdfx`, naming the artwork.
pub(crate) fn refuse_incompatible(
    dl: &DisplayList,
    profiles: &IccProfiles,
    pdfx: &ResolvedPdfx,
) -> Result<(), SessionError> {
    match pdfx_content_refusal(dl, profiles, pdfx.profile.components) {
        Some(refusal) => Err(problem(refusal.code(), refusal.message())),
        None => Ok(()),
    }
}
