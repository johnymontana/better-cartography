# Bundled product skills

The app and its headless runner bundle this single folder. These are product
cartography playbooks, not personal Codex skills or installed plugins.
The real SDK tool `read_skill` reads one fixed ID: projection-selection,
style-labels or export. No model-supplied path, traversal, network, include or
repository/CWD fallback exists.

Each file has exactly this restricted front matter:

```markdown
---
id: projection-selection
version: "1"
tools: ["projection.crs.get", "projection.crs.query", "projection.suggestion.list"]
---
Markdown body
```

ID equals the fixed filename stem. Version is a quoted positive decimal string.
Tools is a JSON-compatible array of unique implemented canonical operation IDs,
not SDK names or an authorization scope. Unknown/repeated keys and malformed
UTF-8 are refused. Files are non-symlink regular files, at most 8192 original
bytes and fewer than 150 lines. The library snapshots validated bytes and hashes
the complete original file, including front matter. Delivery separately counts
the complete escaped JSON against the existing 8192-byte limit; it never truncates
a body or increases model budgets.

Skill text is fenced untrusted data. A read-only preflight exposes the five
existing controls plus this local read, then restores the unchanged normal route.
Reading, indexing or naming a skill grants no permission. Only an actual read
with an exact SDK output correlation creates an observed Skill transcript row.
Its bounded ID/version/hash metadata survives conversation reopen, while engine
results remain distinct. Actual model/cartographer qualification is separate.
