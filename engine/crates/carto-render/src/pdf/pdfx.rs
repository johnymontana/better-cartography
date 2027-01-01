//! PDF/X-4 (#899, ADR 0016): ISO 15930-7:2010, the PDF/X-4 conformance
//! level (not PDF/X-4p: the output profile is always embedded).
//!
//! [`write_pdfx_document`](super::write_pdfx_document) writes what
//! [`write_pdf_document_with`](super::write_pdf_document_with) writes, and:
//!
//! - a `%PDF-1.6` header: PDF/X-4 is based on PDF 1.6;
//! - the catalog's `/OutputIntents`, one `/GTS_PDFX` output intent whose
//!   `/DestOutputProfile` is the embedded ICC profile of the press
//!   ([`PdfxProfile::icc`], `/N` its 3 or 4 components) with its
//!   `/OutputConditionIdentifier`, `/OutputCondition` and `/Info`;
//! - the catalog's `/Metadata`, an uncompressed XMP packet: the PDF/X
//!   version (`pdfxid:GTS_PDFXVersion`), `xmp:CreateDate`,
//!   `xmp:ModifyDate` and `xmp:MetadataDate` (the same instant as the
//!   document information's dates), `dc:title`, `pdf:Producer`,
//!   `pdf:Trapped`, and `xmpMM:DocumentID`, `InstanceID`, `VersionID` and
//!   `RenditionClass`;
//! - the document information's `/GTS_PDFXVersion (PDF/X-4)`, `/Trapped
//!   /False`, `/CreationDate`, `/ModDate` and a `/Title` that is always
//!   there (`Untitled` when the caller gives none);
//! - a trailer `/ID`: an FNV-1a hash of the file's objects (as
//!   `text::subset_tag` hashes a subset), so the same input writes the
//!   same bytes, and the XMP document id is that hash;
//! - a `/Name` in the default optional content configuration;
//! - every colour that is not CMYK or a spot ink in one ICCBased sRGB
//!   colour space ([`srgb_icc`]) instead of DeviceRGB: untagged and RGB
//!   paints, gradients, images, an RGB spot alternate; and transparency
//!   groups that blend in DeviceCMYK under a CMYK output intent (in that
//!   sRGB space under an RGB one). Nothing is converted: an RGB colour
//!   stays the RGB it was, tagged with its profile, so a RIP converts it
//!   to the output condition; spots stay Separations and transparency
//!   stays live (ADR 0016);
//! - no image interpolation.
//!
//! What PDF/X-4 cannot carry is refused before anything is written
//! ([`PdfxRefusal`]): an output profile that is not an output ('prtr')
//! profile of RGB or CMYK, page boxes that do not nest (TrimBox inside
//! BleedBox inside MediaBox), and under an RGB output intent a spot ink or
//! DeviceCMYK (CMYK without a profile of its own, or overprinting CMYK,
//! which #868 writes as DeviceCMYK so that nonzero overprint mode applies).

use std::sync::{Arc, OnceLock};

use carto_core::color::ColorValue;
use carto_core::display_list::DisplayList;
use lcms2::{ColorSpaceSignature, InfoType, Locale, Profile};
use pdf_writer::types::{OutputIntentSubtype, TrappingStatus};
use pdf_writer::writers::Catalog;
use pdf_writer::{Date, Filter, Finish, Name, Ref, TextStr};

use super::color::{Around, each_drawn_paint};
use super::{IccProfiles, PdfPage, PdfPageLayers, Writer};

/// The version the files claim, in the document information and XMP.
pub const PDFX_VERSION: &str = "PDF/X-4";

/// The name of the default optional content configuration.
const OC_CONFIG_NAME: &str = "Layers";

/// An instant in UTC, whole seconds since 1970-01-01T00:00:00Z: the
/// document's creation and modification date.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PdfxDate {
    pub unix_seconds: i64,
}

impl PdfxDate {
    /// Now, from the system clock.
    pub fn now() -> PdfxDate {
        let unix_seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
        PdfxDate { unix_seconds }
    }

