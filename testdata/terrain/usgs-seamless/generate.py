"""Synthetic S1M replay. GDAL 3.10.3, NumPy. No downloaded raster data.

The first tile's NW corner and 12-byte listing discrepancy match USGS.
Use smaller synthetic payloads for Add, and the original 447,032,905
listing plus a one-byte range for the separate identity regression.
"""
import json
from pathlib import Path
import tempfile

from osgeo import gdal, ogr, osr
import numpy as np

gdal.UseExceptions()
ogr.UseExceptions()
root = Path(__file__).parent
srs = osr.SpatialReference()
srs.SetFromUserInput("EPSG:6350+5703")
albers = osr.SpatialReference()
albers.ImportFromEPSG(6350)
products, index = [], []
gdal.SetConfigOption("OGR_CURRENT_DATE", "2026-08-21T00:00:00.000Z")

def evidence(gpkg, x):
    store = ogr.GetDriverByName("GPKG").CreateDataSource(str(gpkg))
    source = store.CreateLayer("s1m_source_inputs", albers, ogr.wkbPolygon)
    for field in ["workunit_name", "collect_start", "collect_end", "data_type"]:
        source.CreateField(ogr.FieldDefn(field, ogr.OFTString))
    for field in ["priority_rank", "source_resolution_meters", "quality_level"]:
        source.CreateField(ogr.FieldDefn(field, ogr.OFTReal))

    def add(layer, west, east, **attributes):
        f = ogr.Feature(layer.GetLayerDefn())
        for name, value in attributes.items():
            f.SetField(name, value)
        f.SetGeometry(ogr.CreateGeometryFromWkt(
            f"POLYGON (({west} 440000,{east} 440000,{east} 450000,{west} 450000,{west} 440000))"))
        layer.CreateFeature(f)

    # No feature for the final strip in tile two: this is unknown quality.
    stop = x + 10000 if x == 1510000 else x + 8
    add(source, x, stop, workunit_name=f"Example_{x}", priority_rank=1,
        collect_start="2018-10-01", collect_end="2018-10-04",
        data_type="linear-mode lidar", source_resolution_meters=0.5, quality_level=1)
    if x == 1510000:
        blend = store.CreateLayer("s1m_blending_area_statistics", albers, ogr.wkbPolygon)
        for field in ["workunit_name", "secondary_workunit_name", "blend_type"]:
            blend.CreateField(ogr.FieldDefn(field, ogr.OFTString))
        add(blend, x + 9996, x + 9998, workunit_name="Example_1510000",
            secondary_workunit_name="Example_coarse", blend_type="backfill blend")
        add(blend, x + 9998, stop, workunit_name="Example_1510000",
            secondary_workunit_name="Example_1520000", blend_type="linear blend")
    else:
        add(source, x, x + 4, workunit_name="Example_coarse", priority_rank=2,
            data_type="1/3 arc-second backfill", source_resolution_meters=10)
        add(source, x + 8, x + 10, workunit_name="Unsupported", priority_rank=3,
            data_type="non-lidar", source_resolution_meters=1)
        filled = store.CreateLayer("s1m_void_interpolation", albers, ogr.wkbPolygon)
        add(filled, x + 4, x + 6)


for west in [1510000, 1520000]:
    tile = f"n0450e{west // 1000}"
    stem = f"S1M_{tile}_20260821"
    base = f"{{{{base}}}}/StagedProducts/Elevation/S1M/n04e15/{tile}/{stem}"
    products.append(dict(sourceId=f"{west:024x}", title=f"S1M {tile} 20260821",
        publicationDate="2026-08-21", sizeInBytes=1048576 - 12, format="GeoTIFF",
        boundingBox=dict(minX=-81.01, maxX=-80.76, minY=25.91, maxY=26.03), downloadURL=base+".tif"))
    index.append(dict(attributes=dict(x_nwcorner=west,y_nwcorner=450000, nwcorner=tile,
        tile=f"S1M_{tile}", production_date="2026-08-21", spec=0, tile_version=1,
        current=1,horiz_units="Meters",vert_units="Meters",horiz_crs_epsg=6350,vert_crs_epsg=5703,
        dataset_link=base+".tif",spatial_metadata_link=base+".gpkg")))
    with tempfile.TemporaryDirectory() as tmp:
        src = gdal.GetDriverByName("GTiff").Create(str(Path(tmp)/"dem.tif"),
            10000,10000,1,gdal.GDT_Float32,["TILED=YES","SPARSE_OK=YES"])
        src.SetSpatialRef(srs)
        src.SetGeoTransform([west,1,0,450000,0,-1])
        b=src.GetRasterBand(1)
        b.SetNoDataValue(-999999)
        b.SetUnitType("metre")
        row,col=np.indices((128,128))
        start = 9872 if west == 1510000 else 0
        values = (100 + (west + start + col - 1520000) * 0.125 + (row - 64) * 0.25).astype(np.float32)
        b.WriteArray(values,start,4936)
        b=None
        src.FlushCache()
        out = root / f"{tile}.tif"
        gdal.GetDriverByName("COG").CreateCopy(str(out),src,options=[
            "BLOCKSIZE=512","COMPRESS=DEFLATE","PREDICTOR=3","OVERVIEWS=NONE","SPARSE_OK=YES"])
        src=None
        verify=gdal.Open(str(out))
        assert verify.GetSpatialRef().IsSame(srs)
        assert verify.GetRasterBand(1).ReadAsArray(start,4936,128,128).tolist() == values.tolist()
        verify=None
        gpkg=Path(tmp)/f"{tile}.gpkg"
        evidence(gpkg,west)
        (root / gpkg.name).write_bytes(gpkg.read_bytes())

(root/"products.json").write_text(json.dumps(dict(total=2,items=products,errors=[]),indent=2)+"\n")
(root/"index.json").write_text(json.dumps(dict(features=index),indent=2)+"\n")
