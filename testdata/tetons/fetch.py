#!/usr/bin/env python3
"""Explicit, bounded acquisition and offline derivation for tetons-fixture-pack@1.

No arguments lists the pinned sources without accessing the network.
--fetch is the only mode that downloads. --verify and --derive are offline and
fail (never skip) when a pinned source is absent or has changed. The DEM, its
window and the GNIS/NHD archives are fetched into testdata/downloads/tetons
(gitignored); only the small derived vector subsets are committed.
"""
from __future__ import annotations

import argparse
import importlib.util
import json
import math
import os
from pathlib import Path
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
DEFAULT_ROOT = HERE.parent / "downloads" / "tetons"
DERIVED = HERE / "derived.json"

# One acquisition contract: reuse the terrain fixture helpers rather than
# copying them, so #476/#320 verification semantics stay byte-identical.
_SPEC = importlib.util.spec_from_file_location("terrain_fetch", HERE.parent / "terrain" / "fetch.py")
TERRAIN = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(TERRAIN)
digest = TERRAIN.digest
verify_bytes = TERRAIN.verify_bytes
download = TERRAIN.download
run = TERRAIN.run
require_gdal = TERRAIN.require_gdal


def manifest() -> dict:
    return json.loads((HERE / "sources.json").read_text())


def validate_metadata_with_nodata(info: dict, dimensions: list[int], affine: list[float],
                                  nodata: float) -> None:
    """terrain/fetch.py's metadata check, but the 3DEP tile declares a nodata value."""
    if info["size"] != dimensions or len(info["bands"]) != 1:
        raise ValueError("fixture dimensions or band count changed")
    if len(info["geoTransform"]) != 6 or any(
        not math.isfinite(value) or not math.isclose(value, expected, abs_tol=1e-11, rel_tol=0)
        for value, expected in zip(info["geoTransform"], affine)
    ):
        raise ValueError("fixture affine changed (including pixel-centre alignment)")
    band = info["bands"][0]
    if band["type"] != "Float32" or band.get("noDataValue") != nodata:
        raise ValueError("fixture scalar type or nodata declaration changed")


def verify_raster(path: Path, size: int, checksum: str, dimensions: list[int],
                  affine: list[float], crs: str, nodata: float) -> None:
    verify_bytes(path, size, checksum)
    info = json.loads(run(["gdalinfo", "--config", "GDAL_PAM_ENABLED", "NO", "-json", str(path)]))
    validate_metadata_with_nodata(info, dimensions, affine, nodata)
    if run(["gdalsrsinfo", "-o", "epsg", str(path)]).strip() != crs:
        raise ValueError(f"fixture CRS changed: {path}")


def verify_dem(dem: dict, root: Path) -> None:
    verify_raster(root / "sources" / dem["source_filename"], dem["source_bytes"],
                  dem["source_sha256"], dem["source_dimensions"], dem["source_affine"],
                  dem["source_crs"], dem["nodata"])
    verify_raster(root / dem["window_filename"], dem["window_bytes"], dem["window_sha256"],
                  dem["srcwin"][2:], dem["window_affine"], dem["source_crs"], dem["nodata"])


def verify_vector(recipe: dict, root: Path) -> None:
    verify_bytes(root / "sources" / recipe["source_filename"], recipe["source_bytes"],
                 recipe["source_sha256"])


def acquire_dem(dem: dict, pack: dict, root: Path) -> None:
    require_gdal(pack["gdal_reference_version"])
    source = root / "sources" / dem["source_filename"]
    download(dem["source_url"], source, dem["source_bytes"], dem["source_sha256"],
             pack["maximum_source_bytes"])
    target = root / dem["window_filename"]
    if not target.exists():
        with tempfile.TemporaryDirectory(prefix=".tetons-window-", dir=root) as directory:
            temporary = Path(directory) / "window.tif"
            # The declared nodata (-999999) is kept: gdal_translate copies it.
            run(["gdal_translate", "--config", "GDAL_PAM_ENABLED", "NO", "-of", "GTiff",
                 "-ot", "Float32", "-co", "COMPRESS=NONE", "-co", "TILED=NO", "-srcwin",
                 *map(str, dem["srcwin"]), str(source), str(temporary)])
            verify_bytes(temporary, dem["window_bytes"], dem["window_sha256"])
            os.link(temporary, target)
    verify_dem(dem, root)


