#!/usr/bin/env python3
"""Recreate the genuine fixed Swiss graph through typed CLI commands; no build/download."""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import shlex
import subprocess

ROOT=Path(__file__).resolve().parent
spec=importlib.util.spec_from_file_location('portable_verify',ROOT/'verify.py')
v=importlib.util.module_from_spec(spec);spec.loader.exec_module(v)


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--repo',type=Path,required=True)
    p.add_argument('--dem',type=Path,required=True)
    p.add_argument('--out',type=Path,required=True,help='new directory for receipt/spec and fixture.bcarto')
    p.add_argument('--cli',type=Path)
    p.add_argument('--cli-sha256')
    p.add_argument('--create',action='store_true',help='explicitly run typed CLI new/add/preset commands; default writes spec only')
    args=p.parse_args();repo=args.repo.resolve();dem=args.dem.resolve();out=args.out.resolve()
    source=json.loads((repo/'testdata/terrain/sources.json').read_text())
    recipe=next(f for f in source['fixtures'] if f['id']=='alps-mattertal')
    assert recipe['window_sha256']==v.REFERENCE['sources'][0]['location']['file']['sha256']
    assert dem.stat().st_size==recipe['window_bytes'] and v.oracle.sha(dem)==recipe['window_sha256'], 'fetch/verify the checksum-pinned original DEM first'
    preset_path=repo/'engine/crates/carto-session/src/terrain/presets/swiss-500000-v1.json'
    preset=json.loads(preset_path.read_text())
    assert (preset['id'],preset['revision'],preset['map_scale_denominator'])==('swiss-generalization-v1-500000',1,500000.0)
    assert v.normalize_pipeline(preset['pipeline'])==v.normalize_pipeline(v.REFERENCE['pipeline'])
    if args.create:
        assert args.cli and args.cli_sha256, '--create requires explicit --cli and --cli-sha256'
        assert v.oracle.sha(args.cli)==args.cli_sha256.lower(), 'CLI hash mismatch'
    out.mkdir(parents=True,exist_ok=False)
    request={'sources':[{'location':{'type':'linked_file','path':str(dem)},'band':1,
        'horizontal_crs':None,'vertical_unit':'metres',
        'expected_revision':{'type':'sha256','value':recipe['window_sha256']},'tile_selection':None}],
        'ownership':'managed_copy','processing':{'mode':'explicit','grid':v.FROZEN_PLAN['grid']},
        'preprocessing':v.REFERENCE['preprocessing'],'map_scale_denominator':500000.0,
        'pipeline':None,'parent':None,'index':None}
    v.oracle.save(out/'import-spec.json',request)
    tracked=['testdata/terrain/fetch.py','testdata/terrain/sources.json',str(preset_path.relative_to(repo)),
        'engine/crates/carto-session/src/terrain.rs','engine/crates/carto-cli/src/terrain/authoring.rs']
    receipt={'status':'SPEC_ONLY' if not args.create else 'CREATING','dem':str(dem),
        'dem_sha256':recipe['window_sha256'],'source_recipe':recipe,'grid':v.FROZEN_PLAN['grid'],
        'preset_id':preset['id'],'preset_revision':preset['revision'],
        'repo_head':subprocess.check_output(['git','-C',str(repo),'rev-parse','HEAD'],text=True).strip(),
        'source_hashes':{name:v.oracle.sha(repo/name) for name in tracked},'commands':[]}
    v.oracle.save(out/'fixture-receipt.json',receipt)
    if not args.create:
        print('Spec and source/hash receipt written. No CLI, download or render executed.');return
    cli=args.cli.resolve();package=out/'fixture.bcarto'
    def run(arguments,label):
        argv=[str(cli),*map(str,arguments)]
        try:
            r=subprocess.run(argv,capture_output=True,text=True,timeout=300)
        except subprocess.TimeoutExpired as e:
            receipt['commands'].append({'argv':argv,'label':label,'status':'TIMEOUT'})
            receipt['status']='FAILED';v.oracle.save(out/'fixture-receipt.json',receipt)
            for suffix,data in [('stdout',e.stdout),('stderr',e.stderr)]:
                (out/(label+'.'+suffix)).write_bytes(data or b'')
            raise
        (out/(label+'.stdout')).write_text(r.stdout);(out/(label+'.stderr')).write_text(r.stderr)
        receipt['commands'].append({'argv':argv,'shell':shlex.join(argv),'label':label,'exit':r.returncode})
        receipt['status']='CREATING' if r.returncode==0 else 'FAILED'
        v.oracle.save(out/'fixture-receipt.json',receipt)
        assert r.returncode==0,f'{label} failed; files/logs preserved'
    run(['new',package,'--name','ScaleBlend physical-DPI reference','--crs','EPSG:2056'],'new')
    run(['terrain','project',package,'add','--spec',out/'import-spec.json','--name','Pinned Alps Swiss v1'],'add')
    project=json.loads((package/'project.json').read_text())
    layers=[l for l in project['layers'] if 'document' in l]
    assert len(layers)==1;layer=layers[0]['id']
    run(['terrain','project',package,'preset-builtin',layer,preset['id']],'preset')
    run(['terrain','project',package,'validate',layer],'validate')
    layer,document=v.check_project(package,layer)
    receipt.update(status='PASS',cli_sha256=v.oracle.sha(cli),layer=layer,
        package_inventory=v.oracle.inventory(package),projection_receipt=document['sources'][0]['preparation']['horizontal_operation'],
        scope='Same pinned numeric source, processing/preprocessing and preset graph; regenerated IDs/timestamps/provenance receipts are not historical package-byte equality.')
    v.oracle.save(out/'fixture-receipt.json',receipt)
    print(package)


if __name__=='__main__':main()
