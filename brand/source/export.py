"""Render SVG exports with Inkscape; Pillow builds ICO/ICNS and review sheets."""
from pathlib import Path
import subprocess, json
from PIL import Image, ImageDraw
root=Path(__file__).resolve().parents[1];a=root/'assets';mac=root/'macos';mac.mkdir(exist_ok=True)
ns='http://www.w3.org/2000/svg'
ridge='M12 76 C30 72 39 61 48 48 C55 38 58 22 67 22 C75 22 80 38 90 48 C102 60 112 68 128 73 M19 83 C36 78 46 68 54 57 C60 49 62 39 68 39 C74 39 79 49 87 57 C99 68 109 75 121 79 M28 88 C43 83 53 74 60 66 C64 61 66 56 70 56 C75 56 80 64 87 69 C98 77 105 82 113 84 M40 93 C52 89 60 82 66 77 C70 73 73 73 78 77 C86 83 94 88 102 90'
small='M14 87 C34 78 46 55 59 32 C65 20 72 20 79 32 C94 55 107 73 126 83 M29 104 C45 96 56 79 64 66 C69 58 73 58 79 67 C88 81 99 93 112 99'
def svg(content):return f'<svg xmlns="{ns}" width="1024" height="1024" viewBox="0 0 1024 1024">{content}</svg>'
def line(color,tiny=False):return f'<g transform="translate(120 88) scale(5.6)" fill="none" stroke="{color}" stroke-width="{7 if tiny else 4}" stroke-linecap="round" stroke-linejoin="round"><path d="{small if tiny else ridge}"/></g>'
def render(src,dest,size=None):
 cmd=['inkscape',str(src),'--export-type=png','--export-filename='+str(dest)]
 if size:cmd+=['--export-width='+str(size),'--export-height='+str(size)]
 subprocess.run(cmd,check=True,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
for variant,bg,fg in [('teal','#287178','#F4F0E6'),('paper','#F4F0E6','#253D40'),('dark','#253D40','#F4F0E6')]:
 (mac/f'composer-background-{variant}.svg').write_text(svg(f'<rect width="1024" height="1024" fill="{bg}"/>'))
 (mac/f'composer-foreground-{variant}.svg').write_text(svg(line(fg)))
 # Flat review/legacy icon: intentional inset silhouette. Do not import its mask into Icon Composer.
 for tiny in [False,True]:
  name=f'app-icon-{variant}'+('-small' if tiny else '')
  (mac/f'{name}.svg').write_text(svg(f'<rect x="96" y="96" width="832" height="832" rx="184" fill="{bg}"/>'+line(fg,tiny)))
 render(mac/f'app-icon-{variant}.svg',mac/f'app-icon-{variant}-1024.png',1024)
catalog=mac/'AppIcon.appiconset';catalog.mkdir(exist_ok=True)
entries=[]
for pt in [16,32,128,256,512]:
 for scale in [1,2]:
  px=pt*scale;name=f'icon_{pt}x{pt}'+('@2x' if scale==2 else '')+'.png'
  render(mac/('app-icon-teal-small.svg' if px<=32 else 'app-icon-teal.svg'),catalog/name,px)
  entries.append({'idiom':'mac','size':f'{pt}x{pt}','scale':f'{scale}x','filename':name})
(catalog/'Contents.json').write_text(json.dumps({'images':entries,'info':{'author':'xcode','version':1}},indent=2)+'\n')
# ICNS uses the same generated optical-size rasters; avoid automatic downsampling of the detailed mark.
import struct
chunks=[]
for kind,size in [('icp4',16),('icp5',32),('icp6',64),('ic07',128),('ic08',256),('ic09',512),('ic10',1024)]:
 candidates=[e for e in entries if int(e['size'].split('x')[0])*int(e['scale'][0])==size]
 data=(catalog/candidates[0]['filename']).read_bytes();chunks.append(kind.encode()+struct.pack('>I',len(data)+8)+data)
payload=b''.join(chunks);(mac/'BetterCartography.icns').write_bytes(b'icns'+struct.pack('>I',len(payload)+8)+payload)
for name in ['mark-ink','mark-reversed','lockup-ink','lockup-reversed']:
 render(a/f'{name}.svg',a/f'{name}.png')
render(a/'mark-square.svg',a/'mark-512.png',512)
render(a/'favicon.svg',a/'favicon-512.png',512)
Image.open(a/'favicon-512.png').save(a/'favicon.ico',sizes=[(16,16),(32,32),(48,48)])
render(a/'identity-review.svg',a/'identity-review.png')
render(a/'social-template.svg',a/'social-template.png')
board=Image.new('RGB',(1400,770),'#F4F0E6');draw=ImageDraw.Draw(board)
from PIL import ImageFont
font=ImageFont.truetype('/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf',24)
smallfont=ImageFont.truetype('/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf',18)
draw.text((60,35),'BETTER CARTOGRAPHY / macOS APP ICON STUDIES',fill='#253D40',font=font)
for n,label in enumerate(['teal','paper','dark']):
 img=Image.open(mac/f'app-icon-{label}-1024.png');img.thumbnail((360,360));x=60+n*440;board.paste(img,(x,95),img)
 draw.text((x+80,455),label.title()+(' — recommended' if n==0 else ''),fill='#253D40',font=smallfont)
draw.text((60,530),'Default artwork at actual export sizes: 16 / 32 / 64 / 128 px',fill='#253D40',font=smallfont)
x=60
for size in [16,32,64,128]:
 entry=next(e for e in entries if int(e['size'].split('x')[0])*int(e['scale'][0])==size)
 im=Image.open(catalog/entry['filename']);board.paste(im,(x,580),im);x+=size+45
draw.text((700,585),'Original vector artwork; native Dock and Icon Composer',fill='#253D40',font=smallfont)
draw.text((700,615),'appearance review remains pending on a Mac.',fill='#253D40',font=smallfont)
board.save(mac/'icon-review.png')
print('Rendered web and macOS assets')
