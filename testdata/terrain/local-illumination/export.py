#!/usr/bin/env python3
"""Repeat the five actual Final exports from a checked typed fixture; no builds."""
import argparse
import json
import shlex
import subprocess
from pathlib import Path
from common import ROOT,PRESETS,EXTENT,sha,save,inventory,document,check_project,normalize

p=argparse.ArgumentParser(description=__doc__)
p.add_argument('--project',type=Path,required=True);p.add_argument('--cli',type=Path,required=True)
p.add_argument('--cli-sha256',required=True);p.add_argument('--cli-commit',required=True)
p.add_argument('--out',type=Path,required=True,help='entirely new output directory')
a=p.parse_args();source=a.project.resolve();cli=a.cli.resolve();out=a.out.resolve()
assert sha(cli)==a.cli_sha256.lower(),'CLI hash mismatch'
assert len(a.cli_commit)==40 and all(c in '0123456789abcdef' for c in a.cli_commit.lower())
layer,source_doc=check_project(source);original=inventory(source)
out.mkdir(parents=True,exist_ok=False)
save(out/'source-before.json',original)
save(out/'provenance.json',{'binary':str(cli),'binary_sha256':sha(cli),'source_commit':a.cli_commit,
 'source_package':str(source),'layer':layer,'physical_page_mm':[120,120],'dpi':300,'extent':EXTENT,
 'stored_scale':25000,'scope':'Functional schedule selection; no GPU/performance or independent numerical-reference claim'})
commands=[];cases={}
def run(args,label):
    argv=[str(cli),*map(str,args)]
    try:r=subprocess.run(argv,capture_output=True,text=True,timeout=300)
    except subprocess.TimeoutExpired as e:
        commands.append({'label':label,'argv':argv,'timeout_seconds':300});save(out/'commands.json',commands)
        for suffix,v in [('stdout',e.stdout),('stderr',e.stderr)]: (out/f'{label}.{suffix}').write_bytes(v or b'')
        raise
    (out/f'{label}.stdout').write_text(r.stdout);(out/f'{label}.stderr').write_text(r.stderr)
    commands.append({'label':label,'argv':argv,'shell':shlex.join(argv),'exit':r.returncode});save(out/'commands.json',commands)
    assert r.returncode==0,label
for val in [8,16,60]:save(out/f'number-{val}.json',{'kind':'number','value':val})
for case,label in [('local','local'),('sky','sky'),('combined','combined'),('sky-preview16','sky'),('sky-final8','sky')]:
    package=out/f'{case}.bcarto'
    subprocess.run(['/bin/cp','-cR',str(source),str(package)],check=True)
    assert inventory(package)==original
    run(['terrain','project',package,'preset-apply',layer,PRESETS[label]['id']],case+'-preset')
    assert normalize(document(package,layer)['pipeline'])==normalize(PRESETS[label]['pipeline'])
    if case.startswith('sky'):
        node=next(n['id'] for n in document(package,layer)['pipeline']['nodes'] if n['operation']['type']=='horizon_sky_view_v1')
        edits=[('preview.directions',16)] if case=='sky-preview16' else [('final_sampling.directions',8),('final_sampling.sample_spacing_m',60)] if case=='sky-final8' else []
        for key,value in edits:run(['terrain','project',package,'parameter',layer,node,key,out/f'number-{value}.json'],case+'-'+key)
    run(['terrain','project',package,'validate',layer],case+'-validate')
    d=document(package,layer);assert d['map_scale_denominator']==25000
    for key in ['sources','processing','preprocessing','managed_files']:assert d[key]==source_doc[key],(case,key)
    before=inventory(package)
    for name,entry in before.items():
        if name.startswith('assets/'):assert entry==original[name]
    save(out/f'{case}-before-export.json',before);save(out/f'{case}-document.json',d)
    output=out/f'{case}-final-300.png'
    run(['export',package,'--out',output,'--extent',','.join(map(str,EXTENT)),'--page','120x120','--dpi','300','--terrain-layer',layer,'--transparent','--world-file'],case+'-export')
    after=inventory(package);save(out/f'{case}-after-export.json',after);assert after==before
    cases[case]={'package':str(package),'output':str(output),'package_unchanged_by_export':True,'physical_inputs_unchanged':True,
      'files':{f.name:{'bytes':f.stat().st_size,'sha256':sha(f)} for f in [output,output.with_suffix('.pgw'),output.with_suffix('.prj')]}}
    save(out/'cases.json',cases)
assert inventory(source)==original;save(out/'source-after.json',inventory(source))
print('Five exports complete; run analyze.py on this new directory')
