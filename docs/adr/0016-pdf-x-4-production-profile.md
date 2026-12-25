# 0016. PDF/X-4 as the production PDF profile

Status: accepted
Date: 2026-11-01

## Context

M5's print path (#381, slice #899) needs a PDF a press accepts without a conversion step that
Better Cartography cannot see. The PDF writer (#848, owner decision D-4: `pdf-writer`, not Skia's
PDF backend) already writes vector paths, embedded subset fonts (#857), transparency groups,
shadings and tiling patterns (#875), ICCBased CMYK, Separations and overprint (#868), and optional
content per map frame layer (#863). The document has a working CMYK profile from its assets
(#860). What is missing is a named, tested output profile: an output intent, the metadata and
identification a PDF/X consumer reads, consistent page boxes, and refusal of what that profile
cannot carry, before any file is written. #381 asks for PDF/X-4 as the first production target,
"a tested output mode, not a filename or unchecked metadata flag".

## Decision

**Standard.** The production profile is **PDF/X-4 as defined by ISO 15930-7:2010** (the
"PDF/X-4" conformance level, PDF 1.6 based). Not PDF/X-4p: the output intent's ICC profile is
always embedded, never referenced. Not PDF/X-1a or PDF/X-3: they forbid live transparency and
optional content, which the writer keeps. Other PDF/X levels, and PDF/X-4 as revised by later
editions of ISO 15930-7, need their own ADR row and evidence.

**Output intent.** One `/GTS_PDFX` output intent whose `/DestOutputProfile` is the embedded ICC
profile of the press: the document's working CMYK profile (#860) by default, or an ICC asset
named for the export (`output_intent: asset:<name>.icc`). It must be an ICC profile Little CMS
reads, of device class `prtr` (header bytes 12–16) and of CMYK or RGB data. `builtin:srgb` is a
display (`mntr`) profile and is refused. `/OutputConditionIdentifier`, `/OutputCondition` and
`/Info` carry the profile's description. No `/RegistryName` is written: a registered condition
(FOGRA39 and the like) is the owner's choice of licensed profile (D-1), not something the engine
asserts.

**Colour policy.** Nothing is converted. CMYK stays CMYK (ICCBased in the profile it is read in,
DeviceCMYK without one, which the output intent defines), spot inks stay Separations, and an RGB
colour (untagged paint, gradients, images, an RGB spot alternate) stays the RGB it was, written
in one ICCBased sRGB colour space instead of DeviceRGB so a RIP converts it with a known source
profile. Transparency stays live: groups keep their opacity, blend modes and soft masks, and
under a CMYK output intent every page and form transparency group blends in DeviceCMYK (in sRGB
under an RGB one). Image interpolation is off.

**Refusals, before any job or file.** At `/pdfx`, code `pdfx_output_intent`: no output intent, a
reference that does not resolve, or a profile that is not a `prtr` CMYK or RGB profile. Code
`pdfx_incompatible`: PDF/X asked of a PNG or SVG, or under an RGB output intent a spot ink or
DeviceCMYK (CMYK without a profile, or overprinting CMYK, which #868 writes as DeviceCMYK so that
nonzero overprint mode applies), naming the artwork and, for several pages, the page. The writer
also refuses page boxes that do not nest (TrimBox ⊆ BleedBox ⊆ MediaBox). Fonts follow the
writer's policy: every font embedded, or refused naming it (#857); PDF/X allows #862's
outline-all policy and the embed policy, never an unembedded font.

**Identification.** Header `%PDF-1.6`; document information with `/GTS_PDFXVersion (PDF/X-4)`,
`/Trapped /False`, `/Title` (always present), `/CreationDate` and `/ModDate`; an uncompressed XMP
packet with the same values (`pdfxid:GTS_PDFXVersion`, `xmp:CreateDate`, `xmp:ModifyDate`,
`dc:title`, `pdf:Trapped`) and `xmpMM:DocumentID`, `InstanceID`, `VersionID` and
`RenditionClass`; a trailer `/ID` that is an FNV-1a hash of the file's objects. The default
optional content configuration is named. The export's date is the only input that changes
between two exports of the same document; the same date gives the same bytes.

**Where.** The writer is `carto_render::pdf::write_pdfx_document` (`pdf/pdfx.rs`); the plain
`write_pdf_document_with` writes the same bytes as before. The session resolves a `PdfxRequest`
in `carto_session::export_presets` (validated options only; a stored preset is #903) and exposes
`Session::export_page_pdfx` and `export_pages_pdfx`, the `pdfx` and `output_intent` arguments of
`export.page.run` and `export.pages.run`, and `carto page export --pdfx x4 [--output-intent
asset:<name>.icc]`.

**Evidence.** D-2: the owner validates with callas pdfToolbox's PDF/X-4 profile on his Mac;
veraPDF is used, if at all, for structural PDF checks only and has no PDF/X-4 profile, so its
report is never PDF/X conformance. In the repository the gate is the internal checklist in the
appendix (`carto_testkit::pdfx`, over `qpdf --json`), run by the tests on synthetic fixtures (D-3)
and on any file with `cargo run -p carto-testkit --features pdfx --example pdfx_check -- x.pdf`.
Passing it is not a PDF/X conformance claim. Print-shop qualification (#381) stays open.

### Independent report workflow

On the licensed Mac, use pdfToolbox CLI 15 or later and a reviewed, check-only PDF/X-4
profile exported as a `.kfpx`. Install qpdf to check the inputs. Pin the exact executable
and profile with `shasum -a 256` and record the complete trimmed output of
`pdfToolbox --version` in a private JSON file. Use the profile's stable error trigger IDs
or unique custom check IDs for a missing output intent, a TrimBox outside the BleedBox
and a missing embedded font respectively. Review the three IDs against the profile before
running. Never derive them from the output being graded.

```json
{
  "version": "<exact version output>",
  "binary_sha256": "<executable sha256>",
  "profile_sha256": "<profile sha256>",
  "error_ids": {
    "X4-07": "<output intent ID>",
    "X4-08": "<page box ID>",
    "X4-09": "<embedding ID>"
  }
}
```

```sh
scripts/validate-pdfx.sh --tool "$PDFTOOLBOX" --profile "$CHECK_PDFX4" \
  --lock "$PDFX_LOCK" --out "$HOME/pdfx-review-$(date +%s)"
```

The default input is `testdata/m5/pdfx/*.pdf` when that directory exists. Otherwise the
script generates the corpus in the new private output directory. It uses the production
writer's A4 spot, transparency, embedded type and layer recipe in `pdfx_tests.rs` with
3 mm bleed, compressed and uncompressed. Three same-length mutations each fail just one
internal clause. To inspect these inputs first, use `--generate-only NEW_DIRECTORY`, then
`--corpus DIRECTORY` on the independent run. Keep generated PDFs outside the committed seed
pack. They embed Mac profiles and fonts.

Exit 0 requires two clean reports and all three matching negative controls. Exit 1 means
a mismatch. Exit 2 means unqualified, including generation alone, missing tools, failed
licensing, changed pins and missing reports. Inspect `index.json` for input and report
hashes, the pins, return codes and error IDs. Retain the original reports privately.
The [JSON v2 reports](https://help.callassoftware.com/m/pdftoolbox/l/1799213-json-report-similar-to-xml-report)
can contain license information and paths. Check any shared evidence for private data.
See the [report options](https://help.callassoftware.com/m/pdftoolbox/l/660095-creating-a-report-using-profiles)
and [profile return codes](https://help.callassoftware.com/m/pdftoolbox/l/658832-results-return-codes-error-codes-and-reason-codes).

## Alternatives considered

- PDF/X-1a or PDF/X-3 — flatten transparency and drop optional content; the maps rely on both.
- PDF/X-4p — the output profile referenced by name only; a press that lacks it cannot check the
  file, and the engine cannot verify that the name means the profile the document shows.
- Converting RGB to the output CMYK at export — silent and irreversible, hides gamut problems from
  the person checking proofs, and needs a rendering-intent decision per object; a RIP does it with
  the sRGB source profile the file now carries.
- DeviceRGB under a CMYK output intent — not allowed by PDF/X-4.
- Skia's PDF backend with a PDF/X flag — D-4 chose `pdf-writer`; Skia writes no output intent.
- veraPDF as the gate — it validates PDF/A and PDF/UA, not PDF/X-4.

## Consequences

- A tester exports a press-ready PDF from the CLI and the capability rows; the app's preset UI is
  #903 and the export sheet #901.
- RGB in a PDF/X file is ICCBased sRGB, so a PDF/X file is larger by one sRGB profile (about 3 KB)
  and transparency blends in CMYK under a CMYK intent: on screen it can differ slightly from the
  plain PDF, which blends RGB-only pages in RGB.
- A missing working CMYK profile is a refusal, not a default: the press's profile is the user's
  choice (D-1); no profile is committed to the repository.
- Clause numbers of ISO 15930-7:2010 in the appendix are marked unverified until someone with the
  standard's text checks them; the requirements themselves are what the writer does and the
  checklist tests.

## Appendix: requirement checklist

Each row is one requirement the writer meets and `carto_testkit::pdfx` checks, by id. "ISO
32000-1" cites the PDF 1.7 standard's section defining the structure (PDF/X-4 restricts PDF 1.6,
whose structures ISO 32000-1 carries over). The ISO 15930-7:2010 clause of each requirement is
**unverified**: the standard's text was not available when this was written, so no clause number
is given rather than guessing one.

| Id | Requirement | ISO 15930-7:2010 | ISO 32000-1 | Broken fixture |
|----|-------------|------------------|-------------|----------------|
| X4-01 | File header PDF 1.6 or earlier | unverified | 7.5.2 | — |
| X4-02 | Not encrypted | unverified | 7.6 | — |
| X4-03 | Trailer `/ID`, two strings | unverified | 14.4 | — |
| X4-04 | Document information: `/GTS_PDFXVersion` `PDF/X-4`, `/Title`, `/CreationDate`, `/ModDate`, `/Trapped` `/True` or `/False` | unverified | 14.3.3 | — |
| X4-05 | Catalog `/Metadata`: uncompressed XMP with `pdfxid:GTS_PDFXVersion` `PDF/X-4`, `xmp:CreateDate`, `xmp:ModifyDate`, `dc:title`, `pdf:Trapped`, `xmpMM:DocumentID`, `VersionID`, `RenditionClass` | unverified | 14.3.2 | — |
| X4-06 | Document information and XMP agree (dates, title, trapping) | unverified | 14.3.2 | — |
| X4-07 | One `/GTS_PDFX` output intent: `/OutputConditionIdentifier`, embedded `/DestOutputProfile` of class `prtr`, CMYK or RGB, `/N` matching | unverified | 14.11.5 | no output intent |
| X4-08 | Every page: `/MediaBox` and `/TrimBox` (no `/ArtBox` beside it); TrimBox ⊆ BleedBox ⊆ MediaBox | unverified | 14.11.2 | TrimBox outside BleedBox |
| X4-09 | Every font program embedded | unverified | 9.9 | unembedded font |
| X4-10 | No device colour the output intent does not define: no DeviceRGB under CMYK; no DeviceCMYK, Separation or DeviceN under RGB (device operators `rg`, `RG`, `k`, `K` included) | unverified | 8.6.4, 8.6.6 | — |
| X4-11 | Every optional content configuration has `/Name`, none has `/AS` | unverified | 8.11.4.3 | — |
| X4-12 | No image with `/Interpolate true` | unverified | 8.9.5 | — |

The broken fixtures are built in the test from the valid fixture's uncompressed output by
same-length byte patches (`/OutputIntents` → `/XutputIntents`, `/FontFile` → `/XontFile`, the
TrimBox's last number made all nines) and fail exactly the row named.

Not checked by the checklist, met by construction and left to pdfToolbox: no transfer functions,
halftones, OPI, PostScript XObjects, JavaScript, actions or annotations in the trim box (the writer
writes none); the ICC profile versions a PDF 1.6 reader accepts (the sRGB profile is written as ICC
2.1); the output profile's own validity beyond Little CMS reading it.
