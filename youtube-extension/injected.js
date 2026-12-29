// Runs in YouTube MAIN world to capture:
// 1. Authenticated YouTube CC timedtext (json3) distinguishing user-enabled CC vs proactive background CC
// 2. Fresh SPA `ytInitialData` / `ytInitialPlayerResponse` via `yt-page-data-updated`
// 3. Official YouTube Content ID ("Music in this video"), full description, keywords, category & chapters
(function () {
  'use strict';

  // Always tear down any prior MAIN-world instance so extension reloads & 1-click updates
  // hot-upgrade injected.js seamlessly in already-open YouTube tabs without F5!
  if (typeof window.__flYtMainCleanup === 'function') {
    try {
      window.__flYtMainCleanup();
    } catch {
      // Ignore cleanup error from older injected version
    }
  }
  let instanceActive = true;
  window.__flYtMainLoaded = true;
  window.__flYtMainVersion = 3;

  const POST_SOURCE = 'FLOAT_LYRIC_YT_MAIN';
  let resolvedVideoId = '';
  let lastEmitted = null;
  let retryTimer = null;
  let latestSpaData = null; // Fresh ytInitialData updated on SPA navigation (`yt-page-data-updated`)
  let latestSpaPlayerResp = null;

  function toUrlString(input) {
    if (typeof input === 'string') return input;
    if (input instanceof URL) return input.href;
    if (input && typeof input.url === 'string') return input.url;
    return '';
  }

  function parseJson3ToCues(data) {
    if (!data || !Array.isArray(data.events)) return [];
    const cues = [];
    for (const ev of data.events) {
      if (!Array.isArray(ev.segs) || typeof ev.tStartMs !== 'number') continue;
      const segs = [];
      let fullText = '';
      for (const s of ev.segs) {
        if (!s || typeof s.utf8 !== 'string') continue;
        const clean = s.utf8.replace(/\n/g, ' ');
        if (!clean.trim()) continue;
        segs.push({
          text: clean.trim(),
          offsetMs: typeof s.tOffsetMs === 'number' ? s.tOffsetMs : 0,
        });
        fullText += clean;
      }
      fullText = fullText.replace(/\s+/g, ' ').trim();
      if (!fullText) continue;
      cues.push({
        startMs: ev.tStartMs,
        durationMs: typeof ev.dDurationMs === 'number' ? ev.dDurationMs : 2800,
        text: fullText,
        segs,
      });
    }
    return cues;
  }

  // Fallback parser for YouTube `fmt=srv3` (`<p t="..." d="..."><s>...</s></p>`) and legacy `<text start="..." dur="...">`
  function parseXmlTimedtextToCues(xmlStr) {
    if (!xmlStr || !xmlStr.includes('<')) return [];
    try {
      const doc = new DOMParser().parseFromString(xmlStr, 'text/xml');
      const cues = [];
      const pNodes = doc.querySelectorAll('p[t]');
      if (pNodes.length > 0) {
        for (const p of pNodes) {
          const startMs = Number(p.getAttribute('t'));
          if (!Number.isFinite(startMs) || startMs < 0) continue;
          const durMs = Number(p.getAttribute('d')) || 2800;
          const sNodes = p.querySelectorAll('s');
          const segs = [];
          let fullText = '';
          if (sNodes.length > 0) {
            for (const s of sNodes) {
              const raw = (s.textContent || '').replace(/\n/g, ' ');
              if (!raw.trim()) continue;
              const offMs = Number(s.getAttribute('t')) || 0;
              segs.push({ text: raw.trim(), offsetMs: offMs });
              fullText += raw;
            }
          } else {
            fullText = (p.textContent || '').replace(/\n/g, ' ');
          }
          fullText = fullText.replace(/\s+/g, ' ').trim();
          if (!fullText) continue;
          cues.push({ startMs, durationMs: durMs, text: fullText, segs });
        }
        return cues;
      }
      const tNodes = doc.querySelectorAll('text[start]');
      for (const t of tNodes) {
        const startSec = Number(t.getAttribute('start'));
        if (!Number.isFinite(startSec) || startSec < 0) continue;
        const durSec = Number(t.getAttribute('dur')) || 2.8;
        const fullText = (t.textContent || '').replace(/\s+/g, ' ').trim();
        if (!fullText) continue;
        cues.push({
          startMs: Math.round(startSec * 1000),
          durationMs: Math.round(durSec * 1000),
          text: fullText,
          segs: [],
        });
      }
      return cues;
    } catch {
      return [];
    }
  }

  function emitCaptionStatus(videoId, status) {
    if (!videoId) return;
    window.postMessage(
      {
        source: POST_SOURCE,
        type: 'CAPTIONS_STATUS',
        videoId,
        status,
      },
      location.origin,
    );
  }

  function extractLangFromUrl(urlStr) {
    try {
      const u = new URL(urlStr, location.origin);
      return u.searchParams.get('tlang') || u.searchParams.get('lang') || '';
    } catch {
      return '';
    }
  }

  function extractVideoIdFromUrl(urlStr) {
    try {
      const u = new URL(urlStr, location.origin);
      return u.searchParams.get('v') || '';
    } catch {
      return '';
    }
  }

  function urlLooksAsr(urlStr) {
    try {
      const u = new URL(urlStr, location.origin);
      return u.searchParams.get('kind') === 'asr';
    } catch {
      return false;
    }
  }

  function getCurrentVideoId() {
    // Prioritize URL (/shorts/<id> and ?v=<id>) BEFORE DOM player so Shorts opened
    // after a regular watch page never read a stale #movie_player video_id!
    const m = location.pathname.match(/\/shorts\/([a-zA-Z0-9_-]{11})/);
    if (m) return m[1];
    const v = new URLSearchParams(location.search).get('v');
    if (v) return v;
    const playerIds = location.pathname.startsWith('/shorts/')
      ? ['shorts-player', 'movie_player']
      : ['movie_player', 'shorts-player'];
    for (const pid of playerIds) {
      try {
        const player = document.getElementById(pid);
        if (player && typeof player.getVideoData === 'function') {
          const vd = player.getVideoData();
          if (vd && vd.video_id) return vd.video_id;
        }
      } catch {
        // Ignore
      }
    }
    return '';
  }

  function emitCaptions(videoId, lang, cues, userEnabled, isAsr) {
    if (!cues || cues.length === 0) return;
    const targetId = videoId || getCurrentVideoId();
    if (!targetId) return;
    resolvedVideoId = targetId;
    lastEmitted = {
      videoId: targetId,
      lang: lang || '',
      cues,
      userEnabled: Boolean(userEnabled),
      isAsr: Boolean(isAsr),
    };
    window.postMessage(
      {
        source: POST_SOURCE,
        type: 'CAPTIONS',
        videoId: targetId,
        lang: lang || '',
        cues,
        userEnabled: Boolean(userEnabled),
        isAsr: Boolean(isAsr),
      },
      location.origin,
    );
  }

  // 1. Hook window.fetch to transparently clone YouTube's OWN authenticated timedtext json3 calls
  // (Fired whenever the user has CC active on the YouTube player!)
  const origFetch = window.fetch;
  const wrappedFetch = function (...args) {
    const promise = origFetch.apply(this, args);
    if (!instanceActive) return promise;
    const reqUrl = toUrlString(args[0]);
    if (reqUrl.includes('/api/timedtext')) {
      promise
        .then((res) => {
          if (!instanceActive || !res || !res.ok) return;
          const cloned = res.clone();
          cloned
            .text()
            .then((txt) => {
              if (!instanceActive) return;
              const trimmed = (txt || '').trim();
              if (!trimmed) return;
              let cues = [];
              if (trimmed.startsWith('{')) {
                cues = parseJson3ToCues(JSON.parse(trimmed));
              } else if (trimmed.startsWith('<')) {
                cues = parseXmlTimedtextToCues(trimmed);
              }
              if (cues.length > 0) {
                emitCaptions(
                  extractVideoIdFromUrl(reqUrl),
                  extractLangFromUrl(reqUrl),
                  cues,
                  true,
                  urlLooksAsr(reqUrl),
                );
              }
            })
            .catch(() => {});
        })
        .catch(() => {});
    }
    return promise;
  };
  window.fetch = wrappedFetch;

  // 2. Hook XMLHttpRequest for players still requesting timedtext via XHR
  const origOpen = XMLHttpRequest.prototype.open;
  const origSend = XMLHttpRequest.prototype.send;
  const wrappedOpen = function (method, url, ...rest) {
    if (instanceActive) {
      this._flUrl = toUrlString(url);
    }
    return origOpen.call(this, method, url, ...rest);
  };
  const wrappedSend = function (...args) {
    if (instanceActive && this._flUrl && this._flUrl.includes('/api/timedtext')) {
      this.addEventListener('load', () => {
        if (!instanceActive) return;
        try {
          if (
            this.status === 200 &&
            (this.responseType === '' || this.responseType === 'text') &&
            typeof this.responseText === 'string'
          ) {
            const trimmed = this.responseText.trim();
            let cues = [];
            if (trimmed.startsWith('{')) {
              cues = parseJson3ToCues(JSON.parse(trimmed));
            } else if (trimmed.startsWith('<')) {
              cues = parseXmlTimedtextToCues(trimmed);
            }
            if (cues.length > 0) {
              emitCaptions(
                extractVideoIdFromUrl(this._flUrl),
                extractLangFromUrl(this._flUrl),
                cues,
                true,
                urlLooksAsr(this._flUrl),
              );
            }
          }
        } catch {
          // Ignore
        }
      });
    }
    return origSend.apply(this, args);
  };
  XMLHttpRequest.prototype.open = wrappedOpen;
  XMLHttpRequest.prototype.send = wrappedSend;

  // 3. Fresh SPA Data Tracking (`yt-page-data-updated`)
  function getVerifiedPageData(videoId) {
    const candidates = [
      latestSpaData,
      document.querySelector('ytd-watch-flexy')?.data?.response,
      document.querySelector('ytd-app')?.data?.response,
      window.ytInitialData,
    ];
    for (const data of candidates) {
      if (!data || typeof data !== 'object') continue;
      const epId = data?.currentVideoEndpoint?.watchEndpoint?.videoId;
      if (!videoId || !epId || epId === videoId) {
        return data;
      }
    }
    return null;
  }

  function findVerifiedPlayerResponse(videoId) {
    if (latestSpaPlayerResp?.videoDetails?.videoId === videoId) {
      return latestSpaPlayerResp;
    }
    const playerIds = location.pathname.startsWith('/shorts/')
      ? ['shorts-player', 'movie_player']
      : ['movie_player', 'shorts-player'];
    for (const pid of playerIds) {
      try {
        const player = document.getElementById(pid);
        if (player && typeof player.getPlayerResponse === 'function') {
          const resp = player.getPlayerResponse();
          if (resp?.videoDetails?.videoId === videoId) {
            return resp;
          }
        }
      } catch {
        // Ignore
      }
    }
    const initial = window.ytInitialPlayerResponse;
    if (initial?.videoDetails?.videoId === videoId) {
      return initial;
    }
    return null;
  }

  function readTextVal(node) {
    if (!node) return '';
    if (typeof node === 'string') return node.trim();
    if (typeof node.content === 'string') return node.content.trim();
    if (typeof node.simpleText === 'string') return node.simpleText.trim();
    if (Array.isArray(node.runs)) {
      return node.runs
        .map((r) => (r && typeof r.text === 'string' ? r.text : ''))
        .join('')
        .trim();
    }
    return '';
  }

  // Extract official YouTube Content ID ("Music in this video") track(s) from ytInitialData & DOM.
  // Returns an array of `{ track, artist, album }` (1 item for single-song videos, 2..40 for 1h mixes!).
  function extractMusicAttributions(videoId) {
    const out = [];
    const seen = new Set();
    const pushCredit = (track, artist, album) => {
      const t = (track || '').trim();
      const a = (artist || '').trim();
      const alb = (album || '').trim();
      if (!t || t.length < 1 || t.length > 140) return;
      const key = `${t.toLowerCase()}|${a.toLowerCase()}`;
      if (seen.has(key)) return;
      seen.add(key);
      out.push({ track: t, artist: a, album: alb });
    };

    const data = getVerifiedPageData(videoId);
    if (data) {
      const walk = (node, inMusicContext, depth) => {
        if (!node || typeof node !== 'object' || depth > 18 || out.length >= 40) return;
        if (Array.isArray(node)) {
          for (const item of node) walk(item, inMusicContext, depth + 1);
          return;
        }

        // Case A: Modern YouTube `videoAttributeViewModel` inside music card/section
        if (node.videoAttributeViewModel && typeof node.videoAttributeViewModel === 'object') {
          const vm = node.videoAttributeViewModel;
          const imgStyle = String(vm.imageStyle || '');
          const looksMusic =
            inMusicContext ||
            imgStyle.includes('SQUARE') ||
            Boolean(vm.secondarySubtitle);
          if (looksMusic) {
            const title = readTextVal(vm.title);
            const subtitle = readTextVal(vm.subtitle);
            const album = readTextVal(vm.secondarySubtitle);
            if (title && subtitle) {
              pushCredit(title, subtitle, album);
            }
          }
        }

        // Case B: `carouselLockupRenderer` (Music section cards)
        if (node.carouselLockupRenderer && typeof node.carouselLockupRenderer === 'object') {
          const cl = node.carouselLockupRenderer;
          let track = readTextVal(cl.videoLockup?.compactVideoRenderer?.title);
          let artist = '';
          let album = '';
          if (Array.isArray(cl.infoRows)) {
            for (const r of cl.infoRows) {
              const ir = r?.infoRowRenderer;
              if (!ir) continue;
              const lbl = readTextVal(ir.title).toLowerCase();
              const val = readTextVal(ir.defaultMetadata) || readTextVal(ir.expandedMetadata);
              if (!val) continue;
              if (/^(song|bài hát|bài nhạc|track|曲|歌曲|곡)$/.test(lbl) && !track) track = val;
              else if (/^(artist|nghệ sĩ|ca sĩ|アーティスト|歌手|아티스트)$/.test(lbl) && !artist)
                artist = val;
              else if (/^(album|đĩa nhạc|アルバム|专辑|앨범)$/.test(lbl) && !album) album = val;
            }
          }
          if (track) pushCredit(track, artist, album);
        }

        // Case C: Legacy `metadataRowContainerRenderer.rows`
        if (Array.isArray(node.rows) && node.rows.length > 0 && node.rows[0]?.metadataRowRenderer) {
          let curTrack = '';
          let curArtist = '';
          let curAlbum = '';
          const flush = () => {
            if (curTrack) pushCredit(curTrack, curArtist, curAlbum);
            curTrack = '';
            curArtist = '';
            curAlbum = '';
          };
          for (const row of node.rows) {
            const mr = row?.metadataRowRenderer;
            if (!mr) continue;
            const lbl = readTextVal(mr.title).toLowerCase();
            const val = Array.isArray(mr.contents)
              ? mr.contents.map(readTextVal).filter(Boolean).join(', ')
              : '';
            if (!val) continue;
            if (/^(song|bài hát|bài nhạc|track|曲|歌曲|곡)$/.test(lbl)) {
              if (curTrack) flush();
              curTrack = val;
            } else if (/^(artist|nghệ sĩ|ca sĩ|アーティスト|歌手|아티스트)$/.test(lbl)) {
              curArtist = val;
            } else if (/^(album|đĩa nhạc|アルバム|专辑|앨범)$/.test(lbl)) {
              curAlbum = val;
            }
          }
          flush();
        }

        // Traverse relevant subtrees only (keeps walk ultra-fast!)
        for (const [k, v] of Object.entries(node)) {
          if (!v || typeof v !== 'object') continue;
          const nextCtx =
            inMusicContext ||
            k === 'videoDescriptionMusicSectionRenderer' ||
            k === 'horizontalCardListRenderer' ||
            k === 'structuredDescriptionContentRenderer';
          if (
            depth < 4 ||
            nextCtx ||
            k === 'engagementPanels' ||
            k === 'engagementPanelSectionListRenderer' ||
            k === 'content' ||
            k === 'contents' ||
            k === 'items' ||
            k === 'cards' ||
            k === 'twoColumnWatchNextResults' ||
            k === 'results' ||
            k === 'videoSecondaryInfoRenderer' ||
            k === 'metadataRowContainer' ||
            k === 'metadataRowContainerRenderer' ||
            k === 'panelIdentifier' ||
            k === 'carouselItems'
          ) {
            walk(v, nextCtx, depth + 1);
          }
        }
      };

      walk(data, false, 0);
    }

    // Case D: DOM fallback if structured description music cards are mounted
    if (out.length === 0) {
      try {
        const cards = document.querySelectorAll(
          'ytd-video-description-music-section-renderer yt-video-attribute-view-model, #structured-description yt-video-attribute-view-model',
        );
        for (const card of cards) {
          const titleEl = card.querySelector('.yt-video-attribute-view-model__title, h1, h3');
          const subEl = card.querySelector('.yt-video-attribute-view-model__subtitle');
          const secEl = card.querySelector('.yt-video-attribute-view-model__secondary-subtitle');
          const t = (titleEl?.textContent || '').trim();
          const a = (subEl?.textContent || '').trim();
          const alb = (secEl?.textContent || '').trim();
          if (t && a) pushCredit(t, a, alb);
        }
      } catch {
        // Ignore DOM errors
      }
    }

    return out;
  }

  function extractChaptersFromData(videoId) {
    try {
      const data = getVerifiedPageData(videoId);
      if (!data) return [];
      const markersMap =
        data?.playerOverlays?.playerOverlayRenderer?.decoratedPlayerBarRenderer
          ?.decoratedPlayerBarRenderer?.playerBar?.multiMarkersPlayerBarRenderer?.markersMap;
      if (!Array.isArray(markersMap)) return [];
      for (const entry of markersMap) {
        const chapters = entry?.value?.chapters;
        if (!Array.isArray(chapters) || chapters.length < 2) continue;
        const out = [];
        for (const ch of chapters) {
          const r = ch?.chapterRenderer;
          if (!r) continue;
          const title = readTextVal(r.title);
          const startMs = Number(r.timeRangeStartMillis);
          if (title && Number.isFinite(startMs) && startMs >= 0) {
            out.push({ startSec: startMs / 1000, rawText: title });
          }
        }
        if (out.length >= 2) return out;
      }
    } catch {
      // Ignore
    }
    return [];
  }

  function emitVideoMeta(videoId, resp) {
    if (!videoId || !resp?.videoDetails) return;
    const vd = resp.videoDetails;
    if (vd.videoId && vd.videoId !== videoId) return;
    const description = typeof vd.shortDescription === 'string' ? vd.shortDescription : '';
    const keywords = Array.isArray(vd.keywords)
      ? vd.keywords
          .filter((k) => typeof k === 'string' && k.trim().length > 0)
          .slice(0, 30)
      : [];
    const category =
      resp?.microformat?.playerMicroformatRenderer?.category || '';
    const chapters = extractChaptersFromData(videoId);
    const musicAttributions = extractMusicAttributions(videoId);
    const musicAttribution =
      musicAttributions.length === 1 ? musicAttributions[0] : null;
    let thumbnailUrl = '';
    const thumbs = vd.thumbnail?.thumbnails;
    if (Array.isArray(thumbs) && thumbs.length > 0) {
      const sorted = thumbs
        .filter((t) => t && typeof t.url === 'string' && t.url.startsWith('https://'))
        .slice()
        .sort((a, b) => (Number(a.width) || 0) - (Number(b.width) || 0));
      const ideal = sorted.filter((t) => (Number(t.width) || 0) <= 1280).pop();
      thumbnailUrl = (ideal || sorted[sorted.length - 1])?.url || '';
    }
    if (!thumbnailUrl && /^[a-zA-Z0-9_-]{11}$/.test(videoId)) {
      thumbnailUrl = `https://i.ytimg.com/vi/${videoId}/hqdefault.jpg`;
    }

    window.postMessage(
      {
        source: POST_SOURCE,
        type: 'VIDEO_META',
        videoId,
        title: vd.title || '',
        author: vd.author || '',
        lengthSeconds: Number(vd.lengthSeconds) || 0,
        description,
        keywords,
        category,
        chapters,
        musicAttribution,
        musicAttributions,
        thumbnailUrl,
      },
      location.origin,
    );
  }

  // Detects the video's original spoken/singing audio language (e.g. "fr", "ja", "ko", "vi", "en")
  // from YouTube's streaming audioTrack metadata or its auto-ASR track's languageCode!
  function detectOriginalAudioLang(resp) {
    try {
      const fmts = [
        ...(resp?.streamingData?.adaptiveFormats || []),
        ...(resp?.streamingData?.formats || []),
      ];
      let fallbackAudioLang = '';
      for (const f of fmts) {
        const id = f?.audioTrack?.id;
        if (typeof id === 'string' && id.trim()) {
          const code = id.split('.')[0].split('-')[0].toLowerCase();
          if (/^[a-z]{2,3}$/.test(code)) {
            if (f.audioTrack.audioIsDefault) return code;
            if (!fallbackAudioLang) fallbackAudioLang = code;
          }
        }
      }
      if (fallbackAudioLang) return fallbackAudioLang;

      // YouTube's auto-ASR track (`kind === 'asr'`) always carries the original audio's languageCode!
      const tracks = resp?.captions?.playerCaptionsTracklistRenderer?.captionTracks;
      if (Array.isArray(tracks)) {
        const asr = tracks.find((t) => t.kind === 'asr' && t.languageCode);
        if (asr) {
          return String(asr.languageCode).split('-')[0].toLowerCase();
        }
      }
    } catch {
      // Ignore
    }
    return '';
  }

  function langMatchesPrefix(langCode, targetPrefix) {
    if (!langCode || !targetPrefix) return false;
    const normCode = String(langCode).toLowerCase().split(/[-_]/)[0];
    const normTarget = String(targetPrefix).toLowerCase().split(/[-_]/)[0];
    return normCode === normTarget;
  }

  // Pick a background caption track respecting the song's ORIGINAL language:
  // - For music videos: prefer original-language Manual CC first, then original-language Auto-ASR
  //   (strictly used by desktop app as a hidden audio-locked timestamp/verification reference — NEVER displayed as raw ASR text!).
  // - For non-music spoken videos: prefer vi -> en -> first track.
  function pickProactiveTrack(tracks, isMusicVideo, preferredLang = '', originalAudioLang = '') {
    if (!Array.isArray(tracks) || tracks.length === 0) return null;
    const manual = tracks.filter((t) => t.kind !== 'asr');
    const asr = tracks.filter((t) => t.kind === 'asr');

    // 1. Explicit language requested by AI / desktop app (e.g. "fr" for a French song)
    if (preferredLang) {
      const exactManual = manual.find((t) => langMatchesPrefix(t.languageCode, preferredLang));
      if (exactManual) return exactManual;
      const exactAsr = asr.find((t) => langMatchesPrefix(t.languageCode, preferredLang));
      if (exactAsr) return exactAsr;
      // On a music video, NEVER substitute a wrong-language translation (e.g. EN instead of FR)!
      if (isMusicVideo) return null;
    }

    // 2. Music video: match the video's detected original audio language FIRST (Manual CC -> Auto-ASR!)
    if (isMusicVideo) {
      if (originalAudioLang) {
        const origManual = manual.find((t) => langMatchesPrefix(t.languageCode, originalAudioLang));
        if (origManual) return origManual;
        const origAsr = asr.find((t) => langMatchesPrefix(t.languageCode, originalAudioLang));
        if (origAsr) return origAsr;
        return null;
      }
      if (manual.length > 0) return manual[0];
      if (asr.length > 0) return asr[0];
      return null;
    }

    // 3. Non-music spoken video (talks / tutorials): prefer vi -> en -> original -> first
    const pool = manual.length > 0 ? manual : tracks;
    const vi = pool.find((t) => /^vi\b/i.test(t.languageCode || ''));
    if (vi) return vi;
    const en = pool.find((t) => /^en\b/i.test(t.languageCode || ''));
    if (en) return en;
    return pool[0];
  }

  function withTimedtextFmt(baseUrl, fmt) {
    if (!baseUrl) return '';
    if (/([?&])fmt=[^&]*/.test(baseUrl)) {
      return baseUrl.replace(/([?&])fmt=[^&]*/, `$1fmt=${fmt}`);
    }
    return `${baseUrl}${baseUrl.includes('?') ? '&' : '?'}fmt=${fmt}`;
  }

  async function fetchSpecificCaptionTrack(videoId, chosen) {
    if (!chosen || !chosen.baseUrl) return false;
    try {
      // 1. Prefer json3 (carries per-word tOffsetMs timestamps!)
      const jsonUrl = withTimedtextFmt(chosen.baseUrl, 'json3');
      const res = await origFetch.call(window, jsonUrl, { credentials: 'include' });
      if (res.ok) {
        const txt = await res.text();
        if (txt && txt.trim().startsWith('{')) {
          const cues = parseJson3ToCues(JSON.parse(txt));
          if (cues.length > 0 && getCurrentVideoId() === videoId) {
            emitCaptionStatus(videoId, 'ok');
            emitCaptions(
              videoId,
              chosen.languageCode || '',
              cues,
              false,
              chosen.kind === 'asr',
            );
            return true;
          }
        }
      }

      // 2. Fallback to standard srv3 XML if json3 returned empty
      const srv3Url = withTimedtextFmt(chosen.baseUrl, 'srv3');
      const resXml = await origFetch.call(window, srv3Url, { credentials: 'include' });
      if (resXml.ok) {
        const xmlTxt = await resXml.text();
        const cues = parseXmlTimedtextToCues(xmlTxt);
        if (cues.length > 0 && getCurrentVideoId() === videoId) {
          emitCaptionStatus(videoId, 'ok');
          emitCaptions(
            videoId,
            chosen.languageCode || '',
            cues,
            false,
            chosen.kind === 'asr',
          );
          return true;
        }
      }
      if (getCurrentVideoId() === videoId) {
        emitCaptionStatus(videoId, 'pot_gated');
      }
    } catch {
      if (getCurrentVideoId() === videoId) {
        emitCaptionStatus(videoId, 'pot_gated');
      }
    }
    return false;
  }

  async function tryFetchPlayerCaptionTrack(videoId, attempt = 0, preferredLang = '') {
    if (!videoId) return;

    const resp = findVerifiedPlayerResponse(videoId);
    if (!resp) {
      if (attempt < 5) {
        const delays = [350, 750, 1300, 2000, 2800];
        clearTimeout(retryTimer);
        retryTimer = setTimeout(() => {
          if (getCurrentVideoId() === videoId) {
            void tryFetchPlayerCaptionTrack(videoId, attempt + 1, preferredLang);
          }
        }, delays[attempt]);
      }
      return;
    }

    // Always emit full verified metadata (description, keywords, Content ID, chapters, category)!
    emitVideoMeta(videoId, resp);

    if (!preferredLang && videoId === resolvedVideoId) return;

    const category = resp?.microformat?.playerMicroformatRenderer?.category || '';
    const musicAttributions = extractMusicAttributions(videoId);
    const isMusicVideo =
      category.toLowerCase() === 'music' ||
      musicAttributions.length > 0 ||
      location.hostname === 'music.youtube.com';

    const originalAudioLang = detectOriginalAudioLang(resp);
    const tracks = resp?.captions?.playerCaptionsTracklistRenderer?.captionTracks;
    const chosen = pickProactiveTrack(tracks, isMusicVideo, preferredLang, originalAudioLang);
    if (!chosen || !chosen.baseUrl) {
      if (!preferredLang) {
        resolvedVideoId = videoId;
        emitCaptionStatus(videoId, 'none');
      }
      return;
    }

    await fetchSpecificCaptionTrack(videoId, chosen);
  }

  // Listen for YouTube's native SPA data update event so `ytInitialData` is ALWAYS fresh!
  function onPageDataUpdated(ev) {
    try {
      const pd = ev?.detail?.pageData;
      if (pd?.response) latestSpaData = pd.response;
      if (pd?.playerResponse) latestSpaPlayerResp = pd.playerResponse;
      const curId = getCurrentVideoId();
      if (!curId) return;
      const resp = findVerifiedPlayerResponse(curId);
      if (resp) {
        emitVideoMeta(curId, resp);
      }
    } catch {
      // Ignore
    }
  }
  document.addEventListener('yt-page-data-updated', onPageDataUpdated);

  function onContentMessage(ev) {
    if (ev.source !== window || ev.origin !== location.origin) return;
    if (!ev.data || ev.data.source !== 'FLOAT_LYRIC_YT_CONTENT') return;
    if (ev.data.type === 'REQUEST_CAPTIONS') {
      const reqId = ev.data.videoId || getCurrentVideoId();
      if (!reqId) return;
      const resp = findVerifiedPlayerResponse(reqId);
      if (resp) {
        emitVideoMeta(reqId, resp);
      }
      if (lastEmitted && lastEmitted.videoId === reqId && lastEmitted.cues.length > 0) {
        emitCaptions(
          lastEmitted.videoId,
          lastEmitted.lang,
          lastEmitted.cues,
          lastEmitted.userEnabled,
          lastEmitted.isAsr,
        );
        return;
      }
      if (reqId !== resolvedVideoId || !resp) {
        clearTimeout(retryTimer);
        void tryFetchPlayerCaptionTrack(reqId, 0, '');
      }
    } else if (ev.data.type === 'REQUEST_CC_LANG') {
      const reqId = ev.data.videoId || getCurrentVideoId();
      const lang = String(ev.data.lang || '').trim().toLowerCase();
      if (!reqId || !lang) return;
      // Drop mismatched cached captions immediately so wrong-language CC can never be re-emitted
      if (
        lastEmitted &&
        lastEmitted.videoId === reqId &&
        !langMatchesPrefix(lastEmitted.lang, lang)
      ) {
        lastEmitted = null;
      }
      void tryFetchPlayerCaptionTrack(reqId, 0, lang);
    }
  }
  window.addEventListener('message', onContentMessage);

  // Allow seamless MAIN-world hot-upgrade on extension reload/1-click update without F5!
  // Only restore window.fetch/XHR when still pointing at our exact wrapper so third-party hooks are never clobbered.
  window.__flYtMainCleanup = () => {
    instanceActive = false;
    clearTimeout(retryTimer);
    document.removeEventListener('yt-page-data-updated', onPageDataUpdated);
    window.removeEventListener('message', onContentMessage);
    if (window.fetch === wrappedFetch) window.fetch = origFetch;
    if (XMLHttpRequest.prototype.open === wrappedOpen) XMLHttpRequest.prototype.open = origOpen;
    if (XMLHttpRequest.prototype.send === wrappedSend) XMLHttpRequest.prototype.send = origSend;
    window.__flYtMainLoaded = false;
  };
})();
