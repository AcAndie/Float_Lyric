// Exercise the content script's actual outgoing bridge packets with a mock player.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');
const source = fs.readFileSync(require.resolve('../youtube-extension/content.js'), 'utf8');
const packets = [];
const player = { videoId: 'mix', duration: 600, playbackRate: 1, isPlaying: true };
const ctx = vm.createContext({
  player, window: { addEventListener() {} },
  chrome: { runtime: { sendMessage({ payload }, cb) { packets.push(payload); cb({ ok: true }); } } },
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
ctx.liveOnly();
assert.equal(at(202).liveCaptionText, 'live');
console.log('Tracklist CC checks passed');
