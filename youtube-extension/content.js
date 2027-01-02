// Isolated-world bridge for YouTube & YouTube Music:
// Event-driven playback/rate/seek tracking + low-frequency 1.8s heartbeat, ad pausing,
// verified CC captions, and scoped postMessage origin.
(function () {
  'use strict';

  if (window.__flYtContentLoaded) return;
  window.__flYtContentLoaded = true;

  const HEARTBEAT_MS = 1800;
  const KEEPALIVE_MS = 3200;

  let cachedVideoId = '';
  let cachedCaptions = null;
  let cachedLang = '';
  let cachedCcUserEnabled = false;
  let cachedCcIsAsr = false;
  let cachedCcFetchState = '';
  let requestedPreferredCcLang = '';
  let sentCaptionsForVideo = '';
  let sentMetaKey = '';
  let lastLiveCaption = '';
  let lastCcToggleOn = false;
  let lastSentKey = '';
  let lastSentAtMs = 0;
  let observedContainer = null;
  let observedCcBtn = null;
  let boundVideoEl = null;
  let boundVideoAbort = null;
  let playbackSample = null;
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
  };

  // Parsed description / chapter / Content ID music tracklist for Nonstop / Mix / Album videos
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
        };
      });
      tracklistVideoId = videoId;
      tracklistInfo = {
        hasTimestamps: true,
        autoEnabled,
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
        parentVersionTag,
        tracks: untimed.map((t, idx) => ({
          idx,
          startSec: null,
          durationSec: 240,
          label: t.label,
          artist: '',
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
        parentVersionTag,
        tracks: musicAttributions.map((m, idx) => ({
          idx,
          startSec: null,
          durationSec: 240,
          label: m.track || '',
          artist: m.artist || '',
        })),
      };
      return;
    }

    if (tracklistVideoId !== videoId) {
      tracklistVideoId = videoId;
      tracklistInfo = {
        hasTimestamps: false,
        autoEnabled: false,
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
      if (tr.startSec <= videoSec) {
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

  // YouTube timestamps use the full mix. Native yttrk sessions start at zero.
  function trackCaptions(cues, startSec, durationSec) {
    const start = Math.round(startSec * 1000);
    const end = start + Math.round(durationSec * 1000);
    const result = [];
    for (const cue of cues) {
      const stop = Math.min(cue.startMs + cue.durationMs, end);
      const from = Math.max(start, cue.startMs);
      if (!(stop > from)) continue;
      const local = { ...cue, startMs: from - start, durationMs: stop - from };
      // Assign each segment to the chapter containing its onset. Without offsets
      // a crossing cue belongs only to the chapter where it began.
      if (cue.segs?.length && (from > cue.startMs || stop < cue.startMs + cue.durationMs)) {
        local.segs = cue.segs
          .filter(seg => cue.startMs + seg.offsetMs >= from && cue.startMs + seg.offsetMs < stop)
          .map(seg => ({ ...seg, offsetMs: cue.startMs + seg.offsetMs - from }));
        if (!local.segs.length) continue;
        const lead = local.segs[0].offsetMs;
        local.startMs += lead;
        local.durationMs -= lead;
        for (const seg of local.segs) seg.offsetMs -= lead;
        local.text = local.segs.map(seg => seg.text).join(' ');
      } else if (cue.startMs < start) continue;
      result.push(local);
    }
    return result;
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
    playbackSample = null;
  }

  function teardownOnInvalidated() {
    if (contextDead) return;
    contextDead = true;
    if (heartbeatTimer !== null) {
      clearInterval(heartbeatTimer);
      heartbeatTimer = null;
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
    lastLiveCaption = '';
    lastSentKey = '';
    lastSentAtMs = 0;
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
        // After a pause (e.g. desktop app restarted), allow re-attaching cached captions once on resume.
        if (pausedAtMs > 0 && Date.now() - pausedAtMs > 2000) {
          sentCaptionsForVideo = '';
          lastSentKey = '';
        }
        pausedAtMs = 0;
        pushUpdate(true);
      },
      opts,
    );
    video.addEventListener('waiting', () => {
      if (!video.seeking && !video.paused) pushUpdate(true);
    }, opts);
    video.addEventListener('playing', () => pushUpdate(true), opts);
    video.addEventListener('seeked', () => pushUpdate(true, true), opts);
    // Compare against the last published media position, never against the
    // start of the video. Ordinary timeupdates do not wake the desktop app.
    video.addEventListener('timeupdate', () => {
      const sample = playbackSample;
      if (!sample || video.seeking || video.paused || video.ended) return;
      const advancing = video.readyState >= HTMLMediaElement.HAVE_FUTURE_DATA;
      if (advancing !== sample.playing) {
        pushUpdate(true);
        return;
      }
      if (!advancing || video.playbackRate !== sample.rate) return;
      const elapsed = (performance.now() - sample.at) / 1000;
      const drift = video.currentTime - sample.position - elapsed * sample.rate;
      if (elapsed >= 0.25 && Math.abs(drift) > 0.18) pushUpdate(true, true);
    }, opts);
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
      capturedAtMs: Date.now(),
      sampledAt: performance.now(),
      position: isAd ? 0 : video.currentTime || 0,
      duration: isAd ? 0 : video.duration || 0,
      playbackRate,
      isPlaying: !isAd && !video.paused && !video.ended && !video.seeking &&
        video.readyState >= HTMLMediaElement.HAVE_FUTURE_DATA,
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
      lastLiveCaption = '';
      manualTrackIdx = null;
      manualTrackAnchorSec = 0;
      tracklistVideoId = '';
      tracklistInfo = {
        hasTimestamps: false,
        autoEnabled: false,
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

    // Description / chapter / Content ID Tracklist mode activates when:
    // - User explicitly selected a song from the Popup Tracklist panel (`manualTrackIdx !== null`), OR
    // - Auto-detected music mix tracklist (`autoEnabled`) — NEVER blocked by YT CC toggle!
    const hasActiveUserCc = Boolean(
      ccToggleOn ||
        (Array.isArray(cachedCaptions) && cachedCaptions.length > 0 && cachedCcUserEnabled) ||
        liveText,
    );
    const activeTrackMatch =
      !state.isAd && (manualTrackIdx !== null || tracklistInfo.autoEnabled || !hasActiveUserCc)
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
      if (tr.artist) {
        effectiveTitle = formatTrackQueryTitle(tr.label, tracklistInfo.parentVersionTag);
        effectiveArtist = tr.artist;
      } else {
        effectiveTitle = formatTrackQueryTitle(tr.label, tracklistInfo.parentVersionTag);
        effectiveArtist = '';
      }
      effectivePos = activeTrackMatch.relativePos;
      effectiveDur = activeTrackMatch.duration;
      effectiveSite = `List (${tr.idx + 1}/${tracklistInfo.tracks.length})`;
    }

    const trackStart = activeTrackMatch?.track.startSec ?? manualTrackAnchorSec;
    const nextStart = activeTrackMatch && tracklistInfo.tracks[activeTrackMatch.track.idx + 1]?.startSec;
    const captionDuration = nextStart > trackStart ? nextStart - trackStart : effectiveDur;
    const captionKey = useTracklistMode
      ? `${effectiveVideoId}|${trackStart}|${captionDuration}`
      : effectiveVideoId;
    let outgoingCaptions;
    if (!state.isAd && cachedCaptions?.length && sentCaptionsForVideo !== captionKey &&
        sentCaptionsForVideo !== `empty:${captionKey}`) {
      outgoingCaptions = useTracklistMode
        ? trackCaptions(cachedCaptions, trackStart, captionDuration)
        : cachedCaptions;
      // Remember empty chapters too, avoiding a full mix scan on each DOM mutation.
      if (!outgoingCaptions.length) sentCaptionsForVideo = `empty:${captionKey}`;
    }
    const shouldAttachCaptions = Boolean(outgoingCaptions?.length);

    // Attach rich metadata (description, keywords, Content ID, category) ONLY ONCE per video/meta change
    const hasVerifiedMeta = verifiedMeta.videoId === state.videoId;
    const curMetaSig = `${effectiveVideoId}|${effectiveTitle}|${hasVerifiedMeta ? verifiedMeta.description.length : 0}|${hasVerifiedMeta && verifiedMeta.musicAttribution ? verifiedMeta.musicAttribution.track : ''}`;
    const shouldAttachMeta = !useTracklistMode && !state.isAd && curMetaSig !== sentMetaKey;

    // Suppress redundant updates while paused or during an unchanged ad,
    // while still sending lightweight keepalives every KEEPALIVE_MS (< 5200ms watchdog)
    // so live paused/ad sessions never expire or lose Feedback context.
    const nowMs = Date.now();
    const needsKeepalive = !state.isPlaying && (nowMs - lastSentAtMs >= KEEPALIVE_MS);
    const stateKey = `${effectiveVideoId}|${effectiveTitle}|${state.isPlaying}|${state.isAd}|${ccToggleOn}|${state.playbackRate.toFixed(2)}|${Math.floor(effectivePos)}`;
    if (
      !force &&
      !shouldAttachCaptions &&
      !shouldAttachMeta &&
      !liveChanged &&
      !ccToggleChanged &&
      !state.isPlaying &&
      !needsKeepalive &&
      stateKey === lastSentKey
    ) {
      return;
    }
    lastSentKey = stateKey;
    lastSentAtMs = nowMs;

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
      capturedAtMs: state.capturedAtMs,
      ccFetchState: cachedCcFetchState || undefined,
      sourceSite: effectiveSite,
      captions: shouldAttachCaptions ? outgoingCaptions : undefined,
      captionsLang: shouldAttachCaptions ? cachedLang : undefined,
      ccUserEnabled: ccToggleOn || (!useTracklistMode && shouldAttachCaptions && cachedCcUserEnabled),
      ccIsAsr: shouldAttachCaptions ? cachedCcIsAsr : undefined,
      liveCaptionText:
        (useTracklistMode || !cachedCaptions || cachedCcFetchState === 'pot_gated') && (liveChanged || (ccToggleOn && liveText))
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
      videoCategory:
        shouldAttachMeta && hasVerifiedMeta && verifiedMeta.category
          ? verifiedMeta.category
          : undefined,
    };

    playbackSample = state.isAd ? null : {
      position: state.position,
      rate: state.playbackRate,
      playing: state.isPlaying,
      at: state.sampledAt,
    };

    try {
      chrome.runtime.sendMessage({ type: 'FLOAT_LYRIC_UPDATE', payload }, (resp) => {
        if (chrome.runtime.lastError) {
          lastSentKey = '';
          lastSentAtMs = 0;
          return;
        }
        if (state.videoId !== cachedVideoId || !lastSentKey.startsWith(effectiveVideoId + '|')) return;
        const confirmedSameVideo =
          Boolean(resp && resp.ok === true && !resp.ignored) &&
          resp.acceptedVideoId === effectiveVideoId;
        if (!confirmedSameVideo) {
          // Desktop app closed/restarted, tab ignored by multi-tab arbitration, or mismatched ack ->
          // never mark metadata or captions as confirmed; retry cleanly next time this tab wins!
          sentCaptionsForVideo = '';
          sentMetaKey = '';
          lastSentKey = '';
          lastSentAtMs = 0;
          return;
        }
        if (shouldAttachCaptions) {
          sentCaptionsForVideo = captionKey;
        }
        if (shouldAttachMeta) {
          sentMetaKey = curMetaSig;
        }
        // If desktop app identified the song's real language (e.g. "fr") and our cached CC is a
        // wrong-language translation (e.g. "en"), drop the mismatched CC and request the original-language track!
        const prefLang =
          resp && typeof resp.preferredCcLang === 'string'
            ? resp.preferredCcLang.trim().toLowerCase()
            : '';
        if (prefLang && !useTracklistMode && !state.videoId.startsWith('ytm:')) {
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
        const needResendCaptions = Boolean(
          resp.needCaptions &&
            !shouldAttachCaptions &&
            !state.isAd &&
            Array.isArray(cachedCaptions) &&
            cachedCaptions.length > 0 &&
            sentCaptionsForVideo === captionKey,
        );
        const needResendMeta = Boolean(
          resp.needMeta &&
            !shouldAttachMeta &&
            !useTracklistMode &&
            !state.isAd &&
            sentMetaKey === curMetaSig,
        );
        if (needResendCaptions || needResendMeta) {
          if (needResendCaptions) sentCaptionsForVideo = '';
          if (needResendMeta) sentMetaKey = '';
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

  // Runtime messages from background.js / popup.js (Auto-Reconnect & Description Tracklist Picker)
  try {
    chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
      if (contextDead || !msg || !msg.type) return;
      if (msg.type === 'FL_YT_PING_ALIVE') {
        sendResponse({ ok: true, videoId: getVideoId() });
        return false;
      }
      if (msg.type === 'FL_YT_FEEDBACK_SNAPSHOT') {
        const st = readMediaState();
        const isStrict11 = Boolean(st?.videoId && /^[A-Za-z0-9_-]{11}$/.test(st.videoId));
        const isYtmSynth = Boolean(st?.videoId && st.videoId.startsWith('ytm:') && st.title);
        const verifiedRealId =
          isYtmSynth &&
          verifiedMeta.videoId === st.videoId &&
          /^[A-Za-z0-9_-]{11}$/.test(verifiedMeta.realVideoId || '')
            ? verifiedMeta.realVideoId
            : '';
        // Capture raw video position rather than the chapter-relative bridge clock.
        // An ad, loading player or unstable ID must never masquerade as song timing.
        if (!st || st.isAd || (!isStrict11 && !isYtmSynth)) {
          sendResponse({ ok: false, reason: st?.isAd ? 'ad' : 'unavailable' });
          return false;
        }
        const chapter = tracklistVideoId === st.videoId ? findActiveTrackForTime(st.position) : null;
        sendResponse({
          ok: true,
          videoId: isStrict11 ? st.videoId : verifiedRealId || st.videoId,
          realVideoId: isStrict11 ? st.videoId : verifiedRealId,
          bridgeVideoId: st.videoId,
          title: st.title,
          artist: st.artist,
          position: st.position,
          duration: st.duration,
          playbackRate: st.playbackRate,
          isPlaying: st.isPlaying,
          sourceSite: st.sourceSite,
          capturedAtMs: st.capturedAtMs,
          chapterIdx: chapter?.track.idx ?? null,
          chapterPosition: chapter?.relativePos ?? null,
          ccEnabled: isYoutubeCcToggleOn(),
          ccFetchState: cachedVideoId === st.videoId ? cachedCcFetchState : '',
        });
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
        lastSentAtMs = 0;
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
        sendResponse({
          ok: true,
          videoId: st?.videoId || '',
          videoTitle: st?.title || '',
          duration: st?.duration || 0,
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