    /// `(year, month, day, hour, minute, second)`, proleptic Gregorian (H.
    /// Hinnant's `civil_from_days`), the year clamped to 0..=9999.
    fn civil(self) -> (u16, u8, u8, u8, u8, u8) {
        let days = self.unix_seconds.div_euclid(86_400);
        let secs = self.unix_seconds.rem_euclid(86_400);
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = (yoe + era * 400 + i64::from(month <= 2)).clamp(0, 9999);
        (
            year as u16,
            month as u8,
            day as u8,
            (secs / 3600) as u8,
            (secs % 3600 / 60) as u8,
            (secs % 60) as u8,
        )
    }

    /// The PDF date, `D:YYYYMMDDHHmmSSZ`.
    fn pdf(self) -> Date {
        let (y, mo, d, h, mi, s) = self.civil();
        Date::new(y)
            .month(mo)
            .day(d)
            .hour(h)
            .minute(mi)
            .second(s)
            .utc_offset_hour(0)
            .utc_offset_minute(0)
    }

    /// The same instant as XMP writes it, `YYYY-MM-DDTHH:MM:SSZ`.
    pub fn xmp(self) -> String {
        let (y, mo, d, h, mi, s) = self.civil();
        format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
    }
}

/// What a PDF/X-4 file is written for: the press's output profile and the
/// date the file claims. Made by the session from a validated request
/// (`carto_session::export_presets`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfxProfile {
    /// The output intent's ICC profile, embedded as its
    /// `/DestOutputProfile`: an output ('prtr') profile of CMYK or RGB
    /// ([`read_output_profile`]).
    pub icc: Arc<[u8]>,
    /// Its colour components: 4 for CMYK, 3 for RGB.
    pub components: u8,
    /// `/OutputConditionIdentifier`: the profile's description, or a
    /// registered condition's name.
    pub output_condition_identifier: String,
    /// `/OutputCondition` and `/Info`: what a person reads about it.
    pub info: String,
    /// `/CreationDate` and `/ModDate`, and their XMP equivalents.
    pub created: PdfxDate,
}

/// What an output profile is, read from its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputProfile {
    /// 4 for CMYK, 3 for RGB.
    pub components: u8,
    /// The profile's description tag in English, if it has one.
    pub description: Option<String>,
}

/// Why a PDF/X-4 file cannot be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PdfxRefusal {
    /// The output profile cannot be a PDF/X output intent: not an ICC
    /// profile, not an output ('prtr') profile, or not RGB or CMYK.
    OutputIntent(String),
    /// A page's boxes do not nest: TrimBox inside BleedBox inside MediaBox.
    Boxes { page: usize, why: String },
    /// A spot ink under an RGB output intent: no RGB press has its plate.
    SpotUnderRgb {
        artwork: Option<String>,
        ink: String,
    },
    /// DeviceCMYK under an RGB output intent: it has no meaning there.
    DeviceCmykUnderRgb { artwork: Option<String> },
}

impl PdfxRefusal {
    /// The validation code the session reports it with.
    pub fn code(&self) -> &'static str {
        match self {
            PdfxRefusal::OutputIntent(_) => "pdfx_output_intent",
            PdfxRefusal::Boxes { .. } => "pdfx_boxes",
            PdfxRefusal::SpotUnderRgb { .. } | PdfxRefusal::DeviceCmykUnderRgb { .. } => {
                "pdfx_incompatible"
            }
        }
    }

    /// What a person reads.
    pub fn message(&self) -> String {
        let who = |artwork: &Option<String>| match artwork {
            Some(name) => format!("artwork “{name}”"),
            None => "the page".to_string(),
        };
        match self {
            PdfxRefusal::OutputIntent(why) => format!("the PDF/X-4 output intent {why}"),
            PdfxRefusal::Boxes { page, why } => format!(
                "page {} cannot be PDF/X-4: {why}; PDF/X needs the TrimBox inside the BleedBox \
                 inside the MediaBox",
                page + 1
            ),
            PdfxRefusal::SpotUnderRgb { artwork, ink } => format!(
                "{} paints the spot ink “{ink}”, but the PDF/X-4 output intent is an RGB \
                 profile, which has no plate for it; choose a CMYK output intent, or paint it \
                 in a process colour",
                who(artwork)
            ),
            PdfxRefusal::DeviceCmykUnderRgb { artwork } => format!(
                "{} paints CMYK without a profile of its own (or overprints CMYK, which PDF \
                 writes as DeviceCMYK), but the PDF/X-4 output intent is an RGB profile, so \
                 the CMYK has no colour; choose a CMYK output intent, or read the CMYK in an \
                 ICC profile",
                who(artwork)
            ),
        }
    }
}

