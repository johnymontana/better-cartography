# Website foundation — implementation evidence

2026-10-14. Scope: #655 first slice and owner-approved website/blog architecture.
Base: `25c0d7e8a14665f10e7f7b4fd5aa21913c6d556a`.

## Executed

- Installed the isolated website dependencies and committed npm lockfile.
- `npm test`: 3 passing tests covering publication dates/draft exclusion, production draft denial, metadata validation and XML escaping.
- `npm run build`: successful Next.js 16.4.1 production build, including TypeScript and static generation.
- `npm run typecheck`: passed.
- Inspected generated HTML/feed/files: homepage anchors and copy present; noindex present; draft absent from blog index, RSS, generated route; expected public routes rendered. Homepage HTML gzip 6,439 bytes, not an overall page transfer measurement.

## Not executed / retained gates

- Git transport could not authenticate; source was prepared in an isolated directory and committed through the authenticated GitHub connector against the base tree. No app source changes.
- Browser automation was unavailable in this managed environment. No visual screenshot, Safari/Firefox, VoiceOver, keyboard, reflow, or measured LCP/CLS claim is made.
- No Vercel connection/deployment, custom domain, production indexing, live signup, email, or app binary release.
- Native CI was not run: this Linux environment has no configured app checkout or Mac toolchain. Keep the PR draft and apply the existing AGENTS.md exact-current-main merge gate before merge. Web-only CI is added without weakening existing checks.
- Signup is an honest unavailable state with no form or storage. Download is an honest unavailable state with no private artifact links. Privacy content is a development disclosure awaiting #652. #653/#654 and #655 integration/acceptance remain open.
- Content is adapted from owner-approved copy. Review the introductory journal article before public publication. The original contour artwork is explicitly an illustration, not a screenshot or measured map.

## 2026-10-15 hero update

Replaced the hero contour study with owner-approved application concept artwork. Added 560px and 1120px WebP sources, descriptive concept alt text, a live HTML development caption and uncropped mobile layout. Production build and TypeScript passed. Generated HTML references both responsive assets and the concept caption, and no longer references the old hero SVG. Image sizes: {'application-concept-1120.webp': 106910, 'application-concept-560.webp': 37676}. Browser screenshot/accessibility gates remain unverified.

## 2026-10-15 workflow feature sections

Added catalog acquisition, AI-assisted geoprocessing and detailed vector-editing concept stories, each with a high-detail AI-generated application mockup, benefits, a user/assistant conversation, and a live concept disclosure. Imagery is illustrative, not evidence of real geography or processing results.

Production build (including TypeScript) passed. Parsed generated HTML inspection passed for three section anchors, three lazy-loaded images with alt text and responsive sources, all six asset references, concept caption and native disclosure controls. Initial raw string-count assertion failed because Next.js also serializes text in its hydration payload; corrected to inspect rendered HTML elements. Browser/VoiceOver/performance verification remains pending. 1600px images total 648,204 bytes; 800px variants total 222,940 bytes.
