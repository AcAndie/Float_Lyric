// Manifest V3 Service Worker: relays YouTube CC & media state from content scripts to Float Lyric.
// Features:
// - Immediately notifies Float Lyric with `isStopped: true` when the active playing tab closes
// - Automatic backoff when Float Lyric desktop app is closed (eliminates localhost connection spam)
// - Multi-tab arbitration (actively playing tab wins over paused background tabs)

const BRIDGE_ENDPOINT = 'http://127.0.0.1:18973/update';
const BACKOFF_MS = 4000;
const ACTIVE_TAB_HOLD_MS = 2500;

let backoffUntil = 0;
let activePlayingTabId = null;
let activePlayingAt = 0;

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
      isPlaying: false,
      isStopped: true,
      isAd: false,
      tabId,
    }),
  }).catch(() => {});
}

chrome.tabs.onRemoved.addListener((tabId) => {
  if (tabId === activePlayingTabId) {
    activePlayingTabId = null;
    activePlayingAt = 0;
    postStopSignal(tabId);
  }
});

chrome.runtime.onMessage.addListener((message, sender, sendResponse) => {
  if (!message || message.type !== 'FLOAT_LYRIC_UPDATE' || !message.payload) return;

  const now = Date.now();
  const tabId = sender?.tab?.id ?? null;
  const payload = message.payload;

  // Immediate stop notification (e.g. tab navigating away from /watch or pagehide)
  if (payload.isStopped) {
    if (tabId === activePlayingTabId || activePlayingTabId === null) {
      activePlayingTabId = null;
      activePlayingAt = 0;
      postStopSignal(tabId);
    }
    sendResponse({ ok: true });
    return false;
  }

  // Multi-tab arbitration: prevent a paused background tab from interrupting an actively playing tab
  if (payload.isPlaying && !payload.isAd) {
    activePlayingTabId = tabId;
    activePlayingAt = now;
  } else if (
    activePlayingTabId !== null &&
    tabId !== null &&
    tabId !== activePlayingTabId &&
    now - activePlayingAt < ACTIVE_TAB_HOLD_MS
  ) {
    sendResponse({ ok: true, ignored: true });
    return false;
  } else if (tabId === activePlayingTabId && !payload.isPlaying) {
    activePlayingAt = 0;
  }

  // Back off when desktop app isn't running (always allow immediate retry if full captions arrived)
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