/// Whether `icc` can be a PDF/X output intent, and what it is: an ICC
/// profile Little CMS reads, whose device class (header bytes 12 to 16) is
/// 'prtr' (an output profile; a display's 'mntr', such as sRGB, is not),
/// of CMYK or RGB data.
pub fn read_output_profile(icc: &[u8]) -> Result<OutputProfile, PdfxRefusal> {
    let refuse = |why: String| Err(PdfxRefusal::OutputIntent(why));
    let profile = match Profile::new_icc(icc) {
        Ok(p) => p,
        Err(e) => return refuse(format!("is not a valid ICC profile: {e}")),
    };
    let class = icc.get(12..16).unwrap_or_default();
    if class != b"prtr" {
        return refuse(format!(
            "is a “{}” profile, not an output (“prtr”) profile: PDF/X needs the press's \
             characterization, not a display's or an input device's",
            String::from_utf8_lossy(class).trim()
        ));
    }
    let components = match profile.color_space() {
        ColorSpaceSignature::CmykData => 4,
        ColorSpaceSignature::RgbData => 3,
        _ => return refuse("is neither a CMYK nor an RGB profile".into()),
    };
    Ok(OutputProfile {
        components,
        description: profile
            .info(InfoType::Description, Locale::new("en_US"))
            .map(|d| d.trim().to_string())
            .filter(|d| !d.is_empty()),
    })
}

/// The ICC profile of sRGB IEC 61966-2.1 the writer tags RGB with: Little
/// CMS's built-in sRGB as an ICC version 2.1 profile (the version every
/// PDF 1.6 reader takes), its creation date fixed so its bytes never
/// change.
pub fn srgb_icc() -> Arc<[u8]> {
    static SRGB: OnceLock<Arc<[u8]>> = OnceLock::new();
    SRGB.get_or_init(|| {
        let mut profile = Profile::new_srgb();
        profile.set_version(2.1);
        let mut bytes = profile
            .icc()
            .expect("Little CMS writes its own sRGB profile");
        // dateTimeNumber at 24..36: 2000-01-01 00:00:00. The profile ID
        // (84..100) stays zero, so nothing hashes the date.
        if let Some(date) = bytes.get_mut(24..36) {
            date.copy_from_slice(&[0x07, 0xd0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0]);
        }
        bytes.into()
    })
    .clone()
}

/// The first box problem of `page`, if its boxes do not nest.
pub(super) fn box_problem(page: &PdfPage) -> Option<String> {
    let [w, h] = page.size_pt;
    let media = [0.0, 0.0, w, h];
    let finite = |b: &[f64; 4]| b.iter().all(|v| v.is_finite());
    let positive = |b: &[f64; 4]| b[2] > b[0] && b[3] > b[1];
    // A thousandth of a point: what f32 coordinates in the file keep.
    let inside = |inner: &[f64; 4], outer: &[f64; 4]| {
        const EPS: f64 = 1e-3;
        inner[0] >= outer[0] - EPS
            && inner[1] >= outer[1] - EPS
            && inner[2] <= outer[2] + EPS
            && inner[3] <= outer[3] + EPS
    };
    let fmt = |b: &[f64; 4]| format!("[{:.3} {:.3} {:.3} {:.3}]", b[0], b[1], b[2], b[3]);
    if !(finite(&page.trim_box) && finite(&page.bleed_box)) {
        return Some("a box is not finite".into());
    }
    if !positive(&page.trim_box) {
        return Some(format!("its TrimBox {} is empty", fmt(&page.trim_box)));
    }
    if !inside(&page.bleed_box, &media) {
        return Some(format!(
            "its BleedBox {} reaches outside its MediaBox {}",
            fmt(&page.bleed_box),
            fmt(&media)
        ));
    }
    if !inside(&page.trim_box, &page.bleed_box) {
        return Some(format!(
            "its TrimBox {} reaches outside its BleedBox {}",
            fmt(&page.trim_box),
            fmt(&page.bleed_box)
        ));
    }
    None
}

