# Print preflight fixture

Run `python3 testdata/preflight/fixture.py /tmp/broken.bcarto` to generate the package, then `carto preflight /tmp/broken.bcarto --profile pdfx4 --output-intent asset:test-rgb-press.icc --json`. The package has a 400 × 300 pt sheet, a blank verso, one original 32 × 16 px grayscale gradient and one deliberately absent image. Its fonts assume the standard macOS installation. The fixture uses the engine’s Little CMS dependency to generate a synthetic printer-class RGB profile. The explicit RGB output intent exercises the same spot-ink restriction as PDF/X export. Omitting that override instead reports a document-level missing press profile.

The page UUID ends in `0064`. The artwork UUID suffixes identify the seven independent cases.

| Code | Target | Evidence |
|---|---|---|
| BLEED-01 | Page 0064 | Footer 0001 reaches the bottom trim edge at y = 300 pt. Page bleed is 0 pt. |
| FONT-01 | 0002 | The title requests the fictional Aventa Next family. |
| TXT-01 | 0003 | Three 12 pt lines in a 15 pt box. |
| IMG-02 | 0004 | 32 × 16 source pixels in 32 × 16 pt, or 72 ppi. |
| CLR-01 | 0005 | Reflex Blue spot under an RGB output intent. |
| ASSET-01 | 0006 | The referenced unavailable.png is absent. |
| ATTR-01 | 0007 | The stored credit remains after its source was removed. |

The generated package contains synthetic test inputs distributed under the repository's Apache-2.0 license.
