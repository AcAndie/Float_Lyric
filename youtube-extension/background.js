// Manifest V3 Service Worker:
// 1. Relays YouTube / YouTube Music CC & playback state to Float Lyric Desktop (127.0.0.1:18973)
// 2. Runs lightweight, zero-idle-overhead Web Story Read Mode & `chrome.tts` controller
//    with hybrid word/sentence sync, live speaking-speed calibration, and optional Auto-Next Chapter.

const BRIDGE_BASE = 'http://127.0.0.1:18973';
const BRIDGE_ENDPOINT = `${BRIDGE_BASE}/update`;
const BACKOFF_MS = 4000;
const ACTIVE_TAB_HOLD_MS = 3000;
const SESSION_KEY = 'floatLyricActiveTab';
const TTS_SESSION_KEY = 'floatLyricTtsSession';
const SETTINGS_KEY = 'floatLyricTtsSettings';

let backoffUntil = 0;
let activePlayingTabId = null;
let activePlayingAt = 0;
let lastBridgeVideoId = '';
let ttsSettingsPromise = null;
let ttsSessionPromise = null;
let bootReattachStarted = false;

// ---- TTS Reader State ----
let chapterSeq = 0;
let readSessionToken = 0;
let ttsHeartbeatTimer = null;
let pendingAutoRead = null;

const tts = {
  status: 'idle', // 'idle' | 'playing' | 'paused'
  tabId: null,
  videoId: '',
  title: '',
  hostname: '',
  lang: 'vi',
  sentences: [],
  cues: [],
  totalDurationSec: 0,
  currentIdx: 0,
  nextUrl: '',
  voiceName: '',
  rate: 1.1,
  readMode: false,
  highlightPage: true,
  autoNext: false,
  calibration: 1.0,
  utteranceToken: 0,
  sentenceStartWallMs: 0,
  sentenceStarted: false,
  lastWordPushMs: 0,
  lastError: '',
};

function loadTtsSettings() {
  if (ttsSettingsPromise) return ttsSettingsPromise;
  ttsSettingsPromise = (async () => {
    try {
      const data = await chrome.storage.local.get(SETTINGS_KEY);
      const saved = data?.[SETTINGS_KEY];
      if (saved && typeof saved === 'object') {
        if (typeof saved.voiceName === 'string') tts.voiceName = saved.voiceName;
        if (typeof saved.rate === 'number' && Number.isFinite(saved.rate)) {
          tts.rate = Math.max(0.6, Math.min(2.5, saved.rate));
        }
        if (typeof saved.readMode === 'boolean') tts.readMode = saved.readMode;
        if (typeof saved.highlightPage === 'boolean') tts.highlightPage = saved.highlightPage;
        if (typeof saved.autoNext === 'boolean') tts.autoNext = saved.autoNext;
      }
    } catch {
      // Ignore storage read errors
    }
  })();
  return ttsSettingsPromise;
}

function saveTtsSettings() {
  chrome.storage.local
    .set({
      [SETTINGS_KEY]: {
        voiceName: tts.voiceName,
        rate: tts.rate,
        readMode: tts.readMode,
        highlightPage: tts.highlightPage,
        autoNext: tts.autoNext,
      },
    })
    .catch(() => {});
}

function capSessionSentences(sentences) {
  const MAX_SENTENCES = 5000;
  const MAX_CHARS = 1_500_000;
  const out = [];
  let chars = 0;
  for (let i = 0; i < sentences.length && out.length < MAX_SENTENCES; i += 1) {
    const s = sentences[i];
    if (typeof s !== 'string') continue;
    if (chars + s.length > MAX_CHARS && out.length > 0) break;
    out.push(s);
    chars += s.length;
  }
  return out;
}

function persistTtsSession() {
  if (!chrome.storage?.session) return;
  if (tts.status === 'idle' && !pendingAutoRead) {
    chrome.storage.session.remove(TTS_SESSION_KEY).catch(() => {});
    return;
  }
  // Persist session snapshot in MV3 `chrome.storage.session` so pausing >30s
  // or SW termination during chapter navigation NEVER wipes the active reading session!
  chrome.storage.session
    .set({
      [TTS_SESSION_KEY]: {
        status: tts.status === 'playing' ? 'paused' : tts.status,
        tabId: tts.tabId,
        videoId: tts.videoId,
        title: tts.title,
        hostname: tts.hostname,
        lang: tts.lang,
        sentences: capSessionSentences(tts.sentences),
        currentIdx: tts.currentIdx,
        nextUrl: tts.nextUrl,
        calibration: tts.calibration,
        chapterSeq,
        pendingAutoRead,
      },
    })
    .catch(() => {});
}

function restoreTtsSession() {
  if (ttsSessionPromise) return ttsSessionPromise;
  ttsSessionPromise = (async () => {
    if (tts.status !== 'idle' || tts.sentences.length > 0 || pendingAutoRead) return;
    try {
      const data = await chrome.storage?.session?.get(TTS_SESSION_KEY);
      const saved = data?.[TTS_SESSION_KEY];
      if (!saved || typeof saved !== 'object') return;
      if (saved.pendingAutoRead && saved.pendingAutoRead.expiresAt > Date.now()) {
        pendingAutoRead = saved.pendingAutoRead;
      }
      if (Array.isArray(saved.sentences) && saved.sentences.length > 0 && saved.status !== 'idle') {
        const { cues, totalDurationSec } = buildChapterCues(saved.sentences, saved.lang || 'vi');
        tts.status = saved.status === 'playing' ? 'paused' : saved.status;
        tts.tabId = typeof saved.tabId === 'number' ? saved.tabId : null;
        tts.videoId = saved.videoId || '';
        tts.title = saved.title || '';
        tts.hostname = saved.hostname || '';
        tts.lang = saved.lang || 'vi';
        tts.sentences = saved.sentences;
        tts.cues = cues;
        tts.totalDurationSec = totalDurationSec;
        tts.currentIdx = Math.max(0, Math.min(saved.sentences.length - 1, saved.currentIdx || 0));
        tts.nextUrl = saved.nextUrl || '';
        tts.calibration = typeof saved.calibration === 'number' ? saved.calibration : 1.0;
        if (typeof saved.chapterSeq === 'number') {
          chapterSeq = Math.max(chapterSeq, saved.chapterSeq);
        }
      }
    } catch {
      // Ignore session hydration errors
    }
  })();
  return ttsSessionPromise;
}

