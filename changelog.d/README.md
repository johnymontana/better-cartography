# Changelog fragments

Each pull request adds one file here, `<issue>-<slug>.md`, holding its `CHANGELOG.md`
entry (one or two lines, the same wording that would go under `[Unreleased]`, ending
with the issue reference). Editing `CHANGELOG.md` directly from several branches makes
every pull request conflict with every other one at the same insertion point, which
defeats CI trains (`scripts/local-ci.sh A B C`). The fragments are folded into
`CHANGELOG.md` when a release or status document is prepared, then deleted.
