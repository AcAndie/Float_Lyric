// Runs in YouTube MAIN world to capture authenticated YouTube CC timedtext (json3) tracks
// without triggering bot/POT token rejections, with SPA-navigation safety checks.
(function () {
  'use strict';

  if (window.__flYtMainLoaded) return;
  window.__flYtMainLoaded = true;

  const POST_SOURCE = 'FLOAT_LYRIC_YT_MAIN';
  let resolvedVideoId = '';
  let lastEmitted = null;
  let retryTimer = null;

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

  function getCurrentVideoId() {
    try {
      const player = document.getElementById('movie_player');
      if (player && typeof player.getVideoData === 'function') {
        const vd = player.getVideoData();
        if (vd && vd.video_id) return vd.video_id;
      }
    } catch {
      // Ignore
    }
    const v = new URLSearchParams(location.search).get('v');
    if (v) return v;
    const m = location.pathname.match(/\/shorts\/([a-zA-Z0-9_-]{11})/);
    return m ? m[1] : '';
  }

  function emitCaptions(videoId, lang, cues) {
    if (!cues || cues.length === 0) return;
    const targetId = videoId || getCurrentVideoId();
    if (!targetId) return;
    resolvedVideoId = targetId;
    lastEmitted = { videoId: targetId, lang: lang || '', cues };
    window.postMessage(
      {
        source: POST_SOURCE,
        type: 'CAPTIONS',
        videoId: targetId,
        lang: lang || '',
        cues,
      },
      location.origin,
    );
  }

  // 1. Hook window.fetch to transparently clone YouTube's OWN authenticated timedtext json3 calls
  const origFetch = window.fetch;
  window.fetch = function (...args) {
    const reqUrl = toUrlString(args[0]);
    const promise = origFetch.apply(this, args);
    if (reqUrl.includes('/api/timedtext')) {
      promise
        .then((res) => {
          if (!res || !res.ok) return;
          const cloned = res.clone();
          cloned
            .text()
            .then((txt) => {
              if (!txt || !txt.trim().startsWith('{')) return;
              const json = JSON.parse(txt);
              const cues = parseJson3ToCues(json);
              if (cues.length > 0) {
                emitCaptions(extractVideoIdFromUrl(reqUrl), extractLangFromUrl(reqUrl), cues);
              }
            })
            .catch(() => {});
        })
        .catch(() => {});
    }
    return promise;
  };

  // 2. Hook XMLHttpRequest for players still requesting timedtext via XHR
  const origOpen = XMLHttpRequest.prototype.open;
  const origSend = XMLHttpRequest.prototype.send;
  XMLHttpRequest.prototype.open = function (method, url, ...rest) {
    this._flUrl = toUrlString(url);
    return origOpen.call(this, method, url, ...rest);
  };
  XMLHttpRequest.prototype.send = function (...args) {
    if (this._flUrl && this._flUrl.includes('/api/timedtext')) {
      this.addEventListener('load', () => {
        try {
          if (
            this.status === 200 &&
            typeof this.responseText === 'string' &&
            this.responseText.trim().startsWith('{')
          ) {
            const cues = parseJson3ToCues(JSON.parse(this.responseText));
            if (cues.length > 0) {
              emitCaptions(extractVideoIdFromUrl(this._flUrl), extractLangFromUrl(this._flUrl), cues);
            }
          }
        } catch {
          // Ignore
        }
      });
    }
    return origSend.apply(this, args);
  };

  // 3. Proactive captionTracks reader with strict videoId verification + SPA retry
  function pickBestTrack(tracks) {
    if (!Array.isArray(tracks) || tracks.length === 0) return null;
    const manual = tracks.filter((t) => t.kind !== 'asr');
    const pool = manual.length > 0 ? manual : tracks;
    const vi = pool.find((t) => /^vi\b/i.test(t.languageCode || ''));
    if (vi) return vi;
    const en = pool.find((t) => /^en\b/i.test(t.languageCode || ''));
    if (en) return en;
    return pool[0];
  }

  function findVerifiedPlayerResponse(videoId) {
    try {
      const player = document.getElementById('movie_player');
      if (player && typeof player.getPlayerResponse === 'function') {
        const resp = player.getPlayerResponse();
        if (resp?.videoDetails?.videoId === videoId) {
          return resp;
        }
      }
    } catch {
      // Ignore
    }
    const initial = window.ytInitialPlayerResponse;
    if (initial?.videoDetails?.videoId === videoId) {
      return initial;
    }
    return null;
  }

  function extractChaptersFromInitialData(videoId) {
    try {
      const data = window.ytInitialData;
      if (!data) return [];
      // Verify ytInitialData matches current videoId if present
      const currentEndpointId = data?.currentVideoEndpoint?.watchEndpoint?.videoId;
      if (videoId && currentEndpointId && currentEndpointId !== videoId) {
        return [];
      }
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
          const title =
            r.title?.simpleText ||
            (Array.isArray(r.title?.runs) ? r.title.runs.map((x) => x.text || '').join('') : '');
          const startMs = Number(r.timeRangeStartMillis);
          if (title.trim() && Number.isFinite(startMs) && startMs >= 0) {
            out.push({ startSec: startMs / 1000, rawText: title.trim() });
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
    const chapters = extractChaptersFromInitialData(videoId);
    window.postMessage(
      {
        source: POST_SOURCE,
        type: 'VIDEO_META',
        videoId,
        title: vd.title || '',
        author: vd.author || '',
        lengthSeconds: Number(vd.lengthSeconds) || 0,
        description,
        chapters,
      },
      location.origin,
    );
  }

  async function tryFetchPlayerCaptionTrack(videoId, attempt = 0) {
    if (!videoId) return;

    const resp = findVerifiedPlayerResponse(videoId);
    if (!resp) {
      // Player hasn't switched its response to the new SPA video yet — retry cleanly!
      if (attempt < 4) {
        const delays = [450, 900, 1500, 2200];
        clearTimeout(retryTimer);
        retryTimer = setTimeout(() => {
          if (getCurrentVideoId() === videoId) {
            void tryFetchPlayerCaptionTrack(videoId, attempt + 1);
          }
        }, delays[attempt]);
      }
      return;
    }

    // Always emit full untruncated description & chapters for music tracklist parsing!
    emitVideoMeta(videoId, resp);

    if (videoId === resolvedVideoId) return;

    const tracks = resp?.captions?.playerCaptionsTracklistRenderer?.captionTracks;
    const chosen = pickBestTrack(tracks);
    if (!chosen || !chosen.baseUrl) {
      // Verified response for this exact videoId truly has no captionTracks
      resolvedVideoId = videoId;
      return;
    }

    try {
      const url = chosen.baseUrl.includes('fmt=')
        ? chosen.baseUrl.replace(/fmt=[^&]+/, 'fmt=json3')
        : `${chosen.baseUrl}&fmt=json3`;

      const res = await origFetch.call(window, url, { credentials: 'include' });
      if (!res.ok) return;
      const txt = await res.text();
      if (!txt || !txt.trim().startsWith('{')) return;
      const cues = parseJson3ToCues(JSON.parse(txt));
      if (cues.length > 0 && getCurrentVideoId() === videoId) {
        emitCaptions(videoId, chosen.languageCode || '', cues);
      }
    } catch {
      // Ignore if POT-gated; hooked fetch/XHR or live DOM observer will catch it when CC is toggled
    }
  }

  window.addEventListener('message', (ev) => {
    if (ev.source !== window || ev.origin !== location.origin) return;
    if (!ev.data || ev.data.source !== 'FLOAT_LYRIC_YT_CONTENT') return;
    if (ev.data.type === 'REQUEST_CAPTIONS') {
      const reqId = ev.data.videoId || getCurrentVideoId();
      if (!reqId) return;
      const resp = findVerifiedPlayerResponse(reqId);
      if (resp) {
        emitVideoMeta(reqId, resp);
      }
      // If user navigated to YouTube Home and Back to the exact same video, re-emit cached cues immediately!
      if (lastEmitted && lastEmitted.videoId === reqId && lastEmitted.cues.length > 0) {
        emitCaptions(lastEmitted.videoId, lastEmitted.lang, lastEmitted.cues);
        return;
      }
      if (reqId !== resolvedVideoId || !resp) {
        clearTimeout(retryTimer);
        void tryFetchPlayerCaptionTrack(reqId, 0);
      }
    }
  });
})();
