// Deterministic JS bug-reproduction script created during the Float Lyric v0.6.0 read-only audit.
// Exercises actual production code in `youtube-extension/` without modifying any runtime files.
// Every check asserts the CURRENT buggy behavior on commit `5b02a10` and logs exact observed values.

const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const contentSrc = fs.readFileSync(require.resolve('../youtube-extension/content.js'), 'utf8');
const backgroundSrc = fs.readFileSync(require.resolve('../youtube-extension/background.js'), 'utf8');
const popupSrc = fs.readFileSync(require.resolve('../youtube-extension/popup.js'), 'utf8');
const F = require('../youtube-extension/feedback-core.js');

// ---------------------------------------------------------------------------
// 1. content.js: Ad > 5.2s & Paused tab heartbeat suppression + sentMetaKey loss
// ---------------------------------------------------------------------------
{
  const sent = [];
  let replyMode = { ok: true };
  let player = {
    videoId: 'abcdefghijk',
    title: 'Synthetic Song',
    artist: 'Synthetic Artist',
    position: 45,
    duration: 210,
    playbackRate: 1.0,
    isPlaying: true,
    isAd: false,
    sourceSite: 'www.youtube.com',
    capturedAtMs: 1000,
    sampledAt: 1000,
  };

  const ctx = vm.createContext({
    setTimeout: () => {},
    window: { addEventListener() {}, postMessage() {} },
    location: { origin: 'https://www.youtube.com', hostname: 'www.youtube.com', pathname: '/watch' },
    chrome: {
      runtime: {
        lastError: null,
        sendMessage(msg, cb) {
          if (msg.type === 'FLOAT_LYRIC_UPDATE') {
            sent.push(msg.payload);
            cb(replyMode);
          }
        },
      },
    },
    player,
  });

  const setup = contentSrc.slice(0, contentSrc.indexOf('  const captionObserver ='));
  vm.runInContext(
    setup +
      `
    readMediaState = () => player;
    isYoutubeCcToggleOn = () => false;
    readLiveCaptionDom = () => '';
    cachedVideoId = 'abcdefghijk';
    verifiedMeta = {
      videoId: 'abcdefghijk',
      title: 'Synthetic Song',
      author: 'Synthetic Artist',
      lengthSeconds: 210,
      description: 'Official video description text',
      keywords: ['synthetic', 'demo'],
      category: 'Music',
      chapters: [],
      musicAttribution: { track: 'Canonical Track', artist: 'Canonical Artist', album: 'Album' },
      musicAttributions: [],
    };
    globalThis.push = (force = false) => pushUpdate(force);
    globalThis.parseLines = parseTimestampedLines;
    globalThis.setPlayer = (p) => { player = p; };
  })();`,
    ctx,
  );

  // 1a. App closed ({ ok: false }) loses rich metadata permanently when app later comes back!
  replyMode = { ok: false };
  ctx.push(false);
  assert.equal(sent.length, 1);
  assert.equal(sent[0].musicAttribution.track, 'Canonical Track');

  replyMode = { ok: true };
  ctx.push(false);
  assert.equal(sent.length, 2);
  console.log(
    '[REPRO JS-1a] after ok:false retry -> musicAttribution=',
    sent[1].musicAttribution,
    'description=',
    sent[1].description,
  );
  // BUG: sentMetaKey was NOT reset on resp.ok === false, so Content ID / description never re-sent!
  assert.equal(sent[1].musicAttribution, undefined);
  assert.equal(sent[1].description, undefined);

  // 1b. During a mid-roll ad >5.2s (or paused >5.2s), all 1.8s non-forced heartbeats are suppressed!
  const beforeAdCount = sent.length;
  ctx.setPlayer({ ...player, isAd: true, isPlaying: false, position: 0, duration: 0 });
  ctx.push(false); // first ad packet sent
  ctx.push(false); // 1.8s heartbeat -> suppressed
  ctx.push(false); // 3.6s heartbeat -> suppressed
  ctx.push(false); // 5.4s heartbeat (> EXT_WATCHDOG_MS 5.2s!) -> STILL suppressed!
  const adPackets = sent.length - beforeAdCount;
  console.log('[REPRO JS-1b] ad packets sent over 4 heartbeats (>5.4s)=', adPackets);
  assert.equal(adPackets, 1);

  // 1c. Trailing & bracketed timestamp ranges misparsed in parseTimestampedLines
  const trailingTracks = ctx.parseLines('01. Synthetic Track One 00:00 - 03:45\n02. Synthetic Track Two 03:45 - 07:10', 600);
  const bracketTracks = ctx.parseLines('[00:00] - [03:45] Synthetic Track One\n[03:45] - [07:10] Synthetic Track Two', 600);
  console.log(
    '[REPRO JS-1c] trailingRange=',
    trailingTracks.map((t) => ({ startSec: t.startSec, label: t.label })),
    '| bracketRange=',
    bracketTracks.map((t) => ({ startSec: t.startSec, label: t.label })),
  );
  // BUG: trailing range captures END time (225s) as startSec and keeps "00:00" in title!
  assert.equal(trailingTracks[0].startSec, 225);
  assert.ok(trailingTracks[0].label.includes('00:00'));
  // BUG: bracketed range leaves "[03:45]" inside label!
  assert.ok(bracketTracks[0].label.includes('[03:45]'));
}

