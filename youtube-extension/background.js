// Manifest V3 Service Worker:
// Relays YouTube / YouTube Music CC & playback state to Float Lyric Desktop (127.0.0.1:18973),
// arbitrates active playing YouTube tabs, and hot-reattaches scripts on open tabs.

const BRIDGE_BASE = 'http://127.0.0.1:18973';
const BRIDGE_ENDPOINT = `${BRIDGE_BASE}/update`;
const BACKOFF_MS = 4000;
const ACTIVE_TAB_HOLD_MS = 3000;
const SESSION_KEY = 'floatLyricActiveTab';
const BOOT_REATTACH_KEY = 'floatLyricBootReattached';

let backoffUntil = 0;
let activePlayingTabId = null;
let activePlayingAt = 0;
let lastBridgeVideoId = '';
let bootReattachStarted = false;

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

// ---- Lifecycle & Hot-Reattach for Already-Open YouTube Tabs ----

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

// Handles Toggle OFF -> ON in chrome://extensions where `onInstalled` does NOT fire
// (Chrome clears chrome.storage.session on disable/enable and browser restart).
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
  void ensureBootReattachOnce(true);
});

chrome.runtime.onStartup.addListener(() => {
  void ensureBootReattachOnce(false);
});

chrome.tabs.onRemoved.addListener((tabId) => {
  void loadActiveTabState().then((state) => {
    if (tabId === state.tabId) {
      persistActiveTab(null, 0);
      postStopSignal(tabId);
    }
  });
});

// ---- Message Router (YouTube CC & Popup Reattach) ----

chrome.runtime.onMessage.addListener((message, sender, sendResponse) => {
  if (!message || !message.type) return;
  if (sender?.id !== chrome.runtime.id) return;
  const isFromExtensionUi = !sender.tab;

  if (message.type === 'FL_ENSURE_YT_ATTACH') {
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
  }

  if (message.type !== 'FLOAT_LYRIC_UPDATE' || !message.payload) return;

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

    // Ask content.js to re-attach cached captions if the desktop app switched away or restarted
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
  });

  return true;
});
