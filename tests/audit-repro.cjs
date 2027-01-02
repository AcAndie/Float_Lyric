// Deterministic JS bug-reproduction script created during the Float Lyric v0.6.0 read-only audit.
// Exercises actual production code in `youtube-extension/` without modifying any runtime files.
// Started at `5b02a10`: fixed cases are now regression checks; remaining REPRO cases
// intentionally assert the known buggy behavior pending the relevant stabilization task.

const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

const contentSrc = fs.readFileSync(require.resolve('../youtube-extension/content.js'), 'utf8');
const backgroundSrc = fs.readFileSync(require.resolve('../youtube-extension/background.js'), 'utf8');
const popupSrc = fs.readFileSync(require.resolve('../youtube-extension/popup.js'), 'utf8');
const F = require('../youtube-extension/feedback-core.js');

// ---------------------------------------------------------------------------
// 1. content.js: Ad/Pause 4/6/30s keepalive + sentMetaKey confirmation on app ack
// ---------------------------------------------------------------------------
{
  const sent = [];
  let fakeNow = 10000;
  let replyMode = { ok: true, acceptedVideoId: 'abcdefghijk' };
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
    Date: { now: () => fakeNow },
    setTimeout: () => {},
    window: { addEventListener() {}, postMessage() {} },
    location: { origin: 'https://www.youtube.com', hostname: 'www.youtube.com', pathname: '/watch' },
    chrome: {
      runtime: {
        lastError: null,
        sendMessage(msg, cb) {
          if (msg.type === 'FLOAT_LYRIC_UPDATE') {
            sent.push({ at: fakeNow, payload: msg.payload });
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
      realVideoId: 'abcdefghijk',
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

  // 1a. H12: Metadata is ONLY committed once desktop app confirms the right video!
  // App closed ({ ok: false }) -> retry must re-send rich metadata
  replyMode = { ok: false };
  ctx.push(false);
  assert.equal(sent.length, 1);
  assert.equal(sent[0].payload.musicAttribution.track, 'Canonical Track');

  // Ignored by multi-tab arbitration ({ ok: true, ignored: true }) -> retry must still re-send rich metadata
  fakeNow += 1800;
  replyMode = { ok: true, ignored: true };
  ctx.push(false);
  assert.equal(sent.length, 2);
  assert.equal(sent[1].payload.musicAttribution?.track, 'Canonical Track', 'Metadata must be retried after ok:false');
  assert.equal(sent[1].payload.description, 'Official video description text');

  // Accepted for WRONG video -> must NOT commit sentMetaKey
  fakeNow += 1800;
  replyMode = { ok: true, acceptedVideoId: 'different11' };
  ctx.push(false);
  assert.equal(sent.length, 3);
  assert.equal(sent[2].payload.musicAttribution?.track, 'Canonical Track', 'Metadata must be retried after ignored:true');

  // Accepted for the RIGHT video -> commits sentMetaKey, subsequent push omits redundant metadata
  fakeNow += 1800;
  replyMode = { ok: true, acceptedVideoId: 'abcdefghijk' };
  ctx.push(false);
  assert.equal(sent.length, 4);
  assert.equal(sent[3].payload.musicAttribution?.track, 'Canonical Track', 'Metadata must be retried after mismatched ack');

  fakeNow += 1800;
  ctx.push(false);
  assert.equal(sent.length, 5);
  assert.equal(sent[4].payload.musicAttribution, undefined, 'Metadata must not be re-sent once confirmed');

  // A transport-only success from an older bridge does not prove native accepted the track.
  fakeNow += 1800;
  replyMode = { ok: true };
  ctx.push(false);
  fakeNow += 1800;
  replyMode = { ok: true, acceptedVideoId: 'abcdefghijk' };
  ctx.push(false);
  assert.equal(sent.at(-1).payload.musicAttribution?.track, 'Canonical Track');

  // 1b. H1: During a 30s ad or 30s pause, keepalive fires every ~3.6s (< 5.2s watchdog) without 1.8s spam
  for (const mode of [
    { label: 'ad', patch: { isAd: true, isPlaying: false, position: 0, duration: 0 } },
    { label: 'pause', patch: { isAd: false, isPlaying: false, position: 45, duration: 210 } },
  ]) {
    const startIdx = sent.length;
    ctx.setPlayer({ ...player, ...mode.patch });
    fakeNow += 1800;
    ctx.push(false); // t=0s of ad/pause
    for (let step = 1; step <= 17; step++) {
      // 17 * 1.8s = 30.6s (covers 4s, 6s, and 30s checkpoints!)
      fakeNow += 1800;
      ctx.push(false);
    }
    const modePkts = sent.slice(startIdx);
    assert.ok(
      modePkts.length >= 8 && modePkts.length <= 12,
      `${mode.label}: expected ~9 keepalives over 30.6s, got ${modePkts.length}`,
    );
    for (let i = 1; i < modePkts.length; i++) {
      const gap = modePkts[i].at - modePkts[i - 1].at;
      assert.ok(gap < 5200, `${mode.label}: keepalive gap ${gap}ms exceeded 5200ms watchdog!`);
    }
  }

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

  // 2a. H14: Listening to Spotify while active tab is YouTube Home (https://www.youtube.com/)
  // must capture Spotify's SMTC native state without mixing YouTube browser info!
  const recHome = F.capture({
    id: 'test-smtc-yt-home',
    now: 1000,
    tab: { id: 10, url: 'https://www.youtube.com/' },
    player: null,
    app: appSmtc,
    extensionVersion: '1.7.0',
  });
  assert.equal(recHome.browser, null, 'YouTube Home without video must not create browser video record');
  assert.equal(recHome.native?.title, 'Spotify Synthetic Track', 'Spotify SMTC must be captured on YT Home');

  // Must NOT mix another background YouTube tab into feedback while on YouTube Home!
  const recHomeOtherYt = F.capture({
    id: 'test-yt-home-other-yt',
    now: 1000,
    tab: { id: 10, url: 'https://www.youtube.com/' },
    player: null,
    app: {
      ...appSmtc,
      feedbackContext: { ...appSmtc.feedbackContext, videoId: 'otherVideo1', tabId: 99 },
    },
    extensionVersion: '1.7.0',
  });
  assert.equal(recHomeOtherYt.native, null, 'Must never mix a different YouTube tab into YT Home feedback');

  // 2b. H14: YouTube Music playlist without ?v= captures verified realVideoId or synthetic ytm: bridgeVideoId
  const recYtmReal = F.capture({
    id: 'test-ytm-no-v-real',
    now: 1000,
    tab: { id: 11, url: 'https://music.youtube.com/playlist?list=PL123' },
    player: {
      ok: true,
      videoId: 'ytmRealId11',
      realVideoId: 'ytmRealId11',
      bridgeVideoId: 'ytm:Artist:Song',
      title: 'YTM Song',
      artist: 'YTM Artist',
      position: 42,
      duration: 200,
      playbackRate: 1,
      isPlaying: true,
      ccEnabled: false,
      chapterIdx: null,
      capturedAtMs: 1000,
    },
    app: {
      ...appSmtc,
      trackTitle: 'YTM Song',
      feedbackContext: { ...appSmtc.feedbackContext, videoId: 'ytm:Artist:Song', tabId: 11 },
    },
    extensionVersion: '1.7.0',
  });
  assert.equal(recYtmReal.browser?.videoId, 'ytmRealId11');
  assert.equal(recYtmReal.native?.title, 'YTM Song');

  // YTM playlist without even realVideoId (synthetic ytm: ID only) still pairs accurately when tabId & position match
  const recYtmSynth = F.capture({
    id: 'test-ytm-no-v-synth',
    now: 1000,
    tab: { id: 11, url: 'https://music.youtube.com/playlist?list=PL123' },
    player: {
      ok: true,
      videoId: 'ytm:Artist:Song',
      realVideoId: '',
      bridgeVideoId: 'ytm:Artist:Song',
      title: 'YTM Song',
      artist: 'YTM Artist',
      position: 42,
      duration: 200,
      playbackRate: 1,
      isPlaying: true,
      ccEnabled: false,
      chapterIdx: null,
      capturedAtMs: 1000,
    },
    app: {
      ...appSmtc,
      trackTitle: 'YTM Song',
      feedbackContext: { ...appSmtc.feedbackContext, videoId: 'ytm:Artist:Song', tabId: 11 },
    },
    extensionVersion: '1.7.0',
  });
  assert.equal(recYtmSynth.native?.title, 'YTM Song');

  // YTM idle page (no player) while listening to Spotify SMTC captures Spotify without mixing
  const recYtmIdleSpotify = F.capture({
    id: 'test-ytm-idle-spotify',
    now: 1000,
    tab: { id: 11, url: 'https://music.youtube.com/' },
    player: { ok: false, reason: 'unavailable' },
    app: appSmtc,
    extensionVersion: '1.7.0',
  });
  assert.equal(recYtmIdleSpotify.browser, null);
  assert.equal(recYtmIdleSpotify.native?.title, 'Spotify Synthetic Track');

  // 2c. Paused YouTube video whose session stayed alive via keepalive preserves native feedback!
  const recPausedAlive = F.capture({
    id: 'test-paused-alive',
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
      trackTitle: 'Synthetic Song',
      isPlaying: false,
      feedbackContext: { ...appSmtc.feedbackContext, videoId: 'abcdefghijk', tabId: 12, mediaPositionSec: 50 },
    },
    extensionVersion: '1.7.0',
  });
  assert.equal(recPausedAlive.native?.title, 'Synthetic Song');
}

// ---------------------------------------------------------------------------
// 3. background.js: Multi-tab arbitration bugs & backoffUntil bypass
// ---------------------------------------------------------------------------
async function runBackgroundRepros() {
  let msgHandler = null;
  let removedHandler = null;
  const posted = [];
  let fetchSucceeds = true;
  let bridgeReply = null;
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
      return { ok: true, json: async () => bridgeReply ?? ({ ok: true, videoId: JSON.parse(init.body).videoId, needCaptions: false }) };
    },
    chrome: {
      storage: {
        session: {
          async get(keys) {
            const out = {};
            for (const k of typeof keys === 'string' ? [keys] : keys) if (k in sessionStore) out[k] = sessionStore[k];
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
        onRemoved: {
          addListener(fn) {
            removedHandler = fn;
          },
        },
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
  assert.ok(removedHandler);

  const sendUpdate = (tabId, payload, tabMeta = {}) =>
    new Promise((resolve) => {
      msgHandler(
        { type: 'FLOAT_LYRIC_UPDATE', payload },
        { tab: { id: tabId, ...tabMeta } },
        resolve,
      );
    });

  // 3a. M2/H1: Active Tab 1 pauses or enters ad -> paused Tab 2 MUST NOT hijack!
  const r1 = await sendUpdate(
    1,
    { videoId: 'vidTab1____', title: 'Song 1', isPlaying: true, isAd: false, position: 30 },
    { audible: true, mutedInfo: { muted: false } },
  );
  assert.equal(r1.ok, true);
  assert.equal(r1.acceptedVideoId, 'vidTab1____');

  bridgeReply = { ok: true, ignored: true };
  const rejected = await sendUpdate(1, { videoId: 'vidTab1____', isPlaying: false });
  assert.equal(rejected.ignored, true, 'Native source rejection is not a metadata ACK');
  assert.equal(rejected.acceptedVideoId, undefined);
  bridgeReply = { ok: true, needCaptions: false };
  const noAck = await sendUpdate(1, { videoId: 'vidTab1____', isPlaying: true });
  assert.equal(noAck.acceptedVideoId, '', 'Do not synthesize ACK from request');
  bridgeReply = null;

  fakeNow += 500;
  await sendUpdate(
    1,
    { videoId: 'vidTab1____', title: 'Song 1', isPlaying: false, isAd: true, position: 0 },
    { audible: true, mutedInfo: { muted: false } },
  );
  fakeNow += 100;
  const r2Paused = await sendUpdate(
    2,
    { videoId: 'vidTab2____', title: 'Song 2', isPlaying: false, isAd: false, position: 10 },
    { audible: false, mutedInfo: { muted: false } },
  );
  assert.equal(r2Paused.ignored, true, 'Paused Tab 2 must not hijack Tab 1 during ad/pause');
  assert.equal(posted.at(-1).body.videoId, 'vidTab1____');

  // Service worker wake/restart reloads the paused/ad owner from storage.session.
  vm.runInContext('activeTabState = { tabId: null }; activeTabLoad = null;', bgCtx);
  const afterWake = await sendUpdate(2, { videoId: 'vidTab2____', isPlaying: false });
  assert.equal(afterWake.ignored, true, 'Worker reload must keep live owner');
  assert.equal(posted.at(-1).body.videoId, 'vidTab1____');

  // Muted playing Tab 2 MUST NOT hijack audible Tab 1 (no two-tab ping-pong!)
  fakeNow += 1000;
  await sendUpdate(
    1,
    { videoId: 'vidTab1____', title: 'Song 1', isPlaying: true, isAd: false, position: 31 },
    { audible: true, mutedInfo: { muted: false } },
  );
  fakeNow += 500;
  const r2Muted = await sendUpdate(
    2,
    { videoId: 'vidTab2____', title: 'Song 2', isPlaying: true, isAd: false, position: 11 },
    { audible: false, mutedInfo: { muted: true } },
  );
  assert.equal(r2Muted.ignored, true, 'Muted playing Tab 2 must not hijack audible playing Tab 1');
  assert.equal(posted.at(-1).body.videoId, 'vidTab1____');

  // Non-owner Tab 2 sending isStopped MUST NOT wipe Tab 1
  const beforeSpuriousStop = posted.length;
  await sendUpdate(2, { isStopped: true });
  await new Promise((r) => setImmediate(r));
  assert.equal(posted.length, beforeSpuriousStop, 'Non-owner Tab 2 isStopped must not send postStopSignal');

  // Real close of paused Tab 1 via chrome.tabs.onRemoved MUST send postStopSignal!
  fakeNow += 1000;
  await sendUpdate(
    1,
    { videoId: 'vidTab1____', title: 'Song 1', isPlaying: false, isAd: false, position: 32 },
    { audible: false, mutedInfo: { muted: false } },
  );
  const beforeRealClose = posted.length;
  removedHandler(1);
  await new Promise((r) => setImmediate(r));
  assert.equal(posted.length, beforeRealClose + 1, 'Closing paused owner Tab 1 must emit postStopSignal');
  assert.equal(posted.at(-1).body.isStopped, true);

  // 3b. L1: When desktop app is closed, backoffUntil MUST stay enforced even when captions are attached!
  fetchSucceeds = false;
  const beforeClosed = posted.length;
  const fail1 = await sendUpdate(1, {
    videoId: 'vidTab1____',
    title: 'Song 1',
    isPlaying: true,
    isAd: false,
    position: 31,
    captions: [{ startMs: 1000, durationMs: 1000, text: 'hi' }],
  });
  assert.equal(fail1.ok, false);

  fakeNow += 1800; // still inside 4000ms backoff window!
  const fail2 = await sendUpdate(1, {
    videoId: 'vidTab1____',
    title: 'Song 1',
    isPlaying: true,
    isAd: false,
    position: 33,
    captions: [{ startMs: 1000, durationMs: 1000, text: 'hi' }],
  });
  assert.equal(fail2.ok, false);
  assert.equal(fail2.backoff, true, 'Backoff must remain enforced even with captions attached');
  assert.equal(posted.length - beforeClosed, 1, 'No second POST allowed during 4000ms backoff');

  // After 4000ms backoff expires and desktop app comes back, retry succeeds cleanly!
  fakeNow += 2500;
  fetchSucceeds = true;
  const recover = await sendUpdate(1, {
    videoId: 'vidTab1____',
    title: 'Song 1',
    isPlaying: true,
    isAd: false,
    position: 35,
    captions: [{ startMs: 1000, durationMs: 1000, text: 'hi' }],
  });
  assert.equal(recover.ok, true);
  assert.equal(posted.length - beforeClosed, 2);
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
