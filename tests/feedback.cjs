const assert = require('node:assert/strict');
const fs = require('node:fs');
const F = require('../youtube-extension/feedback-core.js');
const id = 'abcdefghijk';
const tab = {id: 5, url: `https://www.youtube.com/watch?v=${id}&list=private&token=secret&t=999`};
const player = {ok: true, videoId:id, title:'Example synthetic track', artist:'Test artist', position: 62.75,
  duration: 300, capturedAtMs: 1000, playbackRate: 1.25, isPlaying:true, ccEnabled:true, chapterIdx:null};
const app = {ok:true, appVersion:'0.5.0', trackTitle:'Example synthetic track', trackArtist:'Test artist',
  sourceBadge:'Fixture LRC', currentOffsetMs:-220, lyricRate:1.1, displayMode:'Kinetic', autoSyncWithAudio:true,
  candidateChoices:[{provider:'Fixture',format:'LRC',title:'Test',isActive:true}], syncPreviewLines:[{text:'NEVER_EXPORT_THIS'}],
  feedbackContext:{buildLabel:'fixture',videoId:id,tabId:5,mediaPositionSec:62,mediaDurationSec:300,lyricPositionSec:63,ccSummary:'Hybrid fixture',dspSummary:'DSP fixture'}};
const base = {id:'synthetic-record', now:1000, tab, player, app, extensionVersion:'1.7.0'};
const record = F.capture(base);
assert.equal(record.browser.position, 62.75);
assert.equal(record.native.offsetMs,-220);
assert.equal(record.native.lyricRate,1.1);
assert(!record.saved);
assert.equal(F.makeLink(id,62.75),`https://www.youtube.com/watch?v=${id}&t=62s`);
const report = F.formatReport({...record,category:'Lời chậm',note:'Lời chậm trong bài thử.'});
assert(report.includes('01:02 (62.75s)') && report.includes('offset=-220ms') && report.includes('Lời chậm trong bài thử.'));
for (const forbidden of ['private','token=','secret','999','NEVER_EXPORT_THIS','tabId']) assert(!report.includes(forbidden));
assert(!JSON.stringify(record).includes('NEVER_EXPORT_THIS'));
assert.equal(F.capture({...base, player: {...player, videoId:'zzzzzzzzzzz'}}).browser.position, null);
assert.equal(F.capture({...base, player:null}).native, null);
assert.equal(F.capture({...base, player:{ok:false,reason:'ad'}}).browser.position, null);
assert.equal(F.capture({...base, player:{...player,position:NaN}}).native,null);
assert.equal(F.capture({...base, app:{...app, feedbackContext:{...app.feedbackContext,tabId:6}}}).native,null);
assert.equal(F.capture({...base, app:{...app, feedbackContext:{...app.feedbackContext,mediaPositionSec:30}}}).native,null);
assert.equal(F.capture({...base, app:{...app, showcaseActive:true}}).native,null);
assert.equal(F.capture({...base, app:{...app, feedbackContext:undefined}}).native,null);
const chapter = F.capture({...base, player:{...player,chapterIdx:2,chapterPosition:12.75},
  app:{...app,feedbackContext:{...app.feedbackContext,videoId:`yttrk:${id}:2`,mediaPositionSec:12}}});
assert.equal(chapter.browser.position,62.75);
assert.equal(chapter.native.position,12);
assert.equal(F.capture({...base, player:{...player,chapterIdx:3,chapterPosition:12.75},
  app:{...app,feedbackContext:{...app.feedbackContext,videoId:`yttrk:${id}:2`,mediaPositionSec:12}}}).native,null);
