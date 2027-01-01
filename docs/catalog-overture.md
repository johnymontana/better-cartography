# Overture district imports

Select one polygon in the map's attribute table. Open **Catalog → Overture →
Buildings** and choose **Selected polygon** as the area. Keep whole intersecting
features or choose **Clip** to cut their geometry to the polygon.

Choose **Outlines Only** to keep the feature ID and geometry. Additional
checkboxes request individual attributes. The release and transfer limits
belong to this plan. Changing fields, batches or area requires a new plan.
Preview tiles are for inspection only. **Add to Map** reads the GeoParquet
source and adds one editable layer.

## Read the estimate

Planning uses the bundled index and sends nothing. For Buildings it shows
the metadata size of intersecting parts and the measured mean compressed
size per row group with the chosen columns. An area can touch many groups.
The total stays unknown until Add reads their footers.

- Select fewer fields or a smaller area to reduce transfer. Even a tiny
  polygon may intersect large row groups.
- **Split dense row groups** limits the number of rows processed per local
  batch. It keeps the same download limit. Temporary spill is private and
  bounded to 128 MiB or the projected input size, whichever is smaller.
- Add checks the pinned ETags and lengths, counts metadata against the budget
  and refuses an over-limit projection before downloading row data. Stop
  and Resume retain eligible verified ranges. A changed projection requires
  review and a fresh download.
- Coincident copies with the same ID and selected values appear once.
  Conflicting duplicates stop the import.

The Assistant request “Get building outlines for this district” requires one
selected polygon. It proposes a split job with only ID and geometry.
Review the card and open it in Catalog. Only you can start Add.

To review a CLI plan without contacting Overture, use a saved map and run

```sh
carto catalog plan Berlin.bcarto overture.buildings \
  --area typed-bounds --bounds 13.39,52.51,13.40,52.52 \
  --overture-fields height --split-row-groups --json
```

Use `--overture-fields id` for outlines alone. The engine always includes
geometry and the stable key. Omit both Overture flags for all listed fields.

## Reopen and compare

The layer inspector's **Source → Verify Local Subset** checks the retained
fields and geometry against the local SHA-256 recorded at import. Editing
the table can change that checksum. Source range reads have no published file
digest, and ETags identify versions. Keep the project to retain the data.

**Preview Refresh** requests a comparison against the currently pinned
edition. Review changed or dropped fields and the first 50 missing IDs
before Apply. An absent ID may have moved outside the area or been retired.
The engine preserves your original selection of fields still offered by
the new edition. Apply is undoable.

## Release evidence

The pinned [STAC catalog](https://stac.overturemaps.org/catalog.json)
and [attribution guidance](https://docs.overturemaps.org/attribution/)
cover edition `2026-12-16.0`. Check the usage panel for each theme, including
all applicable source notices. Addresses require separate source review for
publication. Land Cover remains unavailable pending review.

Maintainers can check the anonymous release index with
`python3 scripts/overture-parts.py --check` and the Buildings column costs
with `python3 scripts/overture-costs.py` (requires PyArrow). Both read
public metadata and bounded ranges. Inspect the differences before updating
any pins. To reproduce the offline test pack use PyArrow 27.0.0 and
`python3 scripts/overture-district.py`. It generates four entirely synthetic
parts and a triangle crossing the seam. The [Mac smoke test](mac-ui-smoke.md)
shares this pack with the Rust, CLI and UniFFI tests.
