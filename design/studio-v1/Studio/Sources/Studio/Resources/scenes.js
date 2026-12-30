// One in-memory scene study for the standalone browser and the Mac prototype.
(() => {
'use strict';
const $ = s => document.querySelector(s);
const $$ = s => Array.from(document.querySelectorAll(s));
const sheet = $('#sheet');
const native = location.hash === '#native' && window.webkit?.messageHandlers?.studio;
document.body.classList.toggle('native', !!native);
const rooms = {workbench:'Workbench', drawing:'Drawing Board', proof:'Proof Room'};
const outputs = {
  glb:{name:'3D model', format:'Portable GLB', icon:'cube', suffix:'.glb'},
  print:{name:'Print & image', format:'Guide page', icon:'page', suffix:'.pdf'},
  web:{name:'Interactive web', format:'Terrain tour', icon:'globe', suffix:' · folder'},
  solid:{name:'Physical relief', format:'3MF relief', icon:'stack', suffix:'.3mf'}
};
const icons = {
  cube:'M12 2 2.8 7v10L12 22l9.2-5V7L12 2Zm0 20V12L2.8 7M12 12l9.2-5M7.4 4.5l9.2 5',
  map:'M2 5l7-3 6 3 7-3v17l-7 3-6-3-7 3zM9 2v17m6-14v17',
  page:'M2 4h20v16H2zM5 7h14v8H5zM5 17.5h8',
  stack:'M2 8l10-5 10 5-10 5zM2 12l10 5 10-5M2 16l10 5 10-5',
  mountain:'M1 19 9 4l5 9 3-5 6 11H1ZM6 10l3 2 2-3',
  water:'M2 7q2 2 5 0t5 0 5 0 5 0M2 12q2 2 5 0t5 0 5 0 5 0M2 17q2 2 5 0t5 0 5 0 5 0',
  type:'M4 8V4h16v4m-8-4v16m-4 0h8',
  globe:'M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0M2 12h20M12 2c-6 5-6 15 0 20 6-5 6-15 0-20',
  plus:'M12 4v16M4 12h16', minus:'M4 12h16', chevron:'m6 9 6 6 6-6', arrow:'m9 5 7 7-7 7',
  back:'m15 5-7 7 7 7', close:'M6 6l12 12M18 6 6 18', check:'m4 12 5 5 11-11',
  panel:'M2 4h20v16H2zM9 4v16M5 8h1m-1 3h1', settings:'M2 4h20v16H2zM15 4v16M18 8h1m-1 3h1',
  reset:'M4 11a8 8 0 1 1 2 7M4 4v7h6', undo:'M9 5 3 11l6 6M3 11h11c5 0 7 3 7 8',
  redo:'M15 5l6 6-6 6m6-6H10c-5 0-7 3-7 8',
  eye:'M1 12Q12-4 23 12 12 28 1 12ZM15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0',
  off:'m3 3 18 18M8 5Q15 2 23 12l-3 4M4 8l-3 4q6 9 15 6',
  share:'M12 15V2m-5 5 5-5 5 5M5 11H3v10h18V11h-2',
  orbit:'M20 12a8 8 0 1 1-16 0 8 8 0 0 1 16 0M4 9C-9 17 13 20 22 11m0 0-1 5m1-5-5-1',
  pan:'M5 12V6a2 2 0 0 1 4 0v5-7a2 2 0 0 1 4 0v6-3a2 2 0 0 1 4 0v6-3a2 2 0 0 1 4 0v6c0 10-11 9-14 5l-5-6a1.7 1.7 0 0 1 3-2l3 3',
  camera:'M2 7h5l2-3h6l2 3h5v13H2ZM16 13a4 4 0 1 1-8 0 4 4 0 0 1 8 0',
  fit:'M9 4H4v5m11-5h5v5M4 15v5h5m11-5v5h-5',
  warning:'M2 21 12 3l10 18ZM12 10v5m0 2.5v.3',
  help:'M22 12a10 10 0 1 1-20 0 10 10 0 0 1 20 0M9 9q0-3 3-3c4 0 4 4 1 5.5q-1 .5-1 2.5m0 3h.01',
  frame:'M2 4h20v16H2zM5 7h14v10H5zM6 16l3-4 2 2 3-4 4 6',
  reverse:'M4 8h16l-4-4M20 16H4l4 4',
  edit:'m4 15 12-12 5 5-12 12-6 1zM13 6l5 5',
  lock:'M5 11h14v10H5zM8 11V7a4 4 0 1 1 8 0v4',
  pin:'M7 3h10l-1 7 4 4H4l4-4zM12 14v8',
  saved:'M6 3h12v18l-6-4-6 4z',
  remove:'M3 6h18M9 3h6M6 6l1 15h10l1-15M10 10v7m4-7v7'
};
const icon = (name,size=16) => `<svg aria-hidden="true" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="${icons[name]}"/></svg>`;
const esc = s => String(s).replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('"','&quot;').replaceAll('>','&gt;');
const btn = (action,label,ic='',cls='',title='',disabled=false) =>
  `<button type="button" data-action="${action}" class="${cls}" ${disabled?'disabled':''}
    ${title?`title="${esc(title)}" aria-label="${esc(title)}"`:''}>${ic?icon(ic):''}${label}</button>`;
const tool = (action,ic,title,active=false,disabled=false) => btn(action,'',ic,'tool'+(active?' selected':''),title,disabled);
const row = (k,v) => `<div class="property"><span>${k}</span><b>${v}</b></div>`;
const choice = (key,options,value,title) => `<select data-select="${key}" aria-label="${esc(title)}">${options.map(([k,v])=>`<option value="${k}" ${k==value?'selected':''}>${esc(v)}</option>`).join('')}</select>`;
const clamp=(v,min,max)=>Math.min(max,Math.max(min,v));
const copy = value => JSON.parse(JSON.stringify(value));
const equal = (a,b) => JSON.stringify(a)===JSON.stringify(b);
const round = n => Math.round(n*10)/10;
let nextID=1;
const id=()=>nextID++;
const valley={heading:270,tilt:25,height:2,width:42,x:0,y:0};
const overview={...valley,heading:310,tilt:35};
const home={...valley,heading:0,tilt:35,height:1,width:52};
const overhead={...home,tilt:90};
const lakes=['Jackson Lake','Jenny Lake','Leigh Lake','Phelps Lake'];
const newView=(name,camera)=>({id:id(),name,camera:{...camera}});
function newScene(name,camera) {
  return {id:id(),name,views:[newView('First view',camera)],frames:[],
    layers:{relief:true,water:true,labels:true},
    profiles:{glb:{style:'Baked relief',scale:'1×'}, print:{format:'PDF/X-4',dpi:'300'},
              web:{labels:'Lake names'}, solid:{size:240,scale:'2×'}}};
}
// Only authored edits enter history. Camera exploration, navigation and simulated builds do not.
let project,sceneID,viewID,frameID,pose,room,output,contents,toolMode;
let undo=[],redo=[],receipts=new Map(),job=null,gesture=null,keys=new Set();
let dockLeft=true,dockRight=true,overlay='',selectionBeforeProof=null,noticeID;
let accepted=new Set(),compareProof=false,flipSource=false;
let savedDocks={};
const scene=()=>project.find(s=>s.id===sceneID);
const frame=()=>scene().frames.find(f=>f.id===frameID);
const view=()=>scene().views.find(v=>v.id===(frame()?.viewID??viewID));
const camera=()=>frame()?.override??(frame()?view().camera:pose);
const dirty=()=>!frame()&&!equal(pose,view().camera);
const pageNum=()=>scene().frames.indexOf(frame())+1;
const profile=()=>scene().profiles[output];
const printMissing=()=>output==='print'&&!frame();
const review=()=>room==='proof';
const focusEdit=()=>room==='drawing';
const selectedPage=()=>frame()&&(!review()||output==='print');
const canNavigate=()=>!review()&&(!frame()||contents);
function reset() {
  cancelJob();
  const s=newScene('Teton Range',valley);
  s.views=[newView('Range overview',overview),newView('Valley approach',valley),newView('Reverse bearing',{...valley,heading:90}),newView('Overhead',overhead)];
  project=[s]; sceneID=s.id; viewID=s.views[0].id; frameID=null; pose={...overview};
  room='workbench'; output='glb'; contents=false; overlay=''; toolMode='orbit';
  undo=[];redo=[];receipts.clear();accepted.clear();selectionBeforeProof=null;
  dockLeft=dockRight=true;compareProof=flipSource=false;savedDocks={};
  render(); notifyHost();
}
const snapshot=()=>copy({project,sceneID,viewID,frameID,pose});
function edit(name,fn,before=snapshot()) {
  fn();
  recordEdit(name,before);
  render();
}
function recordEdit(name,before){
  if(!equal(before.project,project)){
    undo.push({name,data:before});
    if(undo.length>60)undo.shift();
    redo=[];
  }
}
function historyMove(isRedo=false) {
  const source=isRedo?redo:undo, target=isRedo?undo:redo;
  if(!source.length||job)return;
  finishGesture(false);
  const {name,data}=source.pop();
  target.push({name,data:snapshot()});
  ({project,sceneID,viewID,frameID,pose}=data);
  contents=false; overlay='';
  if(review()&&output!=='print')frameID=null;
  render(); notice((isRedo?'Redid ':'Undid ')+name);
}
function pickView(v) {
  viewID=v.id;pose={...v.camera};frameID=null;contents=false;overlay='';toolMode='orbit';
}
function pickFrame(f) {
  frameID=f.id;viewID=f.viewID;pose={...view().camera};contents=false;overlay='';toolMode='orbit';
}
function notifyHost(){native?.postMessage?.(room)}
function notice(text) {
  clearTimeout(noticeID);
  $('#notice').textContent=text;
  $('#notice').classList.add('show');

  noticeID=setTimeout(()=>{ $('#notice').textContent='' },2800);
}
const fields = {
  heading:['Heading',0,360,1,'°'],tilt:['Tilt',10,90,1,'°'],
  height:['Height',0.5,4,0.1,'×'],width:['View width',8,85,0.5,'km'],
  x:['East',-12,12,0.1,'km'],y:['North',-18,18,0.1,'km']
};
function numberField(key,n,min,max,step,unit,label){
  return `<label class="number"><input aria-label="${label}" type="number" inputmode="decimal" data-number="${key}" min="${min}" max="${max}" step="${step}" value="${n}">${unit}</label>`;
}
function slider(k){
  const [label,min,max,step,unit]=fields[k],n=camera()[k];
  return `<div class="slider">
    <div class="property">${label}${numberField(k,n,min,max,step,unit,label)}</div>
    <input type="range" class="range" data-slider="${k}" aria-label="Adjust ${label}" min="${min}" max="${max}" step="${step}" value="${n}"></div>`;
}
function badge(){
  if(frame())return frame().override?'Local camera':'Linked camera';
  return dirty()?'Unsaved pose':'Saved view';
}
function inspector(){
  if(review())return proofInspector();
  const f=frame();
  if(f&&!contents)return `<div class="block"><div class="eyebrow">Guide ${pageNum()} · Page artwork</div>
    <h2>Terrain Frame</h2><p>${esc(scene().name)} › ${esc(view().name)}</p>
    ${btn('contents','Edit Terrain Contents','orbit','primary wide')}
    <p>Drag the frame to move it on the page. Double-click to edit its camera.</p></div>
    <div class="block"><h3>Placement <small>inches</small></h3><div class="pair">
    ${[['left','X',0,36-f.w],['top','Y',0,24-f.h],['w','Width',9,36-f.left],['h','Height',6,24-f.top]].map(([k,name,min,max])=>
      `<div>${name} ${numberField('frame:'+k,f[k],min,round(max),0.1,'in','Frame '+name)}</div>`).join('')}</div>
    ${btn('fitFrame','Reset placement','fit','link add')}</div>
    <div class="block"><h3>Camera</h3>${row('Source',badge())}${row('View',esc(view().name))}
    ${f.override?btn('resetCamera','Reset to saved view','reset','link add'):''}</div>
    <div class="block"><h3>Required landmarks</h3><div id="visibility"></div></div>
    <div class="block">${btn('publish','Review page','share','primary wide')}${btn('openView','Open shared view','back','link add')}</div>`;
  return `<div class="block">
    <div class="eyebrow">${f?'Terrain contents':focusEdit()?'3D Scene · Direct editing':'Scene inspector'}</div>
    <div class="section"><h2>Camera</h2>${btn('resetCamera','Reset','reset','link')}</div>
    <div class="cameraState" id="scope">${badge()}</div>
    ${f?`<p>Only Guide ${pageNum()} changes. Reset restores the shared camera.</p>`:''}
    ${['heading','tilt','height','width'].map(slider).join('')}
    <details id="target"><summary>Target offsets</summary>${slider('x')}${slider('y')}${row('Height pivot','1,900 m')}</details>
    <div class="pair">${btn('reverse','Reverse','reverse')}${btn('one','1× height','mountain')}</div>
    ${f?btn('done','Done editing','check','wide primary'):`<div class="saveGroup">${btn('save','Save View…','saved','primary grow')}
      ${btn('update','Update','','','Update shared view',!dirty())}</div>`}
  </div>
  <div class="block"><div class="section"><h3>Required landmarks</h3></div>
    <div id="visibility"></div>${btn('compare','Compare bearings…','eye','link add')}</div>
  <div class="block">${f?btn('openView','Open shared view','back','link'):
    btn('place','Insert Terrain Frame…','frame','wide')}</div>
  ${!f&&!focusEdit()?`<div class="block"><div class="section"><h3>Scene source</h3>${btn('rename','Rename','edit','link')}</div>
    ${row('Terrain','USGS 3DEP · Tetons')}${row('Extent','25.6 × 38.4 km')}${row('Grid','50 m · UTM 12N')}
    ${row('Linked frames',scene().frames.filter(link=>link.viewID===viewID&&!link.override).length)}</div>`:''}`;
}
function proofInspector(){
  if(printMissing())return `<div class="block"><h2>Print &amp; image</h2><p>Choose a saved view to place on a new guide page.</p>
    ${btn('place','Insert Terrain Frame…','frame','primary wide')}</div>`;
  const o=output, p=profile(), item=outputs[o];
  let controls,transfer;
  if(o==='glb'){
    controls=row('Height',choice('scale',[['1×','1× true scale'],['2×','2× illustrated']],p.scale,'Model height'))+
      row('Material',choice('style',[['Baked relief','Baked relief'],['Relightable','Relightable']],p.style,'Material'))+
      row('Units','Metres')+row('Geometry','Full extent');
    transfer='Terrain and water follow scene layers. Editorial labels are omitted. The origin and GPS metadata stay private.';
  } else if(o==='print'){
    controls=row('Format',choice('format',['PDF/X-4','PDF','PNG','SVG'].map(k=>[k,k]),p.format,'Page format'))+
      row('Resolution',choice('dpi',[['150','150 ppi'],['300','300 ppi']],p.dpi,'Resolution'))+
      row('Paper','36 × 24 in')+row('Camera',badge());
    transfer='Terrain becomes a raster plate. The page keeps its title and source credit. Oblique artwork has no geographic registration.';
  } else if(o==='web'){
    controls=row('Start',choice('webView',scene().views.map(v=>[v.id,v.name]),view().id,'Starting view'))+
      row('Fields',choice('labels',[['Lake names','Lake names'],['None','None']],p.labels,'Public fields'))+row('Viewer','MapLibre');
    transfer='Only the chosen public fields and derived terrain tiles are included. A static host is required. No source files or credentials leave the project.';
  } else {
    controls=row('Width',choice('size',[120,140,200,240].map(k=>[k,k+' mm']),p.size,'Relief width'))+
      row('Height',choice('scale',[['1×','1× true relief'],['2×','2× relief']],p.scale,'Relief height'))+
      row('Base','4 mm')+row('Bed','220 × 220 mm');
    transfer='A single ground surface becomes a solid model. Color and type are omitted. Check fit in a slicer before fabrication.';
  }
  const current=status(), last=receipts.get(receiptKey());
  return `<div class="block"><div class="section"><div class="eyebrow">Output profile</div><span class="pill ${current}">${current}</span></div>
    <h2>${item.format}</h2><fieldset ${job?'disabled':''}>${controls}</fieldset></div>
    <div class="block"><h3>Review transfer</h3><p>${transfer}</p>${transferDetails()}
    <label class="ack"><input type="checkbox" id="ack" ${accepted.has(fingerprint())?'checked':''} ${job?'disabled':''}>I reviewed these choices</label></div>
    <div class="block"><h3>Preflight</h3><div id="visibility"></div></div>
    <div class="block job" aria-live="polite">${job?`<strong>Simulating build…</strong><progress></progress>
      <small>Use Stop in the status bar to cancel.</small>`:`${btn('build',last?'Rebuild preview':'Simulate publish','share','primary wide','',true)}
      <small id="buildHint"></small>${last?btn('receipt','View last receipt','page','link add'):''}`}</div>`;
}
function transferDetails(){
  const p=profile(), layers=scene().layers;
  const rows={
    glb:[['Surface','Mesh · '+p.scale],['Water',layers.water?'Baked into color':'Omitted'],
      ['Light',p.style==='Relightable'?'Viewer lighting':layers.relief?'Baked shading':'Unshaded'],
      ['Place names','Omitted'],['Original coordinates','Omitted']],
    print:[['Terrain Frame','Raster · '+p.dpi+' ppi'],['Page type',p.format==='PNG'?'Raster':'Retained'],['Coordinates','Omitted']],
    web:[['Ground','Derived tiles'],['First camera','Approximate'],['Names',layers.labels&&layers.water&&p.labels!=='None'?'Lake names':'Omitted'],['Source paths','Omitted']],
    solid:[['Ground','Solid mesh'],['Text and color','Omitted'],['Water','No separate bodies']]
  };
  return `<details><summary>What carries over</summary>${rows[output].map(([k,v])=>row(k,v)).join('')}</details>`;
}
function pageMarkup(){
  const f=frame();
  return `<div class="paper">
    <div class="title">The Teton Range</div><div class="region">Wyoming&nbsp; / &nbsp;USA</div>
    <div id="box" class="${review()?'':contents?'editing':'movable'}" style="left:${f.left/36*100}%;top:${f.top/24*100}%;width:${f.w/36*100}%;height:${f.h/24*100}%">
      ${viewport()}${!review()&&!contents?'<i class="handle nw"></i><i class="handle ne"></i><i class="handle sw"></i><i class="handle se"></i>':''}
    </div>
    <div class="caption">${esc(view().name)} &nbsp; / &nbsp; <span id="heightLabel"></span></div>
    <div class="credit">Terrain and water · U.S. Geological Survey</div>
  </div>`;
}
function viewport(){
  return `<canvas id="terrain" tabindex="0" role="img" aria-label="Teton Range terrain. Use the camera controls or arrow keys to orbit."></canvas>`;
}
function stage(){
  const f=selectedPage(), item=outputs[output];
  let visual;
  if(review()&&printMissing())visual=`<div class="empty">${icon('frame',50)}<h2>No page yet</h2>
    <p>You can publish a model directly or place a view on a page for print.</p>${btn('place','Insert Terrain Frame…','frame','primary')}</div>`;
  else if(f)visual=pageMarkup();
  else if(review()&&output==='web')visual=`<div class="browser"><div>${icon('globe')} ${esc(scene().name)} · Tour preview</div>
    <div class="webmap">${viewport()}</div><small>${profile().labels==='None'||!scene().layers.labels||!scene().layers.water?'Terrain only':'Lake names'} · USGS 3DEP and NHD</small></div>`;
  else visual=viewport();
  const comparing=review()&&!printMissing()&&compareProof;
  if(comparing)visual=`<div class="duo ${flipSource?'showSource':''}">
    <div class="sourcePane"><div>Saved view · ${esc(view().name)}</div>
      <div class="well"><canvas id="source" role="img" aria-label="Saved scene view"></canvas></div></div>
    <div class="outputPane"><div>Recipient · ${item.format}</div><div class="well">${visual}</div></div>
    ${btn('flip',flipSource?'Show recipient':'Show saved view','reverse','flip')}
  </div>`;
  const title=review()?item.name:f?'Guide '+pageNum()+' › Terrain Frame':esc(scene().name);
  const subtitle=review()?esc(scene().name):f?(contents?'Terrain Contents':'Page artwork'):esc(view().name);
  return `<div class="pathbar">
    ${tool('left','panel',review()?'Destinations':'Project navigator',showLeft())}
    <div class="trail">${icon(f?'page':'cube',15)} <b>${title}</b> ${icon('arrow',12)} <span>${subtitle}</span></div>
    <div class="spacer"></div>
    ${review()?`${printMissing()?'':btn('compareProof',comparing?'End comparison':'Compare','eye','link')}
      <span class="sim">Simulation</span>`:
       f?btn(contents?'done':'contents',contents?'Done':'Edit contents',contents?'check':'orbit','link'):
       btn('place','Insert frame','frame','link','Insert Terrain Frame')}
    ${btn('right',`<span class="compactLabel">${review()?'Review':f&&!contents?'Frame':'Camera'}</span>`,'settings','tool inspectorToggle','Inspector')}
  </div>
  <div class="stage ${f?'art':''} ${review()?'review':''}" id="stage">
    ${visual}
    ${canNavigate()?`<button class="compass" data-action="north" aria-label="Face grid north" title="Face grid north"><b>N</b>
      <svg id="needle" viewBox="0 0 40 40"><path fill="#c2463b" d="M20 1 27 20H13Z"/><path fill="#63717a" d="M20 39 13 20H27Z"/></svg></button>`:''}
    ${!review()&&!f?`<div class="floatName" id="floatName">${icon('camera',14)}<span></span></div>`:''}
    ${canNavigate()?`<div class="floatTools ${f?'frameTools':''}">
      ${tool('orbit','orbit','Orbit',toolMode==='orbit')}${tool('pan','pan','Pan',toolMode==='pan')}<i></i>
      ${tool('zoomOut','minus','Zoom out')}<span class="km"></span>${tool('zoomIn','plus','Zoom in')}
      ${tool('fit','fit','Fit terrain')}<i></i>${tool('resetCamera','reset','Reset to saved view')}
      ${f?tool('done','check','Done editing'):tool('save','saved','Save View')}</div>`:''}
    ${review()&&!printMissing()&&!comparing?`<div class="proofCaption">${item.format} · ${output==='print'?'Guide '+pageNum():output==='solid'?profile().size+' mm':output==='glb'?profile().scale+' height':'Static package'}</div>`:''}
  </div>`;
}
function footer(){
  $('#status').innerHTML=`${tool('undo','undo','Undo '+(undo.at(-1)?.name||''),false,!undo.length||!!job)}
    ${tool('redo','redo','Redo '+(redo.at(-1)?.name||''),false,!redo.length||!!job)}
    <span class="hint">${review()?'Simulated output · No files written':canNavigate()?(toolMode==='pan'?'Drag to pan · Scroll to zoom':'Drag to orbit · Space-drag to pan · Scroll to zoom'):'Drag to move · Return to edit terrain'}</span>
    <span class="spacer"></span>${job?`<span>Building ${outputs[output].format}…</span>${btn('stop','Stop','','primary')}`:''}<span id="reading"></span>
    ${btn('help','Study guide','help','link','3D study guide')}`;
}

const layout={left:2,top:3.5,w:32,h:18};
const receiptKey=()=>[sceneID,output,output==='print'?frameID:0].join('/');
function fingerprint(){
  const {water,relief,labels}=scene().layers;
  let subject;
  if(output==='print')subject=[frame(),view().name,camera(),scene().layers];
  if(output==='glb')subject=[water,profile().style==='Baked relief'&&relief];
  if(output==='web')subject=[view(),water,relief,profile().labels!=='None'&&labels];
  if(output==='solid')subject='ground';
  return JSON.stringify([receiptKey(),scene().name,profile(),subject]);
}
function status(){
  const last=receipts.get(receiptKey());
  return !last?'Draft':last.fingerprint===fingerprint()?'Current':'Stale';
}
function destination(key){
  output=key;
  compareProof=flipSource=false;
  if(key==='print'){
    const f=frame()||scene().frames.find(f=>f.id===selectionBeforeProof?.frameID)||scene().frames.at(-1);
    if(f)pickFrame(f);
  }else if(frame())pickView(view());
}
function changeRoom(next){
  if(job||sheet.open||!(next in rooms)||room===next){notifyHost();return}
  finishGesture(true);
  if(next==='proof'){
    selectionBeforeProof=copy({frameID,viewID,pose,contents,room});
    destination(frame()?'print':'glb');
  }else if(review()&&selectionBeforeProof){
    const old=selectionBeforeProof;
    const f=scene().frames.find(f=>f.id===old.frameID);
    if(f){pickFrame(f);contents=old.contents}
    else{
      const v=scene().views.find(v=>v.id===old.viewID);
      if(v){pickView(v);pose=old.pose}
    }
    selectionBeforeProof=null;
  }
  savedDocks[room]={dockLeft,dockRight};
  room=next;overlay='';
  dockRight=savedDocks[next]?.dockRight??true;
  dockLeft=savedDocks[next]?.dockLeft??(room!=='drawing');
  render();notifyHost();
}
const leftFits=()=>innerWidth>=1100||(innerWidth>=900&&!focusEdit());
const rightFits=()=>innerWidth>=1100||(innerWidth>=900&&focusEdit());
const showLeft=()=>leftFits()?dockLeft:overlay==='left';
const showRight=()=>rightFits()?dockRight:overlay==='right';
function toolbar(){
  $('#toolbar').innerHTML=`<span class="lights"><i></i><i></i><i></i></span>
    <div class="seg subject">${btn('map','Map','map')}${btn('subject','3D Scene','cube','active')}</div>
    <div class="seg rooms">${Object.entries(rooms).map(([key,label],i)=>
      btn('mode:'+key,label,'',key===room?'active':'',label+' · '+(i+1))).join('')}</div>
    <span class="spacer"></span>${btn('new','New Scene','plus','new')}
    ${review()?btn('back','Back to scene','back','back'):btn('publish','Publish…','share','primary publish')}`;
}
function group(title,items,action=''){
  return `<div class="group"><div class="section"><h3>${title}</h3>${action}</div>${items}</div>`;
}
function sidebar(){
  const s=scene();
  const pages=s.frames.map((f,i)=>btn('page:'+f.id,`<span>Guide ${i+1}<small>${f.override?'Local camera':'Linked'} · ${esc(s.views.find(v=>v.id===f.viewID).name)}</small></span>`,'page','nav '+(f===frame()?'active':''))).join('');
  if(review())return `<div class="navTitle">Publish</div>${group('Destinations',Object.entries(outputs).map(([key,o])=>
    btn('output:'+key,`<span>${o.name}<small>${o.format}</small></span>`,o.icon,'nav large '+(key===output?'active':''))).join(''))}
    ${output==='print'&&pages?group('Guide pages',pages,tool('place','plus','Insert Terrain Frame')):''}
    <div class="navNote">${icon('lock')} Local simulation<p>No files are written or uploaded.</p>
      ${btn('back','Back to scene','back','link')}</div>`;
  return `<div class="navTitle">Tetons</div>${group('3D Scenes',project.map(v=>btn('scene:'+v.id,`<span>${esc(v.name)}</span>`,'cube','nav '+(v===s?'active':''))).join(''),
    tool('new','plus','New Scene'))}
    ${group('Saved views',s.views.map(v=>btn('view:'+v.id,`<canvas data-thumb="${v.id}" aria-hidden="true"></canvas>
      <span>${esc(v.name)}<small>${v.camera.heading}° · ${v.camera.tilt}° · ${v.camera.height}×</small></span>`,'','nav thumb '+(!frame()&&v===view()?'active':''))).join(''),
    !frame()?tool('save','plus','Save View'):'')}
    ${group('Scene layers',[['labels','Place names','type'],['water','Lakes & rivers','water'],['relief','Shaded relief','mountain']].map(([k,name,ic])=>
      `<button data-action="layer:${k}" class="nav layer" aria-pressed="${s.layers[k]}">${icon(ic)}<span>${name}</span>${icon(s.layers[k]?'eye':'off')}</button>`).join(''))}
    ${group('Pages',pages||btn('place','Insert Terrain Frame…','frame','nav link'),tool('place','plus','Insert Terrain Frame'))}
    <div class="navNote">USGS 3DEP · NHD<br>UTM 12N · 50 m study grid</div>`;
}
let viewScale=20,blocked=false;
function syncDocks(){
  for(const [side,selector,shown,fits] of [['left','#navigator',showLeft(),leftFits()],['right','#inspector',showRight(),rightFits()]]){
    $(selector).hidden=!shown;
    $(selector).classList.toggle('overlay',!fits);
    const button=$('#center [data-action="'+side+'"]');
    button?.classList.toggle('selected',shown);
    button?.setAttribute('aria-expanded',String(shown));
  }
}
function togglePanel(side){
  if(side==='left'&&leftFits())dockLeft=!dockLeft;
  else if(side==='right'&&rightFits())dockRight=!dockRight;
  else overlay=overlay===side?'':side;
  syncDocks();paintThumbs();
  if(overlay)$(overlay==='left'?'#navigator button':'#inspector :is(input,select,button):not(:disabled)')?.focus({preventScroll:true});
}
function paintThumbs(){
  if(!showLeft())return;
  for(const canvas of $$('[data-thumb]')){
    const v=scene().views.find(v=>v.id===Number(canvas.dataset.thumb));
    drawTerrain(canvas,v.camera,{...scene().layers,labels:false,fast:true});
  }
}
let previousSection='';
function render(){
  document.body.dataset.room=room;
  const inspectorEl=$('#inspector'), navigatorEl=$('#navigator');
  const section=room+!!frame()+contents+(review()?output:'');
  const same=section===previousSection;
  if(!same)$('#notice').textContent='';
  const offsets=[navigatorEl.scrollTop,inspectorEl.scrollTop];
  const expanded=$('#inspector details')?.open;
  const active=document.activeElement;
  const locate=['data-action','data-select','data-slider','data-number','id'].find(a=>active?.hasAttribute(a));
  const focus=locate&&`[${locate}="${active.getAttribute(locate)}"]`;
  previousSection=section;
  toolbar();
  navigatorEl.innerHTML=`<div class="closeOverlay">${btn('left','Done','','link')}</div>`+sidebar();
  $('#center').innerHTML=stage();
  inspectorEl.innerHTML=`<div class="closeOverlay">${btn('right','Done','','link')}</div>`+inspector();
  footer();syncDocks();
  if(job){
    for(const control of $$('button[data-action]')){
      control.disabled=!['left','right','stop'].includes(control.dataset.action);
    }
  }
  if(expanded&&$('#inspector details')&&same)$('#inspector details').open=true;
  if(same){
    navigatorEl.scrollTop=offsets[0];inspectorEl.scrollTop=offsets[1];
  }else navigatorEl.scrollTop=inspectorEl.scrollTop=0;
  paint();paintThumbs();
  if(job)$('[data-action="stop"]').focus({preventScroll:true});
  else if(focus&&!sheet.open) $$(focus).find(el=>el.getClientRects().length)?.focus({preventScroll:true});
}
function preview(){
  const options={...scene().layers};
  let cam=camera();
  if(review()&&output!=='print'){
    if(output==='web'){
      cam=view().camera;
      options.labels=options.labels&&profile().labels!=='None';
      options.lakesOnly=true;
    }else{
      // The model is always full extent. Align the inspection angle with
      // the saved view during a comparison, independent of output geometry.
      const angle=compareProof?view().camera:overview;
      cam={...overview,heading:angle.heading,tilt:angle.tilt,height:parseFloat(profile().scale)};
      options.labels=false;
      options.solid=output==='solid';
      if(profile().style==='Relightable')options.relief=false;
    }
  }
  return {cam,options};
}
function paint(fast=false){
  const canvas=$('#terrain');
  if(!canvas||!canvas.clientWidth||!canvas.clientHeight)return;
  const {cam,options}=preview();
  const result=drawTerrain(canvas,cam,{...options,fast});
  if($('#source'))drawTerrain($('#source'),view().camera,scene().layers);
  viewScale=result.pixelsPerKm;
  for(const el of $$('[data-slider],[data-number]')){
    const k=el.dataset.slider||el.dataset.number;
    if(el===document.activeElement&&el.type==='number'&&!gesture)continue;
    if(k in fields)el.value=cam[k];
    else if(frame())el.value=frame()[k.split(':')[1]];
  }
  if($('#needle'))$('#needle').style.transform=`rotate(${-cam.heading}deg)`;
  if($('#scope'))$('#scope').textContent=badge();
  if($('#floatName'))$('#floatName span').textContent=`Orthographic  ·  ${badge()}`;
  if($('#heightLabel'))$('#heightLabel').textContent=cam.height+'× relief';
  if($('.km'))$('.km').textContent=cam.width+' km';
  if($('[data-action="update"]'))$('[data-action="update"]').disabled=!dirty();
  $('#reading').textContent=review()?outputs[output].format+' · '+status():
    (frame()?badge()+'  ·  ':'')+`${cam.heading}° heading  ·  ${cam.tilt}° tilt  ·  ${cam.height}× relief`;
  preflight(result);
}
function finding(text,warn=false){
  return `<div class="finding ${warn?'warn':'good'}">${icon(warn?'warning':'check',15)} <span>${text}</span></div>`;
}
function preflight({hidden,outside}){
  const target=$('#visibility');
  if(!target)return;
  blocked=false;
  let result='';
  if(review()&&output==='solid'){
    const length=profile().size*1.5;
    blocked=length>220;
    result=finding(`${profile().size} × ${length} mm footprint`,blocked)+
      (blocked?'<p>Too long for the bed. Reduce the model or tile it.</p>':finding('Fits the selected bed'));
  }else if(review()&&output==='glb'){
    result=finding('Full scene · No page required')+finding(profile().scale==='1×'?'True-scale geometry':'Illustrated height · 2×',profile().scale!=='1×');
  }else if(review()&&output==='web'){
    result=finding('Local package · No upload')+finding(esc(view().name)+' opens first')+
      (hidden.length+outside.length?finding('Some lake markers are out of sight at startup.',true):'');
  }else{
    const count=lakes.length-hidden.length-outside.length;
    const missing=!scene().layers.labels||!scene().layers.water;
    blocked=missing||count<4;
    result=finding(`${missing?0:count} of 4 lake markers visible`,blocked);
    if(missing)result+='<p>Turn on Place names and Lakes &amp; rivers.</p>'+btn('restoreLayers','Restore layers','eye','link');
    if(hidden.length)result+='<p>Behind terrain · '+hidden.join(', ')+'</p>';
    if(outside.length)result+='<p>Outside crop · '+outside.join(', ')+'</p>';
    if(!blocked)result+='<p class="lakeList">Jackson, Jenny, Leigh and Phelps</p>';
    if(frame()&&(frame().top<3||frame().top+frame().h>22.25)){
      blocked=true;
      result+=finding('Frame crosses the title or credit margin.',true);
    }
    if(review()&&blocked)result+=btn('repair','Edit this frame','edit','wide');
  }
  if(target.innerHTML!==result)target.innerHTML=result;
  if($('[data-action="build"]')){
    $('[data-action="build"]').disabled=blocked||!accepted.has(fingerprint());
    $('#buildHint').textContent=blocked?'Blocked · Resolve the finding above.':!accepted.has(fingerprint())?'Review the transfer to continue.':'Simulation only · No file is written.';
  }
}


// Every sheet stages a choice. Only the primary action can change authored state.
const presets={overview:['Range overview',overview],valley:['Valley approach',valley],
  reverse:['Reverse bearing',{...valley,heading:90}],home:['North · true scale',home],overhead:['Overhead',overhead]};
function nameInput(label,initial){
  return `<label class="formRow">${label}<input type="text" id="name" autocomplete="off" required maxlength="42" value="${esc(initial)}"></label>`;
}
function sheetPreview(cam){
  const canvas=$('#sample');
  if(!canvas)return;
  const source=sheet.className==='place'?placementScene():scene();
  drawTerrain(canvas,cam,{...source.layers,labels:false,water:sheet.className==='new'||source.layers.water});
  $('#parameters').textContent=`Heading ${cam.heading}°   ·   Tilt ${cam.tilt}°   ·   Height ${cam.height}×`;
}
function placementScene(){
  return project.find(s=>s.id===Number($('[data-select="placeScene"]').value));
}
function displaySheet(action){
  let title,body,primary;
  const s=scene(), v=view();
  const sample='<div class="sample"><canvas id="sample"></canvas><small id="parameters"></small></div>';
  sheet.className=action;
  if(action==='new'){
    title='New 3D Scene';primary='Create Scene';
    body=sample+nameInput('Scene name','Tetons '+(project.length+1))+
      row('Surface',choice('source',[['tetons','USGS 3DEP · Tetons'],['missing','No terrain linked']],'tetons','Terrain source'))+
      '<div id="sourceNote" role="status" hidden>Link an elevation source to create a scene. Choose USGS 3DEP to use the local sample.</div>'+
      '<div id="coverage">'+row('Elevation','Metres · 50 m study grid')+row('Extent','25.6 × 38.4 km · UTM 12N')+
      row('Starting view',choice('preset',Object.entries(presets).map(([k,a])=>[k,a[0]]),'overview','Starting view'))+
      '<p>Uses local elevation and water data. You can place this scene on a page later.</p></div>';
  }else if(action==='rename'){
    title='Rename Scene';primary='Rename';
    body=nameInput('Scene name',s.name)+'<p>Saved views and frames keep their links. Deliveries carrying the previous name will need review.</p>';
  }else if(action==='save'){
    title='Save View';primary='Save View';
    body=sample+nameInput('View name','View '+(s.views.length+1))+
      '<p>Saves this camera in '+esc(s.name)+'. The layers stay shared across views.</p>';
  }else if(action==='update'){
    title='Update “'+esc(v.name)+'”?';primary='Update View';
    const affected=[],local=[];
    s.frames.forEach((f,i)=>{if(f.viewID===v.id)(f.override?local:affected).push('Guide '+(i+1))});
    body=sample+row('Linked pages',affected.join(', ')||'None')+row('Keep local camera',local.join(', ')||'None')+
      '<p>Linked frames adopt this camera. Recheck affected page proofs and tours that start here. The full model stays unchanged.</p>';
  }else if(action==='place'){
    title='Insert Terrain Frame';primary='Insert Frame';
    body=sample+row('Scene',choice('placeScene',project.map(u=>[u.id,u.name]),s.id,'Scene'))+
      row('Saved view',choice('placeView',s.views.map(u=>[u.id,u.name]),v.id,'Saved view'))+
      row('New page','<span id="nextPage">Guide '+(s.frames.length+1)+'</span> · 36 × 24 in')+
      '<p>Linked to the saved camera. Edit terrain contents on the page to change just this frame.</p>'+
      (dirty()&&!review()?`<div class="warn">This preview uses the saved view. Save your current pose first to place it.${btn('save','Save current pose…','saved','link add')}</div>`:'');
  }else if(action==='compare'){
    title='Compare bearings';
    body=`<p>Both views use a 25° tilt and 2× height. Which lake markers are behind the ridge?</p>
      <div class="comparison">${['valley','reverse'].map(k=>`<div><canvas id="${k}"></canvas><b>${presets[k][0]} · ${presets[k][1].heading}°</b>
      <p id="${k}Result"></p>${btn('use:'+k,frame()?'Use for this frame':'Try this pose','orbit','wide')}</div>`).join('')}</div>`;
  }else if(action==='receipt'){
    const r=receipts.get(receiptKey());if(!r)return;
    title='Simulated receipt';
    body=`<div class="receiptIcon">${icon(outputs[output].icon,38)}</div>
      ${row('Scene',esc(s.name))}${row('Delivery',esc(r.name))}${row('Settings',esc(r.settings))}
      ${row('Review status',status())}
      <p>${status()==='Stale'?'The source or settings have changed. Review again before rebuilding. ':''}This is a design simulation. No file was written, uploaded or sent to a printer.</p>`;
  }else if(action==='confirmReset'){
    title='Reset 3D scene sample?';primary='Reset sample';
    body='<p>This clears all scene changes, saved views, guide pages, receipts and undo history for this session. The Map study stays intact.</p>';
  }else{
    title='3D scenes in Studio';
    body=`<h3>1 · Workbench</h3><p>Create a scene from the local Tetons sample. Drag to orbit, hold Space and drag to pan, or use the arrow keys. Shift + arrows moves the target. Scroll to zoom. Save a view to reuse it.</p>
      <h3>2 · Drawing Board</h3><p>Insert a Terrain Frame. Drag its corners to resize. Press Return on a selected frame to edit the camera locally. Reset restores its link.</p>
      <h3>3 · Proof Room</h3><p>Review the model directly, or proof a guide page. Try the reverse bearing and repair the missing lake markers. All publishing is simulated.</p>
      <p>Keys 1–3 switch modes. Changes last for this session. The sampled terrain and line-of-sight checks are illustrative.</p>
      ${btn('confirmReset','Reset scene sample…','reset','link')}`;
  }
  sheet.innerHTML=`<form><div class="section"><h2 id="sheetTitle">${title}</h2>${tool('dismiss','close','Close')}</div>
    ${body}<div class="actions">${btn('dismiss',primary?'Cancel':'Done','',''+(primary?'':'primary'))}
    ${primary?`<button class="primary" type="submit">${primary}</button>`:''}</div></form>`;
  if(!sheet.open)sheet.showModal();
  refreshSheet();
  if($('#name')){$('#name').focus();$('#name').select()}
}
function refreshSheet(){
  if(!sheet.open)return;
  if(sheet.className==='new'&&!$('#sheet .sample').hidden)sheetPreview(presets[$('[data-select="preset"]').value][1]);
  if(sheet.className==='place'){
    const v=placementScene().views.find(v=>v.id===Number($('[data-select="placeView"]').value));
    sheetPreview(v.camera);
  }
  if(sheet.className==='save'||sheet.className==='update')sheetPreview(camera());
  if(sheet.className==='compare'){
    for(const k of ['valley','reverse']){
      const {hidden}=drawTerrain($('#'+k),presets[k][1]);
      $('#'+k+'Result').textContent=hidden.length?'Hidden · '+hidden.join(', '):'All four lake markers visible';
    }
  }
}
sheet.addEventListener('submit',e=>{
  e.preventDefault();
  const action=sheet.className, name=$('#name')?.value.trim();
  const names=action==='save'?scene().views:project.filter(s=>action!=='rename'||s!==scene());
  if($('#name')&&(!name||names.some(item=>item.name.toLowerCase()===name.toLowerCase()))){
    $('#name').setCustomValidity(name?'Choose a different name.':'Enter a name.');
    $('#name').reportValidity();return;
  }
  if(action==='new'&&$('[data-select="source"]').value==='missing')return;
  sheet.close();
  overlay='';
  if(action==='new'){
    const key=$('[data-select="preset"]').value;
    edit('Create scene',()=>{
      const s=newScene(name,presets[key][1]);
      project.push(s);sceneID=s.id;pickView(s.views[0]);
      room='workbench';output='glb';dockLeft=dockRight=true;selectionBeforeProof=null;
    });
    notifyHost();notice('Scene created · No page yet');
  }else if(action==='rename'){
    edit('Rename scene',()=>{scene().name=name});
  }else if(action==='save'){
    edit('Save view',()=>{const v=newView(name,pose);scene().views.push(v);pickView(v)});
    notice('Saved “'+name+'”');
  }else if(action==='update'){
    edit('Update view',()=>{view().camera={...pose}});
    notice('Updated linked views');
  }else if(action==='place'){
    const chosen=Number($('[data-select="placeView"]').value);
    edit('Insert Terrain Frame',()=>{
      sceneID=placementScene().id;
      const f={id:id(),viewID:chosen,override:null,...layout};
      scene().frames.push(f);pickFrame(f);
      room='drawing';dockLeft=false;dockRight=true;selectionBeforeProof=null;
    });
    notifyHost();notice('Frame placed · Double-click to edit its camera');
  }else if(action==='confirmReset')reset();
});
function cancelJob(){
  if(job)clearTimeout(job);
  job=null;
}
function build(){
  if(!review()||job||blocked||!accepted.has(fingerprint())||printMissing())return;
  const p=profile();
  const name={glb:'Portable GLB',print:'Guide '+pageNum()+' · '+p.format,web:'Static web package',solid:'3MF relief'}[output];
  const settings={glb:p.scale+' · '+p.style,print:p.dpi+' ppi · '+badge(),web:view().name+' · '+p.labels,solid:p.size+' mm · '+p.scale}[output];
  const record={name,settings,fingerprint:fingerprint()};
  job=setTimeout(()=>{
    job=null;receipts.set(receiptKey(),record);
    render();displaySheet('receipt');
  },2200);
  render();
}
function moveCamera(values){
  const updated={...camera(),...values};
  if(equal(camera(),updated))return;
  if(frame())frame().override=updated;
  else pose=updated;
}
function alterCamera(values){
  if(!canNavigate())return;
  edit('Change frame camera',()=>moveCamera(values));
}
function zoom(factor){
  return clamp(Math.round(camera().width*factor*2)/2,8,85);
}
function act(action){
  const [key,arg]=action.split(':');
  if(key==='reset'){sheet.close();finishGesture(false);reset();return}
  if(key==='escape'){
    if(sheet.open)sheet.close();
    else if(gesture)finishGesture(false);
    else if(overlay){const side=overlay;overlay='';syncDocks();$('#center [data-action="'+side+'"]').focus()}
    else if(compareProof&&review()){compareProof=false;render()}
    else if(contents){contents=false;render()}
    return;
  }
  if(key==='stop'&&job){cancelJob();render();notice('Stopped · No new receipt');return}
  if(key==='left'||key==='right'){togglePanel(key);return}
  if(job){notice('Stop the simulated build before leaving.');notifyHost();return}
  if(gesture)finishGesture(true);
  if(['new','rename','save','update','place','compare','help','confirmReset','receipt'].includes(key)){
    displaySheet(key);return;
  }
  switch(key){
    case 'dismiss':sheet.close();break;
    case 'map':
      if(native)native.postMessage('map');
      else if(parent!==window)parent.postMessage('studio-map','*');
      else location.href='../../../../studies.html';
      break;
    case 'subject':if(!showLeft())togglePanel('left');else $('#navigator .nav')?.focus();break;
    case 'undo':case 'redo':historyMove(key==='redo');break;
    case 'mode':changeRoom(arg);break;
    case 'back':changeRoom(selectionBeforeProof?.room||'workbench');break;
    case 'scene':sceneID=Number(arg);pickView(scene().views[0]);render();break;
    case 'view':pickView(scene().views.find(v=>v.id===Number(arg)));render();break;
    case 'page':pickFrame(scene().frames.find(f=>f.id===Number(arg)));render();break;
    case 'layer':edit('Toggle layer',()=>{scene().layers[arg]=!scene().layers[arg]});break;
    case 'restoreLayers':edit('Restore layers',()=>{scene().layers.labels=scene().layers.water=true});break;
    case 'orbit':case 'pan':toolMode=key;render();break;
    case 'north':alterCamera({heading:0});break;
    case 'one':alterCamera({height:1});break;
    case 'reverse':alterCamera({heading:(camera().heading+180)%360});break;
    case 'fit':alterCamera({width:42,x:0,y:0});break;
    case 'zoomIn':case 'zoomOut':alterCamera({width:zoom(key==='zoomIn'?0.8:1.25)});break;
    case 'use':sheet.close();alterCamera(presets[arg][1]);break;
    case 'resetCamera':
      if(frame())edit('Restore linked view',()=>{frame().override=null});
      else{pose={...view().camera};render()}
      break;
    case 'contents':case 'done':contents=key==='contents';render();$('#terrain')?.focus({preventScroll:true});break;
    case 'fitFrame':edit('Reset placement',()=>Object.assign(frame(),layout));break;
    case 'openView':pickView(view());changeRoom('workbench');render();break;
    case 'publish':changeRoom('proof');break;
    case 'compareProof':compareProof=!compareProof;flipSource=false;render();break;
    case 'flip':flipSource=!flipSource;render();break;
    case 'output':destination(arg);overlay='';render();break;
    case 'repair':
      room='drawing';selectionBeforeProof=null;contents=frame().top>=3&&frame().top+frame().h<=22.25;dockLeft=false;dockRight=true;
      overlay=rightFits()?'':'right';render();notifyHost();break;
    case 'build':build();break;
  }
}
document.addEventListener('click',e=>{
  const button=e.target.closest('[data-action]');
  if(button)act(button.dataset.action);
  else if(overlay&&e.target.closest('#center')){overlay='';syncDocks()}
});
document.addEventListener('change',e=>{
  const el=e.target;
  if(job)return;
  if(el.id==='ack'){
    if(el.checked)accepted.add(fingerprint());else accepted.delete(fingerprint());
    paint();return;
  }
  if(el.dataset.select){
    const k=el.dataset.select;
    if(k==='preset')sheetPreview(presets[el.value][1]);
    else if(k==='source'){
      const missing=el.value==='missing';
      $('#coverage').hidden=missing;
      $('#sourceNote').hidden=!missing;
      $('#sheet .sample').hidden=missing;
      $('#sheet [type="submit"]').disabled=missing;
      if(!missing)sheetPreview(presets[$('[data-select="preset"]').value][1]);
    }else if(k==='placeScene'){
      const s=placementScene(),v=s.views[0];
      $('[data-select="placeView"]').outerHTML=choice('placeView',s.views.map(u=>[u.id,u.name]),v.id,'Saved view');
      $('#nextPage').textContent='Guide '+(s.frames.length+1);
      sheetPreview(v.camera);
    }else if(k==='placeView')sheetPreview(placementScene().views.find(v=>v.id===Number(el.value)).camera);
    else if(k==='webView'){pickView(scene().views.find(v=>v.id===Number(el.value)));render()}
    else edit('Change output settings',()=>{profile()[k]=k==='size'?Number(el.value):el.value});
  }
  if(el.dataset.number){
    const k=el.dataset.number;
    if(!Number.isFinite(el.valueAsNumber)){paint();return}
    const n=round(clamp(Math.round(el.valueAsNumber/Number(el.step))*Number(el.step),Number(el.min),Number(el.max)));
    if(k.startsWith('frame:'))edit('Place Terrain Frame',()=>{frame()[k.slice(6)]=n});
    else{
      const before=snapshot();
      moveCamera({[k]:n});recordEdit('Change frame camera',before);
      el.value=n;paint();footer();
      if(frame())$('#navigator').innerHTML=`<div class="closeOverlay">${btn('left','Done','','link')}</div>`+sidebar();
      paintThumbs();
    }
  }
  if(el.dataset.slider)finishGesture(true);
});


// Group pointer and slider changes into one frame edit. Exploration has no undo cost.
let wheelTimer;
function startGesture(type,params={}){
  if(gesture)finishGesture(true);
  gesture={type,before:snapshot(),start:{...camera()},...params};
}
function finishGesture(commit){
  if(!gesture)return;
  clearTimeout(wheelTimer);
  const {before,type}=gesture;
  gesture=null;
  if(!commit){
    ({project,sceneID,viewID,frameID,pose}=before);render();return;
  }
  if(frame()&&!equal(before.project,project))edit(type==='box'?'Place Terrain Frame':'Change frame camera',()=>{},before);
  else paint();
}
document.addEventListener('input',e=>{
  const el=e.target;
  if(el.id==='name')el.setCustomValidity('');
  if(!el.dataset.slider)return;
  if(!gesture)startGesture('slider');
  moveCamera({[el.dataset.slider]:el.valueAsNumber});paint(true);
});
document.addEventListener('pointerdown',e=>{
  if(review()||!e.target.matches('#terrain,.handle')||e.button!==0)return;
  if(overlay){overlay='';syncDocks();return}
  if(gesture?.type==='wheel')finishGesture(true);
  if(gesture)return;
  const box=frame()&&!contents;
  startGesture(box?'box':keys.has(' ')?'pan':toolMode,{
    x:e.clientX,y:e.clientY,id:e.pointerId,handle:e.target.classList[1],
    bounds:box?$('.paper').getBoundingClientRect():null,origin:box?{...frame()}:null,scale:viewScale
  });
  e.target.setPointerCapture(e.pointerId);
});
function dragFrame(g,dx,dy){
  const f=frame(), {left,top,w,h}=g.origin;
  const x=dx*36/g.bounds.width,y=dy*24/g.bounds.height;
  if(!g.handle){
    f.left=round(clamp(left+x,0,36-w));f.top=round(clamp(top+y,0,24-h));
  }else{
    if(g.handle.includes('w')){
      f.left=round(clamp(left+x,0,left+w-9));f.w=round(w+left-f.left);
    }else f.w=round(clamp(w+x,9,36-left));
    if(g.handle.includes('n')){
      f.top=round(clamp(top+y,0,top+h-6));f.h=round(h+top-f.top);
    }else f.h=round(clamp(h+y,6,24-top));
  }
  Object.assign($('#box').style,{left:f.left/36*100+'%',top:f.top/24*100+'%',width:f.w/36*100+'%',height:f.h/24*100+'%'});
}
document.addEventListener('pointermove',e=>{
  const g=gesture;
  if(!g||g.id!==e.pointerId)return;
  const dx=e.clientX-g.x,dy=e.clientY-g.y,c=g.start;
  if(g.type==='box')dragFrame(g,dx,dy);
  else if(g.type==='orbit')moveCamera({heading:((Math.round(c.heading+dx*.45)%360)+360)%360,tilt:clamp(Math.round(c.tilt-dy*.26),10,90)});
  else{
    const a=c.heading*Math.PI/180;
    const forward=dy/Math.sin(c.tilt*Math.PI/180);
    moveCamera({x:round(clamp(c.x+(forward*Math.sin(a)-dx*Math.cos(a))/g.scale,-12,12)),
      y:round(clamp(c.y+(forward*Math.cos(a)+dx*Math.sin(a))/g.scale,-18,18))});
  }
  paint(true);
});
for(const event of ['pointerup','pointercancel','lostpointercapture']){
  document.addEventListener(event,e=>{
    if(gesture?.id===e.pointerId)finishGesture(event!=='pointercancel');
  });
}
document.addEventListener('dblclick',e=>{
  if(!review()&&frame()&&!contents&&e.target.id==='terrain')act('contents');
});
document.addEventListener('wheel',e=>{
  if(e.target.id!=='terrain'||!canNavigate()||overlay)return;
  e.preventDefault();
  if(!gesture)startGesture('wheel');
  if(gesture.type!=='wheel')return;
  moveCamera({width:zoom(Math.exp(clamp(e.deltaY*(e.ctrlKey?.012:.002),-.26,.26)))});
  paint(true);
  clearTimeout(wheelTimer);wheelTimer=setTimeout(()=>finishGesture(true),180);
},{passive:false});
window.studioMode=changeRoom;
window.studioAction=action=>{
  if(sheet.open&&!['reset','escape','undo','redo'].includes(action))return;
  if(['undo','redo'].includes(action)&&document.activeElement.matches('input[type=text],input[type=number]')){
    document.execCommand(action);return;
  }
  if(sheet.open&&['undo','redo'].includes(action))return;
  act(action);
};
document.addEventListener('keydown',e=>{
  const key=e.key.toLowerCase(),mod=e.metaKey||e.ctrlKey;
  if(e.isComposing)return;
  if(key==='escape'){e.preventDefault();act('escape');return}
  if(sheet.open)return;
  if(e.target.matches('input,select,textarea')){
    if(key==='enter'&&e.target.type==='number'){e.preventDefault();e.target.blur()}
    return;
  }
  if(key===' '&&!e.target.matches('button,summary')){e.preventDefault();keys.add(' ');return}
  let command;
  if(['1','2','3'].includes(key))command='mode:'+Object.keys(rooms)[Number(key)-1];
  if(mod)command=({z:e.shiftKey?'redo':'undo',y:'redo',e:'publish','0':'fit','+':'zoomIn','=':'zoomIn','-':'zoomOut','.':'stop'})[key]||command;
  if(key==='?')command='help';
  if((key==='enter'||key==='return')&&frame()&&!review()&&!contents&&!e.target.matches('button,summary'))command='contents';
  if(command){e.preventDefault();act(command);return}
  if(canNavigate()&&key.startsWith('arrow')){
    e.preventDefault();const c=camera();
    const dx=Number(key==='arrowright')-Number(key==='arrowleft');
    const dy=Number(key==='arrowup')-Number(key==='arrowdown');
    alterCamera(e.shiftKey?{x:clamp(c.x+dx,-12,12),y:clamp(c.y+dy,-18,18)}:
      {heading:(c.heading+dx*5+360)%360,tilt:clamp(c.tilt+dy*5,10,90)});
  }
});
window.addEventListener('keyup',e=>keys.delete(e.key));
window.addEventListener('blur',()=>{keys.clear();finishGesture(true)});
window.addEventListener('resize',()=>{
  if(!sheet.open){
    if(document.activeElement.closest('#inspector')&&!rightFits())overlay='right';
    else if(document.activeElement.closest('#navigator')&&!leftFits())overlay='left';
    else overlay='';
  }
  syncDocks();paintThumbs();refreshSheet();
});
new ResizeObserver(()=>paint()).observe($('#center'));
reset();
})();