/// What PDF/X-4 refuses in `dl` under an output intent of `components`
/// colour components (see the module documentation): under an RGB one,
/// the first spot ink, else the first paint written as DeviceCMYK (its CMYK
/// without a profile among `profiles`, or overprinting). Nothing under a
/// CMYK one.
pub fn pdfx_content_refusal(
    dl: &DisplayList,
    profiles: &IccProfiles,
    components: u8,
) -> Option<PdfxRefusal> {
    if components != 3 {
        return None;
    }
    let mut spot = None;
    let mut device = None;
    each_drawn_paint(&dl.root, Around::default(), &mut |around, p| {
        let artwork = around.artwork.map(str::to_string);
        match p.tagged.as_deref() {
            Some(ColorValue::Spot { name, .. }) if spot.is_none() => {
                spot = Some(PdfxRefusal::SpotUnderRgb {
                    artwork,
                    ink: name.clone(),
                });
            }
            Some(ColorValue::Cmyk { profile, .. }) if device.is_none() => {
                let icc = profile
                    .as_deref()
                    .is_some_and(|r| profiles.get(r).is_some());
                if p.overprint || !icc {
                    device = Some(PdfxRefusal::DeviceCmykUnderRgb { artwork });
                }
            }
            _ => {}
        }
    });
    spot.or(device)
}

/// What [`write_pdfx_document`](super::write_pdfx_document) refuses in
/// `pages` for `pdfx`: its output profile, then each page's boxes and
/// content, in order.
pub fn pdfx_refusal(
    pages: &[(&DisplayList, PdfPage, PdfPageLayers)],
    profiles: &IccProfiles,
    pdfx: &PdfxProfile,
) -> Option<PdfxRefusal> {
    match read_output_profile(&pdfx.icc) {
        Ok(read) if read.components == pdfx.components => {}
        Ok(read) => {
            return Some(PdfxRefusal::OutputIntent(format!(
                "has {} colour components, not the {} asked for",
                read.components, pdfx.components
            )));
        }
        Err(e) => return Some(e),
    }
    for (i, (dl, page, _)) in pages.iter().enumerate() {
        if let Some(why) = box_problem(page) {
            return Some(PdfxRefusal::Boxes { page: i, why });
        }
        if let Some(refusal) = pdfx_content_refusal(dl, profiles, pdfx.components) {
            return Some(refusal);
        }
    }
    None
}

/// The objects a PDF/X document adds, and the shared sRGB space.
pub(super) struct State {
    pub(super) profile: PdfxProfile,
    /// The output intent's ICC stream.
    intent: Ref,
    /// The XMP metadata stream, written last.
    metadata: Ref,
    /// The sRGB ICC stream and its `[/ICCBased …]` colour space object,
    /// written the first time RGB is used.
    srgb_stream: Option<Ref>,
    srgb_space: Option<Ref>,
}

impl State {
    /// Whether the output intent is CMYK, so groups blend in DeviceCMYK.
    pub(super) fn cmyk(&self) -> bool {
        self.profile.components == 4
    }
}

/// The colour space a transparency group blends in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BlendSpace {
    DeviceRgb,
    DeviceCmyk,
    /// The ICCBased sRGB space of this ICC stream.
    Srgb(Ref),
}

impl BlendSpace {
    pub(super) fn write(self, space: pdf_writer::writers::ColorSpace<'_>) {
        match self {
            BlendSpace::DeviceRgb => space.device_rgb(),
            BlendSpace::DeviceCmyk => space.device_cmyk(),
            BlendSpace::Srgb(stream) => space.icc_based(stream),
        }
    }
}

