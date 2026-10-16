Local terrain tools now validate generated-vector lineage and current nested VRT
sources through the shared bounded source parser and retain a local-only resolver
through worker preparation. The version 2 agent terrain benchmark defaults to 1024 × 1024 cells,
refuse grids above 2048 × 2048 or 4096 tiles, and support registry cancellation.
