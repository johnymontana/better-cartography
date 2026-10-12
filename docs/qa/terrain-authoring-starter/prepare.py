#!/usr/bin/env python3
"""Untimed walkthrough fixture preparation; never a human result.
Requires already-built accepted CLI/bindings helper and Python GDAL. Never renders.
"""
import argparse
import hashlib
import json
import shutil
import subprocess
from pathlib import Path

DEM_SHA = "0ee8f04da39053d213332b5f4762e4ac319069af7690c790e768f7d03c94a27e"
EXTENT = dict(zip(("min_x", "min_y", "max_x", "max_y"),
                  (2608116.6749807, 1110477.39397941, 2612346.6749807, 1114767.39397941)))

def sha(path):
    with Path(path).open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()

def dump(path, value):
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n")

def inventory(path):
    return {str(p.relative_to(path)): {"bytes": p.stat().st_size, "sha256": sha(p)}
            for p in sorted(path.rglob("*")) if p.is_file()}

def quoted(value):
    return '"' + value.replace('"', '""') + '"'

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", required=True, type=Path, help="new directory; never reused")
    parser.add_argument("--cli", required=True, type=Path)
    parser.add_argument("--cli-sha256", required=True)
    parser.add_argument("--engine-helper", required=True, type=Path)
    parser.add_argument("--helper-sha256", required=True)
    parser.add_argument("--accepted-product-receipt", required=True, type=Path,
                        help="root's binding/engine/source/product identity receipt")
    parser.add_argument("--repo", required=True, type=Path)
    parser.add_argument("--reference-root", required=True, type=Path,
                        help="directory containing the exact supplied QA reference inputs")
    args = parser.parse_args()
    for name in ("out", "cli", "engine_helper", "accepted_product_receipt", "repo", "reference_root"):
        setattr(args, name, getattr(args, name).resolve())
    assert not args.out.exists(), "Refusing existing output directory"
    assert sha(args.cli) == args.cli_sha256
    assert sha(args.engine_helper) == args.helper_sha256
    product_receipt = json.loads(args.accepted_product_receipt.read_text())
    dem = args.reference_root / "mattertal-original-glo30-epsg4326.tif"
    gpkg = args.reference_root / "reference-vectors.gpkg"
    records_path = args.reference_root / "qa_lake_2056-source-records.json"
    pinned_path = args.repo / "testdata/terrain/sources.json"
    pinned = next(f for f in json.loads(pinned_path.read_text())["fixtures"] if f["id"] == "alps-mattertal")
    assert sha(dem) == DEM_SHA == pinned["window_sha256"]
    assert dem.stat().st_size == 1049710 == pinned["window_bytes"]
    records = json.loads(records_path.read_text())
    selected = [r for r in records if r["feature_id"] == 0 and r["keep"] is True]
    assert len(selected) == 1
    expected = selected[0]
    expected_wkb = bytes.fromhex(expected["geometry_wkb_hex"])
    inputs = {str(p): {"sha256": sha(p), "bytes": p.stat().st_size}
              for p in (dem, gpkg, records_path, pinned_path, args.accepted_product_receipt)}
    frozen = json.loads((Path(__file__).parent / "source-inputs.json").read_text())
    frozen_by_name = {Path(path).name: record for path, record in frozen.items()}
    for path in (dem, gpkg, records_path, pinned_path):
        assert inputs[str(path)] == frozen_by_name[path.name], f"Frozen source changed: {path.name}"
    # Import only when deliberately executing this utility, never at syntax review.
    from osgeo import gdal, ogr, osr
    gdal.UseExceptions(); ogr.UseExceptions(); osr.UseExceptions()
    source = ogr.Open(str(gpkg), 0)
    layer = source.GetLayerByName("qa_lake_2056")
    assert layer is not None
    srs = layer.GetSpatialRef()
    assert srs is not None and srs.GetAuthorityCode(None) == "2056"
    features = [f.Clone() for f in layer if f.GetField("feature_id") == 0 and f.GetField("keep") == 1]
    assert len(features) == 1
    feature = features[0]
    geometry = feature.GetGeometryRef()
    assert bytes(geometry.ExportToWkb(ogr.wkbNDR)) == expected_wkb
    assert geometry.GetGeometryName() == "POLYGON" and geometry.GetGeometryCount() == 2
    assert feature.GetField("name") == expected["name"]
    info = gdal.Info(str(dem), format="json")
    assert info["size"] == [512, 512] and len(info["bands"]) == 1
    assert info["bands"][0]["type"] == "Float32"
    source_crs = osr.SpatialReference(wkt=info["coordinateSystem"]["wkt"])
    assert source_crs.GetAuthorityCode(None) == "4326"

    args.out.mkdir(parents=True)
    (args.out / "output").mkdir()
    (args.out / "rehearsal").mkdir()
    shutil.copyfile(dem, args.out / "Mattertal.tif")
    dump(args.out / "dem-info.json", info)
    dump(args.out / "source-attribution.json", pinned)
    dump(args.out / "accepted-product-receipt.json", product_receipt)
    selected_path = args.out / "lake-mask.gpkg"
    dest = ogr.GetDriverByName("GPKG").CreateDataSource(str(selected_path))
    dest_layer = dest.CreateLayer("lake_mask", srs, ogr.wkbPolygon,
                                 options=["GEOMETRY_NAME=geom", "FID=gpkg_id"])
    source_definition = layer.GetLayerDefn()
    for i in range(source_definition.GetFieldCount()):
        dest_layer.CreateField(source_definition.GetFieldDefn(i))
    clone = ogr.Feature(dest_layer.GetLayerDefn())
    for i in range(source_definition.GetFieldCount()):
        name = source_definition.GetFieldDefn(i).GetName()
        clone.SetField(name, feature.GetField(name))
    clone.SetGeometry(geometry)
    dest_layer.CreateFeature(clone)
    clone = None; dest_layer = None; dest = None
    feature = None; features = []; layer = None; source = None
    reopened = ogr.Open(str(selected_path), 0)
    check = reopened.GetLayer(0)
    assert reopened.GetLayerCount() == 1 and check.GetFeatureCount() == 1
    checked_feature = check.GetNextFeature()
    assert bytes(checked_feature.GetGeometryRef().ExportToWkb(ogr.wkbNDR)) == expected_wkb
    checked_feature = None; check = None; reopened = None

    package = args.out / "Alps styling starter.bcarto"
    argv = [str(args.engine_helper), str(selected_path), str(package)]
    result = subprocess.run(argv, text=True, capture_output=True, check=False)
    (args.out / "helper.stdout").write_text(result.stdout)
    (args.out / "helper.stderr").write_text(result.stderr)
    assert result.returncode == 0, f"helper failed: {result.returncode}; see retained logs"
    project = json.loads((package / "project.json").read_text())
    assert project["crs"] == {"kind": "epsg", "code": 2056}
    assert project["view"]["extent"] == EXTENT and project["view"]["rotation_deg"] == 0
    assert project.get("terrain_presets", {}) == {}
    assert len(project["layers"]) == 1
    lake = project["layers"][0]
    assert lake["name"] == "Lake mask" and lake["type"] == "vector" and lake["visible"] is False
    assert lake["source"]["kind"] == "table" and lake["source"]["crs"] == project["crs"]
    assert not (package / "assets" / "terrain").exists()
    before = inventory(package)
    # Never query/mutate the saved package database in place.
    db = args.out / "verification-copy.duckdb"
    shutil.copyfile(package / "data.duckdb", db)
    table, geom = lake["source"]["table"], lake["source"]["geometry_column"]
    sql = f"SELECT feature_id, name, keep, hex(ST_AsWKB({quoted(geom)})) AS wkb FROM {quoted(table)}"
    query_argv = [str(args.cli), "sql", "--db", str(db), sql]
    query = subprocess.run(query_argv, text=True, capture_output=True, check=False)
    (args.out / "db-verification.stdout").write_text(query.stdout)
    (args.out / "db-verification.stderr").write_text(query.stderr)
    assert query.returncode == 0
    rows = [json.loads(line) for line in query.stdout.splitlines()]
    assert len(rows) == 1 and rows[0]["feature_id"] == 0
    assert rows[0]["name"] == expected["name"] and rows[0]["keep"] in (True, 1)
    assert bytes.fromhex(rows[0]["wkb"]) == expected_wkb
    assert inventory(package) == before
    assert sha(args.out / "Mattertal.tif") == DEM_SHA
    assert all(sha(Path(p)) == record["sha256"] for p, record in inputs.items())
    # Separate rehearsal copy; no terrain import, style, preset, render or GUI here.
    shutil.copytree(package, args.out / "rehearsal" / package.name)
    assert inventory(args.out / "rehearsal" / package.name) == before
    dump(args.out / "setup-result.json", {
        "status": "untimed fixture preparation passed", "human_attempt": "not performed",
        "inputs": inputs, "cli_sha256": sha(args.cli), "helper_sha256": sha(args.engine_helper),
        "gdal_version": gdal.VersionInfo("--version"), "helper_argv": argv,
        "db_query_argv": query_argv, "starter_inventory": before,
        "selected_geometry_sha256": hashlib.sha256(expected_wkb).hexdigest(),
        "selected_feature_id": 0, "selected_polygon_rings": 2,
        "starter_layer_id": lake["id"], "view": project["view"],
        "rehearsal": "separate identical copy; no import or render performed",
        "determinism": "geometry/content/settings fixed; generated UUIDs and database bytes recorded per run"
    })

if __name__ == "__main__":
    main()