function ensureTtsHydrated() {
  return Promise.all([loadTtsSettings(), restoreTtsSession()]);
}

void ensureTtsHydrated();

// ---- Active Tab Persistence for YouTube CC ----

function persistActiveTab(tabId, playingAt) {
  activePlayingTabId = tabId;
  activePlayingAt = playingAt;
  chrome.storage?.session
    ?.set({
      [SESSION_KEY]: { tabId, playingAt },
    })
    .catch(() => {});
}

async function loadActiveTabState() {
  if (activePlayingTabId !== null) {
    return { tabId: activePlayingTabId, playingAt: activePlayingAt };
  }
  try {
    const data = await chrome.storage?.session?.get(SESSION_KEY);
    const saved = data?.[SESSION_KEY];
    if (saved && typeof saved.tabId === 'number') {
      activePlayingTabId = saved.tabId;
      activePlayingAt = saved.playingAt || 0;
      return saved;
    }
  } catch {
    // Ignore
  }
  return { tabId: null, playingAt: 0 };
}

function postBridge(payload) {
  return fetch(BRIDGE_ENDPOINT, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload),
  });
}

function postStopSignal(tabId) {
  lastBridgeVideoId = '';
  postBridge({
    videoId: '',
    title: '',
    artist: '',
    position: 0,
    duration: 0,
    playbackRate: 1.0,
    isPlaying: false,
    isStopped: true,
    isAd: false,
    tabId,
  }).catch(() => {});
}

// ---- TTS Timeline & Bridge Sync Helpers ----

function buildChapterCues(sentences, lang) {
  const isCjk = lang === 'zh' || lang === 'ja' || lang === 'ko';
  const baseCps = isCjk ? 7.2 : 14.2;
  const cues = [];
  let cursorMs = 0;

  for (const text of sentences) {
    const commaCount = (text.match(/[,;،、]/g) || []).length;
    const endPause = /[.!?…！？。]$/.test(text) ? 240 : 120;
    const rawMs = (text.length / baseCps) * 1000 + commaCount * 150 + endPause;
    const durationMs = Math.round(Math.max(750, Math.min(16500, rawMs)));
    cues.push({
      startMs: cursorMs,
      durationMs,
      text,
      segs: [],
    });
    cursorMs += durationMs + 120;
  }

  return {
    cues,
    totalDurationSec: Math.max(5.5, cursorMs / 1000),
  };
}

function getEffectiveRate() {
  return Math.max(0.35, Math.min(3.8, tts.rate * tts.calibration));
}

function sendTtsBridgeSync(positionSec, isPlaying, attachCaptions = false, forceSnap = false) {
  if (!tts.videoId) return Promise.resolve();
  if (!attachCaptions && !forceSnap && Date.now() < backoffUntil) {
    return Promise.resolve();
  }
  lastBridgeVideoId = tts.videoId;
  const payload = {
    videoId: tts.videoId,
    title: tts.title || 'Đọc trang web',
    artist: tts.hostname || 'Web TTS',
    position: Math.max(0, positionSec),
    duration: tts.totalDurationSec,
    playbackRate: getEffectiveRate(),
    isPlaying,
    isStopped: false,
    isAd: false,
    forceSnap,
    sourceSite: tts.hostname || 'Web',
    captions: attachCaptions ? tts.cues : undefined,
    captionsLang: attachCaptions ? 'tts' : undefined,
    tabId: tts.tabId ?? undefined,
  };
  return postBridge(payload)
    .then((res) => {
      if (res && res.ok) {
        backoffUntil = 0;
      } else {
        backoffUntil = Date.now() + BACKOFF_MS;
      }
    })
    .catch(() => {
      backoffUntil = Date.now() + BACKOFF_MS;
    });
}

function startTtsHeartbeat() {
  stopTtsHeartbeat();
  ttsHeartbeatTimer = setInterval(() => {
    if (tts.status !== 'playing') {
      stopTtsHeartbeat();
      return;
    }
    // Keep MV3 Service Worker alive across long SAPI utterances that omit `word` events
    try {
      chrome.tts.isSpeaking(() => {
        void chrome.runtime.lastError;
      });
    } catch {
      // Ignore
    }
    // Skip sending heartbeat during the brief SAPI startup gap before the sentence actually starts
    if (!tts.sentenceStarted) return;
    const cue = tts.cues[tts.currentIdx];
    if (!cue) return;
    const elapsedSec = Math.max(0, (Date.now() - tts.sentenceStartWallMs) / 1000);
    const estPos =
      cue.startMs / 1000 +
      Math.min((cue.durationMs / 1000) * 0.96, elapsedSec * getEffectiveRate());
    sendTtsBridgeSync(estPos, true, false, false);
  }, 1800);
}

function stopTtsHeartbeat() {
  if (ttsHeartbeatTimer !== null) {
    clearInterval(ttsHeartbeatTimer);
    ttsHeartbeatTimer = null;
  }
}

