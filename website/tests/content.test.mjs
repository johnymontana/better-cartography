import { test } from 'node:test'; import assert from 'node:assert/strict';
import { validate, isPublished, allowDrafts, xml } from '../scripts/content-policy.mjs';
const meta = {title:'Map',description:'A map',slug:'a-map',author:'Better Cartography',date:'2026-10-14',category:'Studio notes',status:'published'};
test('exclude drafts and future posts from publication',()=>{const now=new Date('2026-10-15');assert.ok(isPublished(meta,now));assert.equal(isPublished({...meta,status:'draft'},now),false);assert.equal(isPublished({...meta,date:'2026-10-16'},now),false)});
test('production cannot enable drafts',()=>{assert.equal(allowDrafts({VERCEL_ENV:'production',PREVIEW_DRAFTS:'true'}),false);assert.equal(allowDrafts({NODE_ENV:'production',PREVIEW_DRAFTS:'true'}),false);assert.ok(allowDrafts({VERCEL_ENV:'preview',PREVIEW_DRAFTS:'true'}))});
test('reject invalid metadata and escape feeds',()=>{assert.equal(validate(meta),meta);assert.throws(()=>validate({...meta,slug:'../private'}));assert.throws(()=>validate({...meta,status:'unknown'}));assert.throws(()=>validate({...meta,date:'2026-02-30'}));assert.equal(xml('Maps & <art>'),'Maps &amp; &lt;art&gt;')});
