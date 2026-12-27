// Runs in YouTube MAIN world to capture authenticated YouTube CC timedtext (json3) tracks
// without triggering bot/POT token rejections.
(function () {
  'use strict';

  const POST_SOURCE = 'FLOAT_LYRIC_YT_MAIN';
  let lastExtractedVideoId = '';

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

  function emitCaptions(videoId, lang, cues) {
    if (!cues || cues.length === 0) return;
    window.postMessage(
      {
        source: POST_SOURCE,
        type: 'CAPTIONS',
        videoId: videoId || getCurrentVideoId(),
        lang: lang || '',
        cues,
      },
      '*',
    );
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
    return new URLSearchParams(location.search).get('v') || '';
  }

  // 1. Hook window.fetch to transparently clone YouTube's OWN authenticated timedtext json3 calls
  const origFetch = window.fetch;
  window.fetch = function (...args) {
    const reqUrl = typeof args[0] === 'string' ? args[0] : args[0]?.url || '';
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
    this._flUrl = typeof url === 'string' ? url : '';
    return origOpen.call(this, method, url, ...rest);
  };
  XMLHttpRequest.prototype.send = function (...args) {
    if (this._flUrl && this._flUrl.includes('/api/timedtext')) {
      this.addEventListener('load', () => {
        try {
          if (this.status === 200 && typeof this.responseText === 'string' && this.responseText.trim().startsWith('{')) {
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

  // 3. Proactive captionTracks reader when a video starts (works even if user hasn't turned on CC)
  function pickBestTrack(tracks) {
    if (!Array.isArray(tracks) || tracks.length === 0) return null;
    // Prefer manual subtitles (kind !== 'asr') over auto-generated
    const manual = tracks.filter((t) => t.kind !== 'asr');
    const pool = manual.length > 0 ? manual : tracks;
    const vi = pool.find((t) => /^vi\b/i.test(t.languageCode || ''));
    if (vi) return vi;
    const en = pool.find((t) => /^en\b/i.test(t.languageCode || ''));
    if (en) return en;
    return pool[0];
  }

  async function tryFetchPlayerCaptionTrack(videoId) {
    if (!videoId || videoId === lastExtractedVideoId) return;
    try {
      const player = document.getElementById('movie_player');
      const resp =
        (player && typeof player.getPlayerResponse === 'function' && player.getPlayerResponse()) ||
        window.ytInitialPlayerResponse;
      const tracks = resp?.captions?.playerCaptionsTracklistRenderer?.captionTracks;
      const chosen = pickBestTrack(tracks);
      if (!chosen || !chosen.baseUrl) return;

      lastExtractedVideoId = videoId;
      const url = chosen.baseUrl.includes('fmt=')
        ? chosen.baseUrl.replace(/fmt=[^&]+/, 'fmt=json3')
        : `${chosen.baseUrl}&fmt=json3`;

      const res = await origFetch.call(window, url, { credentials: 'include' });
      if (!res.ok) return;
      const txt = await res.text();
      if (!txt || !txt.trim().startsWith('{')) return;
      const cues = parseJson3ToCues(JSON.parse(txt));
      if (cues.length > 0) {
        emitCaptions(videoId, chosen.languageCode || '', cues);
      }
    } catch {
      // Ignore if POT-gated; hooked fetch/XHR or live DOM observer will catch it when CC is toggled
    }
  }

  window.addEventListener('message', (ev) => {
    if (ev.source !== window || !ev.data || ev.data.source !== 'FLOAT_LYRIC_YT_CONTENT') return;
    if (ev.data.type === 'REQUEST_CAPTIONS') {
      void tryFetchPlayerCaptionTrack(ev.data.videoId || getCurrentVideoId());
    }
  });
})();
