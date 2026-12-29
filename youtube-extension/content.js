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
  let cachedCcUserEnabled = false;
  let cachedCcIsAsr = false;
  let cachedCcFetchState = '';
  let requestedPreferredCcLang = '';
  let sentCaptionsForVideo = '';
  let sentMetaKey = '';
  let sentFrameForKey = '';
  let bridgeAllowsVideoFrame = false;
  let frameRetryForKey = '';
  let frameRetryTimer = null;
  let frameCanvas = null;
  let lumaCanvas = null;
  let lastLiveCaption = '';
  let lastCcToggleOn = false;
  let lastSentKey = '';
  let observedContainer = null;
  let observedCcBtn = null;
  let boundVideoEl = null;
  let boundVideoAbort = null;
  let captionObserverTimer = null;
  let navFinishTimer = null;
  let wasReportingActive = false;
  let pausedAtMs = 0;
  let contextDead = false;
  let heartbeatTimer = null;

  // Verified metadata from MAIN-world `VIDEO_META` (strictly matched to current `videoId`, eliminates SPA stale titles!)
  let verifiedMeta = {
    videoId: '',
    title: '',
    author: '',
    lengthSeconds: 0,
    description: '',
    keywords: [],
    category: '',
    chapters: [],
    musicAttribution: null,
    musicAttributions: [],
    thumbnailUrl: '',
  };

  // Parsed description / chapter / Content ID / AI music tracklist for Nonstop / Mix / Album videos
  let tracklistVideoId = '';
  let tracklistInfo = {
    hasTimestamps: false,
    autoEnabled: false,
    aiExtracted: false,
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
      .replace(/[\(\[\{]?\s*(?:https?:\/\/\S+|www\.\S+|youtu\.be\/\S+)\s*[\)\]\}]?/gi, ' ')
      .replace(/^[\s•·▪▫►▶🎵🎶🎧🔥✨⭐★☆\-–—|:]+/, '')
      .replace(/^\(?\d{1,3}\)?[\.\)\-:]\s+/, '')
      .replace(/^#\d{1,3}\s+/, '')
      .replace(/\s*[\(\[]\d{1,2}:\d{2}(?::\d{2})?[\)\]]\s*$/, '')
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
      .replace(/đ/gi, 'd')
      .toLowerCase()
      .trim();
    return /^(?:intro|outro|ending|opening|sponsor|ad|advertisement|subscribe|conclusion|summary|recap|q&a|qa|bonus|prologue|epilogue|mo dau|ket thuc|ket luan|tong ket|gioi thieu|loi mo dau|quang cao|doan \d+|phan \d+|buoc \d+|chuong \d+|chapter \d+|part \d+|step \d+|tip \d+|lesson \d+|section \d+|#\d+)\b|^\d+$/.test(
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

  function looksLikeMusicTracklist(tracks, videoTitle, description, videoDur) {
    if (!Array.isArray(tracks) || tracks.length < 2) return false;
    const nonGeneric = tracks.filter((t) => !isGenericNonMusicChapter(t.label));
    if (nonGeneric.length < 2) return false;

    // 1. Tracklist MUST start near the beginning of the video (<= 90s), not jump straight into minute 3!
    if (typeof tracks[0].startSec === 'number' && tracks[0].startSec > 90) return false;

    // 2. Reject pasted lyric timestamps or tiny non-song chapters (real songs average >= 35s apart!)
    if (tracks.length >= 2) {
      const span = tracks[tracks.length - 1].startSec - tracks[0].startSec;
      const avgGap = span / (tracks.length - 1);
      if (avgGap < 35) return false;
    }

    // 3. Check if the VIDEO TITLE itself explicitly indicates a multi-song mix / compilation / mashup
    const titleNorm = (videoTitle || '')
      .normalize('NFD')
      .replace(/[\u0300-\u036f]/g, '')
      .replace(/đ/gi, 'd')
      .toLowerCase();
    const titleHasMultiSongCue =
      /\b(nonstop|mashup|medley|lien khuc|tuyen tap|full album|playlist|tracklist|setlist|mixtape|megamix|dj set|1 hour|2 hours|1 tieng|2 tieng|list nhac|tong hop|nhung bai hat|top \d+|nhac san|album)\b/.test(
        titleNorm,
      );

    // 4. Single-song videos (< 7 minutes) MUST NEVER auto-hijack unless title explicitly says Mashup/Medley/Nonstop/Album!
    const durSec = Number.isFinite(videoDur) ? videoDur : 0;
    if (durSec > 0 && durSec < 420 && !titleHasMultiSongCue) {
      return false;
    }

    const withSep = nonGeneric.filter((t) =>
      /\s(-|–|—|\||｜|by|ft\.?|feat\.?|x)\s/i.test(t.label),
    ).length;
    const sepRatio = withSep / nonGeneric.length;

    // Reject if most entries look like tutorial/talk chapters
    if (nonGeneric.length < tracks.length * 0.6) return false;

    // For long videos (>= 7 min) without explicit title cue, require at least 3 distinct songs
    if (!titleHasMultiSongCue && nonGeneric.length < 3) return false;

    const descNorm = (description || '')
      .slice(0, 600)
      .normalize('NFD')
      .replace(/[\u0300-\u036f]/g, '')
      .replace(/đ/gi, 'd')
      .toLowerCase();
    const hasTracklistCue =
      titleHasMultiSongCue ||
      /\b(tracklist|list nhac|danh sach bai hat|playlist|setlist|nonstop|medley|lien khuc|tuyen tap|full album|mashup)\b/.test(
        descNorm,
      );

    return (sepRatio >= 0.45 && nonGeneric.length >= 2) || (hasTracklistCue && nonGeneric.length >= 2);
  }

  function parseTimestampedLines(description, maxDur) {
    if (!description) return [];
    const lines = description.split(/\r?\n/);
    const rawEntries = [];
    // Support 3-digit minutes (`102:15`) and range timestamps (`00:00 - 03:45 Song Name`)
    const leadingRe =
      /^\s*(?:\d{1,3}[\.\)\-]\s*)?[\[\(\{]?(\d{1,3}:\d{2}(?::\d{2})?)(?:\s*[-–—~]\s*\d{1,3}:\d{2}(?::\d{2})?)?[\]\)\}]?\s*(?:[-–—|:•·>»]+\s*)?(.+?)\s*$/;
    const trailingRe =
      /^\s*(?:\d{1,3}[\.\)\-]\s*)?(.+?)\s*(?:[-–—|:•·]+\s*)?[\[\(\{]?(\d{1,3}:\d{2}(?::\d{2})?)[\]\)\}]?\s*$/;

    for (const rawLine of lines) {
      const trimmed = rawLine.trim();
      if (!trimmed || trimmed.length < 6) {
        continue;
      }
      // Skip lines that are pure URLs, but allow lines with a song name + trailing link (stripped in cleanTrackLabel)
      if (/^(?:https?:\/\/|www\.|youtu\.be\/|youtube\.com\/)\S*$/i.test(trimmed)) {
        continue;
      }

      let startSec = null;
      let rawLabel = '';
      let isTrailingParen = false;
      const mLead = trimmed.match(leadingRe);
      if (mLead) {
        startSec = parseTimestampSec(mLead[1]);
        rawLabel = mLead[2];
      } else {
        const mTrail = trimmed.match(trailingRe);
        if (mTrail) {
          startSec = parseTimestampSec(mTrail[2]);
          rawLabel = mTrail[1];
          // Trailing `(03:56)` is very often a recommended song's DURATION, not a video start timestamp!
          isTrailingParen = /[\(\[\{]\d{1,3}:\d{2}(?::\d{2})?[\)\]\}]\s*$/.test(trimmed);
        }
      }
      if (startSec === null) continue;
      if (maxDur > 15 && startSec >= maxDur - 2) continue;

      const label = cleanTrackLabel(rawLabel);
      if (!label) continue;
      rawEntries.push({ startSec, label, isTrailingParen });
    }

    if (rawEntries.length < 2) return [];

    // Reject recommendation/promo lists with song durations like `Song A (3:56)` followed by `Song B (3:12)`:
    // Real YouTube tracklists appear in strictly increasing chronological order and start near 00:00!
    let backwardsCount = 0;
    let trailingParenCount = 0;
    for (let i = 0; i < rawEntries.length; i++) {
      if (rawEntries[i].isTrailingParen) trailingParenCount++;
      if (i > 0 && rawEntries[i].startSec < rawEntries[i - 1].startSec) {
        backwardsCount++;
      }
    }
    if (backwardsCount >= 1 && (backwardsCount * 2 >= rawEntries.length || trailingParenCount >= 1)) {
      return [];
    }
    if (trailingParenCount === rawEntries.length && rawEntries[0].startSec > 30) {
      return [];
    }

    const out = rawEntries.map(({ startSec, label }) => ({ startSec, label }));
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

  function updateTracklistForVideo(
    videoId,
    videoTitle,
    description,
    chapters,
    videoDur,
    musicAttributions = [],
  ) {
    if (!videoId || videoId.startsWith('ytm:')) return;
    // Never overwrite an AI-extracted tracklist for the same video
    if (tracklistVideoId === videoId && tracklistInfo.aiExtracted) return;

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
      const autoEnabled = looksLikeMusicTracklist(timed, videoTitle, descText, maxDur);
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
          artist: '',
          language: '',
          providers: [],
        };
      });
      tracklistVideoId = videoId;
      tracklistInfo = {
        hasTimestamps: true,
        autoEnabled,
        aiExtracted: false,
        parentVersionTag,
        tracks,
      };
      return;
    }

    const untimed = parseUntimedTracklist(descText);
    if (untimed.length >= 2) {
      tracklistVideoId = videoId;
      tracklistInfo = {
        hasTimestamps: false,
        autoEnabled: false,
        aiExtracted: false,
        parentVersionTag,
        tracks: untimed.map((t, idx) => ({
          idx,
          startSec: null,
          durationSec: 240,
          label: t.label,
          artist: '',
          language: '',
          providers: [],
        })),
      };
      return;
    }

    // Fallback: YouTube Content ID multi-song list ("Music in this video" on 1-hour compilations!)
    if (Array.isArray(musicAttributions) && musicAttributions.length >= 2) {
      tracklistVideoId = videoId;
      tracklistInfo = {
        hasTimestamps: false,
        autoEnabled: false,
        aiExtracted: false,
        parentVersionTag,
        tracks: musicAttributions.map((m, idx) => ({
          idx,
          startSec: null,
          durationSec: 240,
          label: m.track || '',
          artist: m.artist || '',
          language: '',
          providers: [],
        })),
      };
      return;
    }

    if (tracklistVideoId !== videoId) {
      tracklistVideoId = videoId;
      tracklistInfo = {
        hasTimestamps: false,
        autoEnabled: false,
        aiExtracted: false,
        parentVersionTag,
        tracks: [],
      };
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
      if (tr.startSec === null || typeof tr.startSec !== 'number') continue;
      if (tr.startSec <= videoSec + 0.5) {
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

  function unbindVideoEvents() {
    if (boundVideoAbort) {
      try {
        boundVideoAbort.abort();
      } catch {
        // Ignore
      }
      boundVideoAbort = null;
    }
    boundVideoEl = null;
  }

  function teardownOnInvalidated() {
    if (contextDead) return;
    contextDead = true;
    if (heartbeatTimer !== null) {
      clearInterval(heartbeatTimer);
      heartbeatTimer = null;
    }
    if (frameRetryTimer !== null) {
      clearTimeout(frameRetryTimer);
      frameRetryTimer = null;
    }
    if (captionObserverTimer !== null) {
      clearTimeout(captionObserverTimer);
      captionObserverTimer = null;
    }
    if (navFinishTimer !== null) {
      clearTimeout(navFinishTimer);
      navFinishTimer = null;
    }
    unbindVideoEvents();
    document.removeEventListener('yt-navigate-finish', onYtNavigateFinish);
    window.removeEventListener('message', onWindowMessage);
    window.removeEventListener('pagehide', sendStopSignal);
    window.removeEventListener('beforeunload', sendStopSignal);
    try {
      captionObserver.disconnect();
      ccButtonObserver.disconnect();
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
    cachedCcUserEnabled = false;
    cachedCcIsAsr = false;
    cachedCcFetchState = '';
    requestedPreferredCcLang = '';
    sentCaptionsForVideo = '';
    sentMetaKey = '';
    sentFrameForKey = '';
    frameRetryForKey = '';
    if (frameRetryTimer !== null) {
      clearTimeout(frameRetryTimer);
      frameRetryTimer = null;
    }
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

  function onWindowMessage(ev) {
    if (contextDead || ev.source !== window || ev.origin !== location.origin) return;
    if (!ev.data || ev.data.source !== 'FLOAT_LYRIC_YT_MAIN') return;
    if (ev.data.type === 'CAPTIONS' && Array.isArray(ev.data.cues) && ev.data.cues.length > 0) {
      const currentId = getVideoId();
      const incomingId = ev.data.videoId || '';
      // Reject late captions from a previously navigated video (including ytm:* when verifiedMeta knows real ID!)
      if (currentId && incomingId) {
        if (!currentId.startsWith('ytm:') && currentId !== incomingId) {
          return;
        }
        if (
          currentId.startsWith('ytm:') &&
          verifiedMeta.videoId === currentId &&
          verifiedMeta.realVideoId &&
          verifiedMeta.realVideoId !== incomingId
        ) {
          return;
        }
      }
      cachedVideoId = currentId || incomingId;
      cachedCaptions = ev.data.cues;
      cachedLang = ev.data.lang || '';
      cachedCcUserEnabled = Boolean(ev.data.userEnabled);
      cachedCcIsAsr = Boolean(ev.data.isAsr);
      cachedCcFetchState = 'ok';
      sentCaptionsForVideo = ''; // Force sending captions on next push
      pushUpdate(true);
    } else if (ev.data.type === 'CAPTIONS_STATUS') {
      const currentId = getVideoId();
      const incomingId = ev.data.videoId || '';
      if (currentId && !currentId.startsWith('ytm:') && incomingId && currentId !== incomingId) {
        return;
      }
      const nextSt = String(ev.data.status || '');
      if (nextSt && nextSt !== cachedCcFetchState) {
        cachedCcFetchState = nextSt;
        pushUpdate(true);
      }
    } else if (ev.data.type === 'VIDEO_META') {
      const currentId = getVideoId();
      const incomingId = ev.data.videoId || '';
      if (!currentId) return;
      if (currentId.startsWith('ytm:')) {
        // On music.youtube.com, content.js uses synthetic `ytm:Artist:Title` while injected.js sends 11-char videoId
        const curTitle = (navigator.mediaSession?.metadata?.title || '').trim().toLowerCase();
        const incTitle = (ev.data.title || '').trim().toLowerCase();
        if (curTitle && incTitle && !incTitle.includes(curTitle) && !curTitle.includes(incTitle)) {
          return;
        }
      } else if (incomingId && currentId !== incomingId) {
        return;
      }
      const vid = findMainVideo();
      const dur = vid && Number.isFinite(vid.duration) ? vid.duration : ev.data.lengthSeconds || 0;
      verifiedMeta = {
        videoId: currentId,
        realVideoId: incomingId || '',
        title: ev.data.title || '',
        author: ev.data.author || '',
        lengthSeconds: dur,
        description: ev.data.description || '',
        keywords: Array.isArray(ev.data.keywords) ? ev.data.keywords : [],
        category: ev.data.category || '',
        chapters: Array.isArray(ev.data.chapters) ? ev.data.chapters : [],
        musicAttribution: ev.data.musicAttribution || null,
        musicAttributions: Array.isArray(ev.data.musicAttributions) ? ev.data.musicAttributions : [],
        thumbnailUrl: typeof ev.data.thumbnailUrl === 'string' ? ev.data.thumbnailUrl : '',
      };
      updateTracklistForVideo(
        currentId,
        verifiedMeta.title,
        verifiedMeta.description,
        verifiedMeta.chapters,
        dur,
        verifiedMeta.musicAttributions,
      );
      // Force sending upgraded metadata (title, description, keywords, Content ID) to desktop app immediately!
      sentMetaKey = '';
      pushUpdate(true);
    }
  }
  window.addEventListener('message', onWindowMessage);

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

  function isYoutubeCcToggleOn() {
    const isShorts = location.pathname.startsWith('/shorts/');
    const btn = isShorts
      ? document.querySelector('#shorts-player .ytp-subtitles-button') ||
        document.querySelector('#movie_player .ytp-subtitles-button')
      : document.querySelector('#movie_player .ytp-subtitles-button');
    if (btn) {
      const pressed = btn.getAttribute('aria-pressed');
      if (pressed === 'true') return true;
      if (pressed === 'false') return false;
    }
    return Boolean(readLiveCaptionDom());
  }

  function findMainVideo() {
    if (location.pathname.startsWith('/shorts/')) {
      const shortsActive = document.querySelector(
        'ytd-reel-video-renderer[is-active] video.html5-main-video, #shorts-player video.html5-main-video, #shorts-player video',
      );
      if (shortsActive) return shortsActive;
    }
    const player = document.getElementById('movie_player');
    if (player) {
      return player.querySelector('video.html5-main-video') || player.querySelector('video');
    }
    if (location.hostname === 'music.youtube.com') {
      return document.querySelector('video.html5-main-video') || document.querySelector('video');
    }
    return null;
  }

  // Captures a lightweight 640x360 JPEG frame from `<video>` for Multimodal Vision AI OCR.
  // Rejects pitch-black intro fade-in frames (unless `allowDark` is true) and gracefully handles DRM/EME videos.
  function captureVideoFrameJpeg(video, allowDark = false) {
    try {
      if (!video || video.readyState < 2) return { ok: false, dark: true };
      const vw = video.videoWidth || 0;
      const vh = video.videoHeight || 0;
      if (vw < 120 || vh < 80) return { ok: false, dark: true };

      if (!allowDark) {
        if (!lumaCanvas) {
          lumaCanvas = document.createElement('canvas');
          lumaCanvas.width = 32;
          lumaCanvas.height = 18;
        }
        const lctx = lumaCanvas.getContext('2d', { willReadFrequently: true });
        if (lctx) {
          lctx.drawImage(video, 0, 0, 32, 18);
          const data = lctx.getImageData(0, 0, 32, 18).data;
          let sum = 0;
          let sumSq = 0;
          const count = data.length / 4;
          for (let i = 0; i < data.length; i += 4) {
            const y = 0.299 * data[i] + 0.587 * data[i + 1] + 0.114 * data[i + 2];
            sum += y;
            sumSq += y * y;
          }
          const mean = sum / count;
          const variance = Math.max(0, sumSq / count - mean * mean);
          if (mean < 14 || variance < 24) {
            return { ok: false, dark: true };
          }
        }
      }

      const targetW = Math.min(640, vw);
      const targetH = Math.max(90, Math.round(targetW * (vh / vw)));
      if (!frameCanvas) {
        frameCanvas = document.createElement('canvas');
      }
      if (frameCanvas.width !== targetW || frameCanvas.height !== targetH) {
        frameCanvas.width = targetW;
        frameCanvas.height = targetH;
      }
      const ctx = frameCanvas.getContext('2d');
      if (!ctx) return { ok: false, dark: false };
      ctx.drawImage(video, 0, 0, targetW, targetH);
      const dataUrl = frameCanvas.toDataURL('image/jpeg', 0.72);
      const b64 = dataUrl.startsWith('data:image/jpeg;base64,')
        ? dataUrl.slice('data:image/jpeg;base64,'.length)
        : '';
      if (b64.length < 128 || b64.length > 185000) {
        return { ok: false, dark: false };
      }
      return { ok: true, b64 };
    } catch {
      // SecurityError on EME/DRM-protected streams — fallback silently to YouTube Thumbnail only
      return { ok: false, dark: false };
    }
  }

  function bindVideoEvents(video) {
    if (!video || video === boundVideoEl) return;
    unbindVideoEvents();
    boundVideoEl = video;
    boundVideoAbort = new AbortController();
    const opts = { passive: true, signal: boundVideoAbort.signal };
    video.addEventListener(
      'pause',
      () => {
        pausedAtMs = Date.now();
        pushUpdate(true);
      },
      opts,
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
      opts,
    );
    video.addEventListener('seeked', () => pushUpdate(true, true), opts);
    for (const evName of ['ratechange', 'ended']) {
      video.addEventListener(evName, () => pushUpdate(true), opts);
    }
  }

  function readMediaState() {
    const videoId = getVideoId();
    if (!videoId) return null;

    const video = findMainVideo();
    if (!video) return null;
    bindVideoEvents(video);

    const isShorts = location.pathname.startsWith('/shorts/');
    const player =
      (isShorts && document.getElementById('shorts-player')) ||
      document.getElementById('movie_player');
    const isAd = Boolean(
      (player && player.classList.contains('ad-showing')) ||
        (isShorts &&
          document.querySelector(
            'ytd-reel-video-renderer[is-active] ytd-ad-slot-renderer, ytd-reel-video-renderer[is-active] .ytp-ad-player-overlay',
          )),
    );

    // Check `isAd` BEFORE duration < 5 so short <5s bumper ads pause cleanly instead of wiping lyrics!
    if (!isAd && (!Number.isFinite(video.duration) || video.duration < 5)) return null;

    const meta = navigator.mediaSession?.metadata;
    const isYtMusic = location.hostname === 'music.youtube.com';
    const hasVerified = Boolean(verifiedMeta.videoId && verifiedMeta.videoId === videoId);
    const domTitle = isShorts
      ? document
          .querySelector(
            'ytd-reel-video-renderer[is-active] h2.ytShortsVideoTitleViewModelShortsVideoTitle, ytd-reel-video-renderer[is-active] yt-formatted-string.title',
          )
          ?.textContent?.trim() || ''
      : document.querySelector('h1.ytd-watch-metadata yt-formatted-string')?.textContent?.trim() ||
        '';
    const docTitle = document.title
      .replace(/^\(\d+\)\s*/, '')
      .replace(/\s*-\s*(YouTube|YouTube Music).*$/i, '')
      .trim();
    const domArtist = isShorts
      ? document
          .querySelector('ytd-reel-video-renderer[is-active] #channel-name a')
          ?.textContent?.trim() || ''
      : document.querySelector('#owner #channel-name a')?.textContent?.trim() || '';

    // On www.youtube.com, prioritize verified playerResponse metadata -> DOM h1 -> mediaSession -> document.title
    // so SPA navigation NEVER sends a stale title from the previous video!
    const rawTitle = isYtMusic
      ? meta?.title || (hasVerified ? verifiedMeta.title : '') || docTitle
      : (hasVerified && verifiedMeta.title) || domTitle || meta?.title || docTitle;
    const rawArtist = isYtMusic
      ? meta?.artist || (hasVerified ? verifiedMeta.author : '') || ''
      : (hasVerified && verifiedMeta.author) || domArtist || meta?.artist || '';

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
      cachedCcUserEnabled = false;
      cachedCcIsAsr = false;
      cachedCcFetchState = '';
      requestedPreferredCcLang = '';
      sentCaptionsForVideo = '';
      sentMetaKey = '';
      sentFrameForKey = '';
      frameRetryForKey = '';
      if (frameRetryTimer !== null) {
        clearTimeout(frameRetryTimer);
        frameRetryTimer = null;
      }
      lastLiveCaption = '';
      manualTrackIdx = null;
      manualTrackAnchorSec = 0;
      tracklistVideoId = '';
      tracklistInfo = {
        hasTimestamps: false,
        autoEnabled: false,
        aiExtracted: false,
        parentVersionTag: '',
        tracks: [],
      };
      if (verifiedMeta.videoId !== state.videoId) {
        verifiedMeta = {
          videoId: '',
          title: '',
          author: '',
          lengthSeconds: 0,
          description: '',
          keywords: [],
          category: '',
          chapters: [],
          musicAttribution: null,
          musicAttributions: [],
          thumbnailUrl: '',
        };
      }
      // Wait for verified MAIN-world VIDEO_META before parsing tracklists (prevents reading stale DOM description from previous video!)
      window.postMessage(
        {
          source: 'FLOAT_LYRIC_YT_CONTENT',
          type: 'REQUEST_CAPTIONS',
          videoId: state.videoId.startsWith('ytm:') ? '' : state.videoId,
        },
        location.origin,
      );
    }

    const ccToggleOn = !state.isAd && isYoutubeCcToggleOn();
    const ccToggleChanged = ccToggleOn !== lastCcToggleOn;
    if (ccToggleChanged) {
      lastCcToggleOn = ccToggleOn;
      if (ccToggleOn) {
        lastLiveCaption = '';
        if (Array.isArray(cachedCaptions) && cachedCaptions.length > 0) {
          cachedCcUserEnabled = true;
          sentCaptionsForVideo = '';
        }
      }
    }

    const liveText = !state.isAd && ccToggleOn ? readLiveCaptionDom() : '';
    const liveChanged = Boolean(liveText && (liveText !== lastLiveCaption || ccToggleChanged));
    if (liveChanged) lastLiveCaption = liveText;
    if (!ccToggleOn) lastLiveCaption = '';

    // Description / AI Tracklist mode activates when:
    // - User explicitly selected a song from the Popup Tracklist panel (`manualTrackIdx !== null`), OR
    // - Auto-detected / AI-extracted music mix tracklist (`autoEnabled || aiExtracted`) — NEVER blocked by YT CC toggle!
    const hasActiveUserCc = Boolean(
      ccToggleOn ||
        (Array.isArray(cachedCaptions) && cachedCaptions.length > 0 && cachedCcUserEnabled) ||
        liveText,
    );
    const activeTrackMatch =
      !state.isAd &&
      (manualTrackIdx !== null ||
        tracklistInfo.autoEnabled ||
        tracklistInfo.aiExtracted ||
        !hasActiveUserCc)
        ? findActiveTrackForTime(state.position)
        : null;

    let effectiveVideoId = state.videoId;
    let effectiveTitle = state.title;
    let effectiveArtist = state.artist;
    let effectivePos = state.position;
    let effectiveDur = state.duration;
    let effectiveSite = state.sourceSite;
    let effectivePrefLang = undefined;
    let effectivePrefProviders = undefined;
    let effectiveSearchKeywords = undefined;
    let useTracklistMode = false;

    if (activeTrackMatch) {
      const tr = activeTrackMatch.track;
      useTracklistMode = true;
      effectiveVideoId = `yttrk:${state.videoId}:${tr.idx}`;
      if (tr.artist) {
        effectiveTitle = formatTrackQueryTitle(tr.label, tracklistInfo.parentVersionTag);
        effectiveArtist = tr.artist;
      } else {
        effectiveTitle = formatTrackQueryTitle(tr.label, tracklistInfo.parentVersionTag);
        effectiveArtist = '';
      }
      effectivePos = activeTrackMatch.relativePos;
      effectiveDur = activeTrackMatch.duration;
      effectiveSite = tracklistInfo.aiExtracted
        ? `AI List (${tr.idx + 1}/${tracklistInfo.tracks.length})`
        : `List (${tr.idx + 1}/${tracklistInfo.tracks.length})`;
      if (tr.language) effectivePrefLang = tr.language;
      if (Array.isArray(tr.providers) && tr.providers.length > 0) {
        effectivePrefProviders = tr.providers;
      }
      if (Array.isArray(tr.searchKeywords) && tr.searchKeywords.length > 0) {
        effectiveSearchKeywords = tr.searchKeywords;
      }
    }

    const shouldAttachCaptions =
      !useTracklistMode &&
      !state.isAd &&
      Array.isArray(cachedCaptions) &&
      cachedCaptions.length > 0 &&
      sentCaptionsForVideo !== state.videoId;

    // Attach rich metadata (description, keywords, Content ID, category, thumbnail) ONLY ONCE per video/meta change
    const hasVerifiedMeta = verifiedMeta.videoId === state.videoId;
    const curMetaSig = `${effectiveVideoId}|${effectiveTitle}|${hasVerifiedMeta ? verifiedMeta.description.length : 0}|${hasVerifiedMeta && verifiedMeta.musicAttribution ? verifiedMeta.musicAttribution.track : ''}`;
    const shouldAttachMeta = !useTracklistMode && !state.isAd && curMetaSig !== sentMetaKey;

    // Capture a single lightweight video frame ONLY when Desktop App explicitly enables Vision AI (`allowVideoFrame`)
    let capturedFrameB64 = undefined;
    if (bridgeAllowsVideoFrame && !state.isAd && sentFrameForKey !== effectiveVideoId) {
      const vidEl = findMainVideo();
      const cap = captureVideoFrameJpeg(vidEl, false);
      if (cap.ok && cap.b64) {
        capturedFrameB64 = cap.b64;
        sentFrameForKey = effectiveVideoId;
        if (frameRetryTimer !== null) {
          clearTimeout(frameRetryTimer);
          frameRetryTimer = null;
        }
      } else if (cap.dark && frameRetryForKey !== effectiveVideoId) {
        frameRetryForKey = effectiveVideoId;
        if (frameRetryTimer !== null) clearTimeout(frameRetryTimer);
        frameRetryTimer = setTimeout(() => {
          frameRetryTimer = null;
          if (!contextDead && bridgeAllowsVideoFrame) pushUpdate(true);
        }, 2600);
      }
    }

    const effectiveThumbnailUrl =
      (shouldAttachMeta || capturedFrameB64) && !state.isAd
        ? (hasVerifiedMeta && verifiedMeta.thumbnailUrl) ||
          (/^[a-zA-Z0-9_-]{11}$/.test(state.videoId)
            ? `https://i.ytimg.com/vi/${state.videoId}/hqdefault.jpg`
            : undefined)
        : undefined;

    // Suppress redundant updates while paused or during an unchanged ad
    const stateKey = `${effectiveVideoId}|${effectiveTitle}|${state.isPlaying}|${state.isAd}|${ccToggleOn}|${state.playbackRate.toFixed(2)}|${Math.floor(effectivePos)}`;
    if (
      !force &&
      !shouldAttachCaptions &&
      !shouldAttachMeta &&
      !capturedFrameB64 &&
      !liveChanged &&
      !ccToggleChanged &&
      !state.isPlaying &&
      stateKey === lastSentKey
    ) {
      return;
    }
    lastSentKey = stateKey;

    const descLimit = state.duration >= 600 ? 12000 : 3500;
    const descForBridge = shouldAttachMeta
      ? ((hasVerifiedMeta ? verifiedMeta.description : '') || readDescriptionFromDom()).slice(
          0,
          descLimit,
        )
      : undefined;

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
      capturedAtMs: Date.now(),
      ccFetchState: !useTracklistMode && cachedCcFetchState ? cachedCcFetchState : undefined,
      sourceSite: effectiveSite,
      captions: shouldAttachCaptions ? cachedCaptions : undefined,
      captionsLang: shouldAttachCaptions ? cachedLang : undefined,
      ccUserEnabled: !useTracklistMode && (ccToggleOn || (shouldAttachCaptions && cachedCcUserEnabled)),
      ccIsAsr: shouldAttachCaptions ? cachedCcIsAsr : undefined,
      liveCaptionText:
        !useTracklistMode && (!cachedCaptions || cachedCcFetchState === 'pot_gated') && (liveChanged || (ccToggleOn && liveText))
          ? liveText
          : undefined,
      description: descForBridge && descForBridge.length > 0 ? descForBridge : undefined,
      keywords:
        shouldAttachMeta && hasVerifiedMeta && verifiedMeta.keywords.length > 0
          ? verifiedMeta.keywords
          : undefined,
      musicAttribution:
        shouldAttachMeta && hasVerifiedMeta && verifiedMeta.musicAttribution
          ? verifiedMeta.musicAttribution
          : undefined,
      musicAttributions:
        shouldAttachMeta && hasVerifiedMeta && verifiedMeta.musicAttributions.length > 0
          ? verifiedMeta.musicAttributions.slice(0, 30)
          : undefined,
      chapters:
        shouldAttachMeta && hasVerifiedMeta && verifiedMeta.chapters.length > 0
          ? verifiedMeta.chapters.slice(0, 40)
          : undefined,
      localTracklist:
        shouldAttachMeta && tracklistInfo.tracks.length > 0
          ? tracklistInfo.tracks.slice(0, 40).map((t) => ({
              startSec: t.startSec,
              label: t.artist ? `${t.label} - ${t.artist}` : t.label,
            }))
          : undefined,
      videoCategory:
        shouldAttachMeta && hasVerifiedMeta && verifiedMeta.category
          ? verifiedMeta.category
          : undefined,
      preferredLanguage: effectivePrefLang,
      preferredProviders: effectivePrefProviders,
      searchKeywords: effectiveSearchKeywords,
      thumbnailUrl: effectiveThumbnailUrl,
      videoFrameJpeg: capturedFrameB64,
    };

    if (shouldAttachCaptions) {
      sentCaptionsForVideo = state.videoId;
    }
    if (shouldAttachMeta) {
      sentMetaKey = curMetaSig;
    }

    try {
      chrome.runtime.sendMessage({ type: 'FLOAT_LYRIC_UPDATE', payload }, (resp) => {
        if (chrome.runtime.lastError) return;
        if (resp && resp.ok === false) {
          // Desktop app closed or restarted -> re-send captions next time it connects
          sentCaptionsForVideo = '';
          lastSentKey = '';
          bridgeAllowsVideoFrame = false;
          return;
        }
        const nextAllowFrame = Boolean(resp && resp.allowVideoFrame);
        const visionJustEnabled = nextAllowFrame && !bridgeAllowsVideoFrame;
        bridgeAllowsVideoFrame = nextAllowFrame;
        if (visionJustEnabled && !state.isAd && sentFrameForKey !== effectiveVideoId) {
          setTimeout(() => {
            if (!contextDead && bridgeAllowsVideoFrame) pushUpdate(true);
          }, 80);
        }
        // If AI / desktop app identified the song's real language (e.g. "fr") and our cached CC is a
        // wrong-language translation (e.g. "en"), drop the mismatched CC and request the original-language track!
        const prefLang =
          resp && typeof resp.preferredCcLang === 'string'
            ? resp.preferredCcLang.trim().toLowerCase()
            : '';
        if (prefLang && !state.videoId.startsWith('ytm:')) {
          const curLangPrefix = (cachedLang || '').toLowerCase().split(/[-_]/)[0];
          if (curLangPrefix && curLangPrefix !== prefLang) {
            cachedCaptions = null;
            cachedLang = '';
            sentCaptionsForVideo = state.videoId;
          }
          if (requestedPreferredCcLang !== prefLang && curLangPrefix !== prefLang) {
            requestedPreferredCcLang = prefLang;
            window.postMessage(
              {
                source: 'FLOAT_LYRIC_YT_CONTENT',
                type: 'REQUEST_CC_LANG',
                videoId: state.videoId,
                lang: prefLang,
              },
              location.origin,
            );
          }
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

  // Observe ONLY the YouTube player's caption container & CC button state (never document.body)
  const captionObserver = new MutationObserver(() => {
    const txt = readLiveCaptionDom();
    if (txt && txt !== lastLiveCaption) {
      pushUpdate(true);
    }
  });

  const ccButtonObserver = new MutationObserver(() => {
    pushUpdate(true);
  });

  function attachCaptionObserver(retries = 6) {
    if (contextDead) return;
    if (captionObserverTimer !== null) {
      clearTimeout(captionObserverTimer);
      captionObserverTimer = null;
    }
    const playerSel = location.pathname.startsWith('/shorts/')
      ? '#shorts-player'
      : '#movie_player';
    const container =
      document.querySelector(`${playerSel} .ytp-caption-window-container`) ||
      document.querySelector('#movie_player .ytp-caption-window-container');
    if (container && container !== observedContainer) {
      captionObserver.disconnect();
      captionObserver.observe(container, { childList: true, subtree: true, characterData: true });
      observedContainer = container;
    }
    const ccBtn =
      document.querySelector(`${playerSel} .ytp-subtitles-button`) ||
      document.querySelector('#movie_player .ytp-subtitles-button');
    if (ccBtn && ccBtn !== observedCcBtn) {
      ccButtonObserver.disconnect();
      ccButtonObserver.observe(ccBtn, { attributes: true, attributeFilter: ['aria-pressed'] });
      observedCcBtn = ccBtn;
    }
    if ((!container || !ccBtn) && retries > 0 && getVideoId()) {
      captionObserverTimer = setTimeout(() => {
        captionObserverTimer = null;
        attachCaptionObserver(retries - 1);
      }, 800);
    }
  }

  function buildCappedRawMeta(st, descNow, hasV) {
    if (!st) return null;
    const rawMeta = {
      videoId: st.videoId,
      title: String(st.title || '').slice(0, 240),
      duration: st.duration,
      currentPosition: st.position || 0,
      description: String(descNow || '').slice(0, 12000),
      keywords: hasV
        ? verifiedMeta.keywords.slice(0, 25).map((k) => String(k || '').slice(0, 80))
        : [],
      chapters: hasV
        ? verifiedMeta.chapters.slice(0, 40).map((c) => ({
            startSec: c.startSec,
            rawText: String(c.rawText || '').slice(0, 120),
          }))
        : [],
      localTracklist: tracklistInfo.tracks.slice(0, 60).map((t) => ({
        startSec: t.startSec,
        label: (t.artist ? `${t.label} - ${t.artist}` : t.label || '').slice(0, 120),
      })),
      musicAttributions: hasV
        ? verifiedMeta.musicAttributions.slice(0, 30).map((m) => ({
            track: String(m.track || '').slice(0, 100),
            artist: String(m.artist || '').slice(0, 100),
            album: String(m.album || '').slice(0, 80),
          }))
        : [],
    };
    const MAX_JSON_CHARS = 38000;
    if (JSON.stringify(rawMeta).length > MAX_JSON_CHARS) {
      rawMeta.keywords = rawMeta.keywords.slice(0, 15);
      rawMeta.chapters = rawMeta.chapters.slice(0, 30);
      rawMeta.musicAttributions = rawMeta.musicAttributions.slice(0, 20);
      rawMeta.localTracklist = rawMeta.localTracklist.slice(0, 40);
    }
    while (rawMeta.description.length > 1000 && JSON.stringify(rawMeta).length > MAX_JSON_CHARS) {
      rawMeta.description = rawMeta.description.slice(0, Math.floor(rawMeta.description.length * 0.7));
    }
    return rawMeta;
  }

  // Runtime messages from background.js / popup.js (Auto-Reconnect & Description Tracklist Picker)
  try {
    chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
      if (contextDead || !msg || !msg.type) return;
      if (msg.type === 'FL_YT_PING_ALIVE') {
        sendResponse({ ok: true, videoId: getVideoId() });
        return false;
      }
      if (msg.type === 'FL_YT_CAPTURE_FRAME') {
        if (!bridgeAllowsVideoFrame) {
          sendResponse({ ok: false, videoFrameJpeg: '' });
          return false;
        }
        const player =
          (location.pathname.startsWith('/shorts/') && document.getElementById('shorts-player')) ||
          document.getElementById('movie_player');
        const isAd = Boolean(player && player.classList.contains('ad-showing'));
        if (isAd) {
          sendResponse({ ok: false, videoFrameJpeg: '' });
          return false;
        }
        const vidEl = findMainVideo();
        const cap = captureVideoFrameJpeg(vidEl, true);
        sendResponse({ ok: Boolean(cap.ok), videoFrameJpeg: cap.ok ? cap.b64 : '' });
        return false;
      }
      if (msg.type === 'FL_YT_TOGGLE_PLAY') {
        const vidEl = findMainVideo();
        if (vidEl) {
          if (vidEl.paused || vidEl.ended) {
            void vidEl.play().catch(() => {});
          } else {
            vidEl.pause();
          }
          setTimeout(() => pushUpdate(true), 60);
          sendResponse({ ok: true });
          return false;
        }
        sendResponse({ ok: false });
        return false;
      }
      if (msg.type === 'FL_YT_PING_RECONNECT') {
        lastSentKey = '';
        sentCaptionsForVideo = '';
        sentMetaKey = '';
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
        const hasV = Boolean(st && verifiedMeta.videoId === st.videoId);
        if (st && tracklistVideoId !== st.videoId) {
          updateTracklistForVideo(
            st.videoId,
            st.title,
            hasV ? verifiedMeta.description : '',
            hasV ? verifiedMeta.chapters : [],
            st.duration,
            hasV ? verifiedMeta.musicAttributions : [],
          );
        }
        const activeMatch = st ? findActiveTrackForTime(st.position) : null;
        const descNow = (hasV ? verifiedMeta.description : '') || readDescriptionFromDom();
        sendResponse({
          ok: true,
          videoId: st?.videoId || '',
          videoTitle: st?.title || '',
          duration: st?.duration || 0,
          hasTimestamps: tracklistInfo.hasTimestamps,
          autoEnabled: tracklistInfo.autoEnabled,
          aiExtracted: tracklistInfo.aiExtracted,
          parentVersionTag: tracklistInfo.parentVersionTag,
          activeIdx: activeMatch ? activeMatch.track.idx : null,
          manualIdx: manualTrackIdx,
          tracks: tracklistInfo.tracks,
          rawMeta: buildCappedRawMeta(st, descNow, hasV),
        });
        return false;
      }
      if (msg.type === 'FL_YT_APPLY_AI_TRACKLIST') {
        const st = readMediaState();
        const items = Array.isArray(msg.tracks) ? msg.tracks : [];
        if (st && items.length > 0) {
          const maxDur = Number.isFinite(st.duration) && st.duration > 15 ? st.duration : 0;
          const hasTimestamps = items.some(
            (t) => typeof t.startSec === 'number' && Number.isFinite(t.startSec),
          );
          const toSortKey = (t) =>
            typeof t.startSec === 'number' && Number.isFinite(t.startSec)
              ? t.startSec
              : Number.POSITIVE_INFINITY;
          const sorted = hasTimestamps
            ? items
                .slice()
                .sort((a, b) => toSortKey(a) - toSortKey(b))
            : items;
          const parentVersionTag = detectParentVersionTag(st.title);
          const tracks = sorted.map((t, idx) => {
            const startSec =
              typeof t.startSec === 'number' && Number.isFinite(t.startSec)
                ? Math.max(0, t.startSec)
                : null;
            const nextStart = sorted[idx + 1]?.startSec;
            const estDur =
              startSec !== null && typeof nextStart === 'number'
                ? Math.max(15, nextStart - startSec)
                : startSec !== null && maxDur > startSec
                  ? Math.max(15, maxDur - startSec)
                  : 240;
            return {
              idx,
              startSec,
              durationSec: Math.round(estDur),
              label: t.title || '',
              artist: t.artist || '',
              searchKeywords: Array.isArray(t.searchKeywords) ? t.searchKeywords : [],
              language: t.language || '',
              providers: Array.isArray(t.providers) ? t.providers : [],
            };
          });
          tracklistVideoId = st.videoId;
          manualTrackIdx = null;
          manualTrackAnchorSec = 0;
          tracklistInfo = {
            hasTimestamps,
            autoEnabled: hasTimestamps && tracks.length >= 2,
            aiExtracted: true,
            parentVersionTag,
            tracks,
          };
          lastSentKey = '';
          pushUpdate(true, true);
          sendResponse({ ok: true, count: tracks.length });
          return false;
        }
        sendResponse({ ok: false });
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
          const tr = tracklistInfo.tracks[idx];
          if (tr.startSec !== null && vid && Number.isFinite(vid.duration) && tr.startSec < vid.duration) {
            // Seek YouTube player directly to the clicked timestamped chapter so relative clock flows live!
            vid.currentTime = tr.startSec;
            manualTrackIdx = null;
            manualTrackAnchorSec = 0;
            tracklistInfo.autoEnabled = true;
          } else {
            manualTrackIdx = idx;
            manualTrackAnchorSec = vid && Number.isFinite(vid.currentTime) ? vid.currentTime : 0;
          }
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

  function onYtNavigateFinish() {
    if (contextDead) return;
    captionObserver.disconnect();
    ccButtonObserver.disconnect();
    observedContainer = null;
    observedCcBtn = null;
    unbindVideoEvents();
    if (captionObserverTimer !== null) {
      clearTimeout(captionObserverTimer);
      captionObserverTimer = null;
    }
    if (navFinishTimer !== null) {
      clearTimeout(navFinishTimer);
      navFinishTimer = null;
    }
    navFinishTimer = setTimeout(() => {
      navFinishTimer = null;
      if (contextDead) return;
      attachCaptionObserver();
      pushUpdate(true);
    }, 500);
  }

  attachCaptionObserver();
  // Push immediately on mount (critical when auto-reattached to an already-playing tab after Reload!)
  pushUpdate(true);

  document.addEventListener('yt-navigate-finish', onYtNavigateFinish);

  window.addEventListener('pagehide', sendStopSignal);
  window.addEventListener('beforeunload', sendStopSignal);

  // Event-driven updates handle play/pause/seek/ratechange immediately;
  // 1.8s lightweight heartbeat keeps desktop clock drift-free with minimal TCP/SW wakeups.
  heartbeatTimer = setInterval(() => {
    if (contextDead || !chrome?.runtime?.id) {
      teardownOnInvalidated();
      return;
    }
    pushUpdate(false);
  }, HEARTBEAT_MS);
})();
