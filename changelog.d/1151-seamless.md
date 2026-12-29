USGS Seamless 1 m now has its own limited-coverage entry under Elevation.
Choose Show source footprints to inspect survey inputs, blends, filled
cells and coarser backfill. The Source inspector keeps this evidence
available offline. Missing evidence means unknown quality. Grid spacing
alone cannot establish accuracy.

Use `catalog 3dep query` or `catalog 3dep add` with `--dataset usgs.3dep-s1m`.
After saving, `catalog 3dep cell <package> <layer-id> <west> <south>`
reports a cell's source at the supplied integral EPSG:6350 metre edges.
