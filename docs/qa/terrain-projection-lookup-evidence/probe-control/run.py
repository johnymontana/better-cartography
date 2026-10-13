from pathlib import Path
import hashlib,json,os,shlex,shutil,subprocess,time
p=Path('/tmp/m2-490-path-control-01'); db=Path('/opt/homebrew/Cellar/proj/9.8.1/share/proj/proj.db')
def sha(q):return hashlib.sha256(q.read_bytes()).hexdigest()
def save(n,x):(p/n).write_text(json.dumps(x,indent=2)+'\n')
assert not (p/'result.json').exists()
flags=shlex.split(subprocess.check_output(['pkg-config','--cflags','--libs','gdal','proj'],text=True))
cmd=['clang++','-std=c++20','-O0','-g',str(p/'probe.cpp'),'-o',str(p/'probe'),*flags]
pre={'source_sha256':sha(p/'probe.cpp'),'compile_command':cmd,'gdal_version':subprocess.check_output(['pkg-config','--modversion','gdal'],text=True).strip(),'proj_version':subprocess.check_output(['pkg-config','--modversion','proj'],text=True).strip(),'database':str(db),'database_before_sha256':sha(db),'database_before_inode':db.stat().st_ino,'limit_seconds':10,'required_contexts':2000,'control':'no GDAL search-path getter or setter; fresh default PROJ contexts under the same version-query stress','global_configuration_changes':False,'database_mutations':False,'free_before_bytes':shutil.disk_usage(p).free}
save('preflight.json',pre)
with (p/'compile.log').open('wb') as log:
 r=subprocess.run(cmd,stdout=log,stderr=subprocess.STDOUT)
assert r.returncode==0,r.returncode
start=time.monotonic()
with (p/'stdout.json').open('wb') as out,(p/'stderr.log').open('wb') as err:
 r=subprocess.run([str(p/'probe')],stdout=out,stderr=err,timeout=15)
result={'exit_code':r.returncode,'elapsed_seconds':time.monotonic()-start,'binary_sha256':sha(p/'probe'),'stdout_sha256':sha(p/'stdout.json'),'stderr_sha256':sha(p/'stderr.log'),'database_after_sha256':sha(db),'database_after_inode':db.stat().st_ino,'database_exact':sha(db)==pre['database_before_sha256'] and db.stat().st_ino==pre['database_before_inode'],'probe':json.loads((p/'stdout.json').read_text()) if r.returncode>=0 else None}
save('result.json',result);print(json.dumps(result,indent=2))
