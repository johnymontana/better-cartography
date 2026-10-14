from pathlib import Path
import json, xml.etree.ElementTree as ET, struct
from PIL import Image
root=Path(__file__).resolve().parents[1]
def lum(h):
 c=[int(h[i:i+2],16)/255 for i in (1,3,5)];c=[x/12.92 if x<=.04045 else ((x+.055)/1.055)**2.4 for x in c]
 return sum(x*y for x,y in zip(c,[.2126,.7152,.0722]))
def ratio(a,b):
 x,y=sorted([lum(a),lum(b)]);return (y+.05)/(x+.05)
pairs=[('ink/paper','#253D40','#F4F0E6',4.5),('muted/paper','#526668','#F4F0E6',4.5),('white/teal','#FFFFFF','#287178',4.5),('teal/paper','#287178','#F4F0E6',4.5),('error/paper','#963D35','#F4F0E6',4.5),('success/paper','#32613F','#F4F0E6',4.5),('border/white','#758781','#FFFFFF',3),('border/paper','#758781','#F4F0E6',3),('focus/paper','#145E95','#F4F0E6',3)]
report={'contrast':[],'svg_count':0,'catalog_images':0}
for name,a,b,threshold in pairs:
 value=ratio(a,b);assert value>=threshold,(name,value);report['contrast'].append({'pair':name,'ratio':round(value,2),'minimum':threshold})
for p in root.rglob('*.svg'):
 tree=ET.parse(p)
 for e in tree.iter():
  assert e.tag.split('}')[-1] not in ['script','foreignObject','image'],str(p)
  assert not any(a.split('}')[-1].startswith('on') or 'href' in a for a in e.attrib),str(p)
 if p.parent.name=='assets' and p.name.startswith(('lockup-','wordmark-')):assert not any(e.tag.endswith('text') for e in tree.iter())
 report['svg_count']+=1
catalog=root/'macos/AppIcon.appiconset'
for e in json.loads((catalog/'Contents.json').read_text())['images']:
 px=int(e['size'].split('x')[0])*int(e['scale'][0]);im=Image.open(catalog/e['filename']);assert im.size==(px,px);assert im.mode=='RGBA';report['catalog_images']+=1
for f in ['mark-512.png','favicon-512.png']:assert Image.open(root/'assets'/f).size==(512,512)
data=(root/'macos/BetterCartography.icns').read_bytes();assert data[:4]==b'icns';assert struct.unpack('>I',data[4:8])[0]==len(data)
assert Image.open(root/'macos/BetterCartography.icns').size==(1024,1024)
assert Image.open(root/'assets/favicon.ico').ico.sizes()=={(16,16),(32,32),(48,48)}
report['limits']=['No Xcode actool or Icon Composer validation in Linux','No native Dock/Finder appearance check','No browser/VoiceOver validation','No full repository merge CI']
(root/'validation.json').write_text(json.dumps(report,indent=2)+'\n');print(json.dumps(report,indent=2))