// ---------------------------------------------------------------------------
// 2. feedback-core.js: SMTC broken on YouTube Home & YTM non-/watch broken
// ---------------------------------------------------------------------------
{
  const appSmtc = {
    ok: true,
    appVersion: '0.6.0',
    trackTitle: 'Spotify Synthetic Track',
    trackArtist: 'Spotify Artist',
    sourceBadge: 'LRCLIB',
    currentOffsetMs: 0,
    lyricRate: 1.0,
    displayMode: 'kinetic_burst',
    autoSyncWithAudio: true,
    candidateChoices: [],
    feedbackContext: {
      buildLabel: 'v0.6.0',
      videoId: '',
      tabId: null,
      mediaPositionSec: 42,
      mediaDurationSec: 200,
      lyricPositionSec: 42,
      ccSummary: '',
      dspSummary: '',
    },
  };

  // 2a. User listening to Spotify while active tab is YouTube Home (https://www.youtube.com/)
  const recHome = F.capture({
    id: 'repro-smtc-yt-home',
    now: 1000,
    tab: { id: 10, url: 'https://www.youtube.com/' },
    player: null,
    app: appSmtc,
    extensionVersion: '1.7.0',
  });
  console.log('[REPRO JS-2a] Spotify SMTC while active tab is youtube.com/ -> native=', recHome.native);
  // BUG: youtubeIdentity('https://www.youtube.com/') returns non-null { videoId: '', site: 'www.youtube.com' },
  // causing capture() to take the YouTube branch and drop Spotify's native state!
  assert.equal(recHome.native, null);
  assert.notEqual(recHome.browser, null);

  // 2b. User listening on YouTube Music Home/Playlist (no ?v= in URL -> synthetic ytm: ID)
  const recYtm = F.capture({
    id: 'repro-ytm-no-v',
    now: 1000,
    tab: { id: 11, url: 'https://music.youtube.com/playlist?list=PL123' },
    player: { ok: false, reason: 'no_video' },
    app: {
      ...appSmtc,
      feedbackContext: { ...appSmtc.feedbackContext, videoId: 'ytm:Artist:Song', tabId: 11 },
    },
    extensionVersion: '1.7.0',
  });
  console.log('[REPRO JS-2b] YTM playlist (no ?v=) -> browser.videoId=', recYtm.browser.videoId, 'native=', recYtm.native);
  assert.equal(recYtm.browser.videoId, '');
  assert.equal(recYtm.native, null);

  // 2c. Paused YouTube video after >5.2s watchdog clears ext_driving -> videoId="" / tabId=null
  const recPausedWatchdog = F.capture({
    id: 'repro-paused-watchdog',
    now: 1000,
    tab: { id: 12, url: 'https://www.youtube.com/watch?v=abcdefghijk' },
    player: {
      ok: true,
      videoId: 'abcdefghijk',
      title: 'Synthetic Song',
      artist: 'Artist',
      position: 50,
      duration: 200,
      playbackRate: 1,
      isPlaying: false,
      ccEnabled: true,
      chapterIdx: null,
      capturedAtMs: 1000,
    },
    app: {
      ...appSmtc,
      feedbackContext: { ...appSmtc.feedbackContext, videoId: '', tabId: null, mediaPositionSec: 50 },
    },
    extensionVersion: '1.7.0',
  });
  console.log('[REPRO JS-2c] Paused YT after >5.2s watchdog -> native=', recPausedWatchdog.native);
  assert.equal(recPausedWatchdog.native, null);
}