def acquire_vector(recipe: dict, pack: dict, root: Path,
                   opener=TERRAIN.urllib.request.urlopen) -> None:
    download(recipe["source_url"], root / "sources" / recipe["source_filename"],
             recipe["source_bytes"], recipe["source_sha256"], pack["maximum_source_bytes"],
             opener)
    verify_vector(recipe, root)


def recipes(pack: dict) -> dict[str, dict]:
    return {pack["dem"]["id"]: pack["dem"], **{v["id"]: v for v in pack["vectors"]}}


def _member(recipe: dict, root: Path) -> str:
    return f"/vsizip/{root / 'sources' / recipe['source_filename']}/{recipe['member']}"


def _ogr(output: Path, layer: str, source: str, sql: str, extra: list[str], aoi: list[float],
         append: bool = False) -> list[str]:
    """One clip-to-AOI, drop-Z/M, reproject-to-WGS84 ogr2ogr invocation."""
    return ["ogr2ogr", "--config", "PROJ_NETWORK", "OFF", "--config", "OGR_GEOJSON_MAX_OBJ_SIZE", "0",
            *(["-append"] if append else ["-f", "GeoJSON", "-lco", "COORDINATE_PRECISION=6",
                                           "-lco", "WRITE_BBOX=NO"]),
            "-nln", layer, *extra, "-dialect", "SQLite", "-sql", sql,
            "-clipsrc", *map(str, aoi), "-dim", "XY",
            "-t_srs", "EPSG:4326", str(output), source]


def derive_commands(pack: dict, root: Path, work: Path) -> dict[str, dict]:
    """The recorded recipe for each committed subset: argv lists and input IDs."""
    aoi = pack["aoi_wgs84"]
    gnis = next(v for v in pack["vectors"] if v["id"] == "gnis-wy")
    nhd = [v for v in pack["vectors"] if v["id"].startswith("nhd-")]
    towns = _ogr(
        work / "towns.geojson", "towns", f"CSV:{_member(gnis, root)}",
        "SELECT feature_name AS name, feature_id AS gnis_id, 'populated_place' AS kind, GEOMETRY "
        "FROM DomesticNames_WY WHERE feature_class = 'Populated Place' ORDER BY CAST(feature_id AS INTEGER)",
        ["-s_srs", gnis["source_crs"], "-oo", "SEPARATOR=PIPE", "-oo", "AUTODETECT_TYPE=NO",
         "-oo", "X_POSSIBLE_NAMES=prim_long_dec", "-oo", "Y_POSSIBLE_NAMES=prim_lat_dec",
         ], aoi)
    rivers, lakes = [], []
    for index, recipe in enumerate(nhd):
        # Named flowlines NHD marks visible at 1:1,000,000 or smaller scales,
        # one dissolved feature per name and sub-basin (0.0001 deg is ~10 m,
        # 0.1 mm at 1:100,000). Artificial paths through lakes are left out
        # (the lake polygon shows the water); those through river areas stay.
        rivers.append(_ogr(
            work / "rivers.geojson", "rivers", _member(recipe, root),
            f"SELECT gnis_name AS name, gnis_id, 'river' AS kind, '{recipe['huc8']}' AS huc8, "
            "ST_LineMerge(ST_Union(SHAPE)) AS geometry FROM NHDFlowline "
            "WHERE gnis_name IS NOT NULL AND visibilityfilter >= 1000000 "
            "AND (wbarea_permanent_identifier IS NULL OR wbarea_permanent_identifier NOT IN "
            "(SELECT permanent_identifier FROM NHDWaterbody)) "
            "GROUP BY gnis_name, gnis_id ORDER BY gnis_name, gnis_id",
            ["-simplify", "0.0001", "-nlt", "MULTILINESTRING"], aoi, append=index > 0))
        # Named natural lakes/ponds (NHD FType 390) of at least 1.5 km².
        lakes.append(_ogr(
            work / "lakes.geojson", "lakes", _member(recipe, root),
            f"SELECT gnis_name AS name, gnis_id, 'lake' AS kind, '{recipe['huc8']}' AS huc8, "
            "areasqkm, SHAPE AS geometry FROM NHDWaterbody "
            "WHERE gnis_name IS NOT NULL AND ftype = 390 AND areasqkm >= 1.5 "
            "ORDER BY gnis_name, gnis_id",
            ["-simplify", "0.0001", "-nlt", "MULTIPOLYGON"], aoi, append=index > 0))
    return {
        "towns.geojson": {"commands": [towns], "inputs": [gnis["id"]]},
        "rivers.geojson": {"commands": rivers, "inputs": [r["id"] for r in nhd]},
        "lakes.geojson": {"commands": lakes, "inputs": [r["id"] for r in nhd]},
    }