function notifyTabHighlight(index) {
  if (tts.tabId === null) return;
  chrome.tabs
    .sendMessage(tts.tabId, {
      type: 'FL_READER_HIGHLIGHT',
      index,
      readMode: tts.readMode,
      highlightPage: tts.highlightPage,
    })
    .catch(() => {});
}

function clearPageHighlightsOnly(tabId) {
  if (tabId === null || tabId === undefined) return;
  chrome.tabs
    .sendMessage(tabId, { type: 'FL_READER_CLEAR', closeOverlay: false })
    .catch(() => {});
  // Clear orphaned `.fl-tts-active-para` classes WITHOUT touching an active Read Mode overlay!
  chrome.scripting
    .executeScript({
      target: { tabId },
      func: () => {
        document.querySelectorAll('.fl-tts-active-para').forEach((el) => {
          el.classList.remove('fl-tts-active-para');
        });
      },
    })
    .catch(() => {});
}

function forceWipeTabHighlights(tabId) {
  if (tabId === null || tabId === undefined) return;
  chrome.tabs
    .sendMessage(tabId, { type: 'FL_READER_CLEAR', closeOverlay: true })
    .catch(() => {});
  // Also wipe any orphaned `.fl-tts-active-para` / overlay left over from an earlier extension reload
  chrome.scripting
    .executeScript({
      target: { tabId },
      func: () => {
        document.querySelectorAll('.fl-tts-active-para').forEach((el) => {
          el.classList.remove('fl-tts-active-para');
        });
        const host = document.getElementById('fl-read-mode-root');
        if (host) host.remove();
      },
    })
    .catch(() => {});
}

function notifyTabClear(closeOverlay = false, fallbackTabId = null) {
  const target = tts.tabId ?? fallbackTabId;
  if (target === null || target === undefined) return;
  if (closeOverlay) {
    forceWipeTabHighlights(target);
  } else {
    chrome.tabs
      .sendMessage(target, {
        type: 'FL_READER_CLEAR',
        closeOverlay: false,
      })
      .catch(() => {});
  }
}

function broadcastStateToPopup() {
  chrome.runtime.sendMessage({ type: 'FL_TTS_STATE', state: getPublicTtsState() }).catch(() => {});
}

function getPublicTtsState() {
  return {
    status: tts.status,
    tabId: tts.tabId,
    title: tts.title,
    hostname: tts.hostname,
    lang: tts.lang,
    currentIdx: tts.currentIdx,
    total: tts.sentences.length,
    nextUrl: tts.nextUrl,
    voiceName: tts.voiceName,
    rate: tts.rate,
    readMode: tts.readMode,
    highlightPage: tts.highlightPage,
    autoNext: tts.autoNext,
    lastError: tts.lastError,
  };
}

function pickBestVoice(voices, preferredName, langHint) {
  if (!Array.isArray(voices) || voices.length === 0) return null;
  if (preferredName) {
    const exact = voices.find((v) => v.voiceName === preferredName);
    if (exact) return exact;
  }
  const prefix = (langHint || 'vi').toLowerCase();
  const matching = voices.filter((v) => (v.lang || '').toLowerCase().startsWith(prefix));
  if (matching.length > 0) {
    // Prefer high-quality Natural/Neural voices (e.g. Edge HoaiMy/NamMinh, Google, Microsoft An)
    const neural = matching.find((v) => /natural|neural|hoaimy|namminh/i.test(v.voiceName || ''));
    if (neural) return neural;
    const msOrGoogle = matching.find((v) => /google|microsoft|an\b/i.test(v.voiceName || ''));
    return msOrGoogle || matching[0];
  }
  return null;
}

function getVoicesAsync() {
  return new Promise((resolve) => {
    try {
      chrome.tts.getVoices((voices) => {
        void chrome.runtime.lastError;
        resolve(Array.isArray(voices) ? voices : []);
      });
    } catch {
      resolve([]);
    }
  });
}