// ---------------------------------------------------------------------------
// 3. background.js: Multi-tab arbitration bugs & backoffUntil bypass
// ---------------------------------------------------------------------------
async function runBackgroundRepros() {
  let msgHandler = null;
  const posted = [];
  let fetchSucceeds = true;
  const sessionStore = {};
  let fakeNow = 10000;

  const bgCtx = vm.createContext({
    Date: { now: () => fakeNow },
    console,
    AbortController,
    setTimeout: () => 1,
    clearTimeout: () => {},
    fetch: async (url, init) => {
      posted.push({ url, body: init?.body ? JSON.parse(init.body) : null });
      if (!fetchSucceeds) throw new Error('ECONNREFUSED');
      return { ok: true, json: async () => ({ ok: true, needCaptions: false }) };
    },
    chrome: {
      storage: {
        session: {
          async get(keys) {
            const out = {};
            for (const k of keys) if (k in sessionStore) out[k] = sessionStore[k];
            return out;
          },
          async set(obj) {
            Object.assign(sessionStore, obj);
          },
        },
      },
      tabs: {
        query: async () => [],
        sendMessage: async () => ({ ok: true }),
        onRemoved: { addListener() {} },
        onUpdated: { addListener() {} },
      },
      scripting: { executeScript: async () => [] },
      runtime: {
        onInstalled: { addListener() {} },
        onStartup: { addListener() {} },
        onMessage: {
          addListener(fn) {
            msgHandler = fn;
          },
        },
      },
    },
  });

  vm.runInContext(backgroundSrc, bgCtx);
  assert.ok(msgHandler);

  const sendUpdate = (tabId, payload) =>
    new Promise((resolve) => {
      msgHandler({ type: 'FLOAT_LYRIC_UPDATE', payload }, { tab: { id: tabId } }, resolve);
    });

  // 3a. Active Tab 1 pauses (or enters ad) -> zeroes playingAt -> Tab 2 immediately hijacks!
  await sendUpdate(1, { videoId: 'vidTab1____', title: 'Song 1', isPlaying: true, isAd: false, position: 30 });
  fakeNow += 500;
  await sendUpdate(1, { videoId: 'vidTab1____', title: 'Song 1', isPlaying: false, isAd: true, position: 0 });
  fakeNow += 100;
  const r2 = await sendUpdate(2, { videoId: 'vidTab2____', title: 'Song 2', isPlaying: false, isAd: false, position: 10 });
  console.log('[REPRO JS-3a] Tab 2 hijacks paused/ad Tab 1 -> ignored=', r2.ignored, 'lastPostedVideo=', posted.at(-1)?.body?.videoId);
  assert.equal(r2.ignored, undefined);
  assert.equal(posted.at(-1).body.videoId, 'vidTab2____');

  // 3b. When desktop app is closed, backoffUntil is bypassed whenever payload carries captions!
  fetchSucceeds = false;
  const beforeClosed = posted.length;
  await sendUpdate(1, {
    videoId: 'vidTab1____',
    title: 'Song 1',
    isPlaying: true,
    isAd: false,
    position: 31,
    captions: [{ startMs: 1000, durationMs: 1000, text: 'hi' }],
  });
  fakeNow += 1800; // still inside 4000ms backoff window!
  await sendUpdate(1, {
    videoId: 'vidTab1____',
    title: 'Song 1',
    isPlaying: true,
    isAd: false,
    position: 33,
    captions: [{ startMs: 1000, durationMs: 1000, text: 'hi' }],
  });
  const closedPosts = posted.length - beforeClosed;
  console.log('[REPRO JS-3b] POSTs attempted inside 4s backoff when captions attached=', closedPosts);
  assert.equal(closedPosts, 2);
}

