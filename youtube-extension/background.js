// Manifest V3 Service Worker:
// Relays YouTube / YouTube Music CC & playback state to Float Lyric Desktop (127.0.0.1:18973),
// arbitrates active playing YouTube tabs, and hot-reattaches scripts on open tabs.

const BRIDGE_BASE = 'http://127.0.0.1:18973';
const BRIDGE_ENDPOINT = `${BRIDGE_BASE}/update`;
const BACKOFF_MS = 4000;
const ACTIVE_TAB_HOLD_MS = 3000;
const SESSION_STALE_MS = 6500;
const SESSION_KEY = 'floatLyricActiveTab';
const BOOT_REATTACH_KEY = 'floatLyricBootReattached';

let backoffUntil = 0;
let activeTabState = {
  tabId: null,
  lastSeenAt: 0,
  playing: false,
  audible: null,
  muted: false,
};
let lastBridgeVideoId = '';
let bootReattachStarted = false;
let activeTabLoad = null;

// ---- Active Tab Persistence for YouTube CC ----

function persistActiveTab(tabId, opts = {}) {
  if (tabId === null) {
    activeTabState = { tabId: null, lastSeenAt: 0, playing: false, audible: null, muted: false };
  } else {
    activeTabState = {
      tabId,
      lastSeenAt: typeof opts.lastSeenAt === 'number' ? opts.lastSeenAt : 0,
      playing: Boolean(opts.playing),
      audible: typeof opts.audible === 'boolean' ? opts.audible : null,
      muted: Boolean(opts.muted),
    };
  }
  chrome.storage?.session
    ?.set({
      [SESSION_KEY]: activeTabState,
    })
    .catch(() => {});
}

async function loadActiveTabState() {
  // Hydrate once per worker. Simultaneous initial messages must not each restore a stale owner.
  if (!activeTabLoad) activeTabLoad = (async () => {
    try {
      const data = await chrome.storage?.session?.get(SESSION_KEY);
      const saved = data?.[SESSION_KEY];
      if (saved && typeof saved.tabId === 'number') {
        activeTabState = {
          tabId: saved.tabId,
          lastSeenAt: typeof saved.lastSeenAt === 'number' ? saved.lastSeenAt : saved.playingAt || 0,
          playing: typeof saved.playing === 'boolean' ? saved.playing : Boolean(saved.playingAt),
          audible: typeof saved.audible === 'boolean' ? saved.audible : null,
          muted: Boolean(saved.muted),
        };
      }
    } catch {
      // Ignore
    }
  })();
  await activeTabLoad;
  return activeTabState;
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
  void loadActiveTabState().then(() => {
    const state = activeTabState;
    if (tabId === state.tabId) {
      persistActiveTab(null);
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

  // Immediate stop notification (tab navigated away from /watch or pagehide).
  // Never let a non-owner tab clear an active session or emit spurious stops!
  if (payload.isStopped) {
    void loadActiveTabState().then(() => {
      const state = activeTabState;
      const ownsSession =
        (state.tabId !== null && tabId === state.tabId) ||
        (state.tabId === null && tabId === null);
      if (ownsSession) {
        persistActiveTab(null);
        postStopSignal(tabId);
      }
    });
    sendResponse({ ok: true });
    return false;
  }

  // Multi-tab arbitration: separate session liveness (`lastSeenAt`) from active playback (`playing`),
  // and prevent muted/paused tabs from hijacking or ping-ponging an audible owner tab.
  void loadActiveTabState().then(() => {
    const tabState = activeTabState;
    const curActiveId = tabState.tabId;
    const curLastSeen = tabState.lastSeenAt || 0;
    const curAlive = curActiveId !== null && now - curLastSeen < SESSION_STALE_MS;
    const incomingPlaying = Boolean(payload.isPlaying && !payload.isAd);
    const incomingMuted = Boolean(sender?.tab?.mutedInfo?.muted);
    const incomingAudible = incomingMuted ? false :
      typeof sender?.tab?.audible === 'boolean' ? sender.tab.audible : null;

    if (curActiveId !== null && tabId !== null && tabId !== curActiveId && curAlive) {
      if (!incomingPlaying) {
        // Paused or ad tab must NEVER hijack a live owner tab (even if owner is paused/in-ad)
        sendResponse({ ok: true, ignored: true });
        return;
      }
      if (incomingMuted && !tabState.muted) {
        // Muted autoplay/background tab must NEVER hijack an unmuted owner tab
        sendResponse({ ok: true, ignored: true });
        return;
      }
      if (tabState.playing && !tabState.muted) {
        if (tabState.audible === true && incomingAudible === false) {
          sendResponse({ ok: true, ignored: true });
          return;
        }
        if (now - curLastSeen < ACTIVE_TAB_HOLD_MS && !(tabState.audible === false && incomingAudible === true)) {
          sendResponse({ ok: true, ignored: true });
          return;
        }
      }
    }

    if (tabId !== null) {
      persistActiveTab(tabId, {
        lastSeenAt: now,
        playing: incomingPlaying,
        audible: incomingAudible,
        muted: incomingMuted,
      });
    }

    // Back off unconditionally when desktop app isn't running (even when captions are attached)
    const hasCaptions = Array.isArray(payload.captions) && payload.captions.length > 0;
    if (now < backoffUntil) {
      sendResponse({ ok: false, backoff: true });
      return;
    }

    // Ask content.js to re-attach cached captions/metadata if the desktop app switched away or restarted
    const switchedOrRestarted = Boolean(
      payload.videoId && !payload.isAd && lastBridgeVideoId !== payload.videoId,
    );
    const needCaptions = Boolean(switchedOrRestarted && !hasCaptions);

    const enriched = tabId !== null ? { ...payload, tabId } : payload;

    postBridge(enriched)
      .then(async (res) => {
        if (res.ok) {
          backoffUntil = 0;
          let bridgeNeedCaptions = false;
          let preferredCcLang = '';
          let acceptedVideoId = '';
          let bridgeNeedMeta = false;
          let ignored = false;
          try {
            const data = await res.json();
            bridgeNeedCaptions = Boolean(data && data.needCaptions);
            bridgeNeedMeta = Boolean(data && data.needMeta);
            ignored = Boolean(data && (data.ignored || data.ok === false));
            if (data && typeof data.preferredCcLang === 'string') {
              preferredCcLang = data.preferredCcLang;
            }
            if (data && typeof data.videoId === 'string' && data.videoId) {
              acceptedVideoId = data.videoId;
            }
          } catch {
            // Ignore non-JSON or older bridge builds
          }
          if (ignored || (tabId !== null && activeTabState.tabId !== tabId)) {
            sendResponse({ ok: true, ignored: true });
            return;
          }
          if (acceptedVideoId === payload.videoId && !payload.isAd) {
            lastBridgeVideoId = acceptedVideoId;
          }
          sendResponse({
            ok: true,
            acceptedVideoId,
            needCaptions: needCaptions || bridgeNeedCaptions,
            needMeta: switchedOrRestarted || bridgeNeedMeta,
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
