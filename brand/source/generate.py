"""Rebuild original vector assets. Requires fontTools and a DejaVu Serif font path."""
from pathlib import Path
import argparse, hashlib, json
from fontTools.ttLib import TTFont
from fontTools.pens.svgPathPen import SVGPathPen
from xml.sax.saxutils import escape
parser=argparse.ArgumentParser();parser.add_argument('--font',required=True);args=parser.parse_args()
root=Path(__file__).resolve().parents[1];out=root/'assets';out.mkdir(exist_ok=True)
font=TTFont(args.font);glyphs=font.getGlyphSet();cmap=font.getBestCmap();units=font['head'].unitsPerEm
ink='#253D40';paper='#F4F0E6';teal='#287178'
ridge=['M12 76 C30 72 39 61 48 48 C55 38 58 22 67 22 C75 22 80 38 90 48 C102 60 112 68 128 73','M19 83 C36 78 46 68 54 57 C60 49 62 39 68 39 C74 39 79 49 87 57 C99 68 109 75 121 79','M28 88 C43 83 53 74 60 66 C64 61 66 56 70 56 C75 56 80 64 87 69 C98 77 105 82 113 84','M40 93 C52 89 60 82 66 77 C70 73 73 73 78 77 C86 83 94 88 102 90']
small=['M14 87 C34 78 46 55 59 32 C65 20 72 20 79 32 C94 55 107 73 126 83','M29 104 C45 96 56 79 64 66 C69 58 73 58 79 67 C88 81 99 93 112 99']
closed=['M28 88 C9 68 19 39 44 29 C58 6 85 12 94 34 C126 39 135 70 114 89 C95 113 49 111 28 88 Z','M42 79 C27 62 38 47 55 42 C64 27 80 30 84 46 C106 51 116 69 101 81 C85 96 58 94 42 79 Z','M57 71 C48 61 60 50 72 51 C85 50 97 65 88 74 C80 84 65 83 57 71 Z']
fold=['M19 32 L51 22 L89 35 L121 24 V94 L89 106 L51 93 L19 104 Z','M51 22 V93 M89 35 V106','M29 78 C44 65 43 45 56 48 S75 88 106 55']
def mark(paths,color=ink,sw=2.3):
 return '<g fill="none" stroke="'+color+'" stroke-width="'+str(sw)+'" stroke-linecap="round" stroke-linejoin="round">'+''.join('<path d="'+d+'"/>' for d in paths)+'</g>'
def wrap(content,w,h,label):
 return f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}" role="img" aria-label="{escape(label)}">{content}</svg>'
def outline(text,size=42):
 x=0;parts=[];scale=size/units
 for ch in text:
  name=cmap[ord(ch)];pen=SVGPathPen(glyphs);glyphs[name].draw(pen)
  if pen.getCommands():parts.append(f'<path transform="translate({x*scale:.4f} 0) scale({scale:.8f} {-scale:.8f})" d="{pen.getCommands()}"/>')
  x+=font['hmtx'][name][0]
 return ''.join(parts),x*scale
word,wordwidth=outline('Better Cartography')
W=round(wordwidth+174)
for variant,color in [('ink',ink),('reversed',paper),('black','#000000')]:
 (out/f'mark-{variant}.svg').write_text(wrap(mark(ridge,color),140,120,'Better Cartography contour ridge symbol'))
 (out/f'lockup-{variant}.svg').write_text(wrap(mark(ridge,color)+f'<g transform="translate(157 76)" fill="{color}">{word}</g>',W,120,'Better Cartography'))
 (out/f'wordmark-{variant}.svg').write_text(wrap(f'<g transform="translate(6 46)" fill="{color}">{word}</g>',round(wordwidth+12),62,'Better Cartography'))
