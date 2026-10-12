# 0005. Neural relief shading trained on an in-house dataset

Status: accepted
Date: 2026-10-08

## Current release amendment — 2026-10-12

The owner-approved M2 disposition ([#40](https://github.com/johnymontana/better-cartography/issues/40))
and [ADR 0011](0011-approved-release-baseline.md) amend the original schedule below:

- Algorithmic editable terrain is the required shipping baseline. Neural dataset,
  curation, training and neural acceptance work are deferred to optional
  [milestone 10](https://github.com/johnymontana/better-cartography/milestone/10);
  they are not M2 or 1.0 prerequisites.
- Resumption requires an explicit owner go decision, licensed/provenance-checked
  inputs and a bounded research budget. The initial shared cap recorded in [#40](https://github.com/johnymontana/better-cartography/issues/40) is
  ten founder workdays unless expanded. No training purchase or cloud spend is
  authorized by this plan.
- Any future candidate needs held-out evaluation and blind comparison with the
  best algorithmic baseline. Customer edits are not implicitly training consent.
  A research result does not waive required terrain or release qualification.

The original research rationale below is retained; its M2 curation requirement and
end-of-M2 neural shipping decision are superseded.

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
