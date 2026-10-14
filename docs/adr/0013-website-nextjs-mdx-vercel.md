# ADR 0013: Next.js and Git-reviewed MDX on Vercel

Status: Accepted by owner, 2026-10-14. Implementation is a reviewable first slice of #655.

## Context

M2.1 expands from a placeholder page to a content-marketing website and blog. The owner selected Vercel and GitHub-hosted MDX, and approved custom branded components with selective Radix use rather than Chakra UI.

## Decision

- Isolate Next.js App Router and TypeScript in `website/`, with its own lockfile and build. Configure Vercel Root Directory to `website`.
- Build static content pages; retain ordinary Next.js deployment for a future server-side signup endpoint. No static-export constraint, database, custom CMS, accounts, or runtime MDX evaluation.
- Store trusted MDX alongside validated JSON metadata. This minor implementation refinement avoids executing article code to discover metadata. Generate a literal import registry at build time; unknown slugs return 404.
- Keep brand colors/fonts/spacing in tokens derived from the approved `brand/tokens.css`. Use CSS Modules for page composition and shared global primitives. Use native HTML where sufficient and Radix only when a complex interactive control is introduced. Do not add an unused UI dependency.
- PR previews are the editorial review workflow. Drafts are excluded from production imports, routes, RSS, and sitemap. Explicit preview mode can render drafts. Future publication requires a deployment after its date; no automatic scheduling initially.
- Keep email subscriber state in a managed provider behind a server-side adapter, with separate beta/article preferences, confirmation and unsubscribe. Provider choice, secrets, abuse controls, and privacy review belong to #652/#653. Do not collect email before these exist.
- Keep binaries in qualified public release storage, separate from website builds. #654 owns the public release manifest and download contract. No private GitHub token or invented download link in client code.
- Default to no analytics and noindex. Production indexing requires an approved origin and explicit opt-in. Vercel Deployment Protection is required for nonpublic previews; noindex alone is insufficient.

## Consequences

A solo founder or coding agent can edit articles through GitHub and inspect deploy previews. Article changes rebuild the site. Custom visual styling remains our responsibility; complex interactions reuse accessible primitives. MDX is trusted code and needs code review. Marketing never implies planned workflows are already available.

## Initial slice and follow-ups

This PR implements the page, journal, RSS, metadata, draft filtering and unavailable signup/download states. It does not close #655: live email integration, final legal/contact text, verified public releases, Vercel configuration, cross-browser/accessibility and performance acceptance remain. The owner has authorized implementation, not public publication or subscriber emails.