def _portable(command: list[str], root: Path, work: Path) -> list[str]:
    """Argv as recorded: machine paths replaced by $ROOT (download root) and $WORK."""
    return [part.replace(str(root), "$ROOT").replace(str(work), "$WORK") for part in command]


def check_committed(record: dict, directory: Path = HERE) -> None:
    """Committed subsets must be the bytes derived.json records (offline, no GDAL)."""
    for name, entry in record["outputs"].items():
        verify_bytes(directory / name, entry["bytes"], entry["sha256"])


def derive(root: Path, update: bool) -> None:
    """Re-derive the committed subsets from verified archives; refuse drift unless --update."""
    pack = manifest()
    version = require_gdal(pack["gdal_reference_version"])
    for recipe in pack["vectors"]:
        verify_vector(recipe, root)
    with tempfile.TemporaryDirectory(prefix=".tetons-derive-") as directory:
        work = Path(directory)
        outputs = {}
        for name, plan in derive_commands(pack, root, work).items():
            for command in plan["commands"]:
                run(command)
            path = work / name
            outputs[name] = {"bytes": path.stat().st_size, "sha256": digest(path),
                             "inputs": plan["inputs"],
                             "argv": [_portable(c, root, work) for c in plan["commands"]]}
        record = {"pack": pack["pack"], "pack_version": pack["pack_version"], "gdal": version,
                  "outputs": outputs}
        if not update:
            committed = json.loads(DERIVED.read_text())
            if committed != record:
                raise ValueError("derived subsets differ from derived.json; inspect, bump "
                                 "pack_version and rerun with --derive --update")
            check_committed(committed)
            return
        for name in outputs:
            (HERE / name).write_bytes((work / name).read_bytes())
        DERIVED.write_text(json.dumps(record, indent=2) + "\n")


def verify_pack(root: Path, selected: list[str] | None = None) -> None:
    """Offline identity checks of the fetched sources and the committed subsets."""
    pack = manifest()
    known = recipes(pack)
    for name in selected or list(known):
        recipe = known[name]
        if recipe is pack["dem"]:
            require_gdal(pack["gdal_reference_version"])
            verify_dem(recipe, root)
        else:
            verify_vector(recipe, root)
    check_committed(json.loads(DERIVED.read_text()))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--fetch", nargs="+", metavar="ID", help="explicit network opt-in; IDs or all")
    mode.add_argument("--verify", nargs="+", metavar="ID", help="required offline identity checks")
    mode.add_argument("--derive", action="store_true",
                      help="offline: rebuild the committed subsets from verified archives")
    parser.add_argument("--update", action="store_true",
                        help="with --derive: write new subsets and derived.json")
    parser.add_argument("--root", type=Path, default=DEFAULT_ROOT)
    args = parser.parse_args()
    pack = manifest()
    known = recipes(pack)
    if args.update and not args.derive:
        parser.error("--update applies only to --derive")
    try:
        if args.derive:
            derive(args.root, args.update)
            print("derived subsets match derived.json" if not args.update else "derived.json updated")
            return
        selected = args.fetch or args.verify
        if selected is None:
            print(f'{pack["pack"]}@{pack["pack_version"]}')
            for name, recipe in known.items():
                print(f'{name}: {recipe["source_url"]} ({recipe["source_bytes"]} source bytes)')
            return
        if selected == ["all"]:
            selected = list(known)
        if any(value not in known for value in selected):
            parser.error("use known source IDs or 'all' alone")
        selected = list(dict.fromkeys(selected))
        if args.fetch:
            for name in selected:
                recipe = known[name]
                if recipe is pack["dem"]:
                    acquire_dem(recipe, pack, args.root)
                else:
                    acquire_vector(recipe, pack, args.root)
                print(f"fetched and verified {name}")
        else:
            verify_pack(args.root, selected)
            for name in selected:
                print(f"verified {name}")
            print("verified committed subsets")
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        detail = getattr(error, "stderr", None)
        parser.exit(1, f"tetons fixture check failed: {error}{f': {detail}' if detail else ''}\n")


if __name__ == "__main__":
    main()
