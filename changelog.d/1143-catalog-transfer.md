Catalog now shows transfer limits and measured progress for eligible files,
AWS terrain tiles, Overture row groups, STAC imagery and feature services.
Stop keeps verified ranges locally when storage is permitted. Resume checks
the reviewed plan and source version. Mutable WFS and OGC service pages
require Start Over from the first page.

Inspect a job with `catalog transfer`. After reviewing the same plan, use
`catalog add --plan … --resume …` or choose `--restart …` for a fresh
download. If interrupted during publication, check the map first. The
transfer report separates received data, reservations, reuse, process peak
memory and final storage. Billing stays unknown without a provider receipt.

When a plan excludes checkpoint storage, Assistant can still verify the
completed Add in the current session. It checks the exact job, source,
layer and map revision. This does not save download data or enable Resume.