async function speakCurrentSentence(forceSnapOnStart = false) {
  if (tts.status !== 'playing') return;
  if (tts.currentIdx < 0 || tts.currentIdx >= tts.sentences.length) {
    if (tts.autoNext && tts.nextUrl && tts.tabId !== null) {
      const navRes = await navigateToNextChapterAndRead();
      if (!navRes?.ok && !navRes?.cancelled && tts.status === 'playing') {
        // Clamp index & exit 'playing' cleanly so TTS never sticks at N+1/N blocking YouTube
        if (tts.sentences.length > 0) {
          tts.currentIdx = tts.sentences.length - 1;
          pauseTts(true);
        } else {
          stopTts(false);
        }
      }
    } else {
      stopTts(true);
    }
    return;
  }

  const token = ++tts.utteranceToken;
  const idx = tts.currentIdx;
  const text = tts.sentences[idx];
  const cue = tts.cues[idx];
  tts.sentenceStarted = false;
  const voices = await getVoicesAsync();
  if (token !== tts.utteranceToken || tts.status !== 'playing') return;

  const markSentenceStarted = () => {
    if (token !== tts.utteranceToken || tts.sentenceStarted) return;
    tts.sentenceStarted = true;
    tts.sentenceStartWallMs = Date.now();
    tts.lastWordPushMs = 0;
    tts.lastError = '';
    notifyTabHighlight(idx);
    // Single authoritative sync right when audio actually begins (prevents ~0.1s double-send rewind!)
    sendTtsBridgeSync(cue.startMs / 1000, true, false, forceSnapOnStart);
    broadcastStateToPopup();
  };

  const chosen = pickBestVoice(voices, tts.voiceName, tts.lang);
  const opts = {
    rate: tts.rate,
    pitch: 1.0,
    desiredEventTypes: ['start', 'word', 'end', 'error', 'interrupted', 'cancelled'],
    onEvent: (ev) => {
      if (token !== tts.utteranceToken) return;
      if (ev.type === 'start') {
        markSentenceStarted();
      } else if (ev.type === 'word' && tts.status === 'playing') {
        if (!tts.sentenceStarted) markSentenceStarted();
        const now = Date.now();
        if (now - tts.lastWordPushMs >= 160 && typeof ev.charIndex === 'number') {
          tts.lastWordPushMs = now;
          const frac = Math.max(0, Math.min(0.96, ev.charIndex / Math.max(1, text.length)));
          const posSec = (cue.startMs + cue.durationMs * frac) / 1000;
          sendTtsBridgeSync(posSec, true, false, false);
        }
      } else if (ev.type === 'end') {
        if (tts.status !== 'playing') return;
        tts.sentenceStarted = false;
        const actualSec = (Date.now() - tts.sentenceStartWallMs) / 1000;
        if (tts.sentenceStartWallMs > 0 && actualSec > 0.45 && actualSec < 25) {
          const expectedSec = (cue.durationMs / 1000) / Math.max(0.5, tts.rate);
          const observedRatio = Math.max(0.60, Math.min(1.65, expectedSec / actualSec));
          tts.calibration = tts.calibration * 0.65 + observedRatio * 0.35;
        }
        tts.currentIdx = idx + 1;
        void speakCurrentSentence(false);
      } else if (ev.type === 'error') {
        tts.lastError = ev.errorMessage || 'Lỗi bộ đọc giọng nói (chrome.tts)';
        stopTts(false);
      } else if (ev.type === 'interrupted' || ev.type === 'cancelled') {
        // Utterance interrupted externally by OS/browser: stop heartbeat cleanly so music is never hijacked
        if (tts.status === 'playing') {
          tts.sentenceStarted = false;
          pauseTts();
        }
      }
    },
  };

  if (chosen?.voiceName) {
    opts.voiceName = chosen.voiceName;
    if (chosen.lang) opts.lang = chosen.lang;
  } else {
    opts.lang = tts.lang === 'vi' ? 'vi-VN' : tts.lang === 'en' ? 'en-US' : tts.lang;
  }

  // Highlight page immediately, but wait for `onEvent('start')` before syncing Float Lyric clock
  // (with a 380ms safety fallback for voices that omit the `start` event).
  persistTtsSession();
  notifyTabHighlight(idx);
  broadcastStateToPopup();
  setTimeout(() => {
    if (token === tts.utteranceToken && tts.status === 'playing' && !tts.sentenceStarted) {
      markSentenceStarted();
    }
  }, 380);

  try {
    chrome.tts.stop();
    chrome.tts.speak(text, opts, () => {
      if (chrome.runtime.lastError && token === tts.utteranceToken) {
        tts.lastError = chrome.runtime.lastError.message || 'Không khởi tạo được giọng đọc';
        stopTts(false);
      }
    });
  } catch (err) {
    tts.lastError = String(err?.message || err);
    stopTts(false);
  }
}

async function injectReaderAndExtract(tabId, fromSelection = false) {
  await chrome.scripting.executeScript({
    target: { tabId },
    files: ['reader_inject.js'],
  });
  return chrome.tabs.sendMessage(tabId, {
    type: 'FL_READER_EXTRACT',
    fromSelection,
    readMode: tts.readMode,
  });
}

async function startReadingTab(tabId, fromSelection = false) {
  const mySession = ++readSessionToken;
  await loadTtsSettings();
  if (mySession !== readSessionToken) return { ok: false, cancelled: true };
  tts.lastError = '';
  pendingAutoRead = null;

  // Prevent accidental full-page TTS scraping on YouTube / YouTube Music
  // (manual text selection via right-click is still allowed!)
  if (!fromSelection) {
    try {
      const tabInfo = await chrome.tabs.get(tabId);
      if (mySession !== readSessionToken) return { ok: false, cancelled: true };
      if (tabInfo?.url && /^https:\/\/(www\.|music\.)?youtube\.com\//i.test(tabInfo.url)) {
        tts.lastError =
          'Trang YouTube tự đồng bộ phụ đề CC — hãy chuyển sang tab "Nhạc" (hoặc bôi đen chữ rồi chuột phải để đọc).';
        broadcastStateToPopup();
        return { ok: false, error: tts.lastError };
      }
    } catch {
      // Ignore tab info lookup failures
    }
  }

  let extracted;
  try {
    extracted = await injectReaderAndExtract(tabId, fromSelection);
  } catch (err) {
    if (mySession !== readSessionToken) return { ok: false, cancelled: true };
    tts.lastError = 'Không đọc được trang này (trang hệ thống Chrome hoặc chưa cấp quyền).';
    broadcastStateToPopup();
    return { ok: false, error: tts.lastError };
  }

  if (mySession !== readSessionToken) return { ok: false, cancelled: true };

  if (!extracted || !extracted.ok || !Array.isArray(extracted.sentences) || extracted.sentences.length === 0) {
    tts.lastError = 'Không tìm thấy nội dung văn bản để đọc trên trang này.';
    broadcastStateToPopup();
    return { ok: false, error: tts.lastError };
  }

  // Stop any previous utterance cleanly before starting new chapter
  tts.utteranceToken += 1;
  try {
    chrome.tts.stop();
  } catch {
    // Ignore
  }

  chapterSeq += 1;
  const { cues, totalDurationSec } = buildChapterCues(extracted.sentences, extracted.lang);

  tts.status = 'playing';
  tts.tabId = tabId;
  tts.videoId = `tts:${tabId}:${chapterSeq}`;
  tts.title = extracted.title || 'Đọc trang web';
  tts.hostname = extracted.hostname || 'Web';
  tts.lang = extracted.lang || 'vi';
  tts.sentences = extracted.sentences;
  tts.cues = cues;
  tts.totalDurationSec = totalDurationSec;
  tts.currentIdx = 0;
  tts.nextUrl = extracted.nextUrl || '';
  tts.calibration = 1.0;

  persistActiveTab(tabId, Date.now());
  persistTtsSession();
  // Preload full chapter cues paused at 0s; clock starts cleanly on `onEvent('start')` of sentence 0
  await sendTtsBridgeSync(0, false, true, true);
  if (mySession !== readSessionToken || tts.status !== 'playing') {
    return { ok: false, cancelled: true };
  }
  startTtsHeartbeat();
  void speakCurrentSentence(true);
  return { ok: true, state: getPublicTtsState() };
}

