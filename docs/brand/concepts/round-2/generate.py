from pathlib import Path
from math import sin,cos,pi
from xml.sax.saxutils import escape
root=Path(__file__).resolve().parent
options=[
('D','Alpine Atelier','The craft of relief.','#F3F5F0','#243C45','#267568','#B6CDD1','Georgia','Swiss national maps + Imhof','Cool mineral tones, spacious serif typography, sculptural terrain.'),
('E','Survey Edition','Every line has purpose.','#F7F0DF','#343C30','#8F482D','#B9C9A3','Arial','Historical USGS topographic sheets','Warm survey paper, rust contours, blue water, technical detail.'),
('F','Park Modern','Make places understood.','#FAF8F1','#202B27','#446947','#D8A54D','Arial','NPS Unigrid + visitor maps','Bold editorial structure, forest green, ochre and clear navigation.'),
('G','Living Atlas','Bring geography to life.','#F4F0E6','#253D40','#287178','#CBB486','Georgia','Patterson + natural-color physical maps','Sea teal, sage and sand; layered landforms with quiet type.'),
('H','Panorama','A broader view of mapmaking.','#EEF1F7','#23334C','#694E79','#D3B484','Georgia','Berann panorama maps','Atmospheric indigo, lavender and warm light; expansive landscapes.')]

def txt(x,y,t,size=16,fill='#000',font='Arial',weight='normal',extra=''):
 font = 'DejaVu Serif' if font == 'Georgia' else 'DejaVu Sans'
 return f'<text x="{x}" y="{y}" font-family="{font}, DejaVu Serif, serif" font-size="{size}" font-weight="{weight}" fill="{fill}" {extra}>{escape(t)}</text>'
def mark(k,ink,accent):
 s=f'<g fill="none" stroke="{ink}" stroke-width="3.5" stroke-linecap="round" stroke-linejoin="round">'
 if k=='D':
  s+='<path d="M4 45 L25 9 L44 45 M16 31 L25 17 L34 31 M3 53 H45"/>'
 elif k=='E':
  s+='<circle cx="25" cy="27" r="17"/><path d="M25 0 V13 M25 41 V54 M0 27 H11 M39 27 H50"/>'
  s+=f'<circle cx="25" cy="27" r="4" fill="{accent}" stroke="none"/>'
 elif k=='F':
  s+='<path d="M5 5 V49 H41 M5 5 H37 V23 H5 M5 29 H29 V43 H5"/>'
 elif k=='G':
  s+='<path d="M2 14 Q15 0 28 14 T54 14 M2 28 Q15 14 28 28 T54 28 M2 42 Q15 28 28 42 T54 42"/>'
 else:
  s+='<path d="M0 42 L15 24 L25 33 L39 9 L55 42 M0 50 H55"/>'
  s+=f'<circle cx="10" cy="9" r="5" stroke="{accent}"/>'
 return s+'</g>'

def mapart(k,bg,ink,accent,secondary):
 s=f'<rect width="560" height="440" fill="{secondary}"/>'
 if k=='H':
  s='<rect width="560" height="440" fill="#DCE5EE"/><circle cx="447" cy="84" r="36" fill="#EBD6AF"/>'
  for j,col in enumerate(['#B6C4D5','#8F9EB8','#737F9E','#54657F','#35485F']):
   pts=[(0,440),(0,210+j*30)]
   for n in range(21):
    x=n*28;y=170+j*43+sin(n*.94+j)*35+cos(n*1.8)*18
    pts.append((x,y))
   pts+=[(560,440)]
   s+=f'<polygon points="'+ ' '.join(f'{x:.1f},{y:.1f}' for x,y in pts)+f'" fill="{col}"/>'
  s+=txt(26,397,'A wider perspective',19,'#FFFFFF','Georgia')
  return s
 if k=='F':
  s=f'<rect width="560" height="440" fill="#DDE5D3"/><path d="M-40 180 Q100 30 180 140 T370 120 T620 120 V440 H-40Z" fill="#BDCDAF"/><path d="M-30 310 Q100 130 240 260 T570 220 V440 H-30Z" fill="#9DB58E"/>'
 if k=='G':
  for n,c in enumerate(['#A7BBB0','#CCD2AB','#D5C9A1','#C2AE8C','#EAE4D2']):
   pts=[]
   for i in range(121):
    t=i/120*2*pi;r=200-n*29+12*sin(5*t)+18*cos(3*t)
    pts.append((255+r*cos(t),210+r*.79*sin(t)))
   s+=f'<polygon points="'+ ' '.join(f'{x:.1f},{y:.1f}' for x,y in pts)+f'" fill="{c}"/>'
 for n in range(16):
  rx=45+n*21;ry=25+n*16;pts=[]
  for i in range(121):
   t=i/120*2*pi;r=1+.10*sin(3*t+n*.18)+.08*cos(5*t)
   pts.append((280+rx*r*cos(t),200+ry*r*sin(t)))
  d='M'+' L'.join(f'{x:.1f} {y:.1f}' for x,y in pts)+' Z'
  col='#9A704C' if k=='E' else ink
  s+=f'<path d="{d}" fill="none" stroke="{col}" stroke-width="{1.5 if n%4==0 else .65}" opacity="{.60 if k=="E" else .25}"/>'
 s+='<path d="M-15 340 C80 360 55 235 130 255 S210 315 240 370 S410 390 600 270" fill="none" stroke="#F4F4E8" stroke-width="17"/><path d="M-15 340 C80 360 55 235 130 255 S210 315 240 370 S410 390 600 270" fill="none" stroke="#6F9FB2" stroke-width="12"/>'
 if k=='E':
  for x in range(0,561,80):s+=f'<path d="M{x} 0 V440" stroke="#6E9297" opacity=".28" stroke-width=".6"/>'
  for y in range(0,441,80):s+=f'<path d="M0 {y} H560" stroke="#6E9297" opacity=".28" stroke-width=".6"/>'
 if k=='F':
  s+='<path d="M90 440 Q110 200 280 190 T490 40" fill="none" stroke="#FFF8E1" stroke-width="10"/><path d="M90 440 Q110 200 280 190 T490 40" fill="none" stroke="#9A5C36" stroke-width="3" stroke-dasharray="9 6"/>'
  for x,y in [(180,238),(320,183),(440,115)]:s+=f'<circle cx="{x}" cy="{y}" r="7" fill="#202B27" stroke="#FAF8F1" stroke-width="3"/>'
 s+=txt(230,185,'RIDGE STUDY',14,ink,'Arial',extra='letter-spacing="3"')
 s+=txt(36,413,'Imaginary terrain / original vector illustration',11,ink)
 return s

