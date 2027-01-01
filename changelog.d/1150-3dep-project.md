Catalog can add a one-metre USGS 3DEP bare-earth survey in its native
NAD83 UTM grid. Find surveys lists project IDs, reported dates, vertical
reference and missing tiles. Choose a project to review overlap and the
six-metre border. Add checks the requested pixels and keeps NoData gaps.
The 1/3 arc-second product remains a separate choice.

Use `catalog 3dep query` and `catalog 3dep add` with
`--dataset usgs.3dep-1m --project-id <ID> --utm-zone <ZONE>`.
Omit the project and zone to list choices. For a paused job, repeat the
same selection with `--resume <JOB_ID>` to reuse verified byte ranges.