function pauseTts(notifyBridge = true) {
  readSessionToken += 1;
  if (tts.status !== 'playing') return;
  const prevTab = tts.tabId;
  tts.status = 'paused';
  tts.sentenceStarted = false;
  tts.utteranceToken += 1;
  stopTtsHeartbeat();
  try {
    chrome.tts.stop();
  } catch {
    // Ignore
  }
  if (prevTab !== null && activePlayingTabId === prevTab) {
    persistActiveTab(null, 0);
  }
  if (notifyBridge) {
    const cue = tts.cues[tts.currentIdx];
    sendTtsBridgeSync(cue ? cue.startMs / 1000 : 0, false, false);
  }
  persistTtsSession();
  broadcastStateToPopup();
}

function resumeTts() {
  if (tts.status !== 'paused' || tts.sentences.length === 0) return;
  tts.status = 'playing';
  persistTtsSession();
  if (tts.tabId !== null) {
    persistActiveTab(tts.tabId, Date.now());
  }
  // Re-attach cues if another music/video source took over the desktop app while TTS was paused
  const needReattach = Boolean(tts.videoId && lastBridgeVideoId !== tts.videoId);
  if (needReattach) {
    const cue = tts.cues[tts.currentIdx];
    void sendTtsBridgeSync(cue ? cue.startMs / 1000 : 0, false, true, true);
  }
  startTtsHeartbeat();
  void speakCurrentSentence(true);
}

function stopTts(closeOverlay = true, fallbackTabId = null) {
  readSessionToken += 1;
  const hadTtsSession = tts.status !== 'idle' || tts.tabId !== null || Boolean(tts.videoId);
  const prevTtsTab = tts.tabId;
  pendingAutoRead = null;
  tts.utteranceToken += 1;
  tts.status = 'idle';
  tts.sentenceStarted = false;
  stopTtsHeartbeat();
  try {
    chrome.tts.stop();
  } catch {
    // Ignore
  }
  notifyTabClear(closeOverlay, fallbackTabId);
  if (prevTtsTab !== null && activePlayingTabId === prevTtsTab) {
    persistActiveTab(null, 0);
  }
  // Only stop the desktop overlay if TTS actually owned a session (never kill an active YouTube tab!)
  if (hadTtsSession && prevTtsTab !== null) {
    postStopSignal(prevTtsTab);
  }
  tts.videoId = '';
  tts.sentences = [];
  tts.cues = [];
  tts.currentIdx = 0;
  tts.nextUrl = '';
  tts.tabId = null;
  persistTtsSession();
  broadcastStateToPopup();
}

function jumpSentence(targetIdx) {
  if (tts.sentences.length === 0) return;
  const clamped = Math.max(0, Math.min(tts.sentences.length - 1, targetIdx));
  tts.currentIdx = clamped;
  persistTtsSession();
  if (tts.status === 'playing') {
    void speakCurrentSentence(true);
  } else if (tts.status === 'paused') {
    const cue = tts.cues[clamped];
    notifyTabHighlight(clamped);
    sendTtsBridgeSync(cue ? cue.startMs / 1000 : 0, false, false, true);
    broadcastStateToPopup();
  }
}

async function navigateToNextChapterAndRead(explicitTabId = null) {
  await ensureTtsHydrated();
  const tabId = explicitTabId ?? tts.tabId;
  if (tabId === null) return { ok: false, error: 'Không xác định được tab đang đọc.' };
  const mySession = ++readSessionToken;

  let currentOrigin = '';
  let currentUrl = '';
  try {
    const tabInfo = await chrome.tabs.get(tabId);
    if (tabInfo?.url) {
      currentUrl = tabInfo.url;
      currentOrigin = new URL(tabInfo.url).origin;
    }
  } catch {
    // Ignore
  }

  let nextUrl = tts.nextUrl;
  if (!nextUrl) {
    // Probe next-chapter link WITHOUT destroying active Read Mode overlay!
    try {
      const probed = await chrome.tabs
        .sendMessage(tabId, { type: 'FL_READER_PROBE_NEXT' })
        .catch(() => null);
      if (probed && probed.ok) {
        nextUrl = probed.nextUrl || '';
      } else {
        const probe = await injectReaderAndExtract(tabId, false);
        if (mySession !== readSessionToken) return { ok: false, cancelled: true };
        nextUrl = probe?.nextUrl || '';
      }
    } catch {
      nextUrl = '';
    }
  }
  if (mySession !== readSessionToken) return { ok: false, cancelled: true };
  if (!nextUrl) {
    tts.lastError = 'Không tìm thấy nút "Chương sau" trên trang này.';
    broadcastStateToPopup();
    return { ok: false, error: tts.lastError };
  }

  // Enforce same-origin navigation & verify optional host permission for seamless auto-read
  try {
    const nextParsed = new URL(nextUrl);
    if (currentOrigin && nextParsed.origin !== currentOrigin) {
      tts.lastError = 'Đã chặn liên kết "Chương sau" trỏ sang tên miền khác.';
      broadcastStateToPopup();
      return { ok: false, error: tts.lastError };
    }
    const hasOriginPerm = await chrome.permissions
      .contains({ origins: [`${nextParsed.origin}/*`] })
      .catch(() => false);
    if (!hasOriginPerm) {
      tts.lastError =
        'Hãy bật lại nút "Tự động đọc chương sau" trên Popup để cấp quyền đọc tự động cho trang web này.';
      broadcastStateToPopup();
      return { ok: false, error: tts.lastError };
    }
  } catch {
    tts.lastError = 'Liên kết chương sau không hợp lệ.';
    broadcastStateToPopup();
    return { ok: false, error: tts.lastError };
  }

  tts.utteranceToken += 1;
  stopTtsHeartbeat();
  try {
    chrome.tts.stop();
  } catch {
    // Ignore
  }

  pendingAutoRead = {
    tabId,
    fromUrl: currentUrl,
    targetUrl: nextUrl,
    expiresAt: Date.now() + 25000,
  };
  persistTtsSession();
  tts.lastError = '';
  try {
    await chrome.tabs.update(tabId, { url: nextUrl });
    return { ok: true };
  } catch (err) {
    pendingAutoRead = null;
    persistTtsSession();
    tts.lastError = String(err?.message || err);
    broadcastStateToPopup();
    return { ok: false, error: tts.lastError };
  }
}

