#!/usr/bin/env python3
"""Create a standalone managed fixture with typed CLI commands; default is spec-only."""
import argparse
import json
import shlex
import subprocess
from pathlib import Path
from common import ROOT,REFERENCE,PRESETS,sha,save,check_project,inventory

p=argparse.ArgumentParser(description=__doc__)
p.add_argument('--repo',type=Path,required=True)
p.add_argument('--dem',type=Path,required=True)
p.add_argument('--out',type=Path,required=True,help='new recipe directory')
p.add_argument('--create',action='store_true')
p.add_argument('--cli',type=Path)
p.add_argument('--cli-sha256')
a=p.parse_args();repo=a.repo.resolve();dem=a.dem.resolve();out=a.out.resolve()
recipe=next(f for f in json.loads((repo/'testdata/terrain/sources.json').read_text())['fixtures'] if f['id']=='alps-mattertal')
assert recipe['window_sha256']==REFERENCE['sources'][0]['location']['file']['sha256']
assert dem.stat().st_size==recipe['window_bytes'] and sha(dem)==recipe['window_sha256']
for name in ['local','sky']:
    actual=json.loads((repo/'testdata/terrain/illumination-reference'/f'{name}.json').read_text())['nodes'][0]['operation']
    assert actual==PRESETS[name]['pipeline']['nodes'][0]['operation'],name
if a.create:assert a.cli and a.cli_sha256 and sha(a.cli)==a.cli_sha256.lower(),'explicit matching CLI hash required'
out.mkdir(parents=True,exist_ok=False)
spec={'sources':[{'location':{'type':'linked_file','path':str(dem)},'band':1,'horizontal_crs':None,
    'vertical_unit':'metres','expected_revision':{'type':'sha256','value':recipe['window_sha256']},'tile_selection':None}],
    'ownership':'managed_copy','processing':{'mode':'explicit','grid':REFERENCE['processing']['grid']},
    'preprocessing':REFERENCE['preprocessing'],'map_scale_denominator':25000,
    'pipeline':PRESETS['sky']['pipeline'],'parent':None,'index':None}
save(out/'import-spec.json',spec)
receipt={'status':'SPEC_ONLY','source_recipe':recipe,'dem_sha256':sha(dem),'commands':[],
         'scope':'Fixed source/grid/graph semantics; regenerated UUIDs, manifests, timestamps and absence of unrelated vectors/presets are not historical package byte identity.'}
save(out/'receipt.json',receipt)
if a.create:
    cli=a.cli.resolve();package=out/'fixture.bcarto'
    def run(args,label):
        argv=[str(cli),*map(str,args)]
        try:r=subprocess.run(argv,capture_output=True,text=True,timeout=300)
        except subprocess.TimeoutExpired as e:
            receipt['status']='TIMEOUT';receipt['commands'].append({'label':label,'argv':argv,'timeout_seconds':300})
            save(out/'receipt.json',receipt)
            for suffix,v in [('stdout',e.stdout),('stderr',e.stderr)]: (out/f'{label}.{suffix}').write_bytes(v or b'')
            raise
        (out/f'{label}.stdout').write_text(r.stdout);(out/f'{label}.stderr').write_text(r.stderr)
        receipt['commands'].append({'label':label,'argv':argv,'shell':shlex.join(argv),'exit':r.returncode})
        receipt['status']='PREPARING' if r.returncode==0 else 'FAILED';save(out/'receipt.json',receipt)
        assert r.returncode==0,label
    run(['new',package,'--name','Local and Sky export reference','--crs','EPSG:2056'],'new')
    run(['terrain','project',package,'add','--spec',out/'import-spec.json','--name','Pinned Mattertal Local and Sky'],'add')
    for label in PRESETS:run(['terrain','project',package,'preset-put',ROOT/'recipes'/f'{label}-preset.json'],f'preset-{label}')
    layer,d=check_project(package)
    run(['terrain','project',package,'validate',layer],'validate')
    receipt.update(status='PASS',layer=layer,package_inventory=inventory(package),cli_sha256=sha(cli),projection_receipt=d['sources'][0]['preparation']['horizontal_operation'])
    save(out/'receipt.json',receipt);print(package)
else:print('Spec/receipt only; no CLI, network, build or render invoked')
