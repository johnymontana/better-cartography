# Skills

Cartography playbooks the agent reads on demand through its `read_skill` tool.
Each file is Markdown with front matter:

```markdown
---
name: projection-selection
description: Choose a map projection from the extent and the map's purpose.
triggers: [projection, CRS, distortion, "which projection"]
---
```

Keep each skill short (under ~150 lines), concrete and opinionated. Examples
should reference tool calls the agent can actually make.
