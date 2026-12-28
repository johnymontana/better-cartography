import io, json, struct, pathlib, urllib.parse
import requests, pyarrow.parquet as pq, pyarrow as pa, shapely
cache=pathlib.Path('engine/crates/carto-catalog/assets')
pin=json.loads((cache/'overture-parts.json').read_text())
descriptions=json.loads((cache/'descriptors.json').read_text())['descriptors']
assert pin['release']=='2026-12-16.0'
w,s,e,n=13.39,52.51,13.40,52.52
area=shapely.box(w,s,e,n)
def meets(box):return box['west']<=e and box['east']>=w and box['south']<=n and box['north']>=s
class S3Part(io.RawIOBase):
    def __init__(self,p):
        self.url=p['location']
        self.size=p['bytes']
        self.etag=p['etag']
        self.offset=0
        assert self.url.startswith('https://overturemaps-us-west-2.s3.us-west-2.amazonaws.com/release/2026-12-16.0/') and '?' not in self.url
    def readable(self): return True
    def seekable(self): return True
    def tell(self): return self.offset
    def seek(self,pos,whence=0):
        self.offset=[0,self.offset,self.size][whence]+pos
        assert 0<=self.offset<=self.size
        return self.offset
    def read(self,length=-1):
        global total,calls
        assert length>=0
        requested=min(length,self.size-self.offset)
        if requested==0:return b''
        calls+=1
        total+=requested
        assert total<=256*1024*1024 and calls<=256 and requested<=32*1024*1024
        start=self.offset
        last=start+requested-1
        with requests.get(self.url,headers={'Range':f'bytes={start}-{last}','If-Match':self.etag},stream=True,timeout=30,allow_redirects=False) as r:
            assert r.status_code==206 and r.headers['ETag']==self.etag
            assert r.headers['Content-Range']==f'bytes {start}-{last}/{self.size}'
            data=r.raw.read(requested+1)
            assert len(data)==requested
            self.offset+=requested
            return data
for dataset,projected in [('overture.places',['names.primary','taxonomy.primary','confidence']),('overture.buildings',['names.primary','class','height','num_floors']),('overture.transportation',['names.primary','subtype','class'])]:
    d=next(d for d in descriptions if d['id']==dataset)
    assert d['release']['id']==pin['release'] and d['licence']['status']=='known' and d['licence']['attribution']
    total=calls=declared=0
    ids=set()
    clips=[]
    for part in pin['parts'][dataset]:
        if not meets(part['bbox']):continue
        pf=pq.ParquetFile(S3Part(part))
        for i in range(pf.num_row_groups):
            group=pf.metadata.row_group(i)
            columns={group.column(j).path_in_schema:group.column(j) for j in range(group.num_columns)}
            bbox=[columns['bbox.'+name].statistics for name in ['xmin','xmax','ymin','ymax']]
            if bbox[0].min>e or bbox[1].max<w or bbox[2].min>n or bbox[3].max<s:continue
            declared+=sum(c.total_compressed_size for c in columns.values())
            assert declared<=256*1024*1024
            selected=['id','geometry','bbox']+projected
            assert all(p in columns for p in projected)
            table=pf.read_row_group(i,columns=selected,use_threads=False)
            import pyarrow.compute as pc
            box=table['bbox'].combine_chunks()
            small=table.filter(pc.and_(pc.and_(pc.less_equal(box.field('xmin'),e),pc.greater_equal(box.field('xmax'),w)),pc.and_(pc.less_equal(box.field('ymin'),n),pc.greater_equal(box.field('ymax'),s))))
            for ident,geometry in zip(small['id'].to_pylist(),small['geometry'].to_pylist()):
                feature=shapely.from_wkb(geometry)
                if not feature.intersects(area): continue
                clip=feature.intersection(area)
                assert not clip.is_empty and area.covers(clip) and ident.strip() and ident not in ids
                ids.add(ident)
                clips.append((ident,clip.wkb))
    assert len(ids)
    sink=io.BytesIO()
    pq.write_table(pa.table({'id':[c[0] for c in clips],'geometry':[c[1] for c in clips]}),sink)
    assert set(pq.ParquetFile(io.BytesIO(sink.getvalue())).read(use_threads=False)['id'].to_pylist())==ids
    print('BERLIN',dataset,pin['release'],len(ids),'features',calls,'requests',total,'wire body bytes',declared,'declared row group bytes',d['licence']['attribution'],flush=True)
