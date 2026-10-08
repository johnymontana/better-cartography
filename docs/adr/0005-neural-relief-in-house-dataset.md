# 0005. Neural relief shading trained on an in-house dataset

Status: accepted
Date: 2026-10-08

## Context

Eduard's distinctive shading comes from a U-Net trained on swisstopo's
hand-made relief shadings (Jenny et al. 2020). Those shadings are not
confirmed to be openly licensed, and Eduard's model is not available.

## Decision

Train our own U-Net (same architecture family) on a dataset we build: (1)
algorithmic ground truth from the M2 pipeline over open DEMs with per-region
parameter curation; (2) cartographer edits made inside the app, so every
reviewed tile becomes a training target; (3) openly licensed cantonal relief
rasters where terms allow. The model ships in 1.0 only if it wins or ties a
blind review against the best algorithmic result at the end of M2.

## Alternatives considered

- Request swisstopo's manual shadings — possible, but a licensing dependency
  on the critical path.
- No NN shading in 1.0 — safe, but gives up the differentiator entirely.

## Consequences

- The algorithmic pipeline is the shipping baseline either way.
- The app needs curation tooling (M2) and an export of corrected tiles to
  `ml/`.
- Honest expectation: the model distils our own pipeline plus human edits;
  hand-drawn character grows with the edited corpus.
