// Isolated-world bridge for YouTube & YouTube Music:
// Event-driven playback/rate/seek tracking + low-frequency 1.8s heartbeat, ad pausing,
// verified CC captions, and scoped postMessage origin.
(function () {
  'use strict';

  const HEARTBEAT_MS = 1800;

  let cachedVideoId = '';
  let cachedCaptions = null;
  let cachedLang = '';
  let sentCaptionsForVideo = '';
  let lastLiveCaption = '';
  let lastSentKey = '';
  let observedContainer = null;
  let boundVideoEl = null;
  let wasReportingActive = false;
  let pausedAtMs = 0;

  function sendStopSignal() {
    if (!wasReportingActive) return;
    wasReportingActive = false;
    cachedVideoId = '';
    cachedCaptions = null;
    cachedLang = '';
    sentCaptionsForVideo = '';
    lastLiveCaption = '';
    lastSentKey = '';
    pausedAtMs = 0;
    try {
      chrome.runtime.sendMessage(
        {
          type: 'FLOAT_LYRIC_UPDATE',
          payload: {
            videoId: '',
            title: '',
            artist: '',
            position: 0,
            duration: 0,
            playbackRate: 1.0,
            isPlaying: false,
            isStopped: true,
            isAd: false,
          },
        },
        () => {
          void chrome.runtime.lastError;
        },
      );
    } catch {
      // Extension context invalidated
    }
  }

  function getVideoId() {
    const v = new URLSearchParams(location.search).get('v');
    if (v) return v;
    const m = location.pathname.match(/\/shorts\/([a-zA-Z0-9_-]{11})/);
    if (m) return m[1];
    if (location.hostname === 'music.youtube.com') {
      const title = navigator.mediaSession?.metadata?.title || '';
      const artist = navigator.mediaSession?.metadata?.artist || '';
      return title ? `ytm:${artist}:${title}` : '';
    }
    return '';
  }

  window.addEventListener('message', (ev) => {
    if (ev.source !== window || ev.origin !== location.origin) return;
    if (!ev.data || ev.data.source !== 'FLOAT_LYRIC_YT_MAIN') return;
    if (ev.data.type === 'CAPTIONS' && Array.isArray(ev.data.cues) && ev.data.cues.length > 0) {
      const currentId = getVideoId();
      const incomingId = ev.data.videoId || '';
      // Reject late captions from a previously navigated video (allow ytm:* synthetic IDs)
      if (currentId && !currentId.startsWith('ytm:') && incomingId && currentId !== incomingId) {
        return;
      }
      cachedVideoId = currentId || incomingId;
      cachedCaptions = ev.data.cues;
      cachedLang = ev.data.lang || '';
      sentCaptionsForVideo = ''; // Force sending captions on next push
      pushUpdate(true);
    }
  });

  function readLiveCaptionDom() {
    const segs = document.querySelectorAll('.ytp-caption-window-container .ytp-caption-segment');
    if (!segs || segs.length === 0) return '';
    return Array.from(segs)
      .map((el) => (el.textContent || '').trim())
      .filter(Boolean)
      .join(' ')
      .replace(/\s+/g, ' ')
      .trim();
  }

  function findMainVideo() {
    const player = document.getElementById('movie_player');
    if (player) {
      return player.querySelector('video.html5-main-video') || player.querySelector('video');
    }
    if (location.hostname === 'music.youtube.com') {
      return document.querySelector('video.html5-main-video') || document.querySelector('video');
    }
    return null;
  }

  function bindVideoEvents(video) {
    if (!video || video === boundVideoEl) return;
    boundVideoEl = video;
    video.addEventListener(
      'pause',
      () => {
        pausedAtMs = Date.now();
        pushUpdate(true);
      },
      { passive: true },
    );
    video.addEventListener(
      'play',
      () => {
        // After a pause (e.g. user read a story with TTS or restarted the desktop app),
        // allow re-attaching cached captions once on resume.
        if (pausedAtMs > 0 && Date.now() - pausedAtMs > 2000) {
          sentCaptionsForVideo = '';
          lastSentKey = '';
        }
        pausedAtMs = 0;
        pushUpdate(true);
      },
      { passive: true },
    );
    for (const evName of ['seeked', 'ratechange', 'ended']) {
      video.addEventListener(evName, () => pushUpdate(true), { passive: true });
    }
  }

  function readMediaState() {
    const videoId = getVideoId();
    if (!videoId) return null;

    const video = findMainVideo();
    if (!video || !Number.isFinite(video.duration) || video.duration < 5) return null;
    bindVideoEvents(video);

    const player = document.getElementById('movie_player');
    const isAd = Boolean(player && player.classList.contains('ad-showing'));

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

    const playbackRate =
      Number.isFinite(video.playbackRate) && video.playbackRate > 0.05
        ? video.playbackRate
        : 1.0;

    // During an ad, never send the ad's position/duration as the main video's timeline
    return {
      videoId,
      title: rawTitle,
      artist: rawArtist,
      position: isAd ? 0 : video.currentTime || 0,
      duration: isAd ? 0 : video.duration || 0,
      playbackRate,
      isPlaying: !isAd && !video.paused && !video.ended,
      isAd,
      sourceSite: location.hostname,
    };
  }

  function pushUpdate(force = false) {
    const state = readMediaState();
    if (!state) {
      sendStopSignal();
      return;
    }
    wasReportingActive = true;

    if (state.videoId !== cachedVideoId) {
      cachedVideoId = state.videoId;
      cachedCaptions = null;
      cachedLang = '';
      sentCaptionsForVideo = '';
      lastLiveCaption = '';
      window.postMessage(
        {
          source: 'FLOAT_LYRIC_YT_CONTENT',
          type: 'REQUEST_CAPTIONS',
          videoId: state.videoId.startsWith('ytm:') ? '' : state.videoId,
        },
        location.origin,
      );
    }

    const liveText = !cachedCaptions && !state.isAd ? readLiveCaptionDom() : '';
    const liveChanged = Boolean(liveText && liveText !== lastLiveCaption);
    if (liveChanged) lastLiveCaption = liveText;

    const shouldAttachCaptions =
      !state.isAd &&
      Array.isArray(cachedCaptions) &&
      cachedCaptions.length > 0 &&
      sentCaptionsForVideo !== state.videoId;

    // Suppress redundant updates while paused or during an unchanged ad
    const stateKey = `${state.videoId}|${state.isPlaying}|${state.isAd}|${state.playbackRate.toFixed(2)}|${Math.floor(state.position)}`;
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
      playbackRate: state.playbackRate,
      isPlaying: state.isPlaying,
      isAd: state.isAd,
      sourceSite: state.sourceSite,
      captions: shouldAttachCaptions ? cachedCaptions : undefined,
      captionsLang: shouldAttachCaptions ? cachedLang : undefined,
      liveCaptionText: liveChanged ? liveText : undefined,
    };

    if (shouldAttachCaptions) {
      sentCaptionsForVideo = state.videoId;
    }

    try {
      chrome.runtime.sendMessage({ type: 'FLOAT_LYRIC_UPDATE', payload }, (resp) => {
        if (chrome.runtime.lastError) return;
        if (resp && resp.ok === false) {
          // Desktop app closed or restarted -> re-send captions next time it connects
          sentCaptionsForVideo = '';
          lastSentKey = '';
          return;
        }
        if (
          resp &&
          resp.needCaptions &&
          Array.isArray(cachedCaptions) &&
          cachedCaptions.length > 0 &&
          sentCaptionsForVideo === state.videoId
        ) {
          sentCaptionsForVideo = '';
          setTimeout(() => pushUpdate(true), 40);
        }
      });
    } catch {
      // Extension context invalidated on reload
    }
  }

  // Observe ONLY the YouTube player's caption container (never document.body)
  const captionObserver = new MutationObserver(() => {
    if (!cachedCaptions) {
      const txt = readLiveCaptionDom();
      if (txt && txt !== lastLiveCaption) {
        pushUpdate(true);
      }
    }
  });

  function attachCaptionObserver(retries = 6) {
    const container = document.querySelector('#movie_player .ytp-caption-window-container');
    if (container) {
      if (container !== observedContainer) {
        captionObserver.disconnect();
        captionObserver.observe(container, { childList: true, subtree: true, characterData: true });
        observedContainer = container;
      }
      return;
    }
    if (retries > 0 && getVideoId()) {
      setTimeout(() => attachCaptionObserver(retries - 1), 800);
    }
  }

  attachCaptionObserver();

  document.addEventListener('yt-navigate-finish', () => {
    captionObserver.disconnect();
    observedContainer = null;
    boundVideoEl = null;
    setTimeout(() => {
      attachCaptionObserver();
      pushUpdate(true);
    }, 500);
  });

  window.addEventListener('pagehide', sendStopSignal);
  window.addEventListener('beforeunload', sendStopSignal);

  // Event-driven updates handle play/pause/seek/ratechange immediately;
  // 1.8s lightweight heartbeat keeps desktop clock drift-free with minimal TCP/SW wakeups.
  setInterval(() => pushUpdate(false), HEARTBEAT_MS);
})();
