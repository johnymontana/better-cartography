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

Meaningful drafted regressions cover infinite endpoints/dimensions, a valid large
center, aspect overflow, no scene worker/request publication, no native history/revision
change, rejected package replacement and a truthful fitted-extent adapter failure.
Formatting/diff checks pass; strict Clippy, GPU-required workspace, schema/benchmark/
exact-current-main CI and native app verification remain pending. No build cache has
been seeded during the other engine lane's exclusive build window.
