// Universal Web Music Bridge for Spotify Web, Zing MP3, NhacCuaTui, SoundCloud, Apple Music Web & Bilibili.
// Reads playback position cleanly (including Spotify negative remaining-time mode & 1s edge-detection).
(function () {
  'use strict';

  const host = location.hostname.replace(/^www\./, '').toLowerCase();
  let wasPlaying = false;
  let lastTrackKey = '';
  let lastEmittedSec = -1;

  function sendStopSignal() {
    if (!wasPlaying && !lastTrackKey) return;
    wasPlaying = false;
    lastTrackKey = '';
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
      // Ignore invalidated context
    }
  }

  function parseMmSs(text) {
    if (!text) return null;
    const raw = String(text).trim();
    const isNegative = raw.startsWith('-') || raw.startsWith('−');
    const clean = isNegative ? raw.slice(1).trim() : raw;
    const m = clean.match(/^(\d+):(\d{2})(?::(\d{2}))?$/);
    if (!m) return null;
    const secs =
      m[3] !== undefined
        ? parseInt(m[1], 10) * 3600 + parseInt(m[2], 10) * 60 + parseInt(m[3], 10)
        : parseInt(m[1], 10) * 60 + parseInt(m[2], 10);
    return { secs, isNegative };
  }

  function readSpotifyWeb() {
    const meta = navigator.mediaSession?.metadata;
    const titleEl =
      document.querySelector('[data-testid="context-item-info-title"] a') ||
      document.querySelector('[data-testid="context-item-info-title"]');
    const artistEls = document.querySelectorAll('[data-testid="context-item-info-artist"]');

    const title = meta?.title || titleEl?.textContent?.trim() || '';
    const artist =
      meta?.artist ||
      Array.from(artistEls)
        .map((el) => el.textContent?.trim())
        .filter(Boolean)
        .join(', ');

    if (!title) return null;

    const posParsed = parseMmSs(document.querySelector('[data-testid="playback-position"]')?.textContent);
    const durParsed = parseMmSs(document.querySelector('[data-testid="playback-duration"]')?.textContent);
    const playBtn = document.querySelector('[data-testid="control-button-playpause"]');
    const aria = (playBtn?.getAttribute('aria-label') || '').toLowerCase();
    const isPlaying =
      navigator.mediaSession?.playbackState === 'playing' ||
      aria.includes('pause') ||
      aria.includes('tạm dừng');

    const posSec = posParsed ? posParsed.secs : 0;
    let duration = 0;
    if (durParsed) {
      // Handle Spotify's toggled "remaining time" mode (e.g. "-2:15"): total = elapsed + remaining
      duration = durParsed.isNegative ? posSec + durParsed.secs : durParsed.secs;
    }

    return {
      videoId: `spotify:${artist}:${title}`,
      title,
      artist,
      position: posSec,
      duration,
      isPlaying,
      isAd: false,
      sourceSite: host,
      isCoarseClock: true,
    };
  }

  function readGenericMediaSite() {
    const mediaEl = Array.from(document.querySelectorAll('audio, video')).find(
      (el) => Number.isFinite(el.duration) && el.duration > 5,
    );
    const meta = navigator.mediaSession?.metadata;

    let title = meta?.title || '';
    let artist = meta?.artist || '';

    if (!title && host === 'bilibili.com') {
      title =
        document.querySelector('h1.video-title')?.textContent?.trim() ||
        document.title.replace(/_哔哩哔哩.*$/, '').trim();
      artist = document.querySelector('.up-name')?.textContent?.trim() || '';
    } else if (!title && host === 'zingmp3.vn') {
      title =
        document.querySelector('.player-controls .song-info-wrapper .title')?.textContent?.trim() ||
        document.querySelector('.media-content .song-title-item')?.textContent?.trim() ||
        '';
      artist =
        document.querySelector('.player-controls .song-info-wrapper .subtitle')?.textContent?.trim() ||
        '';
    } else if (!title && host === 'soundcloud.com') {
      title = document.querySelector('.playbackSoundBadge__titleLink')?.getAttribute('title') || '';
      artist = document.querySelector('.playbackSoundBadge__lightLink')?.textContent?.trim() || '';
    } else if (!title) {
      title = document.title.replace(/\s*[-|·]\s*(Zing MP3|NhacCuaTui|SoundCloud|Apple Music).*$/i, '').trim();
    }

    if (!title) return null;

    let position = mediaEl ? mediaEl.currentTime || 0 : 0;
    let duration = mediaEl ? mediaEl.duration || 0 : 0;
    let isCoarseClock = false;
    const isPlaying = mediaEl
      ? !mediaEl.paused && !mediaEl.ended
      : navigator.mediaSession?.playbackState === 'playing';

    if (duration <= 0 && host === 'soundcloud.com') {
      const p = parseMmSs(document.querySelector('.playbackTimeline__timePassed span:last-child')?.textContent);
      const d = parseMmSs(document.querySelector('.playbackTimeline__duration span:last-child')?.textContent);
      position = p ? p.secs : 0;
      duration = d ? (d.isNegative ? position + d.secs : d.secs) : 0;
      isCoarseClock = true;
    }

    // If neither media element nor DOM timeline exists (e.g. DRM without timeline), don't spam fake position: 0
    const hasReliableClock = Boolean(mediaEl) || duration > 5;
    if (!hasReliableClock && !isPlaying) return null;

    return {
      videoId: `${host}:${artist}:${title}`,
      title,
      artist,
      position,
      duration,
      isPlaying,
      isAd: false,
      sourceSite: host,
      isCoarseClock: isCoarseClock || !hasReliableClock,
    };
  }

  function tick() {
    const state = host === 'open.spotify.com' ? readSpotifyWeb() : readGenericMediaSite();
    if (!state) return;

    const trackKey = state.videoId;
    const trackChanged = trackKey !== lastTrackKey;
    const playStateChanged = state.isPlaying !== wasPlaying;

    // Only send while playing, or once on playing -> paused transition
    if (!state.isPlaying && !wasPlaying && !trackChanged) {
      return;
    }

    // For 1-second resolution DOM clocks (Spotify Web / SoundCloud), emit only when the second ticks
    // or track/play state changes, preventing 400ms clock jitter on the desktop interpolator!
    if (state.isCoarseClock && !trackChanged && !playStateChanged) {
      const sec = Math.floor(state.position);
      if (sec === lastEmittedSec) {
        return;
      }
      lastEmittedSec = sec;
    } else {
      lastEmittedSec = Math.floor(state.position);
    }

    wasPlaying = state.isPlaying;
    lastTrackKey = trackKey;

    const { isCoarseClock: _omit, ...payload } = state;

    try {
      chrome.runtime.sendMessage({ type: 'FLOAT_LYRIC_UPDATE', payload }, () => {
        void chrome.runtime.lastError;
      });
    } catch {
      // Ignore invalidated context
    }
  }

  window.addEventListener('pagehide', sendStopSignal);
  window.addEventListener('beforeunload', sendStopSignal);

  setInterval(tick, 400);
})();
