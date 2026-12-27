"""Regenerate the original CC0 field-survey fixture with GDAL 3.10.3 or later."""
import tempfile
from pathlib import Path
from zipfile import ZipFile, ZIP_DEFLATED

from osgeo import ogr, osr, gdal

gdal.UseExceptions()
ogr.UseExceptions()
crs = osr.SpatialReference()
crs.ImportFromEPSG(3857)


def make_layer(dataset, name, kind, rows, grouped=False):
    options = ["FEATURE_DATASET=Survey"] if grouped else []
    layer = dataset.CreateLayer(name, crs if kind != ogr.wkbNone else None, kind, options)
    code = ogr.FieldDefn("code", ogr.OFTString)
    code.SetAlternativeName("Site code")
    layer.CreateField(code)
    status = ogr.FieldDefn("status", ogr.OFTInteger)
    status.SetDomainName("Quality")
    layer.CreateField(status)
    for identifier, state, wkt in rows:
        feature = ogr.Feature(layer.GetLayerDefn())
        feature.SetField("code", identifier)
        if state is not None:
            feature.SetField("status", state)
        if wkt:
            feature.SetGeometry(ogr.CreateGeometryFromWkt(wkt))
        layer.CreateFeature(feature)


with tempfile.TemporaryDirectory() as temp:
    path = Path(temp) / "survey.gdb"
    database = ogr.GetDriverByName("OpenFileGDB").CreateDataSource(str(path))
    domain = ogr.CreateCodedFieldDomain("Quality", "Review status", ogr.OFTInteger,
                                       ogr.OFSTNone, {"1": "Verified", "2": "Draft"})
    assert database.AddFieldDomain(domain)
    make_layer(database, "Sites", ogr.wkbPointZM, [
        ("001", 1, "POINT ZM (10 20 8 200)"), ("002", None, "POINT ZM (30 40 9 300)")
    ], True)
    make_layer(database, "Paths", ogr.wkbMultiLineString, [
        ("010", 2, "MULTILINESTRING ((0 0, 1 1),(2 3,4 5))")
    ], True)
    make_layer(database, "Notes", ogr.wkbNone, [("001", 1, None), ("002", 2, None)])
    make_layer(database, "Arcs", ogr.wkbMultiCurve, [
        ("011", 1, "CIRCULARSTRING (0 0, 1 1, 2 0)")
    ])
    database = None
    with ZipFile(Path(__file__).with_name("survey.gdb.zip"), "w", compression=ZIP_DEFLATED) as out:
        for member in sorted(path.iterdir()):
            out.write(member, f"survey.gdb/{member.name}")