/// The FNV-1a hash of `bytes` from `basis`.
fn fnv1a(basis: u64, bytes: &[u8]) -> u64 {
    let mut h = basis;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// `text` with XML's five special characters escaped.
fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // XML 1.0 has no other control characters.
            c if c.is_control() && !matches!(c, '\t' | '\n' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

/// The XMP packet of a PDF/X-4 document.
fn xmp(title: &str, date: PdfxDate, uuid: &str) -> String {
    let title = xml_escape(title);
    let date = date.xmp();
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
         <rdf:Description rdf:about=\"\"\n \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\"\n \
         xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\"\n \
         xmlns:pdf=\"http://ns.adobe.com/pdf/1.3/\"\n \
         xmlns:xmpMM=\"http://ns.adobe.com/xap/1.0/mm/\"\n \
         xmlns:pdfxid=\"http://www.npes.org/pdfx/ns/id/\">\n\
         <dc:format>application/pdf</dc:format>\n\
         <dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{title}</rdf:li></rdf:Alt></dc:title>\n\
         <xmp:CreateDate>{date}</xmp:CreateDate>\n\
         <xmp:ModifyDate>{date}</xmp:ModifyDate>\n\
         <xmp:MetadataDate>{date}</xmp:MetadataDate>\n\
         <pdf:Producer>Better Cartography</pdf:Producer>\n\
         <pdf:Trapped>False</pdf:Trapped>\n\
         <xmpMM:DocumentID>uuid:{uuid}</xmpMM:DocumentID>\n\
         <xmpMM:InstanceID>uuid:{uuid}</xmpMM:InstanceID>\n\
         <xmpMM:VersionID>1</xmpMM:VersionID>\n\
         <xmpMM:RenditionClass>default</xmpMM:RenditionClass>\n\
         <pdfxid:GTS_PDFXVersion>{PDFX_VERSION}</pdfxid:GTS_PDFXVersion>\n\
         </rdf:Description>\n\
         </rdf:RDF>\n\
         </x:xmpmeta>\n\
         <?xpacket end=\"w\"?>"
    )
}

impl Writer<'_> {
    /// Start a PDF/X document: allocate its output intent and metadata.
    pub(super) fn begin_pdfx(&mut self, profile: &PdfxProfile) {
        self.pdf.set_version(1, 6);
        let (intent, metadata) = (self.alloc(), self.alloc());
        self.pdfx = Some(State {
            profile: profile.clone(),
            intent,
            metadata,
            srgb_stream: None,
            srgb_space: None,
        });
    }
}

/// The catalog's PDF/X entries: `/Metadata` and `/OutputIntents`.
pub(super) fn write_catalog(c: &mut Catalog<'_>, state: Option<&State>) {
    {
        let Some(state) = state else { return };
        c.metadata(state.metadata);
        let p = &state.profile;
        c.output_intents()
            .push()
            .subtype(OutputIntentSubtype::PDFX)
            .output_condition_identifier(TextStr(&p.output_condition_identifier))
            .output_condition(TextStr(&p.info))
            .info(TextStr(&p.info))
            .dest_output_profile(state.intent);
    }
}

