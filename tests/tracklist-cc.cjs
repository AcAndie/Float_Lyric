// Exercise the content script's actual outgoing bridge packets with a mock player.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const source = fs.readFileSync(require.resolve('../youtube-extension/content.js'), 'utf8');
const packets = [];
const player = { videoId: 'mix', duration: 600, playbackRate: 1, isPlaying: true };
let requestCC = false;
const timers = [];
const ctx = vm.createContext({
  setTimeout: fn => timers.push(fn),
  player, window: { addEventListener() {} },
  chrome: { runtime: { sendMessage({ payload }, cb) { packets.push(payload); cb({ ok: true, acceptedVideoId: payload.videoId, needCaptions: requestCC }); } } },
});
const setup = source.slice(0, source.indexOf('  const captionObserver ='));
vm.runInContext(setup + `
  readMediaState = () => player;
  isYoutubeCcToggleOn = () => player.cc;
  readLiveCaptionDom = () => 'live';
  cachedVideoId = 'mix';
  cachedCcIsAsr = true;
  cachedCaptions = [
    { startMs: 154000, durationMs: 1000, text: 'A' },
    { startMs: 199500, durationMs: 1500, text: 'B' },
    { startMs: 200000, durationMs: 1000, text: 'C' },
  ];
  tracklistInfo = { autoEnabled: true, hasTimestamps: true,
    tracks: [0, 200, 400].map((startSec, idx) => ({ idx, startSec, durationSec: 200, label: 'Track ' + idx })) };
  globalThis.clip = trackCaptions;
  globalThis.send = () => pushUpdate(true);
  globalThis.liveOnly = () => { cachedCaptions = null; };
})();`, ctx);
function at(position, cc = true) {
  Object.assign(player, { position, cc });
  ctx.send();
  return packets.at(-1);
}
const first = at(154);
assert.equal(first.videoId, 'yttrk:mix:0');
assert.equal(first.ccUserEnabled, true);
assert.equal(first.captions.length, 2);
assert.equal(first.captions[1].durationMs, 500);
assert.equal(at(199.9).captions, undefined);
const next = at(201);
assert.equal(next.videoId, 'yttrk:mix:1');
assert.equal(next.position, 1);
assert.equal(next.captions[0].startMs, 0);
assert.equal(at(401).liveCaptionText, 'live');
assert.equal(at(154).captions[0].startMs, 154000);
assert.equal(at(155, false).liveCaptionText, undefined);
assert.equal(at(156).captions.length, 2);
requestCC = true;
at(157);
assert.equal(timers.length, 1);
timers.shift()();
assert.equal(packets.at(-1).captions.length, 2);
assert.equal(timers.length, 0, 'no loop if the native reply is stale');
requestCC = false;
const crossing = [{ startMs: 199000, durationMs: 3000, text: 'a b c', segs: [
  { text: 'a', offsetMs: 0 }, { text: 'b', offsetMs: 1150 }, { text: 'c', offsetMs: 2010 },
] }];
assert.equal(ctx.clip(crossing, 0, 200)[0].text, 'a');
const clipped = ctx.clip(crossing, 200, 200)[0];
assert.equal(clipped.startMs, 150);
assert.equal(clipped.text, 'b c');
assert.equal(clipped.segs[1].offsetMs, 860);
assert.equal(clipped.durationMs, 1850);
assert.equal(crossing[0].segs[1].offsetMs, 1150);
ctx.liveOnly();
assert.equal(at(202).liveCaptionText, 'live');
console.log('Tracklist CC checks passed');
