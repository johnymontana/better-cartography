# Better Cartography identity assets — v0.1

Issue #649. Implements the approved D + G direction and combined website mockup.
This is the first production-format asset candidate, not final logo acceptance.
The founder explicitly added macOS app icons on 2026-10-14, superseding the original
issue's exclusion of app-icon design. No app bundle or native source is changed.

## Recommendation and files

Use the **contour ridge** as the primary symbol. It carries the landform/contour idea
from the approved mockup into original editable vector geometry. The two alternative
studies (`study-contour.svg`, `study-fold.svg`) are options for review, not additional
brands. Review `assets/identity-review.svg` and the packaged `macos/icon-review.png`.

- `assets/mark-{ink,reversed,black}.svg`: main symbol; use at 48px wide or above.
- `assets/mark-small.svg`: simplified two-line symbol for 16–32px uses.
- `assets/lockup-{ink,reversed,black}.svg`: horizontal symbol and outlined wordmark.
- `assets/wordmark-{ink,reversed,black}.svg`: wordmark only; paths need no installed font.
- `assets/mark-square.svg`: square source; `mark-512.png` is its transparent raster export.
- `assets/favicon.svg`, `favicon.ico`, `favicon-512.png`: browser identity.
- `assets/social-template.svg` and PNG: 1200×630 editable social template. Copy remains
  subject to website content review. This template uses system text, unlike outlined logos.
- `tokens.css`: color, type, spacing, focus, control and reduced-motion rules.
- `components.html`: static component specimen; inputs submit/store nothing.
- `macos/`: legacy flat icon set, ICNS, appearance studies and separate Composer layers.
- `source/`: original generator, editable wordmark, font provenance/license and validators.
- `validation.json`: executed checks and outstanding platform checks.

Raster/ICO/ICNS exports are in `exports/better-cartography-assets-v0.1.zip`, with the
same `brand/` directory layout. Extract at the repository root to populate all exports
including `macos/AppIcon.appiconset`. The Git source retains vector masters, scripts,
tokens and guide; the ZIP retains binary exports. No fonts are bundled.

## Usage

The minimum horizontal lockup width is 300 CSS px. Below that use the symbol with a
nearby accessible product name, or use the wordmark alone at >=220px. Do not force the
full wordmark into a favicon. Maintain at least one quarter of the symbol width as
clear space outside visible artwork. Use the ink version on paper/white and reversed
paper artwork on ink/teal. Do not stretch, rotate, add shadows, thicken paths arbitrarily,
place over busy map detail, or recolor individual contour strokes.

For HTML images use `alt="Better Cartography"` for standalone branding and `alt=""`
when adjacent text already names the product. Decorative map art must not be the only
carrier of information. The app icon never contains the long wordmark.

## Palette and typography

| Role | Value | Usage |
|---|---|---|
| Paper | #F4F0E6 | Main reading surface |
| Ink | #253D40 | Text, primary dark surface and logo |
| Teal | #287178 | Buttons and underlined links |
| Sage | #A8B9A2 | Decorative map color only |
| Sand | #CBB486 | Decorative map color only |
| Muted ink | #526668 | Secondary text |
| Border | #758781 | Visible input/card boundary |
| Error | #963D35 | Error text plus an explicit message |
| Success | #32613F | Success text plus explicit confirmation |
| Focus | #145E95 | Focus ring on light surface, with a 4px offset |

See validation.json for measured WCAG contrast ratios. Sage and sand are not body-text
or status colors. The focus recipe is for light surfaces; do not reuse it unchanged on
dark panels. This is pairwise contrast evidence, not a claim of complete accessibility.

Display text uses locally available Georgia/Times/serif; UI uses the platform system
sans-serif. No downloaded web fonts or font tracking. The fixed outlined wordmark uses
DejaVu Serif 2.37 from the local distribution; its exact hash and notice are in source/.
Its appearance is independent of visitor font availability. The original AI mockup did
not identify a reproducible typeface: this is a deliberate, reviewable interpretation,
not a claim that the generated lettering has been reproduced exactly.

## macOS app icon delivery

Recommended default: paper contour ridge on teal. Paper and dark studies are included
for review. The native app is unchanged. The user request covers icon assets; integration
into app/project.yml/assets and installed-app verification are a later reviewed change.

1. Legacy flat assets: `AppIcon.appiconset` contains ten mac slots (16, 32, 128, 256,
   512 points at 1x/2x), optically simplified <=32px. `BetterCartography.icns` contains
   PNG representations from 16 through 1024px. The flat SVG/PNGs have a deliberate
   96px inset silhouette on a 1024px canvas; they are not Composer layer inputs.
2. Modern source: import `composer-background-teal.svg` and
   `composer-foreground-teal.svg` onto a 1024×1024 Mac canvas in Icon Composer.
   The background is full square; let the system apply its mask. Layers have no baked
   shadows, glass effects or text. Other palette pairs are supplied for experimentation.
3. In Icon Composer, preview default/dark/clear/tinted appearances against light/dark
   wallpapers. Adjust the foreground's opacity/material behavior for legibility. Export
   the actual native `.icon` document only from Icon Composer; none is fabricated here.
4. On a Mac, compile the legacy asset catalog with Xcode or integrate the Composer
   document, then inspect Finder, Dock and app switcher at normal/Retina scales. Check
   silhouette alignment alongside system icons. Approve the final icon before integration.

Apple references consulted 2026-10-14:
- https://developer.apple.com/design/human-interface-guidelines/app-icons/
- https://developer.apple.com/documentation/xcode/creating-your-app-icon-using-icon-composer
- https://developer.apple.com/documentation/xcode/configuring-your-app-icon

The delivered appearance studies are not a complete native appearance configuration.
Neither Icon Composer nor Xcode is available in this Linux environment; no native
compilation, Dock check or Apple acceptance is claimed.

## Reproduction and provenance

From repository root with Python, fontTools, Pillow and Inkscape available:

```sh
python brand/source/generate.py --font /path/to/DejaVuSerif.ttf
python brand/source/export.py
python brand/source/validate.py
```

For export review-sheet labels, export.py uses the Linux DejaVu Sans path. Supply that
font at the documented path or adjust only the review-label font path on another OS.
Use the exact font hash in source/font-provenance.json for identical wordmark geometry.
No font file is redistributed. Source linework is original code authored for this
project. It develops the approved generated mockup's concept without tracing its pixels.
Source map artwork, Swiss/NPS marks and app screenshots are not included. Project
licensing governs original artwork; the font-derived outlines retain the font notice.

## Acceptance remaining

Founder selection of the refined logo, native icon appearance review, browser/VoiceOver
specimen checks and repository merge CI remain open. No issue is closed by producing
these files. This asset PR must not be merged ahead of its brand-foundation dependency.