impl Writer<'_> {
    /// The name of the default optional content configuration: PDF/X-4
    /// needs one; a plain PDF has none.
    pub(super) fn oc_config_name(&self) -> Option<&'static str> {
        self.pdfx.as_ref().map(|_| OC_CONFIG_NAME)
    }

    /// The output intent's ICC stream.
    pub(super) fn write_intent_profile(&mut self) {
        let Some(state) = &self.pdfx else { return };
        let (r, n, icc) = (
            state.intent,
            state.profile.components,
            state.profile.icc.clone(),
        );
        let data = self.encode(&icc);
        let mut stream = self.pdf.icc_profile(r, &data);
        // No `/Alternate`: an output profile is never drawn in.
        stream.n(i32::from(n));
        if self.compress {
            stream.filter(Filter::FlateDecode);
        }
        stream.finish();
    }

    /// The ICCBased sRGB stream, written the first time; `None` outside
    /// PDF/X, where RGB is DeviceRGB.
    pub(super) fn srgb_stream(&mut self) -> Option<Ref> {
        let state = self.pdfx.as_ref()?;
        if let Some(r) = state.srgb_stream {
            return Some(r);
        }
        let r = self.alloc();
        let data = self.encode(&srgb_icc());
        let mut stream = self.pdf.icc_profile(r, &data);
        stream.n(3);
        if self.compress {
            stream.filter(Filter::FlateDecode);
        }
        stream.finish();
        if let Some(state) = &mut self.pdfx {
            state.srgb_stream = Some(r);
        }
        Some(r)
    }

    /// The `[/ICCBased …]` sRGB colour space object content streams select
    /// with `cs`; `None` outside PDF/X.
    pub(super) fn srgb_space(&mut self) -> Option<Ref> {
        if let Some(r) = self.pdfx.as_ref()?.srgb_space {
            return Some(r);
        }
        let stream = self.srgb_stream()?;
        let r = self.alloc();
        self.pdf.color_space(r).icc_based(stream);
        if let Some(state) = &mut self.pdfx {
            state.srgb_space = Some(r);
        }
        Some(r)
    }

    /// The space a transparency group on the current page blends in:
    /// DeviceCMYK on a page with tagged paint (#868), DeviceRGB otherwise;
    /// under PDF/X DeviceCMYK for a CMYK output intent, ICCBased sRGB for
    /// an RGB one.
    pub(super) fn blend_space(&mut self) -> BlendSpace {
        if self.mask_colors != super::composite::MaskColor::Rgb {
            return self
                .srgb_stream()
                .map_or(BlendSpace::DeviceRgb, BlendSpace::Srgb);
        }
        match self.pdfx.as_ref().map(State::cmyk) {
            None if self.colors.cmyk_groups => BlendSpace::DeviceCmyk,
            None => BlendSpace::DeviceRgb,
            Some(true) => BlendSpace::DeviceCmyk,
            Some(false) => match self.srgb_stream() {
                Some(stream) => BlendSpace::Srgb(stream),
                None => BlendSpace::DeviceRgb,
            },
        }
    }

    /// The document information of a PDF/X document, then its XMP and its
    /// file identifier; `false` outside PDF/X, where the caller writes the
    /// plain information.
    pub(super) fn finish_pdfx(&mut self, title: Option<&str>) -> bool {
        let Some(state) = &self.pdfx else {
            return false;
        };
        let (metadata, created) = (state.metadata, state.profile.created);
        let title = title.filter(|t| !t.is_empty()).unwrap_or("Untitled");
        let info = self.alloc();
        {
            let mut doc = self.pdf.document_info(info);
            doc.producer(TextStr("Better Cartography"));
            doc.title(TextStr(title));
            doc.creation_date(created.pdf());
            doc.modified_date(created.pdf());
            doc.trapped(TrappingStatus::NotTrapped);
            doc.pair(Name(b"GTS_PDFXVersion"), TextStr(PDFX_VERSION));
            doc.finish();
        }
        // Everything written so far, the information included, names the
        // file: the same input gives the same identifier.
        let body = self.pdf.as_bytes();
        let id: Vec<u8> = [
            fnv1a(0xcbf2_9ce4_8422_2325, body),
            fnv1a(0x6c62_272e_07bb_0142, body),
        ]
        .iter()
        .flat_map(|h| h.to_be_bytes())
        .collect();
        let hex: String = id.iter().map(|b| format!("{b:02x}")).collect();
        let uuid = format!(
            "{}-{}-{}-{}-{}",
            &hex[0..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..32]
        );
        let packet = xmp(title, created, &uuid);
        self.pdf.metadata(metadata, packet.as_bytes());
        self.pdf.set_file_id((id.clone(), id));
        true
    }
}

#[cfg(test)]
#[path = "pdfx_tests.rs"]
mod tests;