// ---- Lifecycle, Context Menus, Shortcuts, Tab Watchers ----

function registerContextMenus() {
  try {
    chrome.contextMenus.removeAll(() => {
      void chrome.runtime.lastError;
      chrome.contextMenus.create(
        {
          id: 'fl-read-selection',
          title: 'Đọc đoạn đang chọn với Float Lyric',
          contexts: ['selection'],
        },
        () => {
          void chrome.runtime.lastError;
        },
      );
      chrome.contextMenus.create(
        {
          id: 'fl-read-page',
          title: 'Đọc trang này với Float Lyric',
          contexts: ['page'],
        },
        () => {
          void chrome.runtime.lastError;
        },
      );
    });
  } catch {
    // Ignore if unavailable
  }
}

async function reattachYouTubeTab(tabId, forceReconnect = false) {
  if (typeof tabId !== 'number') return false;
  try {
    if (!forceReconnect) {
      const alive = await chrome.tabs
        .sendMessage(tabId, { type: 'FL_YT_PING_ALIVE' })
        .catch(() => null);
      if (alive && alive.ok) {
        return true;
      }
    }
    await chrome.scripting
      .executeScript({
        target: { tabId },
        files: ['injected.js'],
        world: 'MAIN',
      })
      .catch(() => {});
    await chrome.scripting
      .executeScript({
        target: { tabId },
        files: ['content.js'],
      })
      .catch(() => {});
    // Only nudge full reconnect when newly injected or explicitly forced
    chrome.tabs.sendMessage(tabId, { type: 'FL_YT_PING_RECONNECT' }).catch(() => {});
    return true;
  } catch {
    return false;
  }
}

async function reattachOpenYouTubeTabs(forceReconnect = false) {
  try {
    const tabs = await chrome.tabs.query({
      url: ['https://www.youtube.com/*', 'https://music.youtube.com/*'],
    });
    for (const tab of tabs) {
      if (tab?.id) {
        void reattachYouTubeTab(tab.id, forceReconnect);
      }
    }
  } catch {
    // Ignore tab query errors
  }
}

const BOOT_REATTACH_KEY = 'floatLyricBootReattached';

// Handles the Toggle OFF -> ON case in chrome://extensions where `onInstalled` does NOT fire
// (Chrome clears chrome.storage.session on disable/enable and browser restart!).
async function ensureBootReattachOnce(forceReconnect = false) {
  if (bootReattachStarted && !forceReconnect) return;
  bootReattachStarted = true;
  try {
    if (forceReconnect) {
      await chrome.storage?.session?.set({ [BOOT_REATTACH_KEY]: true });
      await reattachOpenYouTubeTabs(true);
      return;
    }
    const data = await chrome.storage?.session?.get(BOOT_REATTACH_KEY);
    if (!data?.[BOOT_REATTACH_KEY]) {
      await chrome.storage?.session?.set({ [BOOT_REATTACH_KEY]: true });
      await reattachOpenYouTubeTabs(false);
    }
  } catch {
    void reattachOpenYouTubeTabs(forceReconnect);
  }
}

void ensureBootReattachOnce(false);

chrome.runtime.onInstalled.addListener(() => {
  registerContextMenus();
  // Always force hot-upgrade of injected.js/content.js in already-open YouTube tabs on install/update/reload!
  void ensureBootReattachOnce(true);
});

chrome.runtime.onStartup.addListener(() => {
  registerContextMenus();
  void ensureBootReattachOnce(false);
});

chrome.contextMenus.onClicked.addListener((info, tab) => {
  if (!tab?.id) return;
  if (info.menuItemId === 'fl-read-selection') {
    void startReadingTab(tab.id, true);
  } else if (info.menuItemId === 'fl-read-page') {
    void startReadingTab(tab.id, false);
  }
});

chrome.commands.onCommand.addListener(async (command) => {
  if (command !== 'toggle-read-page') return;
  await ensureTtsHydrated();
  if (tts.status === 'playing') {
    pauseTts();
    return;
  }
  if (tts.status === 'paused' && tts.sentences.length > 0) {
    resumeTts();
    return;
  }
  const [activeTab] = await chrome.tabs.query({ active: true, currentWindow: true });
  if (activeTab?.id) {
    void startReadingTab(activeTab.id, false);
  }
});

