// Isolated-world bridge for YouTube & YouTube Music:
// Event-driven playback/rate/seek tracking + low-frequency 1.8s heartbeat, ad pausing,
// verified CC captions, and scoped postMessage origin.
(function () {
  'use strict';

  if (window.__flYtContentLoaded) return;
  window.__flYtContentLoaded = true;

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
  let contextDead = false;
  let heartbeatTimer = null;

  // Parsed description / chapter music tracklist for Nonstop / Mix / Album / Remix videos
  let tracklistVideoId = '';
  let tracklistInfo = {
    hasTimestamps: false,
    autoEnabled: false,
    parentVersionTag: '',
    tracks: [],
  };
  let manualTrackIdx = null;
  let manualTrackAnchorSec = 0;

  function parseTimestampSec(ts) {
    const parts = ts.split(':').map((p) => Number(p));
    if (parts.some((n) => !Number.isFinite(n) || n < 0)) return null;
    if (parts.length === 2) {
      const [m, s] = parts;
      if (s >= 60) return null;
      return m * 60 + s;
    }
    if (parts.length === 3) {
      const [h, m, s] = parts;
      if (m >= 60 || s >= 60) return null;
      return h * 3600 + m * 60 + s;
    }
    return null;
  }

  function cleanTrackLabel(raw) {
    let s = (raw || '')
      .replace(/^[\s•·▪▫►▶🎵🎶🎧🔥✨⭐★☆\-–—|:]+/, '')
      .replace(/^\(?\d{1,3}\)?[\.\)\-:]\s+/, '')
      .replace(/^#\d{1,3}\s+/, '')
      .replace(/[\s•·\-–—|:]+$/, '')
      .replace(/\s+/g, ' ')
      .trim();
    if (!s || s.length < 2 || s.length > 130) return '';
    if (/^(https?:\/\/|www\.|youtu\.be\/)/i.test(s)) return '';
    if (/^(@|#)/.test(s) && !s.includes(' ')) return '';
    return s;
  }

  function isGenericNonMusicChapter(label) {
    const low = label
      .normalize('NFD')
      .replace(/[\u0300-\u036f]/g, '')
      .toLowerCase()
      .trim();
    return /^(intro|outro|ending|opening|sponsor|ad|advertisement|subscribe|conclusion|summary|recap|q&a|qa|bonus|prologue|epilogue|mo dau|ket thuc|ket luan|tong ket|gioi thieu|loi mo dau|quang cao|phan \d+|buoc \d+|chuong \d+|chapter \d+|part \d+|step \d+|tip \d+|lesson \d+|section \d+|#?\d+)\b/.test(
      low,
    );
  }

  function detectParentVersionTag(videoTitle) {
    const norm = (videoTitle || '')
      .normalize('NFD')
      .replace(/[\u0300-\u036f]/g, '')
      .replace(/đ/gi, 'd')
      .toLowerCase();
    if (/\b(vinahouse|vina house|nhac san)\b/.test(norm)) return 'Vinahouse Remix';
    if (/\b(speed\s*up|sped\s*up)\b/.test(norm)) return 'Speed Up';
    if (/\bnightcore\b/.test(norm)) return 'Nightcore';
    if (/\bslowed\b/.test(norm)) return 'Slowed';
    if (/\b(lofi|lo-fi|lo fi)\b/.test(norm)) return 'Lofi';
    if (/\b(remix|nonstop)\b/.test(norm)) return 'Remix';
    return '';
  }

  function looksLikeMusicTracklist(tracks, videoTitle, description) {
    if (!Array.isArray(tracks) || tracks.length < 2) return false;
    const nonGeneric = tracks.filter((t) => !isGenericNonMusicChapter(t.label));
    if (nonGeneric.length < 2) return false;

    const withSep = nonGeneric.filter((t) =>
      /\s(-|–|—|\||｜|by|ft\.?|feat\.?|x)\s/i.test(t.label),
    ).length;
    const sepRatio = withSep / nonGeneric.length;

    const ctx = `${videoTitle || ''} ${(description || '').slice(0, 600)}`
      .normalize('NFD')
      .replace(/[\u0300-\u036f]/g, '')
      .replace(/đ/gi, 'd')
      .toLowerCase();
    const hasMusicCue =
      /\b(remix|nonstop|vinahouse|lofi|lo-fi|mashup|medley|playlist|tracklist|setlist|mix|full album|album|nhac|tuyen tap|lien khuc|bai hat|list nhac|chill|ballad|edm|ost|cover|acoustic|piano|guitar|rap|vpop|kpop|jpop|cpop|songs|music|beat|bgm)\b/.test(
        ctx,
      );

    // Reject if most entries look like tutorial/talk chapters
    if (nonGeneric.length < tracks.length * 0.6) return false;
    return (sepRatio >= 0.45 && nonGeneric.length >= 2) || (hasMusicCue && nonGeneric.length >= 2);
  }

  function parseTimestampedLines(description, maxDur) {
    if (!description) return [];
    const lines = description.split(/\r?\n/);
    const out = [];
    const leadingRe =
      /^\s*(?:\d{1,3}[\.\)\-]\s*)?[\[\(\{]?(\d{1,2}:\d{2}(?::\d{2})?)[\]\)\}]?\s*(?:[-–—|:•·>»]+\s*)?(.+?)\s*$/;
    const trailingRe =
      /^\s*(?:\d{1,3}[\.\)\-]\s*)?(.+?)\s*(?:[-–—|:•·]+\s*)?[\[\(\{]?(\d{1,2}:\d{2}(?::\d{2})?)[\]\)\}]?\s*$/;

    for (const rawLine of lines) {
      const trimmed = rawLine.trim();
      if (!trimmed || trimmed.length < 6 || /^https?:\/\//i.test(trimmed)) continue;

      let startSec = null;
      let rawLabel = '';
      const mLead = trimmed.match(leadingRe);
      if (mLead) {
        startSec = parseTimestampSec(mLead[1]);
        rawLabel = mLead[2];
      } else {
        const mTrail = trimmed.match(trailingRe);
        if (mTrail) {
          startSec = parseTimestampSec(mTrail[2]);
          rawLabel = mTrail[1];
        }
      }
      if (startSec === null) continue;
      if (maxDur > 15 && startSec >= maxDur - 2) continue;

      const label = cleanTrackLabel(rawLabel);
      if (!label) continue;
      out.push({ startSec, label });
    }

    out.sort((a, b) => a.startSec - b.startSec);
    // Deduplicate entries within 2 seconds of each other
    const dedup = [];
    for (const item of out) {
      if (dedup.length === 0 || item.startSec - dedup[dedup.length - 1].startSec >= 2) {
        dedup.push(item);
      }
    }
    return dedup;
  }

  function parseUntimedTracklist(description) {
    if (!description) return [];
    const lines = description.split(/\r?\n/);
    const out = [];
    let inTrackSection = false;
    const headerRe =
      /^\s*(?:🎵|🎶|🎧|📌|▶|•|-)?\s*(?:track\s*list|list\s*nhạc|danh\s*sách\s*(?:bài\s*hát|nhạc)|songs?|playlist|setlist|nhạc\s*trong\s*video)\b/i;
    const numberedRe = /^\s*(?:\d{1,3}[\.\)\-]|[-•▪►▶🎵🎶])\s+(.+)$/;

    for (const rawLine of lines) {
      const trimmed = rawLine.trim();
      if (!trimmed) {
        if (inTrackSection && out.length >= 2) break;
        continue;
      }
      if (headerRe.test(trimmed)) {
        inTrackSection = true;
        continue;
      }
      const mNum = trimmed.match(numberedRe);
      if (mNum) {
        const label = cleanTrackLabel(mNum[1]);
        if (
          label &&
          !isGenericNonMusicChapter(label) &&
          (inTrackSection || /\s(-|–|—|\||｜|ft\.?|feat\.?)\s/i.test(label))
        ) {
          out.push({ startSec: null, label });
        }
      } else if (inTrackSection) {
        const label = cleanTrackLabel(trimmed);
        if (label && !isGenericNonMusicChapter(label) && label.length <= 95) {
          out.push({ startSec: null, label });
        } else if (out.length >= 2) {
          break;
        }
      }
      if (out.length >= 80) break;
    }

    return out.length >= 2 ? out : [];
  }

  function readDescriptionFromDom() {
    const el =
      document.querySelector('#description-inline-expander yt-attributed-string') ||
      document.querySelector('#description-inline-expander') ||
      document.querySelector('ytd-text-inline-expander');
    return el ? (el.innerText || el.textContent || '').trim() : '';
  }

  function updateTracklistForVideo(videoId, videoTitle, description, chapters, videoDur) {
    if (!videoId || videoId.startsWith('ytm:')) return;
    const descText = (description || '').trim() || readDescriptionFromDom();
    const maxDur = Number.isFinite(videoDur) && videoDur > 15 ? videoDur : 0;

    let timed = parseTimestampedLines(descText, maxDur);
    if (timed.length < 2 && Array.isArray(chapters) && chapters.length >= 2) {
      timed = chapters
        .map((c) => ({ startSec: Number(c.startSec), label: cleanTrackLabel(c.rawText) }))
        .filter((c) => Number.isFinite(c.startSec) && c.startSec >= 0 && c.label);
    }

    const parentVersionTag = detectParentVersionTag(videoTitle);
    if (timed.length >= 2) {
      const autoEnabled = looksLikeMusicTracklist(timed, videoTitle, descText);
      const tracks = timed.map((t, idx) => {
        const nextStart = timed[idx + 1]?.startSec;
        const estDur =
          typeof nextStart === 'number'
            ? Math.max(15, nextStart - t.startSec)
            : maxDur > t.startSec
              ? Math.max(15, maxDur - t.startSec)
              : 240;
        return {
          idx,
          startSec: t.startSec,
          durationSec: Math.round(estDur),
          label: t.label,
        };
      });
      tracklistVideoId = videoId;
      tracklistInfo = { hasTimestamps: true, autoEnabled, parentVersionTag, tracks };
      return;
    }

    const untimed = parseUntimedTracklist(descText);
    if (untimed.length >= 2) {
      tracklistVideoId = videoId;
      tracklistInfo = {
        hasTimestamps: false,
        autoEnabled: false,
        parentVersionTag,
        tracks: untimed.map((t, idx) => ({
          idx,
          startSec: null,
          durationSec: 240,
          label: t.label,
        })),
      };
      return;
    }

    if (tracklistVideoId !== videoId) {
      tracklistVideoId = videoId;
      tracklistInfo = { hasTimestamps: false, autoEnabled: false, parentVersionTag, tracks: [] };
    }
  }

  function findActiveTrackForTime(videoSec) {
    if (tracklistInfo.tracks.length === 0) return null;
    if (manualTrackIdx !== null && tracklistInfo.tracks[manualTrackIdx]) {
      const tr = tracklistInfo.tracks[manualTrackIdx];
      const baseStart = tr.startSec !== null ? tr.startSec : manualTrackAnchorSec;
      return {
        track: tr,
        relativePos: Math.max(0, videoSec - baseStart),
        duration: tr.durationSec || 240,
        isManual: true,
      };
    }
    if (!tracklistInfo.hasTimestamps || !tracklistInfo.autoEnabled) return null;

    let active = null;
    for (const tr of tracklistInfo.tracks) {
      if (tr.startSec !== null && tr.startSec <= videoSec + 0.5) {
        active = tr;
      } else {
        break;
      }
    }
    if (!active) return null;
    return {
      track: active,
      relativePos: Math.max(0, videoSec - active.startSec),
      duration: active.durationSec || 240,
      isManual: false,
    };
  }

  function formatTrackQueryTitle(label, parentVersionTag) {
    if (!parentVersionTag) return label;
    const low = label
      .normalize('NFD')
      .replace(/[\u0300-\u036f]/g, '')
      .toLowerCase();
    if (/\b(remix|vinahouse|speed\s*up|sped\s*up|slowed|nightcore|lofi|lo-fi)\b/.test(low)) {
      return label;
    }
    return `${label} (${parentVersionTag})`;
  }

  function teardownOnInvalidated() {
    if (contextDead) return;
    contextDead = true;
    if (heartbeatTimer !== null) {
      clearInterval(heartbeatTimer);
      heartbeatTimer = null;
    }
    try {
      captionObserver.disconnect();
    } catch {
      // Ignore
    }
  }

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
    if (contextDead) return;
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
      teardownOnInvalidated();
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
    } else if (ev.data.type === 'VIDEO_META') {
      const currentId = getVideoId();
      const incomingId = ev.data.videoId || '';
      if (!currentId || (incomingId && currentId !== incomingId)) return;
      const vid = findMainVideo();
      const dur = vid && Number.isFinite(vid.duration) ? vid.duration : ev.data.lengthSeconds || 0;
      updateTracklistForVideo(
        currentId,
        ev.data.title || '',
        ev.data.description || '',
        ev.data.chapters || [],
        dur,
      );
      if (tracklistInfo.autoEnabled && tracklistInfo.tracks.length >= 2) {
        pushUpdate(true);
      }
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

  function pushUpdate(force = false, forceSnap = false) {
    if (contextDead) return;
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
      manualTrackIdx = null;
      manualTrackAnchorSec = 0;
      tracklistVideoId = '';
      tracklistInfo = { hasTimestamps: false, autoEnabled: false, parentVersionTag: '', tracks: [] };
      // Immediate DOM description fallback before MAIN-world VIDEO_META arrives
      updateTracklistForVideo(state.videoId, state.title, '', [], state.duration);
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

    // Description Tracklist mode activates when:
    // - User explicitly selected a song from the Popup Tracklist panel (`manualTrackIdx !== null`), OR
    // - Auto-detected music mix tracklist AND YouTube CC is NOT active (never hijacks spoken CC videos!)
    const hasActiveCc = Boolean(
      (Array.isArray(cachedCaptions) && cachedCaptions.length > 0) || liveText,
    );
    const activeTrackMatch =
      !state.isAd && (manualTrackIdx !== null || !hasActiveCc)
        ? findActiveTrackForTime(state.position)
        : null;

    let effectiveVideoId = state.videoId;
    let effectiveTitle = state.title;
    let effectiveArtist = state.artist;
    let effectivePos = state.position;
    let effectiveDur = state.duration;
    let effectiveSite = state.sourceSite;
    let useTracklistMode = false;

    if (activeTrackMatch) {
      const tr = activeTrackMatch.track;
      useTracklistMode = true;
      effectiveVideoId = `yttrk:${state.videoId}:${tr.idx}`;
      // Pass full "Song - Artist" in `title` with empty `artist` so Rust's bidirectional hypothesis
      // matcher handles both "Tên Bài - Ca Sĩ" and "Artist - Title" without DJ channel pollution!
      effectiveTitle = formatTrackQueryTitle(tr.label, tracklistInfo.parentVersionTag);
      effectiveArtist = '';
      effectivePos = activeTrackMatch.relativePos;
      effectiveDur = activeTrackMatch.duration;
      effectiveSite = `List (${tr.idx + 1}/${tracklistInfo.tracks.length})`;
    }

    const shouldAttachCaptions =
      !useTracklistMode &&
      !state.isAd &&
      Array.isArray(cachedCaptions) &&
      cachedCaptions.length > 0 &&
      sentCaptionsForVideo !== state.videoId;

    // Suppress redundant updates while paused or during an unchanged ad
    const stateKey = `${effectiveVideoId}|${state.isPlaying}|${state.isAd}|${state.playbackRate.toFixed(2)}|${Math.floor(effectivePos)}`;
    if (!force && !shouldAttachCaptions && !liveChanged && !state.isPlaying && stateKey === lastSentKey) {
      return;
    }
    lastSentKey = stateKey;

    const payload = {
      videoId: effectiveVideoId,
      title: effectiveTitle,
      artist: effectiveArtist,
      position: effectivePos,
      duration: effectiveDur,
      playbackRate: state.playbackRate,
      isPlaying: state.isPlaying,
      isAd: state.isAd,
      forceSnap: forceSnap || undefined,
      sourceSite: effectiveSite,
      captions: shouldAttachCaptions ? cachedCaptions : undefined,
      captionsLang: shouldAttachCaptions ? cachedLang : undefined,
      liveCaptionText: !useTracklistMode && liveChanged ? liveText : undefined,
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
      teardownOnInvalidated();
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

  // Runtime messages from background.js / popup.js (Auto-Reconnect & Description Tracklist Picker)
  try {
    chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
      if (contextDead || !msg || !msg.type) return;
      if (msg.type === 'FL_YT_PING_RECONNECT') {
        lastSentKey = '';
        sentCaptionsForVideo = '';
        const curId = getVideoId();
        if (curId && !curId.startsWith('ytm:')) {
          window.postMessage(
            { source: 'FLOAT_LYRIC_YT_CONTENT', type: 'REQUEST_CAPTIONS', videoId: curId },
            location.origin,
          );
        }
        pushUpdate(true);
        sendResponse({ ok: true });
        return false;
      }
      if (msg.type === 'FL_YT_GET_TRACKLIST') {
        const st = readMediaState();
        if (st && tracklistVideoId !== st.videoId) {
          updateTracklistForVideo(st.videoId, st.title, '', [], st.duration);
        }
        const activeMatch = st ? findActiveTrackForTime(st.position) : null;
        sendResponse({
          ok: true,
          videoId: st?.videoId || '',
          videoTitle: st?.title || '',
          hasTimestamps: tracklistInfo.hasTimestamps,
          autoEnabled: tracklistInfo.autoEnabled,
          parentVersionTag: tracklistInfo.parentVersionTag,
          activeIdx: activeMatch ? activeMatch.track.idx : null,
          manualIdx: manualTrackIdx,
          tracks: tracklistInfo.tracks,
        });
        return false;
      }
      if (msg.type === 'FL_YT_SELECT_TRACK') {
        const idx = msg.index;
        if (idx === null || idx === undefined) {
          manualTrackIdx = null;
          manualTrackAnchorSec = 0;
          lastSentKey = '';
          pushUpdate(true, true);
        } else if (Number.isInteger(idx) && tracklistInfo.tracks[idx]) {
          const vid = findMainVideo();
          manualTrackIdx = idx;
          manualTrackAnchorSec = vid && Number.isFinite(vid.currentTime) ? vid.currentTime : 0;
          lastSentKey = '';
          pushUpdate(true, true);
        }
        const st = readMediaState();
        const activeMatch = st ? findActiveTrackForTime(st.position) : null;
        sendResponse({
          ok: true,
          activeIdx: activeMatch ? activeMatch.track.idx : null,
          manualIdx: manualTrackIdx,
        });
        return false;
      }
    });
  } catch {
    // Ignore
  }

  attachCaptionObserver();
  // Push immediately on mount (critical when auto-reattached to an already-playing tab after Reload!)
  pushUpdate(true);

  document.addEventListener('yt-navigate-finish', () => {
    if (contextDead) return;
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
  heartbeatTimer = setInterval(() => pushUpdate(false), HEARTBEAT_MS);
})();
