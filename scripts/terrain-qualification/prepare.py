#!/usr/bin/env python3
"""Create four declared maps using shared CLI/FFI commands. No download/build/render.
Execution is explicit (--execute), later under the owner's allocated setup slot.
"""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess

HERE = Path(__file__).resolve().parent

def sha(path):
    with Path(path).open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()

def save(path, value):
    Path(path).write_text(json.dumps(value, indent=2, allow_nan=False) + '\n')

def require_quiet_receipt(value):
    if not isinstance(value, dict) or value.get('no_background_builds_or_renders') is not True:
        raise ValueError('explicit no-background-build/render operator receipt required')
    return value

def inventory(package):
    return {str(p.relative_to(package)): {'bytes': p.stat().st_size, 'sha256': sha(p)}
            for p in sorted(package.rglob('*')) if p.is_file()}

def polygon(path, w):
    from osgeo import ogr, osr
    grid = w['processing']; x0, y1 = grid['origin']; r = grid['resolution_m']
    x1, y0 = x0 + r * grid['width'], y1 - r * grid['height']
    def ring(frac, reverse=False):
        a,b,c,d = frac
        points = [(x0+a*(x1-x0),y0+b*(y1-y0)), (x0+c*(x1-x0),y0+b*(y1-y0)),
                  (x0+c*(x1-x0),y0+d*(y1-y0)), (x0+a*(x1-x0),y0+d*(y1-y0))]
        if reverse: points.reverse()
        result = ogr.Geometry(ogr.wkbLinearRing)
        for x,y in points+[points[0]]: result.AddPoint_2D(x,y)
        return result
    geometry = ogr.Geometry(ogr.wkbPolygon)
    geometry.AddGeometry(ring(w['mask']['outer_fraction']))
    geometry.AddGeometry(ring(w['mask']['hole_fraction'], True))
    srs = osr.SpatialReference(); srs.ImportFromEPSG(grid['crs']['code'])
    ds = ogr.GetDriverByName('GPKG').CreateDataSource(str(path))
    layer = ds.CreateLayer('qualification_mask', srs, ogr.wkbPolygon)
    field = ogr.FieldDefn('keep', ogr.OFTInteger); field.SetSubType(ogr.OFSTBoolean)
    if layer.CreateField(field) != 0: raise RuntimeError('mask field creation failed')
    feature = ogr.Feature(layer.GetLayerDefn()); feature.SetField('keep',1); feature.SetGeometry(geometry)
    if layer.CreateFeature(feature) != 0: raise RuntimeError('mask feature creation failed')
    record = {'wkb_hex': bytes(geometry.ExportToWkb()).hex(), 'geometry_count': 1, 'ring_count': 2,
              'area': geometry.GetArea(), 'crs': w['display_crs']}
    feature = layer = ds = None
    return record

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--inputs',type=Path,required=True,help='Directory containing the two pinned window TIFFs')
    p.add_argument('--cli',type=Path,required=True);p.add_argument('--cli-sha256',required=True)
    p.add_argument('--helper',type=Path,required=True);p.add_argument('--helper-sha256',required=True)
    p.add_argument('--artifact-receipt',type=Path,required=True,help='Verified Release Swift/Rust/bindings/kernel provenance JSON')
    p.add_argument('--out',type=Path,required=True);p.add_argument('--execute',action='store_true')
    a=p.parse_args()
    if not a.execute: raise SystemExit('No work executed. Pass --execute only in the authorized setup window.')
    manifest=json.loads((HERE/'workloads/manifest.json').read_text())
    if sha(a.cli)!=a.cli_sha256 or sha(a.helper)!=a.helper_sha256: raise ValueError('binary hash mismatch')
    for w in manifest['workloads']:
        source=a.inputs/w['source_filename']
        if sha(source)!=w['source_sha256'] or source.stat().st_size!=w['source_bytes']: raise ValueError('pinned source mismatch')
        if sha(HERE/'workloads'/w['pipeline_file'])!=w['pipeline_sha256']: raise ValueError('pipeline template mismatch')
    a.out.mkdir(parents=True,exist_ok=False)
    receipt={'status':'PREPARING','spec_sha256':sha(HERE/'workloads/manifest.json'),
             'cli_sha256':sha(a.cli),'helper_sha256':sha(a.helper),'artifact_receipt':json.loads(a.artifact_receipt.read_text()),
             'artifact_receipt_sha256':sha(a.artifact_receipt),'commands':[],'maps':[]}
    def run(argv,name):
        with (a.out/(name+'.stdout')).open('wb') as out, (a.out/(name+'.stderr')).open('wb') as err:
            try: code=subprocess.run(list(map(str,argv)),stdout=out,stderr=err,timeout=600).returncode
            except subprocess.TimeoutExpired:
                code='TIMEOUT'
        receipt['commands'].append({'argv':list(map(str,argv)),'exit':code})
        save(a.out/'preparation.json',receipt)
        if code!=0: raise RuntimeError(f'{name}: failed, existing logs retained')
    try:
        for w in manifest['workloads']:
            name=w['id']; package=a.out/(name+'.bcarto'); pipeline=json.loads((HERE/'workloads'/w['pipeline_file']).read_text())
            run([a.cli,'new',package,'--name',name,'--crs',w['display_crs']],name+'-new')
            mask_record=None
            if w['mask']:
                mask=a.out/(name+'-mask.gpkg'); mask_record=polygon(mask,w)
                run([a.cli,'add',package,mask,'--name',w['mask']['name']],name+'-mask')
                layers=json.loads((package/'project.json').read_text())['layers']
                if len(layers)!=1: raise ValueError('expected single mask layer')
                mask_id=layers[0]['id']
                run([a.cli,'layer',package,mask_id,'--hide'],name+'-hide')
                for node in pipeline['nodes']:
                    if node['operation']['type']=='vector_mask_v1':
                        if node['operation']['layer']!=w['mask']['layer_placeholder']: raise ValueError('unknown mask binding')
                        node['operation']['layer']=mask_id
            spec={'sources':[{'location':{'type':'linked_file','path':str((a.inputs/w['source_filename']).resolve())},
                    'band':1,'horizontal_crs':None,'vertical_unit':'metres','expected_revision':{'type':'sha256','value':w['source_sha256']},'tile_selection':None}],
                  'ownership':w['ownership'],'processing':{'mode':'explicit','grid':w['processing']},
                  'preprocessing':w['preprocessing'],'map_scale_denominator':w['map_scale_denominator'],
                  'pipeline':pipeline,'parent':None,'index':None}
            specpath=a.out/(name+'-import.json');save(specpath,spec)
            run([a.cli,'terrain','project',package,'add','--spec',specpath,'--name',name],name+'-terrain')
            run([a.helper,'freeze-view',package,*w['display_extent']],name+'-view')
            project=json.loads((package/'project.json').read_text()); layers=[l for l in project['layers'] if 'document' in l]
            if len(layers)!=1: raise ValueError('expected one terrain layer')
            layer=layers[0]; doc=layer['document']
            if doc['pipeline']!=pipeline or doc['processing']['grid']!=w['processing']: raise ValueError('stored pipeline/grid differs')
            if doc['map_scale_denominator']!=w['map_scale_denominator']: raise ValueError('stored scale differs')
            if project['view']['rotation_deg']!=0: raise ValueError('unexpected rotation')
            if [project['view']['extent'][k] for k in ('min_x','min_y','max_x','max_y')]!=w['display_extent']: raise ValueError('stored extent differs')
            run([a.cli,'terrain','project',package,'validate',layer['id']],name+'-validate')
            if w['mask']: run([a.cli,'terrain','project',package,'masks',layer['id'],'--verify'],name+'-mask-verify')
            receipt['maps'].append({'id':name,'package':str(package.resolve()),'terrain_layer':layer['id'],
                'project':project,'inventory':inventory(package),'mask_geometry':mask_record,'spec':w})
            save(a.out/'preparation.json',receipt)
        receipt['status']='PREPARED_NOT_QUALIFIED'
    except BaseException:
        receipt['status']='FAILED';save(a.out/'preparation.json',receipt);raise
    save(a.out/'preparation.json',receipt)

if __name__=='__main__': main()
