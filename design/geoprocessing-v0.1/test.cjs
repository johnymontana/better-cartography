const {JSDOM}=require('jsdom'),fs=require('fs'),assert=require('node:assert/strict');
const dom=new JSDOM(fs.readFileSync(require('path').join(__dirname,'prototype.html'),'utf8'),{runScripts:'dangerously'}),d=dom.window.document,$=id=>d.getElementById(id);
const click=id=>{assert.ok($(id),id);assert.ok(!$(id).disabled,'disabled '+id);$(id).click()},set=(id,v)=>{$(id).value=v;$(id).dispatchEvent(new dom.window.Event('change'))},run=()=>{click('prepare');click('finish')};
run();assert.equal($('layers').children.length,5);assert.match($('detail').textContent,/500 m/);click('apply');assert.equal($('layers').children.length,6);click('undo');assert.equal($('layers').children.length,5);
click('reset');run();click('ask-clip');assert.equal($('apply'),null);click('rerun');click('finish');assert.match($('detail').textContent,/clipped to park/);click('apply');assert.match($('layers').textContent,/park clipped/);
click('reset');click('prepare');click('manual');assert.equal($('finish'),null);click('rerun');click('finish');click('apply');assert.match($('layers').textContent,/Visitor information/);click('undo');assert.match($('layers').textContent,/Visitor information/);
click('reset');run();click('source-edit');assert.equal($('apply'),null);assert.ok($('overlay').hidden);
click('reset');run();set('distance','800');assert.equal($('apply'),null);click('rerun');click('finish');assert.match($('detail').textContent,/800 m/);
click('reset');set('predicate','contains');run();assert.match($('summary').textContent,/trail-012/);
for(const c of ['crs','geometry']){click('reset');set('condition',c);assert.ok($('prepare').disabled);assert.equal($('apply'),null)}
click('reset');set('crs','angular');assert.ok($('prepare').disabled);set('crs','projected');set('distance','-1');assert.ok($('prepare').disabled);
click('reset');set('condition','empty');run();assert.match($('heading').textContent,/empty/);assert.ok($('overlay').hidden);click('apply');assert.match($('layers').textContent,/0 features/);
click('reset');set('condition','failed');run();assert.match($('heading').textContent,/failed/);assert.equal($('layers').children.length,5);assert.equal($('apply'),null);
click('reset');set('condition','locked');run();assert.ok($('apply').disabled);
click('reset');set('condition','model');assert.ok($('ask-clip').disabled);run();click('apply');assert.equal($('layers').children.length,6);
click('reset');click('prepare');click('stop');assert.equal($('finish'),null);assert.equal($('layers').children.length,5);click('retry');click('finish');click('discard');assert.equal($('layers').children.length,5);
console.log('PASS: recipe/review/apply/Undo; clip revision; manual/source/parameter staleness; predicate; CRS/geometry/units; empty vs failed; locked target; unavailable model/manual path; Stop/retry/discard. DOM fixture only.');
