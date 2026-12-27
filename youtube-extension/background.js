// Manifest V3 Service Worker:
// 1. Relays YouTube / YouTube Music CC & playback state to Float Lyric Desktop (127.0.0.1:18973)
// 2. Runs lightweight, zero-idle-overhead Web Story Read Mode & `chrome.tts` controller
//    with hybrid word/sentence sync, live speaking-speed calibration, and optional Auto-Next Chapter.

const BRIDGE_BASE = 'http://127.0.0.1:18973';
const BRIDGE_ENDPOINT = `${BRIDGE_BASE}/update`;
const BACKOFF_MS = 4000;
const ACTIVE_TAB_HOLD_MS = 3000;
const SESSION_KEY = 'floatLyricActiveTab';
const SETTINGS_KEY = 'floatLyricTtsSettings';

let backoffUntil = 0;
let activePlayingTabId = null;
let activePlayingAt = 0;
let lastBridgeVideoId = '';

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

async function loadTtsSettings() {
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
}

function saveTtsSettings() {
  try {
    chrome.storage.local.set({
      [SETTINGS_KEY]: {
        voiceName: tts.voiceName,
        rate: tts.rate,
        readMode: tts.readMode,
        highlightPage: tts.highlightPage,
        autoNext: tts.autoNext,
      },
    });
  } catch {
    // Ignore
  }
}

void loadTtsSettings();

// ---- Active Tab Persistence for YouTube CC ----

function persistActiveTab(tabId, playingAt) {
  activePlayingTabId = tabId;
  activePlayingAt = playingAt;
  try {
    chrome.storage?.session?.set({
      [SESSION_KEY]: { tabId, playingAt },
    });
  } catch {
    // Ignore storage unavailable
  }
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
  return postBridge(payload).catch(() => {});
}