chrome.tabs.onUpdated.addListener((tabId, changeInfo, tab) => {
  if (changeInfo.status !== 'complete') return;
  void ensureTtsHydrated().then(() => {
    if (!pendingAutoRead || tabId !== pendingAutoRead.tabId) return;
    if (Date.now() > pendingAutoRead.expiresAt) {
      pendingAutoRead = null;
      persistTtsSession();
      return;
    }
    // Wait until the tab has actually navigated away from `fromUrl` before consuming pendingAutoRead
    const curTabUrl = tab?.url || changeInfo.url || '';
    if (pendingAutoRead.fromUrl && curTabUrl && curTabUrl === pendingAutoRead.fromUrl) {
      return;
    }
    const targetTab = pendingAutoRead.tabId;
    pendingAutoRead = null;
    persistTtsSession();
    // Wait briefly for JS-rendered story chapters to mount before extracting
    setTimeout(() => {
      void startReadingTab(targetTab, false);
    }, 700);
  });
});

chrome.tabs.onRemoved.addListener((tabId) => {
  void ensureTtsHydrated().then(() => {
    if (tabId === tts.tabId) {
      stopTts(false);
    }
  });
  void loadActiveTabState().then((state) => {
    if (tabId === state.tabId) {
      persistActiveTab(null, 0);
      postStopSignal(tabId);
    }
  });
});

// ---- Unified Message Router (YouTube CC + Popup + Reader Overlay) ----

