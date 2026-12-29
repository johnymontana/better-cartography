"""Regenerate tiny fictional EPSG:4326 shapefile archives. No publisher rows."""
import base64
import hashlib
import io
import json
from pathlib import Path
from struct import pack
from zipfile import ZipFile, ZipInfo


def shape(kind, xy):
    if kind == 1:
        return pack("<i2d", 1, *xy[0])
    xs, ys = zip(*xy)
    return (pack("<i4diii", kind, min(xs), min(ys), max(xs), max(ys), 1, len(xy), 0)
            + b"".join(pack("<dd", *point) for point in xy))


def dbase(fields, rows):
    # Match DBF identifier widths, including 12-digit Pfafstetter codes.
    schema = []
    for name in fields.split():
        text = name in ("Lake_name", "Country", "Continent", "Poly_src")
        width = 13 if name == "PFAF_ID" else 11 if name in (
            "HYBAS_ID", "NEXT_SINK", "MAIN_BAS", "NEXT_DOWN", "HYBAS_L12") else 9
        schema.append((name, "C" if text else "N", width))
    header = pack("<BBBBIHH20x", 3, 126, 1, 1, len(rows),
                  len(schema)*32+33, 1+sum(w for _, _, w in schema))
    columns = b"".join(pack("<11sc4xBB14x", name.encode(), kind.encode(), w, 0)
                       for name, kind, w in schema)
    data = b""
    for row in rows:
        data += b" "
        for name, kind, width in schema:
            value = str(row.get(name, "Sample" if kind == "C" else 1))
            data += value.rjust(width).encode()
    return header + columns + b"\r" + data + b"\x1a"


def archive(product, stem, kind, fields, first, second):
    b = (-111., 43., -109., 44.)
    index = body = b""
    for number, x in enumerate((-110.8, -109.9), 1):
        xy = [(x, 43.7)]
        if kind == 3:
            xy += [(x + 0.2, 43.7)]
        if kind == 5:
            xy += [(x, 43.75), (x + 0.15, 43.75), (x + 0.15, 43.7), xy[0]]
        record = shape(kind, xy)
        index += pack(">ii", (100+len(body))//2, len(record)//2)
        body += pack(">ii", number, len(record)//2) + record

    def part(raw):
        return (pack(">i20xi", 9994, (len(raw)+100)//2)
                + pack("<ii4d32x", 1000, kind, *b) + raw)

    files = {"shp": part(body), "shx": part(index), "dbf": dbase(fields, [first, second]),
             "prj": b'GEOGCS["GCS_WGS_1984",DATUM["D_WGS_1984",SPHEROID["WGS_1984",6378137.0,298.257223563]],PRIMEM["Greenwich",0.0],UNIT["Degree",0.0174532925199433]]'}
    output = io.BytesIO()
    with ZipFile(output, "w") as z:
        for ext, content in files.items():
            z.writestr(ZipInfo(f"data/{stem}.{ext}"), content)
    data = output.getvalue()
    return {"archive": {"path": product+".zip", "stem": stem, "features": 2,
                        "bytes": len(data), "sha1": hashlib.sha1(data).hexdigest(),
                        "expanded": sum(map(len, files.values())), "bounds": list(b)},
            "zip": base64.b64encode(data).decode()}


def fixtures():
    result = {
        "rivers-na": archive(
            "rivers-na", "HydroRIVERS_v10_na", 3,
            "HYRIV_ID NEXT_DOWN MAIN_RIV LENGTH_KM DIST_DN_KM DIST_UP_KM CATCH_SKM "
            "UPLAND_SKM ENDORHEIC DIS_AV_CMS ORD_STRA ORD_CLAS ORD_FLOW HYBAS_L12",
            dict(HYRIV_ID=70000001, NEXT_DOWN=70000002, ORD_FLOW=6, ORD_STRA=3, HYBAS_L12=7120000010),
            dict(HYRIV_ID=70000002, NEXT_DOWN=0)),
        "lakes": archive(
            "lakes", "HydroLAKES_points_v10", 1,
            "Hylak_id Lake_name Country Continent Poly_src Lake_type Grand_id Lake_area "
            "Shore_len Shore_dev Vol_total Vol_res Vol_src Depth_avg Dis_avg Res_time "
            "Elevation Slope_100 Wshd_area Pour_long Pour_lat",
            dict(Hylak_id=1188, Vol_src=3, Depth_avg=12), dict(Hylak_id=1189, Vol_src=1)),
    }
    for level in ["06", "12"]:
        product = "basins-na-" + level
        result[product] = archive(
            product, "hybas_na_lev"+level+"_v1c", 5,
            "HYBAS_ID NEXT_DOWN NEXT_SINK MAIN_BAS DIST_SINK DIST_MAIN SUB_AREA UP_AREA "
            "PFAF_ID ENDO COAST ORDER SORT",
            dict(HYBAS_ID="7"+level+"0000010", NEXT_DOWN="7"+level+"0000020",
                 PFAF_ID="782199917999"[:int(level)]),
            dict(HYBAS_ID="7"+level+"0000020", NEXT_DOWN=0, PFAF_ID="782198888888"[:int(level)]))
    return result


if __name__ == "__main__":
    Path(__file__).with_name("fixtures.json").write_text(json.dumps(fixtures(), indent=2)+"\n")
