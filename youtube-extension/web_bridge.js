// Universal Web Music Bridge for Spotify Web, Zing MP3, NhacCuaTui, SoundCloud, Apple Music Web & Bilibili.
// Reads exact playback position (with DRM DOM fallbacks) and sends to Float Lyric only while actively playing.
(function () {
  'use strict';

  const host = location.hostname.replace(/^www\./, '').toLowerCase();
  let wasPlaying = false;
  let lastTrackKey = '';

  function parseMmSs(text) {
    if (!text) return 0;
    const m = String(text).trim().match(/^(\d+):(\d{2})(?::(\d{2}))?$/);
    if (!m) return 0;
    if (m[3] !== undefined) {
      return parseInt(m[1], 10) * 3600 + parseInt(m[2], 10) * 60 + parseInt(m[3], 10);
    }
    return parseInt(m[1], 10) * 60 + parseInt(m[2], 10);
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

    const posEl = document.querySelector('[data-testid="playback-position"]');
    const durEl = document.querySelector('[data-testid="playback-duration"]');
    const playBtn = document.querySelector('[data-testid="control-button-playpause"]');
    const aria = (playBtn?.getAttribute('aria-label') || '').toLowerCase();
    const isPlaying =
      navigator.mediaSession?.playbackState === 'playing' ||
      aria.includes('pause') ||
      aria.includes('tạm dừng');

    const position = parseMmSs(posEl?.textContent);
    const duration = parseMmSs(durEl?.textContent);

    return {
      videoId: `spotify:${artist}:${title}`,
      title,
      artist,
      position,
      duration,
      isPlaying,
      isAd: false,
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
    let isPlaying = mediaEl ? !mediaEl.paused && !mediaEl.ended : navigator.mediaSession?.playbackState === 'playing';

    if (duration <= 0 && host === 'soundcloud.com') {
      position = parseMmSs(document.querySelector('.playbackTimeline__timePassed span:last-child')?.textContent);
      duration = parseMmSs(document.querySelector('.playbackTimeline__duration span:last-child')?.textContent);
    }

    if (duration <= 5 && !isPlaying) return null;

    return {
      videoId: `${host}:${artist}:${title}`,
      title,
      artist,
      position,
      duration,
      isPlaying,
      isAd: false,
    };
  }

  function tick() {
    const state = host === 'open.spotify.com' ? readSpotifyWeb() : readGenericMediaSite();
    if (!state) return;

    const trackKey = `${state.videoId}`;
    // Only send while playing, or once when transitioning from playing -> paused (prevents background paused tabs fighting!)
    if (!state.isPlaying && !wasPlaying && trackKey === lastTrackKey) {
      return;
    }

    wasPlaying = state.isPlaying;
    lastTrackKey = trackKey;

    try {
      chrome.runtime.sendMessage({ type: 'FLOAT_LYRIC_UPDATE', payload: state }, () => {
        void chrome.runtime.lastError;
      });
    } catch {
      // Ignore invalidated context
    }
  }

  setInterval(tick, 400);
})();
