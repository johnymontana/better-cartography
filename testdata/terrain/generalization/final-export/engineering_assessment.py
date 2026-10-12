"""Reproducible scientific comparison figure from existing exports and numeric DEM."""
from pathlib import Path
import json, hashlib, argparse
from PIL import Image, ImageDraw, ImageFont
parser=argparse.ArgumentParser(description=__doc__)
parser.add_argument('--run',type=Path,required=True,help='disposable run with exports and independent-dem.json')
parser.add_argument('--font',default='/System/Library/Fonts/Supplemental/Arial.ttf',help='TrueType font used only for evidence annotations')
args=parser.parse_args();r=args.run.resolve()
p=json.loads((r/'plan.json').read_text()); dem=json.loads((r/'independent-dem.json').read_text())
x0,y0,x1,y1=p['extent']; z=dem['z']
controls=[
 {'id':'R1','label':'eastern crest','kind':'ridge','color':'#bd2256','offsets':[(2340,900),(2370,1200),(2430,1500),(2490,1800),(2490,2100)],'profile':[(dx,1500) for dx in range(1950,2911,30)],'centre':(2430,1500)},
 {'id':'R2','label':'western spur','kind':'ridge','color':'#9a6800','offsets':[(300,1830),(450,1920),(600,1860),(750,2010),(900,2040)],'profile':[(450,dy) for dy in range(1620,2221,30)],'centre':(450,1920)},
 {'id':'V1','label':'central valley','kind':'valley','color':'#1268b1','offsets':[(1050,900),(1080,1200),(1110,1500),(1230,1800),(1410,2100),(1680,2400),(1890,2700)],'profile':[(dx,1500) for dx in range(630,1591,30)],'centre':(1110,1500)}
]
for c in controls:
 c['epsg2056_points']=[[x0+dx,y0+dy] for dx,dy in c['offsets']]
 c['heights_m']=[z[dy//30][dx//30] for dx,dy in c['offsets']]
 c['profile_samples']=[{'easting':x0+dx,'northing':y0+dy,'height_m':z[dy//30][dx//30]} for dx,dy in c['profile']]
 cx,cy=c['centre']; c['centre_height_m']=z[cy//30][cx//30]
 c['profile_endpoint_heights_m']=[c['profile_samples'][i]['height_m'] for i in [0,-1]]
(r/'engineering-controls.json').write_text(json.dumps({'scope':'Post-execution engineering visual assessment, not numeric threshold selection. Descriptive controls identified from independent raw DEM cross-profiles; official geographic names not required or asserted.','crs':'EPSG:2056','offset_origin':[x0,y0],'reference':'independent-dem.json','controls':controls},indent=2)+'\n')
font=args.font
def f(n): return ImageFont.truetype(font,n)
fig=Image.new('RGB',(1510,935),'white'); dr=ImageDraw.Draw(fig)
dr.text((30,18),'Stored generalization 25k vs 500k | common physical frame 1:100000',font=f(27),fill='#111111')
dr.text((30,55),'Same 3000 x 3000 m extent, 30 x 30 mm page, 600 DPI (709 x 709 px); north up',font=f(20),fill='#333333')
for k,(name,title) in enumerate([('assessment-25000.png','25k setting: fine branch'),('assessment-500000.png','500k setting: coarse branch')]):
 left=30+k*750; top=120
 dr.text((left,90),title,font=f(23),fill='#111111')
 fig.paste(Image.open(r/name).convert('RGB'),(left,top))
 dr.rectangle((left,top,left+708,top+708),outline='#777777')
 for c in controls:
  pts=[(left+dx/3000*709,top+(1-dy/3000)*709) for dx,dy in c['offsets']]
  dr.line(pts,fill=c['color'],width=3)
  cx,cy=c['centre'];px,py=left+cx/3000*709,top+(1-cy/3000)*709
  dr.ellipse((px-4,py-4,px+4,py+4),fill=c['color'])
  dr.text((px+8,py-24),c['id'],font=f(22),fill=c['color'],stroke_width=2,stroke_fill='white')
 dr.line((left,top+729,left+709/3,top+729),fill='#111111',width=3)
 dr.text((left,top+742),'1 km',font=f(17),fill='#111111')
dr.text((30,892),'R1 eastern crest   |   R2 western spur   |   V1 central valley — descriptive DEM-backed controls; not a human quality signoff',font=f(18),fill='#333333')
fig.save(r/'paired-engineering-controls.png')
# Cross-profiles are drawn from independent heights, not shade minima/maxima.
fig=Image.new('RGB',(1100,945),'white'); dr=ImageDraw.Draw(fig)
dr.text((30,20),'Independent source DEM cross-profiles',font=f(28),fill='#111111')
dr.text((30,60),'Bilinear samples of original GLO-30, 30 m spacing; EPSG:2056 positions in engineering-controls.json',font=f(18),fill='#333333')
for k,c in enumerate(controls):
 left,top,w,h=90,130+k*270,950,175
 vals=[s['height_m'] for s in c['profile_samples']];low=int(min(vals)//50)*50;high=int(max(vals)//50+1)*50
 dr.text((30,top-32),f"{c['id']} {c['label']} — centre {c['centre_height_m']:.1f} m; flanks {vals[0]:.1f} / {vals[-1]:.1f} m",font=f(21),fill=c['color'])
 for i in range(5):
  y=top+h*i/4;val=high-(high-low)*i/4
  dr.line((left,y,left+w,y),fill='#dddddd');dr.text((25,y-9),f'{val:.0f}',font=f(16),fill='#555555')
 pts=[(left+i*w/(len(vals)-1),top+(high-v)/(high-low)*h) for i,v in enumerate(vals)]
 dr.line(pts,fill=c['color'],width=3)
 ci=c['profile'].index(c['centre']);px,py=pts[ci];dr.ellipse((px-5,py-5,px+5,py+5),fill=c['color'])
 dr.text((left,top+h+8),'0 m',font=f(16),fill='#444444');dr.text((left+w-80,top+h+8),f'{(len(vals)-1)*30} m',font=f(16),fill='#444444')
fig.save(r/'independent-dem-profiles.png')
print(json.dumps([{k:c[k] for k in ['id','label','epsg2056_points','centre_height_m','profile_endpoint_heights_m']} for c in controls],indent=2))
