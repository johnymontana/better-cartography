"""Small generated COGs with full 3DEP geometry and disagreeing 6 m borders.

Run with GDAL 3.10.3 Python bindings. Only the two synthetic windows are
populated. The real TNM object lengths are restored as trailing padding in
the loopback servers. No third-party raster bytes are stored.
"""
from pathlib import Path
import tempfile

from osgeo import gdal, osr
import numpy as np

gdal.UseExceptions()
root = Path(__file__).parent
srs = osr.SpatialReference()
srs.ImportFromEPSG(26913)
for y in (443, 444):
    with tempfile.TemporaryDirectory() as tmp:
        ds = gdal.GetDriverByName("GTiff").Create(
            str(Path(tmp) / "src.tif"), 10012, 10012, 1, gdal.GDT_Float32,
            ["TILED=YES", "SPARSE_OK=YES", "BLOCKXSIZE=512", "BLOCKYSIZE=512"])
        ds.SetSpatialRef(srs)
        ds.SetGeoTransform([469993.999982, 1, 0, y * 10000 + 5.999956, 0, -1])
        band = ds.GetRasterBand(1)
        band.SetNoDataValue(-999999)
        # False values in the overlapping borders ensure that reversing
        # file order can never substitute for explicit interior priority.
        row, col = np.indices((512, 512))
        if y == 443:
            samples = np.where(row < 6, -80, 100 + row)
            samples[6, 398:400] = [0, -999999]  # x=475000 and its neighbour
            band.WriteArray(samples.astype(np.float32), 4608, 0)
            band.WriteArray((2000 + row + col * 0.125).astype(np.float32), 512, 2560)
        else:
            samples = np.where(row < 278, 500 + row, -90)
            band.WriteArray(samples[:284].astype(np.float32), 4608, 9728)
        band = None
        ds.FlushCache()
        out = root / f"x47y{y}.tif"
        gdal.GetDriverByName("COG").CreateCopy(str(out), ds, options=[
            "BLOCKSIZE=512", "COMPRESS=DEFLATE", "PREDICTOR=3",
            "OVERVIEWS=NONE", "SPARSE_OK=YES"])
        ds = None
        full = gdal.Open(str(out))
        assert full.GetMetadata("IMAGE_STRUCTURE")["LAYOUT"] == "COG"
        assert full.RasterXSize == full.RasterYSize == 10012
        # Direct full-tile reads establish the independent test expectations.
        band = full.GetRasterBand(1)
        if y == 443:
            assert band.ReadAsArray(5006, 5, 2, 2).tolist() == [[-80, -80], [0, -999999]]
            assert band.ReadAsArray(5000, 19, 1, 1)[0,0] == 119
        else:
            assert band.ReadAsArray(5006, 10005, 1, 2).ravel().tolist() == [777, -90]
            assert band.ReadAsArray(5000, 9992, 1, 1)[0,0] == 764
        band, full = None, None