(out/'favicon.svg').write_text(wrap(f'<rect width="140" height="140" rx="28" fill="{teal}"/><g transform="translate(0 4)">{mark(small,paper,8)}</g>',140,140,'Better Cartography'))
(out/'mark-square.svg').write_text(wrap(mark(ridge,ink),140,140,'Better Cartography square symbol'))
(out/'mark-small.svg').write_text(wrap(mark(small,ink,8),140,140,'Better Cartography small symbol'))
for name,paths in [('contour',closed),('fold',fold)]:
 (out/f'study-{name}.svg').write_text(wrap(mark(paths,ink,2.7),140,120,'Alternative '+name+' logo study'))
(out/'social-template.svg').write_text(wrap(f'<rect width="1200" height="630" fill="{paper}"/><g transform="translate(60 48)">{mark(ridge)}</g><g transform="translate(220 124)" fill="{ink}">{word}</g><text x="72" y="330" font-family="Georgia,serif" font-size="80" fill="{ink}">Bring geography to life.</text><text x="76" y="394" font-family="Arial,sans-serif" font-size="27" fill="{ink}">Native Mac cartography · In development</text><path d="M76 482 H1124" stroke="{teal}" stroke-width="2"/>',1200,630,'Editable social preview template for Better Cartography'))
(root/'source/wordmark-editable.svg').write_text(wrap(f'<text x="6" y="46" font-family="DejaVu Serif" font-size="42" fill="{ink}">Better Cartography</text>',round(wordwidth+12),62,'Editable Better Cartography wordmark'))
def text(x,y,t,size=20,color=ink):return f'<text x="{x}" y="{y}" font-family="DejaVu Sans,sans-serif" font-size="{size}" fill="{color}">{escape(t)}</text>'
b=f'<rect width="1400" height="1120" fill="{paper}"/>'+text(60,55,'BETTER CARTOGRAPHY / IDENTITY DEVELOPMENT',16)+text(60,105,'Contour ridge — recommended',34)
b+=f'<g transform="translate(95 150) scale(1.8)">{mark(ridge)}</g><g transform="translate(390 286) scale(1.45)" fill="{ink}">{word}</g>'
b+=text(60,410,'An original landform mark, refined from the approved D + G mockup.',20)
b+=f'<rect x="60" y="448" width="1280" height="188" rx="5" fill="{ink}"/><g transform="translate(95 480)">{mark(ridge,paper)}</g><g transform="translate(255 556)" fill="{paper}">{word}</g>'
b+=text(60,690,'ALTERNATIVE SYMBOL STUDIES',14)
b+=f'<g transform="translate(65 715)">{mark(closed,ink,2.7)}</g>'+text(220,770,'Closed contour',24)+text(220,803,'Compact, abstract landform',16)
b+=f'<g transform="translate(720 715)">{mark(fold,ink,2.7)}</g>'+text(880,770,'Folded terrain',24)+text(880,803,'Map sheet with a flowing contour',16)
b+='<path d="M60 860 H1340" stroke="#87938B"/>'+text(60,905,'CORE COLORS',14)
for n,(name,c) in enumerate([('Paper',paper),('Ink',ink),('Teal',teal),('Sage','#A8B9A2'),('Sand','#CBB486')]):
 x=60+n*184;b+=f'<rect x="{x}" y="930" width="148" height="52" fill="{c}" stroke="{ink}" stroke-width=".4"/>'+text(x,1011,name+' '+c,13)
b+=text(60,1080,'Recommended assets prepared for review; alternative symbols are not parallel brand identities.',15)
(out/'identity-review.svg').write_text(wrap(b,1400,1120,'Contour ridge identity review with two alternative logo studies and brand palette'))
(root/'source/font-provenance.json').write_text(json.dumps({'family':'DejaVu Serif','file_sha256':hashlib.sha256(Path(args.font).read_bytes()).hexdigest(),'version':str(font['name'].getDebugName(5)),'usage':'wordmark outlines; no font binary bundled'},indent=2)+'\n')
print('Generated vector assets')
