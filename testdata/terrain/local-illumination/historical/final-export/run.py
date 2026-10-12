from pathlib import Path
import subprocess, json, hashlib, shlex, sys, zlib, struct, math
ROOT=Path('/tmp/m2-312-final-export')
SOURCE=Path('/tmp/m2-312-native/local-sky-saveas.bcarto')
CLI=Path('/tmp/m2-315-native/bin/carto-cd6496a')
LAYER='c90d7e7e-d31e-4f25-8cab-db4eda18f056'
EXTENT='2608731.6749807,1111122.39397941,2611731.6749807,1114122.39397941'
def sha(p): return hashlib.sha256(p.read_bytes()).hexdigest()
def inventory(p): return {str(f.relative_to(p)):{'bytes':f.stat().st_size,'sha256':sha(f)} for f in sorted(p.rglob('*')) if f.is_file()}
def save(name,value): (ROOT/name).write_text(json.dumps(value,indent=2,ensure_ascii=False)+'\n')
def document(p): return next(l['document'] for l in json.loads((p/'project.json').read_text())['layers'] if l['id']==LAYER)
original=inventory(SOURCE);save('source-before.json',original)
source_doc=document(SOURCE)
commands=[]
def run(args,label):
 command=[str(CLI),*map(str,args)]
 print(label,flush=True)
 p=subprocess.run(command,capture_output=True,text=True,timeout=300)
 (ROOT/(label+'.stdout')).write_text(p.stdout);(ROOT/(label+'.stderr')).write_text(p.stderr)
 commands.append({'label':label,'argv':command,'shell':shlex.join(command),'exit':p.returncode})
 save('commands.json',commands)
 if p.returncode: raise RuntimeError(label+' failed: '+p.stderr)
 return p.stdout
save('provenance.json',{'binary':str(CLI),'binary_bytes':CLI.stat().st_size,'binary_sha256':sha(CLI),'source_commit':'cd6496ac254fdb0a2ed7108165407174ee045351','merged_export':'a98be4e6d5aef806aeba04ad9a9265a6b1023048','source_package':str(SOURCE),'mode':'functional checks, not timings','physical_page_mm':[120,120],'dpi':300,'extent':[float(v) for v in EXTENT.split(',')],'stored_scale':25000,'read_only_export':True})
for val in [8,16,60]: save('number-'+str(val)+'.json',{'kind':'number','value':val})
cases={}
for case,preset in [('local','QA 312 · Local'),('sky','QA 312 · Sky'),('combined','QA 312 · Combined'),('sky-preview16','QA 312 · Sky'),('sky-final8','QA 312 · Sky')]:
 package=ROOT/(case+'.bcarto')
 if package.exists(): raise RuntimeError('refuse to overwrite existing evidence '+str(package))
 subprocess.run(['/bin/cp','-cR',str(SOURCE),str(package)],check=True)
 assert inventory(package)==original
 run(['terrain','project',package,'preset-apply',LAYER,preset],case+'-preset')
 if case.startswith('sky'):
  node=next(n['id'] for n in document(package)['pipeline']['nodes'] if n['operation']['type']=='horizon_sky_view_v1')
  edits=[]
  if case=='sky-preview16': edits=[('preview.directions',16)]
  if case=='sky-final8': edits=[('final_sampling.directions',8),('final_sampling.sample_spacing_m',60)]
  for key,value in edits:
   run(['terrain','project',package,'parameter',LAYER,node,key,ROOT/('number-'+str(value)+'.json')],case+'-'+key)
 run(['terrain','project',package,'validate',LAYER],case+'-validate')
 d=document(package)
 assert d['map_scale_denominator']==25000
 for key in ['sources','processing','preprocessing','managed_files']:
  assert d[key]==source_doc[key],(case,key)
 before=inventory(package);save(case+'-before-export.json',before)
 for name,entry in before.items():
  if name.startswith('assets/'):
   assert entry==original[name],(case,name)
 save(case+'-document.json',d)
 output=ROOT/(case+'-final-300.png')
 run(['export',package,'--out',output,'--extent',EXTENT,'--page','120x120','--dpi','300','--terrain-layer',LAYER,'--transparent','--world-file'],case+'-export')
 after=inventory(package);save(case+'-after-export.json',after)
 assert after==before,case+' export mutated package'
 cases[case]={'package':str(package),'output':str(output),'package_unchanged_by_export':True,'physical_inputs_unchanged':True,'files':{p.name:{'bytes':p.stat().st_size,'sha256':sha(p)} for p in [output,output.with_suffix('.pgw'),output.with_suffix('.prj')]}}
 save('cases.json',cases)
assert inventory(SOURCE)==original
save('source-after.json',inventory(SOURCE))
print('ALL FIVE EXPORTS PASSED; ORIGINAL AND EXPORT PACKAGE INVENTORIES EXACT',flush=True)
