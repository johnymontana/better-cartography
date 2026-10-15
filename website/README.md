# Better Cartography website

Initial implementation of #655, following [ADR 0013](../docs/adr/0013-website-nextjs-mdx-vercel.md). This is a review build, not a public launch or M2.1 completion.

## Local work

Use Node 22 or newer and npm. From this directory:

```sh
npm ci
npm test
npm run dev
npm run build
npm start
```

The production build includes TypeScript checks. `npm run typecheck` is also available. Copy `.env.example` to `.env.local` for local settings. Next.js telemetry can be disabled with `NEXT_TELEMETRY_DISABLED=1`.

## Content workflow

Create `src/content/posts/<directory>/post.json` and `article.mdx`. Copy the existing metadata shape, use a unique lowercase slug, ISO calendar date, and `status: draft` or `published`. The generator validates metadata and imports only visible posts; it runs before dev/build/typecheck. Restart the dev command after adding a post or changing its metadata. MDX body edits hot-reload.

This version uses JSON metadata next to MDX instead of exported objects inside MDX, so discovery does not execute content. Components `MapFigure` and `ProductStatus` are available in articles. MapFigure requires alt text, dimensions, a caption, and credit. Keep web-ready illustrations under `public/images`; record source/license/permission with each real map. The hero uses AI-generated application concept artwork approved by the owner. It is labeled as a concept, not an app screenshot or evidence of shipped features. See `public/images/README.md` for provenance. The earlier contour study is retained as an unused brand illustration.

Set `PREVIEW_DRAFTS=true` only for local development or an access-protected Vercel preview. Production cannot enable drafts. Future posts require a deployment after their date. Drafts never enter RSS, even on previews. Review MDX as executable code. No public submissions or remote compilation.

The introductory article is adapted from the owner-approved website copy. Its date is an editorial draft date; review before public publication. The workflow article is deliberately unpublished.

## Vercel handoff

1. Connect the existing GitHub repository to a Vercel project; Root Directory `website`, framework Next.js, Node 22+, install `npm ci`, build `npm run build`. Use the committed lockfile. No output-directory override and no static export.
2. Enable Deployment Protection for previews. Drafts can contain nonpublic work; robots directives are not access control. Production must also stay protected until launch approval.
3. Set `SITE_URL` to the verified production HTTPS origin. Keep `SITE_INDEXABLE=false` until public launch review. Configure preview `PREVIEW_DRAFTS=true` only if needed; leave it false in production. No email provider credentials are used yet.
4. Review PR previews at 320px, 390px, 768px and desktop; keyboard, 200%/400% zoom, reduced motion, VoiceOver, mobile Safari, Chromium, Firefox. Validate generated social image and all links.
5. Before publishing, complete #652 privacy/contact/provider review, #653 working signup/confirmation/unsubscribe with separate beta/article choices, and #654 qualified public artifact contract. Replace the explicit unavailable states; never show a successful signup before a real provider accepts it. Add rate limits and spam controls with the provider integration.
6. Measure the #655 transfer/LCP/CLS budgets on the real deployment. Add a tested CSP suitable for Next.js before acceptance; do not copy an untested policy that breaks hydration. Current headers provide framing, MIME, referrer and permission restrictions only.
7. After owner approval, enable production indexing and deploy. Verify canonical origin, RSS, sitemap, robots, download state and signup. Revert a bad release by restoring a previously verified Vercel production deployment; revert source in a follow-up PR to keep Git aligned.

No Vercel project, account, custom domain, public deployment, emails or paid service has been created by this change. The provider decision remains open. No analytics is installed.

## Scope and dependencies

Brand mark/favicon/tokens are copied from the committed `brand/` originals. Update both copies when identity changes; tokens retain their source header. CSS Modules own page composition; native disclosure controls provide FAQ behavior. Radix is the approved option for future complex controls; no unnecessary Radix/Chakra dependency is installed now.

`.github/workflows/website.yml` checks web changes independently on Linux. Existing native merge gates remain unchanged. This PR does not exempt itself from AGENTS.md merge policy and must not auto-close #655 while its acceptance items remain outstanding.
