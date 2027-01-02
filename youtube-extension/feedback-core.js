/* Shared, pure feedback snapshot helpers. Never persist raw bridge responses. */
(function (root) {
  'use strict';
  const PREFIX = 'fl.feedback.v1.';
  const MAX_REPORTS = 100;
  const CATEGORIES = ['Sai lời / sai bài', 'Không có lời / mất câu', 'Lời chậm', 'Lời nhanh',
    'Remix / speedup / lặp', 'Nhịp từ / nhấn nhá', 'Giao diện / hiệu năng', 'Hoạt động tốt', 'Khác'];
  const clean = (value, max = 300) => typeof value === 'string' ? value.replace(/[\x00-\x1f\x7f]/g, ' ').trim().slice(0, max) : '';
  const number = value => typeof value === 'number' && Number.isFinite(value) && value >= 0 ? value : null;
  const signed = value => typeof value === 'number' && Number.isFinite(value) ? value : null;
  const bool = value => typeof value === 'boolean' ? value : null;
  const videoId = value => typeof value === 'string' && /^[A-Za-z0-9_-]{11}$/.test(value) ? value : '';

  function youtubeIdentity(url) {
    try {
      const u = new URL(url);
      if (u.protocol !== 'https:' || !['www.youtube.com','music.youtube.com','youtube.com'].includes(u.hostname)) return null;
      const id = videoId(u.pathname === '/watch' ? u.searchParams.get('v') : u.pathname.match(/^\/shorts\/([\w-]+)\/?$/)?.[1]);
      // Non-video YouTube pages (Home, /results, /feed) have no video; never block SMTC (Spotify) capture!
      // On music.youtube.com, the persistent bottom player can play even on Home/Playlist URLs without ?v=.
      if (!id && u.hostname !== 'music.youtube.com') return null;
      return { videoId: id, site: u.hostname };
    } catch { return null; }
  }

  function makeLink(id, seconds, site = 'www.youtube.com') {
    const safe = videoId(id);
    if (!safe) return '';
    const host = site === 'music.youtube.com' ? site : 'www.youtube.com';
    return `https://${host}/watch?v=${safe}${number(seconds) !== null ? `&t=${Math.floor(seconds)}s` : ''}`;
  }

  function time(value) {
    if (number(value) === null) return 'không xác định';
    const s = Math.floor(value);
    const min = Math.floor(s / 60);
    return `${Math.floor(min / 60) ? `${Math.floor(min / 60)}:` : ''}${String(min % 60).padStart(2,'0')}:${String(s % 60).padStart(2,'0')} (${value.toFixed(2)}s)`;
  }

  function capture({ id, now, tab, player, app, extensionVersion }) {
    const ytRaw = youtubeIdentity(tab?.url);
    const isYtmNoParam = Boolean(ytRaw && !ytRaw.videoId && ytRaw.site === 'music.youtube.com');
    const ytmRealId = isYtmNoParam ? videoId(player?.realVideoId || player?.videoId) : '';
    const ytmBridgeId = isYtmNoParam
      ? (typeof player?.bridgeVideoId === 'string' && player.bridgeVideoId.startsWith('ytm:')
        ? clean(player.bridgeVideoId, 200)
        : (typeof player?.videoId === 'string' && player.videoId.startsWith('ytm:')
          ? clean(player.videoId, 200)
          : ''))
      : '';
    // On YTM pages without ?v=, only treat the tab as a YouTube video when the bottom player is actually active;
    // otherwise treat as a non-video tab so SMTC players (e.g. Spotify) capture cleanly without mixing.
    const yt = isYtmNoParam
      ? (player?.ok && number(player.position) !== null && (ytmRealId || ytmBridgeId)
        ? { videoId: ytmRealId, bridgeVideoId: ytmBridgeId || ytmRealId, site: ytRaw.site }
        : null)
      : ytRaw;

    // Verify the page ID and player ID agree; never use URL's `t` parameter as live time.
    const playerOk = Boolean(
      yt &&
      player?.ok &&
      number(player.position) !== null &&
      (isYtmNoParam ? Boolean(ytmRealId || ytmBridgeId) : player.videoId === yt.videoId)
    );
    const browser = yt ? {
      videoId: yt.videoId, site: yt.site, title: playerOk ? clean(player.title) : '',
      artist: playerOk ? clean(player.artist) : '',
      position: playerOk ? number(player.position) : null,
      duration: playerOk ? number(player.duration) : null,
      playbackRate: playerOk ? number(player.playbackRate) : null,
      isPlaying: playerOk ? bool(player.isPlaying) : null,
      ccEnabled: playerOk ? bool(player.ccEnabled) : null,
      ccFetchState: playerOk ? clean(player.ccFetchState) : '',
      chapterIdx: playerOk ? number(player.chapterIdx) : null,
      chapterPosition: playerOk ? number(player.chapterPosition) : null,
      capturedAtMs: playerOk ? number(player.capturedAtMs) : null,
    } : null;
    const ctx = app?.feedbackContext;
    let reason = 'App chưa kết nối hoặc chưa hỗ trợ chụp thông tin có xác minh.';
    let native = null;
    let matched = false;
    if (app?.ok && ctx && !app.showcaseActive) {
      if (yt) {
        const rawId = browser?.videoId;
        const bridgeId = yt.bridgeVideoId || rawId;
        const chapterId = rawId && browser?.chapterIdx !== null ? `yttrk:${rawId}:${browser.chapterIdx}` : null;
        const exactVideo = Boolean((rawId && ctx.videoId === rawId) || (bridgeId && ctx.videoId === bridgeId));
        const exactChapter = Boolean(chapterId && ctx.videoId === chapterId);
        const expectedPos = exactVideo ? browser?.position : browser?.chapterPosition;
        matched = playerOk && ctx.tabId === tab?.id && (exactVideo || exactChapter)
          && number(ctx.mediaPositionSec) !== null && number(expectedPos) !== null
          && Math.abs(ctx.mediaPositionSec - expectedPos) <= 5;
        reason = 'App đang ở tab/bài/mốc khác hoặc chưa đồng bộ; không ghép trạng thái để tránh báo sai.';
      } else {
        matched = !ctx.videoId && Boolean(app.trackTitle);
        reason = 'Không có tab YouTube xác minh được; không ghép trạng thái YouTube từ tab khác.';
      }
      if (matched) {
        reason = '';
        const choices = Array.isArray(app.candidateChoices) ? app.candidateChoices.slice(0, 5) : [];
        native = {
          build: clean(ctx.buildLabel), appVersion: clean(app.appVersion), title: clean(app.trackTitle), artist: clean(app.trackArtist),
          source: clean(app.sourceBadge), status: clean(app.syncStatusBadge), hint: clean(app.statusHint),
          resolvedTitle: clean(app.resolvedTitle), resolvedArtist: clean(app.resolvedArtist), resolvedSource: clean(app.resolvedSource),
          matchedTitle: clean(app.matchedTitle), matchedArtist: clean(app.matchedArtist),
          position: number(ctx.mediaPositionSec), duration: number(ctx.mediaDurationSec), lyricPosition: signed(ctx.lyricPositionSec),
          offsetMs: signed(app.currentOffsetMs), lyricRate: number(app.lyricRate), anchors: number(app.anchorsCount),
          activeLine: number(app.activeLineIdx), words: number(app.bubblesCount), versionKind: clean(app.versionKind),
          mode: clean(app.displayMode), isPlaying: bool(app.isPlaying), visible: bool(app.visible),
          autoCc: bool(app.autoSyncWithCc), autoAudio: bool(app.autoSyncWithAudio), prosody: bool(app.prosodyEnabled),
          referenceFallback: bool(app.isReferenceFallback), manualOverride: bool(app.hasManualOverride),
          dsp: clean(ctx.dspSummary, 500), cc: clean(ctx.ccSummary, 500),
          candidates: choices.map(c => ({ source: clean(c.provider), format: clean(c.format),
            title: clean(c.title), artist: clean(c.artist), duration: number(c.durationSec),
            ccMatch: number(c.ccMatchPct), active: bool(c.isActive) })),
        };
      }
    }
    return { schema: 1, id, createdAt: new Date(now).toISOString(), extensionVersion: clean(extensionVersion),
      browser, native, nativeReason: reason, category: '', note: '', saved: false };
  }

  const show = v => v === null || v === undefined || v === '' ? '—' : typeof v === 'boolean' ? (v ? 'bật/đúng' : 'tắt/sai') : String(v);
  function formatReport(r) {
    const b = r.browser, n = r.native;
    const lines = [ '=== Float Lyric | Phản hồi người dùng (v1) ===',
      `Mã: ${r.id} | Ghi nhận: ${r.createdAt} | Extension: ${r.extensionVersion}`,
      `Phân loại: ${r.category || 'Chưa phân loại'}`, `Nhận xét: ${r.note || '(chưa ghi)'}` ];
    if (b) lines.push(`Video: ${b.title || '(chưa xác minh tên)'} — ${b.artist || '—'}`,
      `Link: ${makeLink(b.videoId, b.position, b.site) || '(không xác định)'}`,
      `Mốc video: ${time(b.position)} / ${time(b.duration)} | tốc độ phát=${show(b.playbackRate)} | đang phát=${show(b.isPlaying)}`,
      `CC trình phát: ${show(b.ccEnabled)} | trạng thái=${show(b.ccFetchState)}`,
      ...(b.chapterIdx !== null ? [`Chapter index: ${b.chapterIdx} | mốc tương đối: ${time(b.chapterPosition)}`] : []));
    else lines.push('Tab: không có video YouTube đang được chọn.');
    if (n) lines.push(`App: ${n.appVersion} (${n.build}) | chế độ=${show(n.mode)} | đang phát=${show(n.isPlaying)}`,
      `Bài app: ${n.title} — ${n.artist} | nguồn lời=${show(n.source)}`,
      `Nhận diện: ${n.resolvedTitle} — ${n.resolvedArtist} [${n.resolvedSource}]`,
      `Lời khớp: ${n.matchedTitle} — ${n.matchedArtist}`,
      `Mốc app: ${time(n.position)} / ${time(n.duration)} | lyric clock=${show(n.lyricPosition)}s | dòng index=${show(n.activeLine)} | số từ=${show(n.words)}`,
      `Sync: offset=${show(n.offsetMs)}ms | lyric rate=${show(n.lyricRate)}x | anchors=${show(n.anchors)} | phiên bản=${show(n.versionKind)}`,
      `Auto CC=${show(n.autoCc)} | Audio DSP=${show(n.autoAudio)} | Prosody=${show(n.prosody)} | override=${show(n.manualOverride)} | fallback=${show(n.referenceFallback)} | hiện=${show(n.visible)}`,
      `Trạng thái: ${show(n.status)} | ${show(n.hint)}`, `CC/Hybrid: ${show(n.cc)}`, `DSP: ${show(n.dsp)}`,
      ...n.candidates.map(c => `Ứng viên ${c.active ? '*' : '-'} ${c.source}/${c.format}: ${c.title} — ${c.artist} (${show(c.duration)}s, CC ${show(c.ccMatch)}%)`));
    else lines.push(`App: ${r.nativeReason}`);
    return lines.join('\n');
  }

  function listReports(all) {
    return Object.entries(all || {}).filter(([key, value]) => key.startsWith(PREFIX) && value?.schema === 1 && key === PREFIX + value.id)
      .map(([, value]) => value).sort((a,b) => b.createdAt.localeCompare(a.createdAt));
  }
  const api = { PREFIX, MAX_REPORTS, CATEGORIES, capture, makeLink, time, formatReport, listReports };
  if (typeof module !== 'undefined' && module.exports) module.exports = api;
  else root.FloatLyricFeedback = api;
})(globalThis);
