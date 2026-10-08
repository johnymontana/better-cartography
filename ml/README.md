# ml — relief shading model

Training code for the neural relief shading node (ADR 0005). Python; PyTorch
for training; `coremltools` for conversion; the resulting `.mlpackage` is
loaded by the app's Core ML runner.

- `docs/data-generation-design.md` — how the training dataset is built.
- `data/` (gitignored) — generated tiles.
- `train/`, `export/` — to be written in M2.