function startTtsHeartbeat() {
  stopTtsHeartbeat();
  ttsHeartbeatTimer = setInterval(() => {
    if (tts.status !== 'playing') {
      stopTtsHeartbeat();
      return;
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
      await navigateToNextChapterAndRead();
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
          'Trang YouTube tự đồng bộ phụ đề CC — hãy chuyển sang tab "Chỉnh App" (hoặc bôi đen chữ rồi chuột phải để đọc).';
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
  broadcastStateToPopup();
}

function resumeTts() {
  if (tts.status !== 'paused' || tts.sentences.length === 0) return;
  tts.status = 'playing';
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
  broadcastStateToPopup();
}

function jumpSentence(targetIdx) {
  if (tts.sentences.length === 0) return;
  const clamped = Math.max(0, Math.min(tts.sentences.length - 1, targetIdx));
  tts.currentIdx = clamped;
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
  const tabId = explicitTabId ?? tts.tabId;
  if (tabId === null) return { ok: false, error: 'Không xác định được tab đang đọc.' };
  const mySession = ++readSessionToken;

  let nextUrl = tts.nextUrl;
  if (!nextUrl) {
    try {
      const probe = await injectReaderAndExtract(tabId, false);
      if (mySession !== readSessionToken) return { ok: false, cancelled: true };
      nextUrl = probe?.nextUrl || '';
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

  tts.utteranceToken += 1;
  stopTtsHeartbeat();
  try {
    chrome.tts.stop();
  } catch {
    // Ignore
  }

  pendingAutoRead = {
    tabId,
    targetUrl: nextUrl,
    expiresAt: Date.now() + 25000,
  };
  tts.lastError = '';
  try {
    await chrome.tabs.update(tabId, { url: nextUrl });
    return { ok: true };
  } catch (err) {
    pendingAutoRead = null;
    tts.lastError = String(err?.message || err);
    broadcastStateToPopup();
    return { ok: false, error: tts.lastError };
  }
}

// ---- Lifecycle, Context Menus, Shortcuts, Tab Watchers ----

function registerContextMenus() {
  try {
    chrome.contextMenus.removeAll(() => {
      chrome.contextMenus.create({
        id: 'fl-read-selection',
        title: 'Đọc đoạn đang chọn với Float Lyric',
        contexts: ['selection'],
      });
      chrome.contextMenus.create({
        id: 'fl-read-page',
        title: 'Đọc trang này với Float Lyric',
        contexts: ['page'],
      });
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

async function reattachOpenYouTubeTabs() {
  try {
    const tabs = await chrome.tabs.query({
      url: ['https://www.youtube.com/*', 'https://music.youtube.com/*'],
    });
    for (const tab of tabs) {
      if (tab?.id) {
        void reattachYouTubeTab(tab.id);
      }
    }
  } catch {
    // Ignore tab query errors
  }
}

const BOOT_REATTACH_KEY = 'floatLyricBootReattached';

// Handles the Toggle OFF -> ON case in chrome://extensions where `onInstalled` does NOT fire
// (Chrome clears chrome.storage.session on disable/enable and browser restart!).
async function ensureBootReattachOnce() {
  try {
    const data = await chrome.storage?.session?.get(BOOT_REATTACH_KEY);
    if (!data?.[BOOT_REATTACH_KEY]) {
      await chrome.storage?.session?.set({ [BOOT_REATTACH_KEY]: true });
      await reattachOpenYouTubeTabs();
    }
  } catch {
    void reattachOpenYouTubeTabs();
  }
}

void ensureBootReattachOnce();

chrome.runtime.onInstalled.addListener(() => {
  registerContextMenus();
  try {
    chrome.storage?.session?.set({ [BOOT_REATTACH_KEY]: true });
  } catch {
    // Ignore
  }
  void reattachOpenYouTubeTabs();
});

chrome.runtime.onStartup.addListener(() => {
  registerContextMenus();
  void reattachOpenYouTubeTabs();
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

chrome.tabs.onUpdated.addListener((tabId, changeInfo) => {
  if (!pendingAutoRead || tabId !== pendingAutoRead.tabId) return;
  if (Date.now() > pendingAutoRead.expiresAt) {
    pendingAutoRead = null;
    return;
  }
  if (changeInfo.status === 'complete') {
    const targetTab = pendingAutoRead.tabId;
    pendingAutoRead = null;
    // Wait briefly for JS-rendered story chapters to mount before extracting
    setTimeout(() => {
      void startReadingTab(targetTab, false);
    }, 700);
  }
});

chrome.tabs.onRemoved.addListener((tabId) => {
  if (tabId === tts.tabId) {
    stopTts(false);
  }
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

  // 1. TTS Reader & Popup Control Messages
  switch (message.type) {
    case 'FL_TTS_GET_STATE':
      void loadTtsSettings().then(() => {
        sendResponse({ ok: true, state: getPublicTtsState() });
      });
      return true;

    case 'FL_TTS_START_TAB':
      void startReadingTab(message.tabId, Boolean(message.fromSelection)).then(sendResponse);
      return true;

    case 'FL_TTS_PAUSE':
      pauseTts();
      sendResponse({ ok: true, state: getPublicTtsState() });
      return false;

    case 'FL_TTS_RESUME':
      resumeTts();
      sendResponse({ ok: true, state: getPublicTtsState() });
      return false;

    case 'FL_TTS_STOP':
      stopTts(true, message.tabId ?? null);
      sendResponse({ ok: true, state: getPublicTtsState() });
      return false;

    case 'FL_TTS_PREV':
      jumpSentence(tts.currentIdx - 1);
      sendResponse({ ok: true, state: getPublicTtsState() });
      return false;

    case 'FL_TTS_NEXT':
      jumpSentence(tts.currentIdx + 1);
      sendResponse({ ok: true, state: getPublicTtsState() });
      return false;

    case 'FL_TTS_JUMP':
      if (typeof message.index === 'number') {
        jumpSentence(message.index);
      }
      sendResponse({ ok: true, state: getPublicTtsState() });
      return false;

    case 'FL_TTS_NEXT_CHAPTER':
      void navigateToNextChapterAndRead(message.tabId ?? null).then(sendResponse);
      return true;

    case 'FL_TTS_UPDATE_SETTINGS': {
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
            forceWipeTabHighlights(targetTab);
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
      return false;
    }

    case 'FL_TTS_READ_MODE_CLOSED':
      tts.readMode = false;
      saveTtsSettings();
      broadcastStateToPopup();
      sendResponse({ ok: true });
      return false;

    case 'FL_ENSURE_YT_ATTACH':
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

  // Multi-tab arbitration: actively playing tab takes ownership over paused background tabs
  if (payload.isPlaying && !payload.isAd) {
    persistActiveTab(tabId, now);
  } else if (
    activePlayingTabId !== null &&
    tabId !== null &&
    tabId !== activePlayingTabId &&
    now - activePlayingAt < ACTIVE_TAB_HOLD_MS
  ) {
    sendResponse({ ok: true, ignored: true });
    return false;
  } else if (tabId === activePlayingTabId && !payload.isPlaying) {
    persistActiveTab(tabId, 0);
  }

  // Back off when desktop app isn't running (always allow immediate retry when full captions arrive)
  const hasCaptions = Array.isArray(payload.captions) && payload.captions.length > 0;
  if (now < backoffUntil && !hasCaptions) {
    sendResponse({ ok: false, backoff: true });
    return false;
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
        let preferredCcLang = '';
        try {
          const data = await res.json();
          bridgeNeedCaptions = Boolean(data && data.needCaptions);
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

  return true;
});
