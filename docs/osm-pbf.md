# Editable OpenStreetMap snapshots

Choose **Catalog → OpenStreetMap → Liechtenstein · Trails**. The dated regional
file is downloaded in full even for a local corridor. Choose **Use regional
extent** or set the area in the plan. Confirm the whole file and choose **Add
to Map**. Only that step can contact Geofabrik.

**Browse Geofabrik regions** reads an offline hierarchy. The cache includes
554 region names and GeoPackage availability from the
[public index](https://download.geofabrik.de/index-v1-nogeom.json) on
29 December 2026. The
[Liechtenstein footprint](https://download.geofabrik.de/europe/liechtenstein/liechtenstein.geojson)
is a cached boundary, which may differ from the extract's exact footprint.
Only the annual [Liechtenstein PBF](https://download.geofabrik.de/europe/liechtenstein/liechtenstein-260101.osm.pbf)
has a verified edition, size and digest here. The PBF header gives a snapshot
time of 1 January 2026 at 21:21:30 UTC. Border corridors may need neighbouring
extracts. A GeoPackage's reduced fields cannot recover the original PBF tags.

For other regions choose **Choose local PBF files**. Select one to four OSM
v0.6 snapshots together and confirm their terms. The host hashes the contents
again during Add. Newer object versions win in overlaps and conflicts are
flagged. Matching versions with different geometry or tags fail the import.
Only local content digests and header facts enter the source record. Select
the files again to use them in another session.

## Geometry and limits

The editable layer contains linework in WGS84. Trails include paths,
footways, bridleways, cycleways, tracks, steps and route members. Streets
include named and unnamed roads. Water includes waterways and shorelines.
Inspect `tags_json` for the original emitted way or relation tags. Each
relation retains complete member ways as separate lines. Missing or invalid
ways, nodes used as members and nested relations leave gaps. The
`incomplete` and `missing_members` fields flag those gaps. The source record
also counts dropped features before area filtering. No route connectivity or
access status is inferred.

Use raw or zlib PBF snapshots up to 64 MiB combined, with blobs up to
2 MiB and up to 32,768 references per object. The reader uses a disk index,
up to 256 MiB of parsing scratch space including a 64 MiB output cap, and a
bounded lookup and decode budget. Very complex extracts can hit those limits.
Choose a smaller region if refused. This importer never requests replication
updates, Overpass queries or map tiles.

## Command line

```sh
carto catalog osm --request '{"region":"liechtenstein","preset":"trails","budget_bytes":1000000}'
carto catalog plan map.carto osm.liechtenstein-trails --area typed-bounds --bounds 9.5,47.1,9.6,47.2 --json > plan.json
# Review plan.json before Add.
carto catalog add map.carto --plan plan.json
carto catalog plan map.carto osm-local.trails --pbf region.osm.pbf --confirm-odbl --area typed-bounds --bounds 9.5,47.1,9.6,47.2 --json > local.json
# Supply the same files after reviewing local.json.
carto catalog add map.carto --plan local.json --pbf region.osm.pbf --confirm-odbl
```

## Attribution and redistribution

Credit **© OpenStreetMap contributors** on published maps and include
[the copyright page](https://www.openstreetmap.org/copyright). Review the
[ODbL 1.0](https://opendatacommons.org/licenses/odbl/1-0/) separately for
an edited database. Sharing an adapted database can require sharing it under
the same licence and offering access to the data.

For a local copy of the reviewed Liechtenstein file, choose that one PBF
and confirm its terms. The plan checks the file digest, size and header
against the installed edition. Add a visible attribution block to the page
before exporting. A different file or a combined selection has no verified
printing decision. A map credit does not clear database redistribution.
