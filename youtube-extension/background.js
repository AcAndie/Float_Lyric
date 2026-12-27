// Manifest V3 Service Worker: relays YouTube / YouTube Music CC & playback state to Float Lyric.
// Features:
// - Persists activePlayingTabId in `chrome.storage.session` so closing a tab after SW sleep (>30s)
//   still sends an immediate `isStopped: true` signal!
// - Automatic backoff when Float Lyric desktop app is closed
// - Multi-tab arbitration (actively playing tab wins over paused background tabs)

const BRIDGE_ENDPOINT = 'http://127.0.0.1:18973/update';
const BACKOFF_MS = 4000;
const ACTIVE_TAB_HOLD_MS = 3000;
const SESSION_KEY = 'floatLyricActiveTab';

let backoffUntil = 0;
let activePlayingTabId = null;
let activePlayingAt = 0;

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

function postStopSignal(tabId) {
  fetch(BRIDGE_ENDPOINT, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({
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
    }),
  }).catch(() => {});
}

chrome.tabs.onRemoved.addListener((tabId) => {
  void loadActiveTabState().then((state) => {
    if (tabId === state.tabId) {
      persistActiveTab(null, 0);
      postStopSignal(tabId);
    }
  });
});

chrome.runtime.onMessage.addListener((message, sender, sendResponse) => {
  if (!message || message.type !== 'FLOAT_LYRIC_UPDATE' || !message.payload) return;

  const now = Date.now();
  const tabId = sender?.tab?.id ?? null;
  const payload = message.payload;

  // Immediate stop notification (tab navigated away from /watch or pagehide)
  if (payload.isStopped) {
    void loadActiveTabState().then((state) => {
      if (tabId === state.tabId || state.tabId === null) {
        persistActiveTab(null, 0);
        postStopSignal(tabId);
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

  const enriched = tabId !== null ? { ...payload, tabId } : payload;

  fetch(BRIDGE_ENDPOINT, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(enriched),
  })
    .then((res) => {
      if (res.ok) {
        backoffUntil = 0;
        sendResponse({ ok: true });
      } else {
        backoffUntil = Date.now() + BACKOFF_MS;
        sendResponse({ ok: false, status: res.status });
      }
    })
    .catch(() => {
      backoffUntil = Date.now() + BACKOFF_MS;
      sendResponse({ ok: false });
    });

  return true;
});
