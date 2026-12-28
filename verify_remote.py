"""Probe only release metadata. Python 3 and pyarrow."""
import concurrent.futures, json, runpy, struct, sys, time, urllib.request
from pathlib import Path
import pyarrow as pa
import pyarrow.parquet as pq
s = runpy.run_path('scripts/overture-parts.py')
edition = '2026-12-16.0'
bundle = json.loads(s['BUNDLE'].read_text())
def get(key, start, end, length, etag):
    request = urllib.request.Request(s['BASE'] + '/' + key, headers={'Range': f'bytes={start}-{end}', 'If-Match': etag})
    with urllib.request.urlopen(request, timeout=60) as r:
        assert r.status == 206 and r.headers['ETag'] == etag
        assert r.headers['Content-Range'] == f'bytes {start}-{end}/{length}'
        body = r.read(end-start+2)
        assert len(body)==end-start+1
        return body
def verify(info):
    key,d=info
    for i in range(3):
        try:
            request = urllib.request.Request(s['BASE']+'/'+key, headers={'Range':'bytes=-8'})
            with urllib.request.urlopen(request,timeout=50) as r:
                assert r.status==206
                tail=r.read(9); assert tail[4:]==b'PAR1'
                h=r.headers
                n=int(h['Content-Range'].split('/')[1])
                assert h['Content-Range']==f'bytes {n-8}-{n-1}/{n}' and h['ETag']
                m=struct.unpack('<I',tail[:4])[0]
                assert 0<m<16*1024*1024 and n>m+12
            footer=get(key,n-8-m,n-9,n,h['ETag'])
            p=pq.ParquetFile(pa.BufferReader(b'PAR1'+footer+tail))
            geo=json.loads(p.metadata.metadata[b'geo'])
            assert geo['primary_column']=='geometry'
            g=geo['columns']['geometry']
            assert g['encoding']=='WKB' and 'crs' not in g and len(g['bbox'])==4
            types={(c.path,c.physical_type,c.converted_type) for c in p.schema}
            assert ('id','BYTE_ARRAY','UTF8') in types
            paths={c.path for c in p.schema}
            assert all(c['name'] in paths for c in d['columns']), (d['id'], paths)
            assert all('bbox.'+k in paths for k in ['xmin','ymin','xmax','ymax'])
            if key.split('/')[-1].startswith('part-00000-'):
                print(d['id'],g['geometry_types'], sorted(t for t in types if t[0] in [c['name'] for c in d['columns']]),flush=True)
            return {'location':s['BASE']+'/'+key,'bytes':n,'sha256':None,'etag':h['ETag'],'last_modified':h['Last-Modified'],'bbox':dict(zip(['west','south','east','north'],g['bbox']))}
        except OSError:
            if i==2: raise
            time.sleep(3*(i+1))
index={'release':edition,'parts':{}}
for d in bundle['descriptors']:
    if d['provider_id']!='overture' or d['product']=='buildings':continue
    prefix=s['prefix_of'](d).replace(d['release']['id'],edition)
    keys=s['list_keys'](prefix)
    assert keys and len(keys)==len(set(keys)) and all(k.startswith(prefix) and '?' not in k for k in keys)
    print(d['id'],len(keys),flush=True)
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        index['parts'][d['id']]=list(pool.map(verify,[(k,d) for k in keys]))
    Path('overture-additional.json').write_text(s['dump'](index))
