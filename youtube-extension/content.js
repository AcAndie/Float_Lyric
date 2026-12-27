// Isolated-world bridge: tracks YouTube playback, skips ads, receives intercepted CC captions,
// observes live CC DOM as universal fallback, and relays to Float Lyric desktop app via background.js.
(function () {
  'use strict';

  let cachedVideoId = '';
  let cachedCaptions = null;
  let cachedLang = '';
  let sentCaptionsForVideo = '';
  let lastLiveCaption = '';
  let lastSentKey = '';

  window.addEventListener('message', (ev) => {
    if (ev.source !== window || !ev.data || ev.data.source !== 'FLOAT_LYRIC_YT_MAIN') return;
    if (ev.data.type === 'CAPTIONS' && Array.isArray(ev.data.cues) && ev.data.cues.length > 0) {
      cachedVideoId = ev.data.videoId || getVideoId();
      cachedCaptions = ev.data.cues;
      cachedLang = ev.data.lang || '';
      sentCaptionsForVideo = ''; // Force sending captions on next tick
      pushUpdate(true);
    }
  });

  function getVideoId() {
    const v = new URLSearchParams(location.search).get('v');
    if (v) return v;
    const m = location.pathname.match(/\/shorts\/([a-zA-Z0-9_-]{11})/);
    return m ? m[1] : '';
  }

  function readLiveCaptionDom() {
    const segs = document.querySelectorAll('.ytp-caption-segment');
    if (!segs || segs.length === 0) return '';
    return Array.from(segs)
      .map((el) => (el.textContent || '').trim())
      .filter(Boolean)
      .join(' ')
      .replace(/\s+/g, ' ')
      .trim();
  }

  function readMediaState() {
    const video = document.querySelector('video.html5-main-video') || document.querySelector('video');
    if (!video || !Number.isFinite(video.duration) || video.duration < 5) return null;

    const player = document.getElementById('movie_player');
    const isAd = Boolean(player && player.classList.contains('ad-showing'));
    const videoId = getVideoId();

    const meta = navigator.mediaSession?.metadata;
    const rawTitle =
      meta?.title ||
      document.querySelector('h1.ytd-watch-metadata yt-formatted-string')?.textContent?.trim() ||
      document.title.replace(/\s*-\s*(YouTube|YouTube Music).*$/i, '').trim();
    const rawArtist =
      meta?.artist ||
      document.querySelector('#owner #channel-name a')?.textContent?.trim() ||
      '';

    if (!rawTitle) return null;

    return {
      videoId: videoId || rawTitle,
      title: rawTitle,
      artist: rawArtist,
      position: video.currentTime || 0,
      duration: video.duration || 0,
      isPlaying: !video.paused && !video.ended,
      isAd,
    };
  }

  function pushUpdate(force = false) {
    const state = readMediaState();
    if (!state) return;

    if (state.videoId !== cachedVideoId) {
      cachedVideoId = state.videoId;
      cachedCaptions = null;
      cachedLang = '';
      sentCaptionsForVideo = '';
      lastLiveCaption = '';
      window.postMessage(
        { source: 'FLOAT_LYRIC_YT_CONTENT', type: 'REQUEST_CAPTIONS', videoId: state.videoId },
        '*',
      );
    }

    const liveText = !cachedCaptions ? readLiveCaptionDom() : '';
    const liveChanged = liveText && liveText !== lastLiveCaption;
    if (liveChanged) lastLiveCaption = liveText;

    const shouldAttachCaptions =
      Array.isArray(cachedCaptions) && cachedCaptions.length > 0 && sentCaptionsForVideo !== state.videoId;

    // Avoid spamming when paused unless state changed
    const stateKey = `${state.videoId}|${state.isPlaying}|${state.isAd}|${Math.floor(state.position * 2)}`;
    if (!force && !shouldAttachCaptions && !liveChanged && !state.isPlaying && stateKey === lastSentKey) {
      return;
    }
    lastSentKey = stateKey;

    const payload = {
      videoId: state.videoId,
      title: state.title,
      artist: state.artist,
      position: state.position,
      duration: state.duration,
      isPlaying: state.isPlaying,
      isAd: state.isAd,
      captions: shouldAttachCaptions ? cachedCaptions : undefined,
      captionsLang: shouldAttachCaptions ? cachedLang : undefined,
      liveCaptionText: liveChanged ? liveText : undefined,
    };

    if (shouldAttachCaptions) {
      sentCaptionsForVideo = state.videoId;
    }

    try {
      chrome.runtime.sendMessage({ type: 'FLOAT_LYRIC_UPDATE', payload }, () => {
        void chrome.runtime.lastError;
      });
    } catch {
      // Extension context invalidated on reload
    }
  }

  // Observe live CC subtitle DOM changes immediately for zero-latency fallback
  const captionObserver = new MutationObserver(() => {
    if (!cachedCaptions) {
      const txt = readLiveCaptionDom();
      if (txt && txt !== lastLiveCaption) {
        pushUpdate(true);
      }
    }
  });

  function attachCaptionObserver() {
    const container = document.querySelector('.ytp-caption-window-container') || document.body;
    if (container) {
      captionObserver.observe(container, { childList: true, subtree: true, characterData: true });
    }
  }

  attachCaptionObserver();
  document.addEventListener('yt-navigate-finish', () => {
    setTimeout(() => pushUpdate(true), 600);
  });

  // 350ms cadence keeps CPU near zero while keeping millisecond accuracy on seeks/play/pause
  setInterval(() => pushUpdate(false), 350);
})();
