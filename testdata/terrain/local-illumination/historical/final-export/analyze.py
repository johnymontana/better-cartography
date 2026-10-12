from pathlib import Path
import json,struct,zlib,hashlib,math
ROOT=Path('/tmp/m2-312-final-export')
def decode(path):
 b=path.read_bytes();assert b[:8]==b'\x89PNG\r\n\x1a\n'
 pos=8;payload=[];density=None
 while pos<len(b):
  n=struct.unpack('>I',b[pos:pos+4])[0];name=b[pos+4:pos+8];data=b[pos+8:pos+8+n];crc=struct.unpack('>I',b[pos+8+n:pos+12+n])[0]
  assert zlib.crc32(name+data)&0xffffffff==crc
  pos+=n+12
  if name==b'IHDR': w,h,depth,color,compression,filtering,interlace=struct.unpack('>IIBBBBB',data)
  if name==b'IDAT':payload.append(data)
  if name==b'pHYs':density=struct.unpack('>IIB',data)
 assert (depth,color,compression,filtering,interlace)==(8,6,0,0,0)
 raw=zlib.decompress(b''.join(payload));stride=w*4
 assert len(raw)==h*(stride+1)
 out=bytearray(w*h*4);prev=bytearray(stride)
 for y in range(h):
  start=y*(stride+1);kind=raw[start];row=bytearray(raw[start+1:start+1+stride])
  if kind==1:
   for x in range(4,stride):row[x]=(row[x]+row[x-4])&255
  elif kind==2:
   for x in range(stride):row[x]=(row[x]+prev[x])&255
  elif kind==3:
   for x in range(stride):row[x]=(row[x]+((row[x-4] if x>=4 else 0)+prev[x])//2)&255
  elif kind==4:
   for x in range(stride):
    a=row[x-4] if x>=4 else 0;b=prev[x];c=prev[x-4] if x>=4 else 0;p=a+b-c
    pa,pb,pc=abs(p-a),abs(p-b),abs(p-c)
    row[x]=(row[x]+(a if pa<=pb and pa<=pc else b if pb<=pc else c))&255
  else:assert kind==0
  out[y*stride:(y+1)*stride]=row;prev=row
 return w,h,bytes(out),density
cases=json.loads((ROOT/'cases.json').read_text());images={};summary={}
for key,case in cases.items():
 w,h,p,density=decode(Path(case['output']));assert (w,h)==(1417,1417)
 images[key]=p
 summary[key]={'width':w,'height':h,'decoded_rgba_sha256':hashlib.sha256(p).hexdigest(),'pHYs':density,'opaque_pixels':sum(a==255 for a in p[3::4]),'transparent_pixels':sum(a==0 for a in p[3::4]),'non_gray_pixels':sum(p[i]!=p[i+1] or p[i+1]!=p[i+2] for i in range(0,len(p),4))}
 assert summary[key]['opaque_pixels']==w*h
 assert summary[key]['non_gray_pixels']==0
world={k:Path(v['output']).with_suffix('.pgw').read_bytes() for k,v in cases.items()}
prj={k:Path(v['output']).with_suffix('.prj').read_bytes() for k,v in cases.items()}
assert len(set(world.values()))==1 and len(set(prj.values()))==1
coeff=[float(v) for v in world['sky'].decode().split()]
expected=[3000/1417,0,0,-3000/1417,2608731.6749807+1500/1417,1114122.39397941-1500/1417]
assert all(abs(a-b)<=1e-9 for a,b in zip(coeff,expected))
assert all(s['pHYs']==(11811,11811,1) for s in summary.values())
assert images['sky']==images['sky-preview16'],'Preview-only change affected Final export'
assert images['sky']!=images['sky-final8'],'Changed Final schedule is not discriminating'
a=images['sky'];b=images['sky-final8'];d=[abs(a[i]-b[i]) for i in range(0,len(a),4)];maxd=max(d);idx=d.index(maxd);x=idx%1417;y=idx//1417
lut=[(v/255/12.92 if v/255<=.04045 else ((v/255+.055)/1.055)**2.4) for v in range(256)]
linear=[abs(lut[a[i]]-lut[b[i]]) for i in range(0,len(a),4)]
comparisons={'preview_only_decoded_exact':True,'preview_only_file_exact':cases['sky']['files']['sky-final-300.png']['sha256']==cases['sky-preview16']['files']['sky-preview16-final-300.png']['sha256'],'final_changed_pixel_count':sum(v!=0 for v in d),'total_pixels':len(d),'final_changed_pixel_fraction':sum(v!=0 for v in d)/len(d),'max_rgb_code_difference':maxd,'mean_absolute_rgb_code_difference':sum(d)/len(d),'linear_max_absolute_difference':max(linear),'linear_rmse':math.sqrt(sum(v*v for v in linear)/len(linear)),'alpha_exact':a[3::4]==b[3::4],'largest_difference_control':{'pixel_xy':[x,y],'world_xy':[2608731.6749807+(x+.5)*3000/1417,1114122.39397941-(y+.5)*3000/1417],'sky32_code':a[idx*4],'sky8_code':b[idx*4]},'world_files_exact':True,'world_file_coefficients':coeff,'world_file_literal_max_error_m':max(abs(a-b) for a,b in zip(coeff,expected)),'projection_files_exact':True,'reference_limit':'No independent same-grid numerical8/60 export reference was available; this is an actual schedule discriminator, not an independent numerical oracle.'}
for key in ['local','combined']:
 comparisons[key+'_differs_from_sky']=images[key]!=images['sky']
expected_keys={'sky-preview16':'preview','sky-final8':'final_sampling'}
def without_ids(doc):
 nodes=doc['pipeline']['nodes'];index={n['id']:i for i,n in enumerate(nodes)}
 def norm(v):
  if isinstance(v,dict):return {k:(index[vv] if k=='id' and vv in index else norm(vv)) for k,vv in v.items()}
  if isinstance(v,list):return [norm(x) for x in v]
  return v
 return norm(doc)
base=without_ids(json.loads((ROOT/'sky-document.json').read_text()))
def diffs(a,b,path=''):
 if type(a)!=type(b):return [(path,a,b)]
 if isinstance(a,dict):return sum((diffs(a.get(k),b.get(k),path+'/'+k) for k in sorted(set(a)|set(b))),[])
 if isinstance(a,list):return sum((diffs(x,y,path+'/'+str(i)) for i,(x,y) in enumerate(zip(a,b))),[]) if len(a)==len(b) else [(path,a,b)]
 return [] if a==b else [(path,a,b)]
comparisons['normalized_document_diffs']={k:diffs(base,without_ids(json.loads((ROOT/(k+'-document.json')).read_text()))) for k in expected_keys}
result={'images':summary,'comparisons':comparisons,'checks':'asserted all five images1417²,allopaque,grayscale,world/PRJidentical,Preview exact,Final distinct; raw metrics have no fitted pass tolerance'}
(ROOT/'analysis.json').write_text(json.dumps(result,indent=2)+'\n')
print(json.dumps(result,indent=2))
