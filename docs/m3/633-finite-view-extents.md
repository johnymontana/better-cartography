# Finite shared view extents

Bbox::is_valid previously accepted infinite endpoints and finite endpoints whose
subtraction overflowed. All four endpoints and both positive dimensions must now be
finite. Center calculation avoids overflowing the sum of valid large endpoints.
Aspect fitting remains shared; callers reject any unrepresentable fitted output.

Native view preparation and project storage/replacement reject invalid view extents
before mutation. Scene/cache entry points reject invalid viewports before starting a
worker or allocating/querying a scene. Raster export and terrain-map layout reject an
overflowing fitted footprint before preparation. Normal finite extents retain existing
fit/history behavior. The CRS catalog's antimeridian bounds retain their independent
longitude-span representation; they are not passed through the map/view predicate.

Independent review prompted a point-only zoom regression test and caught a first-import
padding escape. The first full workspace run showed that raw data bounds already
dropped zero-size points before fitting. Finite nondecreasing geometry bounds now
remain distinct from usable positive-size views. Point-only data keeps the current
finite view dimensions around its point;
when changing CRS it uses that projection's actual world bounds as the reference,
instead of carrying dimensions in the previous CRS's units. First vector/raster imports
also validate the padded bounds before publishing SetView; an unrepresentable padded
footprint keeps the existing view. Tests cover actual point import/zoom/Undo/projection
and a prepared raster whose finite bounds overflow only when padded.
Invalid source/combined dimensions report a failure before view/history mutation
instead of being omitted as though the map contained no data.

Regressions cover infinite endpoints/dimensions, a valid large
center, aspect overflow, no scene worker/request publication, no native history/revision
change, rejected package replacement and a truthful fitted-extent adapter failure.
On the accepted-main baseline `25c0d7e8`, formatting/diff checks, strict workspace
Clippy, schema receipt check, deployment and local-only guards pass. GPU-required
`cargo test --workspace` passed 1,763 workspace tests plus the isolated subprocess
test, with eight ignored tests; all 36 rendering goldens passed. Final logs are
`/tmp/bcarto-633-clippy-qualified.log`, `/tmp/bcarto-633-workspace-final.log` and
`/tmp/bcarto-633-schema.log`. The earlier full run's failing point test is retained at
`/tmp/bcarto-633-workspace.log`; its corrected focused run passed before the full rerun.
Independent review confirmed the finite geometry/view distinction and padding fixes.

The native staging foundation (#675) moves vector publication into a separate module.
Integration must port the first-vector padding guard to that actual path and rerun
mandatory gates on the aligned source. Benchmark budgets, exact-current-main train
and running-app verification remain pending. An immutable helper-seeded cache was used;
no live Cargo target was shared.