// ---------------------------------------------------------------------------
// 4. popup.js: Play/Pause YouTube misdetection, Hybrid CC disabled buttons, stale candKey/trackKey
// ---------------------------------------------------------------------------
{
  // 4a. Verify exact popup.js Play/Pause check fails when online lyrics loaded
  const playMatch = popupSrc.match(/const appPlayingYoutube = ([^;]+);/);
  assert.ok(playMatch, 'appPlayingYoutube expression found');
  const checkPlay = new Function('src', `return ${playMatch[1]};`);
  const ytWithLrclib = checkPlay('LRCLIB');
  const ytWithAmll = checkPlay('AMLL TTML');
  console.log('[REPRO JS-4a] appPlayingYoutube("LRCLIB")=', ytWithLrclib, 'appPlayingYoutube("AMLL TTML")=', ytWithAmll);
  assert.equal(ytWithLrclib, false);
  assert.equal(ytWithAmll, false);

  // 4b. Verify popup.js enables btnResetTimeMap & btnSaveWarpedLrc during Hybrid CC (even with 0 anchors / 1.0x / 0ms)
  const resetMatch = popupSrc.match(/btnResetTimeMap\.disabled =\s*([^;]+);/);
  const saveMatch = popupSrc.match(/btnSaveWarpedLrc\.disabled =\s*([^;]+);/);
  assert.ok(resetMatch, 'btnResetTimeMap.disabled expression found');
  assert.ok(saveMatch, 'btnSaveWarpedLrc.disabled expression found');
  const isResetDisabled = new Function('anchors', 'rate', 'st', 'isHybridCc', `return ${resetMatch[1]};`);
  const isSaveDisabled = new Function('hasLines', 'anchors', 'rate', 'st', 'isHybridCc', `return ${saveMatch[1]};`);
  assert.equal(
    isResetDisabled(0, 1.0, { currentOffsetMs: 0, isHybridCc: true }, true),
    false,
    'Hybrid CC with 0 anchors / 1.0x / 0ms must enable btnResetTimeMap'
  );
  assert.equal(
    isSaveDisabled(true, 0, 1.0, { currentOffsetMs: 0, isHybridCc: true }, true),
    false,
    'Hybrid CC with 0 anchors / 1.0x / 0ms must enable btnSaveWarpedLrc'
  );
  assert.equal(
    isResetDisabled(0, 1.0, { currentOffsetMs: 0, isHybridCc: false }, false),
    true,
    'Non-Hybrid identity map must keep btnResetTimeMap disabled'
  );

  // 4c. Verify exact popup.js candKey collides across two different songs with matching providers
  const candKeyMatch = popupSrc.match(/const candKey = cands\s*([\s\S]*?)\.join\('\|'\);/);
  assert.ok(candKeyMatch, 'candKey expression found');
  const computeCandKey = new Function('cands', `return cands ${candKeyMatch[1]}.join('|');`);
  const songACands = [
    { idx: 0, provider: 'LRCLIB', format: 'LRC', title: 'Song A', durationSec: 200, ccMatchPct: null, consensusCount: 1, isActive: true },
    { idx: 1, provider: 'NetEase', format: 'LRC', title: 'Song A', durationSec: 202, ccMatchPct: null, consensusCount: 1, isActive: false },
  ];
  const songBCands = [
    { idx: 0, provider: 'LRCLIB', format: 'LRC', title: 'Song B', durationSec: 245, ccMatchPct: null, consensusCount: 1, isActive: true },
    { idx: 1, provider: 'NetEase', format: 'LRC', title: 'Song B', durationSec: 246, ccMatchPct: null, consensusCount: 1, isActive: false },
  ];
  console.log('[REPRO JS-4c] candKey Song A === Song B ->', computeCandKey(songACands) === computeCandKey(songBCands));
  assert.equal(computeCandKey(songACands), computeCandKey(songBCands));
}

runBackgroundRepros()
  .then(() => {
    console.log('All JS audit reproduction checks confirmed.');
  })
  .catch((err) => {
    console.error(err);
    process.exitCode = 1;
  });
