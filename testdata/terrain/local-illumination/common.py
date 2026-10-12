"""Pinned input admission for the portable #312 evidence recipe; no renderer."""
import hashlib
import json
from pathlib import Path

if not __debug__:
    raise RuntimeError('Do not use -O/PYTHONOPTIMIZE; assertions enforce this recipe')
ROOT = Path(__file__).resolve().parent
REFERENCE = json.loads((ROOT/'recipes/source-document.json').read_text())
EXTENT = [2608731.6749807,1111122.39397941,2611731.6749807,1114122.39397941]
PRESETS = {k: json.loads((ROOT/'recipes'/f'{k}-preset.json').read_text())
           for k in ['local','sky','combined']}

def sha(path):
    h=hashlib.sha256()
    with Path(path).open('rb') as f:
        for b in iter(lambda:f.read(1<<20),b''): h.update(b)
    return h.hexdigest()

def save(path,obj):
    Path(path).write_text(json.dumps(obj,indent=2,ensure_ascii=False)+'\n')

def inventory(path):
    return {p.relative_to(path).as_posix():{'bytes':p.stat().st_size,'sha256':sha(p)}
            for p in sorted(Path(path).rglob('*')) if p.is_file()}

def normalize(pipeline):
    ids={n['id']:i for i,n in enumerate(pipeline['nodes'])}
    assert len(ids)==len(pipeline['nodes'])
    def visit(v):
        if isinstance(v,dict):return {k:(ids[x] if k=='id' and x in ids else visit(x)) for k,x in v.items()}
        if isinstance(v,list):return [visit(x) for x in v]
        return v
    return visit(pipeline)

def document(package,layer):
    p=json.loads((package/'project.json').read_text())
    assert p['crs']==REFERENCE['processing']['grid']['crs']
    return next(l['document'] for l in p['layers'] if l['id']==layer)

def check_project(package):
    project=json.loads((package/'project.json').read_text())
    candidates=[l for l in project['layers'] if 'document' in l]
    assert len(candidates)==1,'one root terrain layer required'
    layer=candidates[0]['id'];d=document(package,layer)
    assert d['processing']==REFERENCE['processing']
    assert d['preprocessing']==REFERENCE['preprocessing']
    assert d['map_scale_denominator']==25000
    assert normalize(d['pipeline'])==normalize(PRESETS['sky']['pipeline'])
    assert len(d['sources'])==1 and not d.get('retouch') and not d.get('legacy')
    s,e=d['sources'][0],REFERENCE['sources'][0]
    for k in ['revision','horizontal_crs','geo_transform','size','band']:assert s[k]==e[k],k
    assert s['location']['type']=='managed'
    f=s['location']['file'];ef=e['location']['file']
    assert (f['bytes'],f['sha256'])==(ef['bytes'],ef['sha256'])
    op=s['preparation']['horizontal_operation'];old=e['preparation']['horizontal_operation']
    for k in ['pipeline','source_crs','processing_crs','area_of_interest_wgs84','source_epoch','processing_epoch','grids']:assert op[k]==old[k],k
    assert f in d['managed_files']
    assert s['preparation']['dependency_manifest'] in d['managed_files']
    for f in d['managed_files']:
        p=(package/f['path']).resolve()
        assert p.is_relative_to(package.resolve())
        assert p.stat().st_size==f['bytes'] and sha(p)==f['sha256']
    for label,expected in PRESETS.items():
        actual=project['terrain_presets'][expected['id']]
        assert (actual['version'],actual['revision'],actual['map_scale_denominator'])==(1,1,25000)
        assert normalize(actual['pipeline'])==normalize(expected['pipeline']),label
    return layer,d