const unknown = F.capture({...base,tab:{...tab,url:'https://example.test/private?token=secret'},player:null,app:null});
assert.equal(unknown.browser,null); assert(!F.formatReport(unknown).includes('example.test'));
const smtc = F.capture({...base,tab:{id:7,url:'https://example.test'},player:null,app:{...app,feedbackContext:{...app.feedbackContext,videoId:'',tabId:null}}});
assert.equal(smtc.native.title,app.trackTitle);
assert.equal(F.makeLink(id,null),`https://www.youtube.com/watch?v=${id}`);
assert.equal(F.makeLink('bad/id',12),'');
assert.equal(F.time(3661.1),'1:01:01 (3661.10s)');
assert.equal(F.makeLink(id,62,'music.youtube.com'),`https://music.youtube.com/watch?v=${id}&t=62s`);
assert.equal(F.makeLink(id,62,'evil.test'),`https://www.youtube.com/watch?v=${id}&t=62s`);
assert.equal(F.listReports({[F.PREFIX + record.id]:record, unrelated:record, [F.PREFIX+'wrong']:record}).length,1);
// Static UI bindings and script ordering.
for (const [html,js,pattern] of [['popup.html','popup.js',/getElementById\(['"]([^'"]+)['"]\)/g],['feedback.html','feedback.js',/\$\(['"]([^'"]+)['"]\)/g]]) {
  const h = fs.readFileSync(`youtube-extension/${html}`,'utf8'), j = fs.readFileSync(`youtube-extension/${js}`,'utf8');
  const ids = new Set([...h.matchAll(/\bid="([^"]+)"/g)].map(m=>m[1]));
  for (const match of j.matchAll(pattern)) assert(ids.has(match[1]),`Missing ${html} ID: ${match[1]}`);
  assert(h.indexOf('feedback-core.js') < h.indexOf(js));
}
const manifest = JSON.parse(fs.readFileSync('youtube-extension/manifest.json','utf8'));
assert.deepEqual(manifest.permissions,['storage','activeTab','scripting']);
console.log('Feedback snapshot, privacy, report format & UI bindings passed.');

// Exercise the actual editor controller with an in-memory DOM/storage/clipboard.
// This is a logic test, not a real Chrome rendering or clipboard permissions test.
const vm = require('node:vm');
class FakeElement {
  constructor(){this.value='';this.textContent='';this.children=[];this.handlers={};this.hidden=false;this.disabled=false;this.classList={toggle(){}};}
  append(...items){this.children.push(...items);}
  replaceChildren(){this.children=[];}
  setAttribute(){} removeAttribute(){} focus(){} select(){}
  addEventListener(type,handler){this.handlers[type]=handler;}
  fire(type){this.handlers[type]?.({preventDefault(){}});}
}
const elements = new Map();
const el = name => {if(!elements.has(name)) elements.set(name,new FakeElement());return elements.get(name);};
const saved = {[F.PREFIX+record.id]:structuredClone(record)};
const clipboard = [];
const storage = {async get(key){return key === null ? structuredClone(saved) : {[key]:structuredClone(saved[key])};},
  async set(update){Object.assign(saved,structuredClone(update));}, async remove(key){delete saved[key];}};
const flush = () => new Promise(resolve=>setImmediate(resolve));
(async()=>{
  const editor = fs.readFileSync('youtube-extension/feedback.js','utf8');
  vm.runInNewContext(editor,{FloatLyricFeedback:F,URL,location:{href:`chrome-extension://test/feedback.html?id=${record.id}`},
    document:{getElementById:el,createElement:()=>new FakeElement(),querySelector:()=>el('preview')},
    chrome:{storage:{local:storage}},navigator:{clipboard:{async writeText(text){clipboard.push(text);}}},window:{addEventListener(){}},confirm:()=>true});
  await flush();
  assert.equal(el('trackTitle').textContent,player.title);
  el('category').value='Lời chậm'; el('category').fire('input'); el('note').value='Kiểm thử nội dung'; el('note').fire('input');
  assert.equal(el('savedStatus').textContent,'Chưa lưu thay đổi');
  el('saveReport').fire('click'); await flush();
  assert(saved[F.PREFIX+record.id].saved); assert.equal(saved[F.PREFIX+record.id].note,'Kiểm thử nội dung');
  el('copyReport').fire('click'); await flush(); assert(clipboard[0].includes('Kiểm thử nội dung'));
  const second={...record,id:'synthetic-2',createdAt:new Date(2000).toISOString(),category:'Hoạt động tốt',note:'Đã khớp',saved:true};
  saved[F.PREFIX+second.id]=second;
  el('copyAll').fire('click'); await flush(); assert(clipboard[1].includes('Đã khớp') && clipboard[1].includes('Kiểm thử nội dung'));
  el('deleteReport').fire('click'); await flush(); assert(!saved[F.PREFIX+record.id]); assert(saved[F.PREFIX+second.id]);
  console.log('Feedback editor save, copy, batch copy and delete workflow passed (mocked browser).');
})().catch(err=>{console.error(err);process.exitCode=1;});
