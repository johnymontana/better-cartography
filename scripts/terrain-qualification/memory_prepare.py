#!/usr/bin/env python3
"""Prepare the three fixed analytic memory inputs. Explicit setup; never build/render."""
import argparse
import copy
import json
from pathlib import Path
import subprocess

from prepare import sha, save, inventory, polygon

HERE = Path(__file__).resolve().parent
SPEC = HERE / 'workloads/memory.json'


def case(spec, size):
    if size not in (512, 2048, 4096):
        raise ValueError('only the three declared source sizes are admitted')
    x, top = spec['origin']; side = size * spec['resolution_m']
    # The 8:5 output contains the complete square grid, widening X only.
    extent = [x - side * .3, top - side, x + side * 1.3, top]
    return {'id': f'memory-{size}', 'source_cells': size * size,
            'source_bounds': [x, top-side, x+side, top], 'display_extent': extent,
            'display_crs': 'EPSG:2056', 'map_scale_denominator': spec['map_scale_denominator'],
            'processing': {'crs': spec['crs'], 'origin': spec['origin'],
                           'resolution_m': spec['resolution_m'], 'width': size, 'height': size},
            'mask': spec['mask'], 'preprocessing': spec['preprocessing']}


def create_source(path, spec, w):
    # Fixture generation is blockwise and outside every measured helper process.
    import numpy as np
    from osgeo import gdal, osr
    gdal.UseExceptions()
    n = w['processing']['width']
    ds = gdal.GetDriverByName('GTiff').Create(str(path), n, n, 1, gdal.GDT_Float32,
                                             options=spec['geotiff_options'])
    if ds is None: raise RuntimeError('cannot create analytic DEM')
    srs = osr.SpatialReference(); srs.ImportFromEPSG(2056)
    ds.SetProjection(srs.ExportToWkt())
    x, top = spec['origin']; resolution = spec['resolution_m']
    transform = [x, resolution, 0., top, 0., -resolution]
    ds.SetGeoTransform(transform)
    band = ds.GetRasterBand(1); band.SetUnitType('m')
    for row in range(0, n, 256):
        y = np.arange(row, min(row+256, n), dtype=np.int64)[:, None]
        for column in range(0, n, 256):
            x = np.arange(column, min(column+256, n), dtype=np.int64)[None, :]
            values = (500. + (x % 127)/8. - (y % 113)/16.).astype(np.float32)
            band.WriteArray(values, column, row)
    ds.FlushCache(); band = ds = None
    ds = gdal.Open(str(path), gdal.GA_ReadOnly)
    if ds is None or (ds.RasterXSize, ds.RasterYSize, ds.RasterCount) != (n,n,1):
        raise ValueError('generated source dimensions differ')
    band = ds.GetRasterBand(1)
    if band.DataType != gdal.GDT_Float32 or band.GetNoDataValue() is not None:
        raise ValueError('generated source type/nodata differ')
    if list(ds.GetGeoTransform()) != transform or not ds.GetSpatialRef().IsSame(srs):
        raise ValueError('generated source grid/CRS differ')
    probes = []
    for column, row in [(0,0), (n-1,0), (0,n-1), (n-1,n-1), (n//2,n//2)]:
        actual = float(band.ReadAsArray(column,row,1,1)[0,0])
        expected = 500. + (column % 127)/8. - (row % 113)/16.
        if actual != expected: raise ValueError('analytic sample differs')
        probes.append({'column':column,'row':row,'height_m':actual})
    result = {'path': str(path.resolve()), 'bytes': path.stat().st_size, 'sha256': sha(path),
              'transform': transform, 'crs_wkt': ds.GetProjection(), 'block_size': band.GetBlockSize(),
              'gdal_version': gdal.VersionInfo('--version'), 'numpy_version': np.__version__,
              'formula': spec['formula'], 'probes':probes,
              'provenance':'Synthetic analytic input; no external dataset or measured output'}
    band = ds = None
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('cli','helper','artifact-receipt','out'):
        parser.add_argument('--'+name, type=Path, required=True)
    parser.add_argument('--cli-sha256', required=True)
    parser.add_argument('--helper-sha256', required=True)
    parser.add_argument('--execute', action='store_true')
    args = parser.parse_args()
    if not args.execute: raise SystemExit('No work executed; setup requires an authorized --execute slot.')
    spec = json.loads(SPEC.read_text())
    if spec['sizes'] != [512,2048,4096] or spec['output']['width'] != 2048 or spec['output']['height'] != 1280:
        raise ValueError('fixed memory matrix changed')
    if sha(args.cli) != args.cli_sha256 or sha(args.helper) != args.helper_sha256:
        raise ValueError('accepted binary hash mismatch')
    template = HERE/'workloads'/spec['pipeline_file']
    if sha(template) != spec['pipeline_sha256']: raise ValueError('frozen Swiss graph changed')
    artifact = json.loads(args.artifact_receipt.read_text())
    if artifact.get('swift_profile') != 'Release' or artifact.get('rust_profile') != 'Release':
        raise ValueError('verified Release artifact receipt required')
    args.out.mkdir(parents=True, exist_ok=False)
    args.out = args.out.resolve()
    receipt = {'version':1, 'status':'PREPARING', 'spec':spec, 'spec_sha256':sha(SPEC),
               'script_sha256':sha(__file__), 'cli_sha256':sha(args.cli), 'helper_sha256':sha(args.helper),
               'artifact':artifact, 'artifact_receipt_sha256':sha(args.artifact_receipt),
               'commands':[], 'maps':[]}
    def run(argv, name):
        argv = list(map(str,argv))
        with (args.out/(name+'.stdout')).open('wb') as stdout, (args.out/(name+'.stderr')).open('wb') as stderr:
            try: code = subprocess.run(argv, stdout=stdout, stderr=stderr, timeout=600).returncode
            except subprocess.TimeoutExpired: code = 'TIMEOUT'
        receipt['commands'].append({'argv':argv,'exit':code})
        save(args.out/'preparation.json',receipt)
        if code != 0: raise RuntimeError(name+': command failed; logs retained')
    try:
        for size in spec['sizes']:
            w = case(spec,size); name = w['id']; source = args.out/(name+'.tif')
            source_record = create_source(source,spec,w)
            package = args.out/(name+'.bcarto')
            run([args.cli,'new',package,'--name',name,'--crs','EPSG:2056'],name+'-new')
            mask = args.out/(name+'-mask.gpkg'); mask_record = polygon(mask,w)
            run([args.cli,'add',package,mask,'--name',spec['mask']['name']],name+'-mask')
            layers = json.loads((package/'project.json').read_text())['layers']
            if len(layers) != 1: raise ValueError('expected exactly one vector mask layer')
            mask_id = layers[0]['id']
            run([args.cli,'layer',package,mask_id,'--hide'],name+'-hide')
            pipeline = copy.deepcopy(json.loads(template.read_text()))
            bound = 0
            for node in pipeline['nodes']:
                if node['operation']['type'] == 'vector_mask_v1':
                    if node['operation']['layer'] != spec['mask']['layer_placeholder']:
                        raise ValueError('unexpected mask placeholder')
                    node['operation']['layer'] = mask_id; bound += 1
            if bound != 1: raise ValueError('expected one unchanged mask graph input')
            imported = {'sources':[{'location':{'type':'linked_file','path':str(source)}, 'band':1,
                        'horizontal_crs':None,'vertical_unit':'metres','expected_revision':{'type':'sha256','value':source_record['sha256']},
                        'tile_selection':None}], 'ownership':spec['ownership'],
                        'processing':{'mode':'explicit','grid':w['processing']},
                        'preprocessing':w['preprocessing'],'map_scale_denominator':w['map_scale_denominator'],
                        'pipeline':pipeline,'parent':None,'index':None}
            import_path = args.out/(name+'-import.json'); save(import_path,imported)
            run([args.cli,'terrain','project',package,'add','--spec',import_path,'--name',name],name+'-terrain')
            run([args.helper,'freeze-view',package,*w['display_extent']],name+'-view')
            project = json.loads((package/'project.json').read_text())
            terrain = [layer for layer in project['layers'] if 'document' in layer]
            if len(terrain) != 1: raise ValueError('expected one terrain layer')
            layer = terrain[0]; document = layer['document']
            if document['processing']['grid'] != w['processing'] or document['pipeline'] != pipeline:
                raise ValueError('source grid or numerical graph changed')
            if document['preprocessing'] != w['preprocessing'] or document['map_scale_denominator'] != 100000.:
                raise ValueError('physical preprocessing or stored scale changed')
            if project['view']['rotation_deg'] != 0 or [project['view']['extent'][k] for k in ('min_x','min_y','max_x','max_y')] != w['display_extent']:
                raise ValueError('view no longer contains exact complete source')
            before = inventory(package)
            run([args.cli,'terrain','project',package,'validate',layer['id']],name+'-validate')
            run([args.cli,'terrain','project',package,'show',layer['id'],'--verify'],name+'-source-verify')
            run([args.cli,'terrain','project',package,'masks',layer['id'],'--verify'],name+'-mask-verify')
            if inventory(package) != before or sha(source) != source_record['sha256']:
                raise ValueError('verification mutated source or package')
            receipt['maps'].append({'id':name,'package':str(package),'terrain_layer':layer['id'],
                'case':w,'source':source_record,'project':project,'inventory':before,'mask_geometry':mask_record})
            save(args.out/'preparation.json',receipt)
        receipt['status'] = 'PREPARED_NOT_QUALIFIED'
    except BaseException:
        receipt['status'] = 'FAILED'; save(args.out/'preparation.json',receipt); raise
    save(args.out/'preparation.json',receipt)


if __name__ == '__main__': main()