for k,name,tag,bg,ink,accent,second,font,source,desc in options:
 s=f'<svg xmlns="http://www.w3.org/2000/svg" width="1400" height="900" viewBox="0 0 1400 900" role="img" aria-labelledby="title desc"><title id="title">{k}: {name}, Better Cartography brand direction</title><desc id="desc">{desc} Proposed identity and website hero, not a working app screenshot.</desc><defs><clipPath id="map"><rect width="560" height="440" rx="2"/></clipPath></defs><rect width="1400" height="900" fill="{bg}"/>'
 s+=txt(50,43,k+' / '+name.upper(),17,ink,extra='letter-spacing="2"')+txt(1350,43,'BETTER CARTOGRAPHY · ROUND 02',13,ink,extra='text-anchor="end" letter-spacing="2"')
 s+=f'<path d="M50 64 H1350" stroke="{ink}" opacity=".25"/>'
 s+=f'<g transform="translate(50 87)">{mark(k,ink,accent)}</g>'+txt(122,121,'Better Cartography',29,ink,font,'bold' if k=='F' else 'normal')
 s+=txt(1020,117,'Product',14,ink)+txt(1120,117,'FAQ',14,ink)
 s+=f'<rect x="1200" y="88" width="150" height="43" rx="{0 if k=="F" else 4}" fill="{ink}"/>'+txt(1275,115,'Join beta list',14,bg,extra='text-anchor="middle"')
 if k=='F':s+=f'<rect x="50" y="174" width="700" height="56" fill="{ink}"/>'+txt(73,210,'MAPMAKING, WITH PURPOSE.',21,bg,'Arial','bold')
 else:s+=txt(50,207,'MAC-NATIVE CARTOGRAPHY / IN DEVELOPMENT',13,accent,extra='letter-spacing="2"')
 lines={'D':['Shape the land.','Refine the map.'],'E':['Every line','has purpose.'],'F':['Make places','understood.'],'G':['Bring geography','to life.'],'H':['A broader view','of mapmaking.']}[k]
 for j,line in enumerate(lines):s+=txt(50,323+j*69,line,58,ink,font,'bold' if k=='F' else 'normal')
 s+=txt(53,454,'Geographic data. Terrain. Considered design.',20,ink)
 s+=txt(53,486,'Coming together in a native Mac workspace.',20,ink)
 s+=f'<rect x="53" y="529" width="206" height="51" rx="{0 if k=="F" else 4}" fill="{accent}"/>'+txt(156,561,'Join the beta list',16,'#FFFFFF',extra='text-anchor="middle"')
 s+=txt(54,614,'Concept preview — signup is not active',13,ink)
 s+=f'<g transform="translate(790 187)" clip-path="url(#map)">{mapart(k,bg,ink,accent,second)}</g>'
 s+=txt(790,651,'BRAND ART STUDY / NOT APP OUTPUT',11,ink,extra='letter-spacing="2"')
 s+=f'<path d="M50 692 H1350" stroke="{ink}" opacity=".25"/>'
 s+=txt(50,730,'INSPIRATION',11,accent,extra='letter-spacing="2"')+txt(50,761,source,19,ink)
 s+=txt(50,799,desc,15,ink)
 for n,c in enumerate([bg,ink,accent,second]):
  x=870+n*120;s+=f'<rect x="{x}" y="718" width="96" height="40" fill="{c}" stroke="{ink}" stroke-opacity=".2"/>'+txt(x,782,c.upper(),12,ink)
 s+=txt(50,865,'Original concept; no source-map artwork or institutional identity reproduced. Founder selection pending.',12,ink)
 s+='</svg>'
 (root/f'{k.lower()}-{name.lower().replace(" ","-")}.svg').write_text(s)
print('Created five SVG studies')