chrome.runtime.onMessage.addListener((message, sender, sendResponse) => {
  if (!message || !message.type) return;
  if (sender?.id !== chrome.runtime.id) return;
  const isFromExtensionUi = !sender.tab;
  const senderTabId = sender?.tab?.id ?? null;

  // 1. TTS Reader & Popup Control Messages
  switch (message.type) {
    case 'FL_TTS_GET_STATE':
      if (!isFromExtensionUi) {
        sendResponse({ ok: false, error: 'forbidden' });
        return false;
      }
      void ensureTtsHydrated().then(() => {
        sendResponse({ ok: true, state: getPublicTtsState() });
      });
      return true;

    case 'FL_TTS_START_TAB':
      if (!isFromExtensionUi) {
        sendResponse({ ok: false, error: 'forbidden' });
        return false;
      }
      void ensureTtsHydrated()
        .then(() => startReadingTab(message.tabId, Boolean(message.fromSelection)))
        .then(sendResponse);
      return true;

    case 'FL_TTS_PAUSE':
      if (!isFromExtensionUi) {
        sendResponse({ ok: false, error: 'forbidden' });
        return false;
      }
      void ensureTtsHydrated().then(() => {
        pauseTts();
        sendResponse({ ok: true, state: getPublicTtsState() });
      });
      return true;

    case 'FL_TTS_RESUME':
      if (!isFromExtensionUi) {
        sendResponse({ ok: false, error: 'forbidden' });
        return false;
      }
      void ensureTtsHydrated().then(() => {
        resumeTts();
        sendResponse({ ok: true, state: getPublicTtsState() });
      });
      return true;

    case 'FL_TTS_STOP':
      if (!isFromExtensionUi) {
        sendResponse({ ok: false, error: 'forbidden' });
        return false;
      }
      void ensureTtsHydrated().then(() => {
        stopTts(true, message.tabId ?? null);
        sendResponse({ ok: true, state: getPublicTtsState() });
      });
      return true;

    case 'FL_TTS_PREV':
      if (!isFromExtensionUi) {
        sendResponse({ ok: false, error: 'forbidden' });
        return false;
      }
      void ensureTtsHydrated().then(() => {
        jumpSentence(tts.currentIdx - 1);
        sendResponse({ ok: true, state: getPublicTtsState() });
      });
      return true;

    case 'FL_TTS_NEXT':
      if (!isFromExtensionUi) {
        sendResponse({ ok: false, error: 'forbidden' });
        return false;
      }
      void ensureTtsHydrated().then(() => {
        jumpSentence(tts.currentIdx + 1);
        sendResponse({ ok: true, state: getPublicTtsState() });
      });
      return true;

    case 'FL_TTS_JUMP':
      void ensureTtsHydrated().then(() => {
        if (!isFromExtensionUi && senderTabId !== tts.tabId) {
          sendResponse({ ok: false, error: 'forbidden' });
          return;
        }
        if (typeof message.index === 'number') {
          jumpSentence(message.index);
        }
        sendResponse({ ok: true, state: getPublicTtsState() });
      });
      return true;

    case 'FL_TTS_NEXT_CHAPTER':
      void ensureTtsHydrated().then(async () => {
        if (!isFromExtensionUi && senderTabId !== tts.tabId) {
          sendResponse({ ok: false, error: 'forbidden' });
          return;
        }
        const targetTab = isFromExtensionUi ? (message.tabId ?? null) : tts.tabId;
        const res = await navigateToNextChapterAndRead(targetTab);
        sendResponse(res);
      });
      return true;

    case 'FL_TTS_UPDATE_SETTINGS': {
      if (!isFromExtensionUi) {
        sendResponse({ ok: false, error: 'forbidden' });
        return false;
      }
      void ensureTtsHydrated().then(() => {
        let needRespeak = false;
        if (typeof message.voiceName === 'string' && message.voiceName !== tts.voiceName) {
          tts.voiceName = message.voiceName;
          tts.calibration = 1.0;
          needRespeak = true;
        }
        if (typeof message.rate === 'number' && Number.isFinite(message.rate)) {
          const clamped = Math.max(0.6, Math.min(2.5, message.rate));
          if (Math.abs(clamped - tts.rate) > 0.01) {
            tts.rate = clamped;
            needRespeak = true;
          }
        }
        if (typeof message.readMode === 'boolean' && message.readMode !== tts.readMode) {
          tts.readMode = message.readMode;
          if (tts.tabId !== null) {
            chrome.tabs
              .sendMessage(tts.tabId, {
                type: 'FL_READER_SET_MODE',
                readMode: tts.readMode,
                highlightPage: tts.highlightPage,
                index: tts.currentIdx,
              })
              .catch(() => {});
          }
        }
        if (typeof message.highlightPage === 'boolean' && message.highlightPage !== tts.highlightPage) {
          tts.highlightPage = message.highlightPage;
          const targetTab = tts.tabId ?? message.tabId ?? null;
          if (targetTab !== null) {
            if (!tts.highlightPage) {
              clearPageHighlightsOnly(targetTab);
            } else if (tts.status !== 'idle') {
              notifyTabHighlight(tts.currentIdx);
            }
          }
        }
        if (typeof message.autoNext === 'boolean') {
          tts.autoNext = message.autoNext;
        }
        saveTtsSettings();
        if (needRespeak && tts.status === 'playing') {
          void speakCurrentSentence(true);
        }
        sendResponse({ ok: true, state: getPublicTtsState() });
      });
      return true;
    }

    case 'FL_TTS_READ_MODE_CLOSED':
      void ensureTtsHydrated().then(() => {
        if (!isFromExtensionUi && senderTabId !== tts.tabId) {
          sendResponse({ ok: false, error: 'forbidden' });
          return;
        }
        tts.readMode = false;
        saveTtsSettings();
        broadcastStateToPopup();
        sendResponse({ ok: true });
      });
      return true;

    case 'FL_ENSURE_YT_ATTACH':
      if (!isFromExtensionUi) {
        sendResponse({ ok: false, error: 'forbidden' });
        return false;
      }
      if (typeof message.tabId === 'number') {
        void reattachYouTubeTab(message.tabId).then((ok) => sendResponse({ ok }));
        return true;
      }
      void reattachOpenYouTubeTabs().then(() => sendResponse({ ok: true }));
      return true;

    default:
      break;
  }

  // 2. YouTube / YouTube Music CC Bridge Relay
  if (message.type !== 'FLOAT_LYRIC_UPDATE' || !message.payload) return;

  const now = Date.now();
  const tabId = sender?.tab?.id ?? null;
  const payload = message.payload;

  // While TTS Reader is actively reading:
  // - Suppress paused/idle YouTube updates so TTS keeps focus
  // - If the user explicitly starts playing YouTube/YouTube Music, pause TTS quietly so music takes over cleanly
  if (tts.status === 'playing') {
    if (!payload.isPlaying || payload.isAd) {
      sendResponse({ ok: true, ignored: true });
      return false;
    }
    pauseTts(false);
  }

  // Immediate stop notification (tab navigated away from /watch or pagehide)
  if (payload.isStopped) {
    void loadActiveTabState().then((state) => {
      if (tabId === state.tabId || state.tabId === null) {
        persistActiveTab(null, 0);
        if (tts.status !== 'playing') {
          postStopSignal(tabId);
        }
      }
    });
    sendResponse({ ok: true });
    return false;
  }

  // Multi-tab arbitration: hydrate active tab from session storage before deciding ownership
  void loadActiveTabState().then((tabState) => {
    const curActiveId = tabState.tabId;
    const curActiveAt = tabState.playingAt || 0;
    if (payload.isPlaying && !payload.isAd) {
      persistActiveTab(tabId, now);
    } else if (
      curActiveId !== null &&
      tabId !== null &&
      tabId !== curActiveId &&
      now - curActiveAt < ACTIVE_TAB_HOLD_MS
    ) {
      sendResponse({ ok: true, ignored: true });
      return;
    } else if (tabId === curActiveId && !payload.isPlaying) {
      persistActiveTab(tabId, 0);
    }

    // Back off when desktop app isn't running (always allow immediate retry when full captions arrive)
    const hasCaptions = Array.isArray(payload.captions) && payload.captions.length > 0;
    if (now < backoffUntil && !hasCaptions) {
      sendResponse({ ok: false, backoff: true });
      return;
    }

    // If the desktop app previously switched away (e.g. TTS story, another tab, or app restart),
    // ask content.js to re-attach its cached captions for this video!
    const needCaptions = Boolean(
      payload.videoId &&
        !payload.isAd &&
        !hasCaptions &&
        lastBridgeVideoId !== payload.videoId,
    );

    const enriched = tabId !== null ? { ...payload, tabId } : payload;

    postBridge(enriched)
      .then(async (res) => {
        if (res.ok) {
          backoffUntil = 0;
          let bridgeNeedCaptions = false;
          let allowVideoFrame = false;
          let preferredCcLang = '';
          try {
            const data = await res.json();
            bridgeNeedCaptions = Boolean(data && data.needCaptions);
            allowVideoFrame = Boolean(data && data.allowVideoFrame);
            if (data && typeof data.preferredCcLang === 'string') {
              preferredCcLang = data.preferredCcLang;
            }
          } catch {
            // Ignore non-JSON or older bridge builds
          }
          if (payload.videoId && !payload.isAd) {
            lastBridgeVideoId = payload.videoId;
          }
          sendResponse({
            ok: true,
            needCaptions: needCaptions || bridgeNeedCaptions,
            allowVideoFrame,
            preferredCcLang: preferredCcLang || undefined,
          });
        } else {
          lastBridgeVideoId = '';
          backoffUntil = Date.now() + BACKOFF_MS;
          sendResponse({ ok: false, status: res.status });
        }
      })
      .catch(() => {
        lastBridgeVideoId = '';
        backoffUntil = Date.now() + BACKOFF_MS;
        sendResponse({ ok: false });
      });
  });

  return true;
});
