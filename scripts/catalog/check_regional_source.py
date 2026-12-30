#!/usr/bin/env python3
"""Opt-in, one-publisher consistency check for Catalog regional pilots.

Confirms public product identity and the specific fields the pilot uses.
Does not authorize reuse, send a map area or download a full dataset.
"""
import argparse
import csv
import io
import json
from http.client import HTTPException
from pathlib import Path
from urllib.request import HTTPRedirectHandler, build_opener

ASSETS = Path(__file__).resolve().parents[2] / "engine/crates/carto-catalog/assets"
URLS = {
    "canada": "https://open.canada.ca/data/api/3/action/package_search?q=hydrographie%20qu%C3%A9bec&rows=3",
    "switzerland": "https://data.geo.admin.ch/api/stac/v1/collections/ch.swisstopo.swissalti3d",
    "nz": "https://data.linz.govt.nz/services/api/v1/layers/50327/",
    "australia": "https://geoserver.dea.ga.gov.au/geoserver/wfs?service=WFS&version=2.0.0&request=DescribeFeatureType&typeNames=dea:shorelines_annual",
    "africa": "https://docs.digitalearthafrica.org/en/latest/data_specs/Landsat_WOfS_specs.html",
    "brasil": "https://brasil.mapbiomas.org/wp-content/uploads/sites/3/2026/08/legend_code_mapbiomas_brazil_collection_11.csv",
}


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise ValueError("Distribution moved. Review it separately.")


def verify(publisher, body):
    if publisher == "canada":
        records = json.loads(body)["result"]["results"]
        return any(r["id"] == "b4893e20-3a65-44fe-a428-68c79e303fb4"
                   and r["title_translated"]["fr"] == "Hydrographie - Bassins Versants"
                   and r["license_id"] == "qc-cc-by"
                   and any(f["format"] == "GEOJSON" and f["url"].startswith("https://www.donneesquebec.ca/")
                           for f in r["resources"]) for r in records)
    if publisher == "nz":
        layer = json.loads(body)
        return (layer["id"] == 50327 and layer["published_version"].endswith("/448226/")
                and layer["license"]["type"] == "cc-by" and layer["license"]["version"] == "4.0"
                and layer["data"]["crs"] == "EPSG:2193"
                and layer["data"]["primary_key_fields"] == ["t50_fid"])
    if publisher == "switzerland":
        return json.loads(body)["id"] == "ch.swisstopo.swissalti3d"
    if publisher == "australia":
        return all(f'name="{f}"' in body for f in ("shorelines_annual", "year", "certainty", "tide_datum"))
    if publisher == "africa":
        return all(name in body for name in ("count_clear", "6933", "-999", "int16"))
    if publisher == "brasil":
        legend = next(l for l in json.loads((ASSETS / "land-cover.json").read_text())
                      if l["id"] == "mapbiomas.cover-11")
        data = csv.DictReader(io.StringIO(body))
        return sorted([[int(r["class_id"]), r["hex_code"], r["class_name_pt_br"]]
                       for r in data]) == legend["classes"]
    return False


def read_metadata(response, limit):
    """Only complete, bounded responses can qualify a distribution."""
    if response.status != 200 or "Content-Range" in response.headers:
        raise ValueError("Expected a complete metadata document")
    length = response.headers.get("Content-Length")
    if length is not None and (not length.isdecimal() or int(length) > limit):
        raise ValueError("Invalid or excessive metadata length")
    data = response.read(limit + 1)
    if len(data) > limit or (length is not None and len(data) != int(length)):
        raise ValueError("Incomplete or excessive metadata document")
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--live", required=True, choices=URLS)
    publisher = parser.parse_args().live
    limit = 2 << 20
    try:
        with build_opener(NoRedirect()).open(URLS[publisher], timeout=15) as response:
            data = read_metadata(response, limit)
        matched = verify(publisher, data.decode("utf-8-sig"))
    except (HTTPException, OSError, ValueError, KeyError, TypeError, AttributeError, csv.Error) as exc:
        raise SystemExit(f"{publisher} verification failed ({type(exc).__name__})") from None
    if not matched:
        raise SystemExit(f"{publisher} needs distribution review")
    print(f"{publisher} matched the reviewed fields in {len(data)} bytes")


if __name__ == "__main__":
    main()
