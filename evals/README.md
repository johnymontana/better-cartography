# Agent evals

Task files in `tasks/` describe a prompt, a fixture project and assertions.
`carto eval --provider <name>` (M3) runs them headless; CI gates on the
bundled model's pass rate. See `tasks/001-import-and-style.yaml` for the shape.
