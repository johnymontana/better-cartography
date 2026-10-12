"""Independent numeric DEM inspection only; no Carto/generalization renderer."""
from osgeo import gdal, osr
import json, math, argparse, hashlib
from pathlib import Path
parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument('--run',type=Path,required=True,help='disposable run containing plan/documents')
parser.add_argument('--dem',type=Path,required=True,help='original checksum-pinned DEM window')
args=parser.parse_args(); r=args.run.resolve()
d=json.loads((r/'scale100k-document.json').read_text()); p=json.loads((r/'plan.json').read_text())
source=args.dem.resolve()
assert hashlib.sha256(source.read_bytes()).hexdigest()==d['sources'][0]['revision']['value'], 'wrong source DEM'
gdal.UseExceptions(); osr.UseExceptions(); ds=gdal.Open(str(source)); a=ds.ReadAsArray(); t=ds.GetGeoTransform()
s=osr.SpatialReference(); s.ImportFromEPSG(2056); s.SetAxisMappingStrategy(osr.OAMS_TRADITIONAL_GIS_ORDER)
e=osr.SpatialReference(); e.ImportFromEPSG(4326); e.SetAxisMappingStrategy(osr.OAMS_TRADITIONAL_GIS_ORDER)
ct=osr.CreateCoordinateTransformation(s,e)
x0,y0,x1,y1=p['extent']
def height(x,y):
 lon,lat,_=ct.TransformPoint(x,y); u=(lon-t[0])/t[1]-.5; v=(lat-t[3])/t[5]-.5
 i,j=math.floor(u),math.floor(v); fx,fy=u-i,v-j
 assert 0<=i<a.shape[1]-1 and 0<=j<a.shape[0]-1
 return float((1-fx)*(1-fy)*a[j,i]+fx*(1-fy)*a[j,i+1]+(1-fx)*fy*a[j+1,i]+fx*fy*a[j+1,i+1])
xs=[x0+i*30 for i in range(101)]; ys=[y0+i*30 for i in range(101)]
z=[[height(x,y) for x in xs] for y in ys]
(r/'independent-dem.json').write_text(json.dumps({'source':str(source),'source_sha256':d['sources'][0]['revision']['value'],'reference':'Raw GLO-30 source, independent bilinear numeric inspection via GDAL/PROJ EPSG2056 to EPSG4326 traditionalXY; no Carto generalization/shading','gdal_version':gdal.VersionInfo('--version'),'x':xs,'y':ys,'z':z},indent=2)+'\n')
