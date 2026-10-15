const {JSDOM}=require('jsdom'),fs=require('fs'),assert=require('node:assert/strict');
const dom=new JSDOM(fs.readFileSync(require('path').join(__dirname,'prototype.html'),'utf8'),{runScripts:'dangerously'}),d=dom.window.document,$=id=>d.getElementById(id);
const click=id=>{assert.ok($(id),id);assert.ok(!$(id).disabled,'disabled '+id);$(id).click()},set=(id,v)=>{$(id).value=v;$(id).dispatchEvent(new dom.window.Event('change'))},plan=()=>{click('choose');click('authorize');click('start')},complete=()=>{click('advance');click('finish');click('publish')};
plan();complete();assert.equal($('layers').children.length,3);assert.match($('planfacts').textContent,/Credit:/);click('undo');assert.equal($('layers').children.length,2);
click('reset');click('choose');click('authorize');set('aoi','valley');assert.equal($('start'),null);click('replan');assert.match($('detail').textContent,/valley/);click('authorize');click('start');complete();assert.match($('detail').textContent,/valley/);
click('reset');plan();click('manual');assert.equal($('advance'),null);click('replan');click('authorize');click('start');complete();assert.match($('layers').textContent,/Visitor information/);
click('reset');set('condition','partial');plan();click('advance');assert.equal($('layers').children.length,2);click('keep');assert.match($('layers').textContent,/INCOMPLETE/);assert.match($('detail').textContent,/not offline-ready/);
click('reset');plan();click('cancel');assert.equal($('publish'),null);assert.equal($('layers').children.length,2);click('retry');click('authorize');click('start');complete();assert.equal($('layers').children.length,3);
click('reset');set('condition','failed');plan();click('advance');assert.match($('heading').textContent,/failed/);assert.equal($('layers').children.length,2);
click('reset');click('choose');click('deny');assert.equal($('layers').children.length,2);assert.equal($('start'),null);
for(const c of ['offline','credentials','unknown']){click('reset');set('condition',c);assert.ok($('choose').disabled);click('manual');assert.match($('layers').textContent,/Visitor information/)}
click('reset');set('aoi','outside');assert.ok($('choose').disabled);assert.match($('heading').textContent,/coverage/);
click('reset');click('source-trails');click('choose');assert.match($('planfacts').textContent,/unknown/);$('query').value='unmatched';click('search');assert.match($('searchnote').textContent,/No matching/);
console.log('PASS: acquisition/provenance/Undo; stale area and document; partial explicit publication; cancel/retry; failure/denial; offline/credentials/terms blocks; no coverage; unknown estimates and empty search. DOM fixture only.');
