// Popup controller for Float Lyric:
// 3-Tab Architecture: Music & Sync, Appearance, App Settings
(function () {
  'use strict';

  const BRIDGE_BASE = 'http://127.0.0.1:18973';
  const PAGE_PREF_KEY = 'floatLyricPopupPage';
  const RELEASE_URL_FALLBACK = 'https://github.com/AcAndie/Float_Lyric/releases/latest';
  const VALID_PAGES = new Set(['music', 'style', 'settings']);

  // Header & 3-Tab Navigation
  const bridgePill = document.getElementById('bridgePill');
  const bridgeText = document.getElementById('bridgeText');
  const contentScroll = document.querySelector('.content-scroll');
  const tabButtons = Array.from(document.querySelectorAll('.tab-btn'));
  const tabMusicDot = document.getElementById('tabMusicDot');
  const tabSettingsDot = document.getElementById('tabSettingsDot');
  const pages = {
    music: document.getElementById('pageMusic'),
    style: document.getElementById('pageStyle'),
    settings: document.getElementById('pageSettings'),
  };

  // Desktop App Controls elements
  const appOfflineView = document.getElementById('appOfflineView');
  const appOfflineTitle = document.getElementById('appOfflineTitle');
  const appOfflineDesc = document.getElementById('appOfflineDesc');
  const btnRetryApp = document.getElementById('btnRetryApp');

  const appTrackTitle = document.getElementById('appTrackTitle');
  const appTrackArtist = document.getElementById('appTrackArtist');
  const appSourceBadge = document.getElementById('appSourceBadge');
  const appMatchedInfo = document.getElementById('appMatchedInfo');
  const appSyncStatus = document.getElementById('appSyncStatus');
  const appLyricHint = document.getElementById('appLyricHint');
  const candidateDetails = document.getElementById('candidateDetails');
  const candidateCountBadge = document.getElementById('candidateCountBadge');
  const candidateList = document.getElementById('candidateList');
  const btnAppLock = document.getElementById('btnAppLock');
  const btnAppLockLabel = document.getElementById('btnAppLockLabel');
  const icLockUse = document.getElementById('icLockUse');
  const btnAppVisible = document.getElementById('btnAppVisible');
  const btnAppVisibleLabel = document.getElementById('btnAppVisibleLabel');
  const icVisibleUse = document.getElementById('icVisibleUse');
  const btnAppPlayPause = document.getElementById('btnAppPlayPause');
  const btnAppPlayPauseLabel = document.getElementById('btnAppPlayPauseLabel');
  const icPlayPauseUse = document.getElementById('icPlayPauseUse');
  const btnAppShowcase = document.getElementById('btnAppShowcase');
  const btnAppShowcaseLabel = document.getElementById('btnAppShowcaseLabel');

  // Fix Song Title / Manual Search elements
  const fixTitleBadge = document.getElementById('fixTitleBadge');
  const inpFixTitle = document.getElementById('inpFixTitle');
  const inpFixArtist = document.getElementById('inpFixArtist');
  const btnFixSearch = document.getElementById('btnFixSearch');
  const btnFixClear = document.getElementById('btnFixClear');

  const appOffsetValue = document.getElementById('appOffsetValue');
  const appOffsetRange = document.getElementById('appOffsetRange');
  const btnOffM5000 = document.getElementById('btnOffM5000');
  const btnOffM1000 = document.getElementById('btnOffM1000');
  const btnOffP1000 = document.getElementById('btnOffP1000');
  const btnOffP5000 = document.getElementById('btnOffP5000');
  const btnOffM500 = document.getElementById('btnOffM500');
  const btnOffM100 = document.getElementById('btnOffM100');
  const btnOffReset = document.getElementById('btnOffReset');
  const btnOffP100 = document.getElementById('btnOffP100');
  const btnOffP500 = document.getElementById('btnOffP500');
  const btnAppResyncCc = document.getElementById('btnAppResyncCc');
  const btnAppRefetch = document.getElementById('btnAppRefetch');
  const btnAppClearOverride = document.getElementById('btnAppClearOverride');

  // Remix / Speed Up / Tap-Sync elements
  const remixDetails = document.getElementById('remixDetails');
  const remixStatusBadge = document.getElementById('remixStatusBadge');
  const appLyricRateLabel = document.getElementById('appLyricRateLabel');
  const appLyricRateRange = document.getElementById('appLyricRateRange');
  const ratePresetButtons = Array.from(document.querySelectorAll('.rate-preset'));
  const remixAnchorsLabel = document.getElementById('remixAnchorsLabel');
  const btnTapSyncFirst = document.getElementById('btnTapSyncFirst');
  const btnSaveWarpedLrc = document.getElementById('btnSaveWarpedLrc');
  const btnResetTimeMap = document.getElementById('btnResetTimeMap');
  const syncLineFilter = document.getElementById('syncLineFilter');
  const syncLineList = document.getElementById('syncLineList');

  // YouTube Description Tracklist elements
  const ytTracklistDetails = document.getElementById('ytTracklistDetails');
  const ytTracklistTitle = document.getElementById('ytTracklistTitle');
  const ytTracklistBadge = document.getElementById('ytTracklistBadge');
  const ytTracklistHint = document.getElementById('ytTracklistHint');
  const btnYtTracklistAuto = document.getElementById('btnYtTracklistAuto');
  const ytTracklistList = document.getElementById('ytTracklistList');

  // Appearance elements
  const appColorHex = document.getElementById('appColorHex');
  const appColorPicker = document.getElementById('appColorPicker');
  const customColorWrap = document.getElementById('customColorWrap');
  const swatchButtons = Array.from(document.querySelectorAll('.swatch'));
  const modeButtons = Array.from(document.querySelectorAll('.mode-btn'));
  const cornerButtons = Array.from(document.querySelectorAll('.corner-btn'));

  const appScaleRange = document.getElementById('appScaleRange');
  const appScaleLabel = document.getElementById('appScaleLabel');
  const appSpeedField = document.getElementById('appSpeedField');
  const appSpeedRange = document.getElementById('appSpeedRange');
  const appSpeedLabel = document.getElementById('appSpeedLabel');
  const appBgRange = document.getElementById('appBgRange');
  const appBgLabel = document.getElementById('appBgLabel');

  const chkAppProsody = document.getElementById('chkAppProsody');
  const chkAppProsodySub = document.getElementById('chkAppProsodySub');
  const chkAppFx = document.getElementById('chkAppFx');
  const chkAppTrans = document.getElementById('chkAppTrans');
  const chkAppHeader = document.getElementById('chkAppHeader');
  const chkAppAutoHide = document.getElementById('chkAppAutoHide');
  const chkAppHoverFade = document.getElementById('chkAppHoverFade');
  const chkAppTopmost = document.getElementById('chkAppTopmost');
  const chkAppFullscreen = document.getElementById('chkAppFullscreen');
  const chkAppExcludeCap = document.getElementById('chkAppExcludeCap');
  const chkAppLowRam = document.getElementById('chkAppLowRam');
  const chkAppAutostart = document.getElementById('chkAppAutostart');

  const provCountBadge = document.getElementById('provCountBadge');
  const chkAutoSyncCc = document.getElementById('chkAutoSyncCc');
  const chkAutoSyncAudio = document.getElementById('chkAutoSyncAudio');
  const chkProvAmll = document.getElementById('chkProvAmll');
  const chkProvLrclib = document.getElementById('chkProvLrclib');
  const chkProvQq = document.getElementById('chkProvQq');
  const chkProvNetease = document.getElementById('chkProvNetease');
  const chkProvKugou = document.getElementById('chkProvKugou');
  const btnAppClearCache = document.getElementById('btnAppClearCache');
  const btnAppOpenDir = document.getElementById('btnAppOpenDir');

  // Update Check & Tester Feedback elements
  const updateBanner = document.getElementById('updateBanner');
  const updateBannerTitle = document.getElementById('updateBannerTitle');
  const updateBannerTag = document.getElementById('updateBannerTag');
  const updateBannerNotes = document.getElementById('updateBannerNotes');
  const btnOpenRelease = document.getElementById('btnOpenRelease');
  const appVersionMeta = document.getElementById('appVersionMeta');
  const chkAppAutoCheckUpdates = document.getElementById('chkAppAutoCheckUpdates');
  const btnCheckUpdate = document.getElementById('btnCheckUpdate');
  const btnCheckUpdateLabel = document.getElementById('btnCheckUpdateLabel');
  const btnCopyFeedback = document.getElementById('btnCopyFeedback');
  const updateInlineMsg = document.getElementById('updateInlineMsg');
  const feedbackInlineMsg = document.getElementById('feedbackInlineMsg');
  const controlErrorBanner = document.getElementById('controlErrorBanner');

  let activeTab = null;
  let currentPage = 'music';
  let appConnected = false;
  let appState = null;
  let activeDragCount = 0;
  let controlInFlight = 0;
  let stateFetchGen = 0;
  let controlQueue = Promise.resolve();
  let appPollTimer = null;
  let lastRenderedSyncTrackKey = '';
  let lastRenderedCandidateKey = '';
  let lastAutoOpenedRemixTrack = '';
  let lastRenderedYtTracklistKey = '';
  let lastAutoOpenedTracklistVideo = '';
  let lastPrefilledTrackTitle = '';
  let lastPrefilledResolvedKey = '';
  let userEditedFixFields = false;

  const EXT_VERSION = chrome.runtime.getManifest?.().version || '';

  function isAllowedReleaseUrl(url) {
    if (typeof url !== 'string') return false;
    const trimmed = url.trim();
    if (!trimmed || trimmed.includes('\\') || /[\x00-\x20\x7f]/.test(trimmed)) {
      return false;
    }
    try {
      const u = new URL(trimmed);
      if (u.protocol !== 'https:' || u.username || u.password || u.port) {
        return false;
      }
      if (u.hostname.toLowerCase() !== 'github.com') {
        return false;
      }
      const rawLower = trimmed.toLowerCase();
      const pathLower = u.pathname.toLowerCase();
      if (
        rawLower.includes('..') ||
        rawLower.includes('%2e') ||
        rawLower.includes('%2f') ||
        rawLower.includes('%5c')
      ) {
        return false;
      }
      return pathLower.startsWith('/acandie/float_lyric/releases/');
    } catch {
      return false;
    }
  }

  function sendMsg(payload) {
    return new Promise((resolve) => {
      chrome.runtime.sendMessage(payload, (resp) => {
        void chrome.runtime.lastError;
        resolve(resp);
      });
    });
  }

  // ================================================================
  // 3-Tab Page Navigation + Keyboard ARIA Support
  // ================================================================

  function normalizePage(page) {
    if (page === 'app') return 'music';
    return VALID_PAGES.has(page) ? page : 'music';
  }

  function syncVisiblePage() {
    const showOffline = !appConnected;

    for (const btn of tabButtons) {
      const isMatch = btn.dataset.page === currentPage;
      btn.classList.toggle('active', isMatch);
      btn.setAttribute('aria-selected', String(isMatch));
      btn.setAttribute('tabindex', isMatch ? '0' : '-1');
    }

    appOfflineView.classList.toggle('hidden', !showOffline);

    for (const [key, el] of Object.entries(pages)) {
      if (!el) continue;
      const shouldShow = key === currentPage && appConnected;
      el.classList.toggle('active', shouldShow);
    }

    if (updateBanner) {
      if (!appConnected) {
        updateBanner.classList.add('hidden');
      } else if (appState?.updateStatus) {
        renderUpdateUi(appState.updateStatus);
      }
    }
  }

  function setPage(page, persist = true, skipFetch = false) {
    currentPage = normalizePage(page);
    syncVisiblePage();
    if (contentScroll) contentScroll.scrollTop = 0;

    if (persist) {
      try {
        chrome.storage.local.set({ [PAGE_PREF_KEY]: currentPage });
      } catch {
        // Ignore
      }
    }

    if (!skipFetch) {
      void fetchAppState();
    }
    if (currentPage === 'music') {
      void refreshYtTracklist();
    }
    startAppPolling();
  }

  for (let i = 0; i < tabButtons.length; i++) {
    const btn = tabButtons[i];
    btn.addEventListener('click', () => setPage(btn.dataset.page, true));
    btn.addEventListener('keydown', (ev) => {
      let nextIdx = -1;
      if (ev.key === 'ArrowRight') nextIdx = (i + 1) % tabButtons.length;
      else if (ev.key === 'ArrowLeft') nextIdx = (i - 1 + tabButtons.length) % tabButtons.length;
      else if (ev.key === 'Home') nextIdx = 0;
      else if (ev.key === 'End') nextIdx = tabButtons.length - 1;
      if (nextIdx >= 0) {
        ev.preventDefault();
        const target = tabButtons[nextIdx];
        setPage(target.dataset.page, true);
        target.focus();
      }
    });
  }

  bridgePill.addEventListener('click', () => {
    void fetchAppState();
  });

  // ================================================================
  // Desktop App Bridge Sync (/state & /control)
  // ================================================================

  function setConnectionVisual(online, legacyBuild = false) {
    appConnected = online;
    bridgePill.classList.toggle('online', online);
    bridgeText.textContent = online ? 'Đã kết nối' : legacyBuild ? 'Cần bản mới' : 'Chưa mở App';

    if (!online) {
      tabMusicDot.classList.remove('live', 'warn');
    }

    if (!online && legacyBuild) {
      appOfflineTitle.textContent = 'App đang chạy phiên bản cũ';
      appOfflineDesc.innerHTML =
        'Đã kết nối với Float Lyric nhưng bản hiện tại chưa hỗ trợ chỉnh từ xa. Hãy khởi động lại file <strong>float-lyric.exe</strong> mới nhất.';
    } else if (!online) {
      appOfflineTitle.textContent = 'Chưa kết nối với Float Lyric Desktop';
      appOfflineDesc.innerHTML =
        'Hãy mở ứng dụng <strong>float-lyric.exe</strong> trên Windows để điều khiển lời nhạc, màu sắc và cài đặt ngay tại đây.';
    }

    syncVisiblePage();
  }

  function formatOffsetSec(ms) {
    const val = (ms || 0) / 1000;
    if (Math.abs(ms || 0) < 1) return '0.00s';
    return `${val > 0 ? '+' : ''}${val.toFixed(2)}s`;
  }

  function renderOffsetUi(ms) {
    appOffsetValue.textContent = formatOffsetSec(ms);
    appOffsetValue.classList.remove('neg', 'zero');
    if (ms < 0) appOffsetValue.classList.add('neg');
    else if (ms === 0) appOffsetValue.classList.add('zero');
    btnOffReset.classList.toggle('has-offset', Math.abs(ms || 0) >= 1);
    appOffsetRange.value = String(Math.max(-60000, Math.min(60000, ms)));
  }

  function formatMmSs(sec) {
    const s = Math.max(0, Math.floor(sec || 0));
    const m = Math.floor(s / 60);
    const r = s % 60;
    return `${String(m).padStart(2, '0')}:${String(r).padStart(2, '0')}`;
  }

  function renderRemixSyncLines(st, forceRebuild = false) {
    const lines = Array.isArray(st?.syncPreviewLines) ? st.syncPreviewLines : [];
    const filterQ = (syncLineFilter.value || '').trim().toLowerCase();
    const trackKey = `${st?.trackTitle || ''}|${lines.length}|${filterQ}`;

    if (forceRebuild || trackKey !== lastRenderedSyncTrackKey) {
      lastRenderedSyncTrackKey = trackKey;
      syncLineList.innerHTML = '';
      const filtered = filterQ
        ? lines.filter((l) => (l.text || '').toLowerCase().includes(filterQ))
        : lines;

      if (filtered.length === 0) {
        const empty = document.createElement('div');
        empty.className = 'hint-note';
        empty.style.margin = '6px 0';
        empty.textContent =
          lines.length === 0 ? 'Chưa có câu lời nào để neo' : 'Không thấy câu lời khớp từ khóa';
        syncLineList.appendChild(empty);
      } else {
        const frag = document.createDocumentFragment();
        for (const l of filtered) {
          const btn = document.createElement('button');
          btn.type = 'button';
          btn.className = 'sync-line-item';
          btn.dataset.lineIdx = String(l.idx);
          btn.title = 'Bấm đúng lúc ca sĩ hát câu này để neo nhịp Remix!';
          const ts = document.createElement('span');
          ts.className = 'sync-line-ts';
          ts.textContent = formatMmSs(l.startSec);
          const txt = document.createElement('span');
          txt.className = 'sync-line-txt';
          txt.textContent = l.text || '';
          btn.appendChild(ts);
          btn.appendChild(txt);
          frag.appendChild(btn);
        }
        syncLineList.appendChild(frag);
      }
    }

    const activeIdx = typeof st?.activeLineIdx === 'number' ? st.activeLineIdx : -1;
    for (const btn of syncLineList.querySelectorAll('.sync-line-item')) {
      btn.classList.toggle('active', Number(btn.dataset.lineIdx) === activeIdx);
    }
  }

  function renderRemixUi(st) {
    const vKind = st.versionKind || 'original';
    const isRef = Boolean(st.isReferenceFallback);
    const rate = Number(st.lyricRate || 1.0);
    const anchors = Number(st.anchorsCount || 0);
    const isRemix = vKind !== 'original' || isRef;

    remixDetails.classList.toggle('highlighted', isRemix);
    const isHybridCc = Boolean(st.isHybridCc);
    if (isRemix) {
      remixStatusBadge.classList.remove('hidden');
      remixStatusBadge.textContent = isRef
        ? vKind === 'linear_tempo_shift'
          ? 'Speed Up · Lời gốc'
          : 'Remix · Lời gốc'
        : vKind === 'linear_tempo_shift'
          ? 'Speed Up / Slowed'
          : 'Remix';
      const autoKey = `${st.trackTitle || ''}|${vKind}|${isRef}`;
      if (isRef && autoKey !== lastAutoOpenedRemixTrack) {
        lastAutoOpenedRemixTrack = autoKey;
        remixDetails.open = true;
      }
    } else if (anchors > 0 || Math.abs(rate - 1.0) >= 0.01) {
      remixStatusBadge.classList.remove('hidden');
      remixStatusBadge.textContent = `${rate.toFixed(2)}x · ${anchors} neo`;
    } else if (isHybridCc) {
      remixStatusBadge.classList.remove('hidden');
      remixStatusBadge.textContent = 'Hybrid CC';
    } else {
      remixStatusBadge.classList.add('hidden');
    }

    if (activeDragCount === 0) {
      appLyricRateLabel.textContent = `${rate.toFixed(2)}x`;
      appLyricRateRange.value = Math.max(0.55, Math.min(1.85, rate)).toFixed(2);
    }
    for (const btn of ratePresetButtons) {
      const presetVal = Number(btn.dataset.rate || 1.0);
      btn.classList.toggle('active-pill', Math.abs(rate - presetVal) < 0.015);
    }
    remixAnchorsLabel.textContent = `${anchors} neo`;

    const hasLines = Array.isArray(st.syncPreviewLines) && st.syncPreviewLines.length > 0;
    btnTapSyncFirst.disabled = !hasLines;
    btnSaveWarpedLrc.disabled =
      !hasLines ||
      (!isHybridCc && anchors === 0 && Math.abs(rate - 1.0) < 0.01 && (st.currentOffsetMs || 0) === 0);
    btnResetTimeMap.disabled =
      !isHybridCc && anchors === 0 && Math.abs(rate - 1.0) < 0.01 && (st.currentOffsetMs || 0) === 0;

    renderRemixSyncLines(st, false);
  }

  function renderColorUi(st) {
    const hex = (st.effectiveAccentHex || '#5eead4').toLowerCase();
    document.documentElement.style.setProperty('--app-accent', hex);
    appColorHex.textContent = hex.toUpperCase();
    if (document.activeElement !== appColorPicker) {
      appColorPicker.value = hex;
    }

    let matchedSwatch = false;
    for (const btn of swatchButtons) {
      const btnTheme = btn.dataset.theme || '';
      const btnCustom = (btn.dataset.custom || '').toLowerCase();
      const isMatch = st.customAccentColor
        ? btnCustom !== '' && btnCustom === hex
        : btnTheme !== '' && btnTheme === st.theme;
      btn.classList.toggle('selected', isMatch);
      if (isMatch) matchedSwatch = true;
    }
    customColorWrap.classList.toggle('selected', Boolean(st.customAccentColor) && !matchedSwatch);
  }

  function renderAppState(st) {
    if (!st || !st.ok) return;
    appState = st;
    setConnectionVisual(true, false);

    // Track info
    if (st.trackTitle) {
      appTrackTitle.textContent = st.trackTitle;
      appTrackArtist.textContent = st.trackArtist || (st.isPlaying ? 'Đang phát' : 'Đang tạm dừng');
    } else {
      appTrackTitle.textContent = 'Chưa có bài nhạc nào đang phát';
      appTrackArtist.textContent = 'Mở YouTube, Spotify hoặc bấm Chạy thử để xem trước';
    }
    appSourceBadge.textContent = st.sourceBadge || (st.isPlaying ? 'Đang phát' : 'Sẵn sàng');

    // Matched & resolved song transparency line
    const matchedLabel = st.matchedTitle
      ? st.matchedArtist
        ? `${st.matchedTitle} — ${st.matchedArtist}`
        : st.matchedTitle
      : st.resolvedTitle
        ? st.resolvedArtist
          ? `${st.resolvedTitle} — ${st.resolvedArtist}`
          : st.resolvedTitle
        : '';
    if (matchedLabel && !st.showcaseActive) {
      const prefix = st.matchedTitle ? '✓ Khớp: ' : '🔎 Tìm: ';
      const srcNote = st.resolvedSource ? ` · ${st.resolvedSource}` : '';
      appMatchedInfo.textContent = `${prefix}${matchedLabel}${srcNote}`;
      appMatchedInfo.title = appMatchedInfo.textContent;
      appMatchedInfo.style.display = 'block';
    } else {
      appMatchedInfo.style.display = 'none';
    }

    // Auto-Sync & Cross-Provider verification status badge
    const syncStatus = (st.syncStatusBadge || '').trim();
    if (syncStatus && !st.showcaseActive) {
      appSyncStatus.textContent = syncStatus;
      appSyncStatus.classList.toggle('warn', syncStatus.startsWith('⚠'));
      appSyncStatus.style.display = 'block';
    } else {
      appSyncStatus.style.display = 'none';
    }

    // 1-Click Candidate Switcher (shown whenever 2+ candidates were found across providers)
    const cands = Array.isArray(st.candidateChoices) ? st.candidateChoices : [];
    if (cands.length > 1 && !st.showcaseActive) {
      candidateDetails.classList.remove('hidden');
      candidateCountBadge.textContent = `${cands.length} bản`;
      const candKey = cands
        .map((c) => `${c.idx}:${c.provider}:${c.format}:${c.ccMatchPct ?? ''}:${c.consensusCount}:${c.isActive}`)
        .join('|');
      if (candKey !== lastRenderedCandidateKey) {
        lastRenderedCandidateKey = candKey;
        candidateList.innerHTML = '';
        const frag = document.createDocumentFragment();
        for (const c of cands) {
          const btn = document.createElement('button');
          btn.type = 'button';
          btn.className = `sync-line-item${c.isActive ? ' active' : ''}`;
          btn.dataset.candIdx = String(c.idx);
          const durStr =
            typeof c.durationSec === 'number' && c.durationSec > 5 ? formatMmSs(c.durationSec) : '--:--';
          const ts = document.createElement('span');
          ts.className = 'sync-line-ts';
          ts.textContent = durStr;
          const txt = document.createElement('span');
          txt.className = 'sync-line-txt';
          const labelTitle = c.title ? `${c.provider} · ${c.title}` : c.provider;
          txt.textContent =
            c.consensusCount > 0 ? `${labelTitle} (${c.consensusCount + 1} nguồn)` : labelTitle;
          txt.title = `${c.provider} (${c.format}) — ${c.title}${c.artist ? ` - ${c.artist}` : ''}`;
          btn.appendChild(ts);
          btn.appendChild(txt);
          if (typeof c.ccMatchPct === 'number') {
            const pct = document.createElement('span');
            pct.className = 'cand-cc-pct';
            pct.textContent = `CC ${c.ccMatchPct}%`;
            btn.appendChild(pct);
          } else {
            const fmtSpan = document.createElement('span');
            fmtSpan.className = 'cand-meta';
            fmtSpan.textContent = c.format || '';
            btn.appendChild(fmtSpan);
          }
          frag.appendChild(btn);
        }
        candidateList.appendChild(frag);
      }
    } else {
      candidateDetails.classList.add('hidden');
      lastRenderedCandidateKey = '';
    }

    // Manual fix title box
    fixTitleBadge.classList.toggle('hidden', !st.hasQueryOverride);
    btnFixClear.classList.toggle('hidden', !st.hasQueryOverride);
    btnFixSearch.disabled = !st.trackTitle || Boolean(st.showcaseActive);

    if (st.trackTitle !== lastPrefilledTrackTitle) {
      lastPrefilledTrackTitle = st.trackTitle || '';
      lastPrefilledResolvedKey = '';
      userEditedFixFields = false;
    }
    const resolvedKey = `${st.trackTitle || ''}|${st.resolvedTitle || ''}|${st.resolvedArtist || ''}`;
    if (
      st.trackTitle &&
      resolvedKey !== lastPrefilledResolvedKey &&
      !userEditedFixFields &&
      document.activeElement !== inpFixTitle &&
      document.activeElement !== inpFixArtist
    ) {
      lastPrefilledResolvedKey = resolvedKey;
      inpFixTitle.value = st.resolvedTitle || '';
      inpFixArtist.value = st.resolvedArtist || '';
    }

    if (!st.visible) {
      appLyricHint.textContent =
        'Khung lời đang bị ẩn — bấm "Đang ẩn" (hoặc Ctrl+Alt+H) để hiện lại.';
      appLyricHint.style.display = 'block';
    } else if (st.showcaseActive) {
      appLyricHint.textContent =
        'Đang ở chế độ Chạy thử — bấm "Đang thử" lần nữa để quay về lời nhạc thật.';
      appLyricHint.style.display = 'block';
    } else if (st.trackTitle && st.bubblesCount === 0 && st.statusHint) {
      appLyricHint.textContent = st.statusHint;
      appLyricHint.style.display = 'block';
    } else {
      appLyricHint.style.display = 'none';
    }

    // Quick action dock buttons
    icLockUse.setAttribute('href', st.locked ? '#ic-lock' : '#ic-unlock');
    btnAppLockLabel.textContent = st.locked ? 'Đã khóa' : 'Mở khóa';
    btnAppLock.classList.toggle('is-active', Boolean(st.locked));

    icVisibleUse.setAttribute('href', st.visible ? '#ic-eye' : '#ic-eye-off');
    btnAppVisibleLabel.textContent = st.visible ? 'Đang hiện' : 'Đang ẩn';
    btnAppVisible.classList.toggle('is-warn', !st.visible);

    icPlayPauseUse.setAttribute('href', st.isPlaying ? '#ic-pause' : '#ic-play');
    btnAppPlayPauseLabel.textContent = st.isPlaying ? 'Tạm dừng' : 'Phát nhạc';
    btnAppPlayPause.classList.toggle('is-active', Boolean(st.isPlaying));

    btnAppShowcaseLabel.textContent = st.showcaseActive ? 'Đang thử' : 'Chạy thử';
    btnAppShowcase.classList.toggle('is-active', Boolean(st.showcaseActive));

    // Music tab indicator dot
    tabMusicDot.classList.remove('live', 'warn');
    if (!st.visible) {
      tabMusicDot.classList.add('warn');
    } else if (st.isPlaying) {
      tabMusicDot.classList.add('live');
    }

    // Offset, Remix Tempo / Tap-Sync & override
    if (activeDragCount === 0) {
      renderOffsetUi(st.currentOffsetMs || 0);
    }
    renderRemixUi(st);
    const isCcSource = Boolean(st.sourceBadge && st.sourceBadge.startsWith('YouTube CC'));
    btnAppResyncCc.disabled =
      !st.trackTitle || Boolean(st.showcaseActive) || isCcSource || Boolean(st.hasManualOverride) || st.bubblesCount === 0;
    btnAppRefetch.disabled = !st.trackTitle || Boolean(st.showcaseActive);
    btnAppClearOverride.classList.toggle('hidden', !st.hasManualOverride);

    // Color & mode
    renderColorUi(st);
    for (const btn of modeButtons) {
      btn.classList.toggle('active-pill', btn.dataset.mode === st.displayMode);
    }

    // Sliders (avoid fighting active pointer drag)
    if (activeDragCount === 0) {
      const sc = Number(st.bubbleScale || 1.0);
      appScaleRange.value = sc.toFixed(2);
      appScaleLabel.textContent = `${Math.round(sc * 100)}%`;

      const sp = Number(st.floatSpeed || 1.0);
      appSpeedRange.value = sp.toFixed(2);
      appSpeedLabel.textContent = `${sp.toFixed(2)}x`;

      const bg = Number(st.backdropOpacity || 0);
      appBgRange.value = bg.toFixed(2);
      appBgLabel.textContent = `${Math.round(bg * 100)}%`;
    }
    appSpeedField.classList.toggle('hidden', st.displayMode !== 'kinetic_burst');

    // Corner buttons
    for (const btn of cornerButtons) {
      btn.classList.toggle('active-pill', btn.dataset.corner === st.corner);
    }

    // Checkboxes
    chkAppFx.checked = Boolean(st.fxEnabled);
    chkAppProsody.checked = st.prosodyEnabled !== false;
    chkAppProsody.disabled = st.autoSyncWithAudio === false;
    chkAppProsodySub.textContent = chkAppProsody.disabled
      ? 'Cần bật Audio DSP trong tab Cài đặt'
      : 'Tinh tế theo lực nhấn & cao độ từ Audio DSP';
    chkAppTrans.checked = Boolean(st.showTranslation);
    chkAppHeader.checked = Boolean(st.showTrackHeader);
    chkAppAutoHide.checked = Boolean(st.autoHideWhenPaused);
    chkAppHoverFade.checked = Boolean(st.fadeOnHoverLocked);
    chkAppTopmost.checked = Boolean(st.alwaysOnTop);
    chkAppFullscreen.checked = Boolean(st.autoHideFullscreen);
    chkAppExcludeCap.checked = Boolean(st.excludeFromCapture);
    chkAppLowRam.checked = Boolean(st.lowRamMode);
    chkAppAutostart.checked = Boolean(st.autostart);
    chkAppAutoCheckUpdates.checked = st.autoCheckUpdates !== false;

    chkAutoSyncCc.checked = st.autoSyncWithCc !== false;
    chkAutoSyncAudio.checked = st.autoSyncWithAudio !== false;
    chkProvAmll.checked = Boolean(st.enableAmll);
    chkProvLrclib.checked = Boolean(st.enableLrclib);
    chkProvQq.checked = Boolean(st.enableQqmusic);
    chkProvNetease.checked = Boolean(st.enableNetease);
    chkProvKugou.checked = Boolean(st.enableKugou);

    if (provCountBadge) {
      const enabledCount = [
        st.enableAmll,
        st.enableLrclib,
        st.enableQqmusic,
        st.enableNetease,
        st.enableKugou,
      ].filter(Boolean).length;
      provCountBadge.textContent = `${enabledCount}/5 nguồn`;
    }

    // Version & Update check status
    const curAppVer = st.appVersion || '';
    appVersionMeta.textContent = EXT_VERSION
      ? `App ${curAppVer ? `v${curAppVer}` : '—'} · Ext v${EXT_VERSION}`
      : `App ${curAppVer ? `v${curAppVer}` : '—'}`;
    renderUpdateUi(st.updateStatus);
  }

  function renderUpdateUi(up) {
    const stage = up?.stage || 'idle';
    const latest = up?.latestVersion || '';
    const notes = (up?.releaseNotes || '').trim();

    if (stage === 'available') {
      tabSettingsDot.classList.add('live');
      updateBanner.classList.toggle('hidden', !appConnected);
      updateBannerTitle.textContent = `Có bản Float Lyric mới v${latest}`;
      updateBannerTag.textContent = latest ? `v${latest}` : '';
      if (notes) {
        updateBannerNotes.textContent = notes;
        updateBannerNotes.classList.remove('hidden');
      } else {
        updateBannerNotes.classList.add('hidden');
      }
      btnCheckUpdate.disabled = false;
      btnCheckUpdateLabel.textContent = 'Kiểm tra cập nhật';
      updateInlineMsg.style.display = 'none';
    } else {
      tabSettingsDot.classList.remove('live');
      updateBanner.classList.add('hidden');
      btnCheckUpdate.disabled = stage === 'checking';
      btnCheckUpdateLabel.textContent = stage === 'checking' ? 'Đang kiểm tra...' : 'Kiểm tra cập nhật';
      if (stage === 'up_to_date' && up?.message) {
        updateInlineMsg.style.color = '#4ade80';
        updateInlineMsg.textContent = `✓ ${up.message}`;
        updateInlineMsg.style.display = 'block';
      } else if (stage === 'error' && up?.message) {
        updateInlineMsg.style.color = '#fb7185';
        updateInlineMsg.textContent = `⚠ ${up.message}`;
        updateInlineMsg.style.display = 'block';
      } else {
        updateInlineMsg.style.display = 'none';
      }
    }
  }

  async function fetchAppState() {
    const myGen = ++stateFetchGen;
    try {
      const res = await fetch(`${BRIDGE_BASE}/state`, { cache: 'no-store' });
      if (res.ok) {
        const data = await res.json();
        if (data && data.ok) {
          if (myGen !== stateFetchGen || activeDragCount > 0 || controlInFlight > 0) {
            return true;
          }
          renderAppState(data);
          return true;
        }
      }
      if (res.status === 404) {
        setConnectionVisual(false, true);
        return false;
      }
    } catch {
      // App is closed or unreachable
    }
    setConnectionVisual(false, false);
    return false;
  }

  function formatControlError(status, rawError) {
    if (status === 403) {
      return '⚠ Bị từ chối (HTTP 403): phiên đang ghim extension khác hoặc thiếu quyền Origin. Hãy đóng popup trình duyệt khác hoặc khởi động lại Float Lyric.';
    }
    if (status === 504) {
      return '⚠ Float Lyric Desktop phản hồi quá chậm (HTTP 504). Thử lại sau giây lát.';
    }
    if (rawError) return `⚠ ${rawError}`;
    return status > 0
      ? `⚠ Float Lyric Desktop từ chối yêu cầu (HTTP ${status}).`
      : '⚠ Không kết nối được Float Lyric Desktop (hãy kiểm tra app đang chạy).';
  }

  function showControlError(msg) {
    if (!controlErrorBanner) return;
    controlErrorBanner.textContent = msg;
    controlErrorBanner.classList.remove('hidden');
  }

  function clearControlError() {
    if (!controlErrorBanner) return;
    controlErrorBanner.textContent = '';
    controlErrorBanner.classList.add('hidden');
  }

  function sendAppControl(patch) {
    stateFetchGen += 1;
    controlInFlight += 1;
    const reqPromise = controlQueue.then(async () => {
      try {
        const res = await fetch(`${BRIDGE_BASE}/control`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(patch),
        });
        let data = null;
        try {
          data = await res.json();
        } catch {
          data = null;
        }
        if (res.ok && data && data.ok) {
          clearControlError();
          appState = data;
          if (controlInFlight <= 1) {
            renderAppState(data);
          }
          return { ok: true, state: data, status: res.status, error: '' };
        }
        if (res.status === 404) {
          setConnectionVisual(false, true);
        }
        const errMsg = formatControlError(
          res.status,
          data && typeof data.error === 'string' ? data.error : '',
        );
        if (!patch?.silent || res.status === 403) {
          showControlError(errMsg);
        }
        return { ok: false, state: null, status: res.status, error: errMsg };
      } catch {
        setConnectionVisual(false, false);
        const errMsg = formatControlError(0, '');
        if (!patch?.silent) {
          showControlError(errMsg);
        }
        return {
          ok: false,
          state: null,
          status: 0,
          error: errMsg,
        };
      } finally {
        controlInFlight = Math.max(0, controlInFlight - 1);
      }
    });
    controlQueue = reqPromise.then(
      () => undefined,
      () => undefined,
    );
    return reqPromise;
  }

  function renderYtTracklist(info) {
    const count = Array.isArray(info?.tracks) ? info.tracks.length : 0;
    if (!info || !info.ok || count < 2) {
      ytTracklistDetails.classList.add('hidden');
      return;
    }

    ytTracklistDetails.classList.remove('hidden');
    const isManual = info.manualIdx !== null && info.manualIdx !== undefined;
    ytTracklistTitle.textContent = `List nhạc mô tả (${count} bài)`;
    ytTracklistBadge.textContent = isManual
      ? 'Đang chọn tay'
      : info.autoEnabled
        ? 'Tự đổi theo mốc'
        : info.hasTimestamps
          ? 'Bấm để chọn'
          : 'Không có mốc giờ';
    ytTracklistHint.textContent = info.hasTimestamps
      ? info.autoEnabled
        ? 'Tự tìm lời từng bài theo mốc giờ · Bấm bài khác để đổi nhanh'
        : 'Video có mốc chương · Bấm tên bài nếu muốn tìm lời theo bài đó'
      : 'List không có mốc giờ · Bấm tên bài đúng lúc bắt đầu hát!';
    btnYtTracklistAuto.classList.toggle('hidden', !isManual);

    if (info.autoEnabled && info.videoId && info.videoId !== lastAutoOpenedTracklistVideo) {
      lastAutoOpenedTracklistVideo = info.videoId;
      ytTracklistDetails.open = true;
    }

    const listKey = `${info.videoId || ''}|${count}|${info.hasTimestamps}`;
    if (listKey !== lastRenderedYtTracklistKey) {
      lastRenderedYtTracklistKey = listKey;
      ytTracklistList.innerHTML = '';
      const frag = document.createDocumentFragment();
      for (const tr of info.tracks || []) {
        const btn = document.createElement('button');
        btn.type = 'button';
        btn.className = 'sync-line-item';
        btn.dataset.trackIdx = String(tr.idx);
        const ts = document.createElement('span');
        ts.className = 'sync-line-ts';
        ts.textContent = tr.startSec !== null ? formatMmSs(tr.startSec) : `#${tr.idx + 1}`;
        const txt = document.createElement('span');
        txt.className = 'sync-line-txt';
        txt.textContent = tr.artist ? `${tr.label} — ${tr.artist}` : tr.label || '';
        btn.appendChild(ts);
        btn.appendChild(txt);
        frag.appendChild(btn);
      }
      ytTracklistList.appendChild(frag);
    }

    const activeIdx = typeof info.activeIdx === 'number' ? info.activeIdx : -1;
    for (const btn of ytTracklistList.querySelectorAll('.sync-line-item')) {
      btn.classList.toggle('active', Number(btn.dataset.trackIdx) === activeIdx);
    }
  }

  async function refreshYtTracklist() {
    if (!activeTab?.id || !activeTab?.url) return;
    if (!/^https:\/\/(www\.|music\.)?youtube\.com\//i.test(activeTab.url)) {
      ytTracklistDetails.classList.add('hidden');
      return;
    }
    try {
      const info = await chrome.tabs.sendMessage(activeTab.id, { type: 'FL_YT_GET_TRACKLIST' });
      renderYtTracklist(info);
    } catch {
      // Tab content script may still be attaching
    }
  }

  function startAppPolling() {
    stopAppPolling();
    appPollTimer = setInterval(() => {
      if (activeDragCount === 0 && controlInFlight === 0) {
        void fetchAppState();
        if (currentPage === 'music') {
          void refreshYtTracklist();
        }
      }
    }, 1500);
  }

  function stopAppPolling() {
    if (appPollTimer !== null) {
      clearInterval(appPollTimer);
      appPollTimer = null;
    }
  }

  // Helper for smooth throttled live-dragging sliders / color picker
  function bindLiveInput(el, onPreview, buildPatch) {
    let lastSentAt = 0;
    let pendingTimer = null;
    let keyHoldTimer = null;
    let isDragging = false;
    const isRange = el.type === 'range';

    const endDrag = () => {
      if (keyHoldTimer !== null) {
        clearTimeout(keyHoldTimer);
        keyHoldTimer = null;
      }
      if (isDragging) {
        isDragging = false;
        activeDragCount = Math.max(0, activeDragCount - 1);
      }
    };

    const flush = (silent) => {
      lastSentAt = Date.now();
      if (pendingTimer !== null) {
        clearTimeout(pendingTimer);
        pendingTimer = null;
      }
      void sendAppControl(buildPatch(silent));
    };

    if (isRange) {
      el.addEventListener('pointerdown', () => {
        if (!isDragging) {
          isDragging = true;
          activeDragCount += 1;
        }
      });
      el.addEventListener('keydown', () => {
        if (!isDragging) {
          isDragging = true;
          activeDragCount += 1;
        }
        if (keyHoldTimer !== null) clearTimeout(keyHoldTimer);
        keyHoldTimer = setTimeout(endDrag, 450);
      });
      window.addEventListener('pointerup', endDrag);
      window.addEventListener('pointercancel', endDrag);
      window.addEventListener('blur', endDrag);
    }

    el.addEventListener('input', () => {
      onPreview();
      const now = Date.now();
      const wait = 65 - (now - lastSentAt);
      if (wait <= 0) {
        flush(true);
      } else if (pendingTimer === null) {
        pendingTimer = setTimeout(() => flush(true), wait);
      }
    });

    el.addEventListener('change', () => {
      onPreview();
      endDrag();
      flush(false);
    });
  }

  // Bind Controls
  btnRetryApp.addEventListener('click', () => {
    void fetchAppState();
  });

  btnAppLock.addEventListener('click', () => {
    if (!appState) return;
    const next = !appState.locked;
    appState.locked = next;
    void sendAppControl({ locked: next });
  });

  btnAppVisible.addEventListener('click', () => {
    if (!appState) return;
    const next = !appState.visible;
    appState.visible = next;
    void sendAppControl({ visible: next });
  });

  btnAppPlayPause.addEventListener('click', async () => {
    const src = String(appState?.sourceBadge || '');
    const appPlayingYoutube = !src || /youtube|list \(/i.test(src);
    if (
      !appState?.showcaseActive &&
      appPlayingYoutube &&
      activeTab?.id &&
      activeTab?.url &&
      /^https:\/\/(www\.|music\.)?youtube\.com\//i.test(activeTab.url)
    ) {
      try {
        const resp = await chrome.tabs.sendMessage(activeTab.id, { type: 'FL_YT_TOGGLE_PLAY' });
        if (resp?.ok) {
          setTimeout(() => void fetchAppState(), 140);
          return;
        }
      } catch {
        // Fallback to desktop SMTC toggle
      }
    }
    void sendAppControl({ action: 'toggle_play' });
  });

  btnAppShowcase.addEventListener('click', () => {
    void sendAppControl({ action: 'toggle_showcase' });
  });

  // Sync offset nudges (±60s)
  btnOffM5000.addEventListener('click', () => void sendAppControl({ adjustOffsetMs: -5000 }));
  btnOffM1000.addEventListener('click', () => void sendAppControl({ adjustOffsetMs: -1000 }));
  btnOffP1000.addEventListener('click', () => void sendAppControl({ adjustOffsetMs: 1000 }));
  btnOffP5000.addEventListener('click', () => void sendAppControl({ adjustOffsetMs: 5000 }));
  btnOffM500.addEventListener('click', () => void sendAppControl({ adjustOffsetMs: -500 }));
  btnOffM100.addEventListener('click', () => void sendAppControl({ adjustOffsetMs: -100 }));
  btnOffReset.addEventListener('click', () => void sendAppControl({ offsetMs: 0 }));
  btnOffP100.addEventListener('click', () => void sendAppControl({ adjustOffsetMs: 100 }));
  btnOffP500.addEventListener('click', () => void sendAppControl({ adjustOffsetMs: 500 }));

  bindLiveInput(
    appOffsetRange,
    () => renderOffsetUi(Number(appOffsetRange.value)),
    (silent) => ({ offsetMs: Number(appOffsetRange.value), silent }),
  );

  // Remix / Speed Up / Tap-Sync controls
  for (const btn of ratePresetButtons) {
    btn.addEventListener('click', () => {
      const rate = Number(btn.dataset.rate || 1.0);
      void sendAppControl({ lyricRate: rate });
    });
  }

  bindLiveInput(
    appLyricRateRange,
    () => {
      appLyricRateLabel.textContent = `${Number(appLyricRateRange.value).toFixed(2)}x`;
    },
    (silent) => ({ lyricRate: Number(appLyricRateRange.value), silent }),
  );

  btnTapSyncFirst.addEventListener('click', () => void sendAppControl({ action: 'tap_sync_first' }));
  btnSaveWarpedLrc.addEventListener('click', () =>
    void sendAppControl({ action: 'save_warped_override' }),
  );
  btnResetTimeMap.addEventListener('click', () => void sendAppControl({ action: 'reset_time_map' }));

  syncLineFilter.addEventListener('input', () => {
    if (appState) renderRemixSyncLines(appState, true);
  });

  syncLineList.addEventListener('click', (ev) => {
    const btn = ev.target.closest('.sync-line-item');
    if (!btn) return;
    const idx = Number(btn.dataset.lineIdx);
    if (Number.isInteger(idx) && idx >= 0) {
      void sendAppControl({ anchorLineIdx: idx });
    }
  });

  ytTracklistList.addEventListener('click', async (ev) => {
    const btn = ev.target.closest('.sync-line-item');
    if (!btn || !activeTab?.id) return;
    const idx = Number(btn.dataset.trackIdx);
    if (!Number.isInteger(idx) || idx < 0) return;
    try {
      await chrome.tabs.sendMessage(activeTab.id, { type: 'FL_YT_SELECT_TRACK', index: idx });
      void refreshYtTracklist();
      setTimeout(() => void fetchAppState(), 300);
    } catch {
      // Ignore
    }
  });

  btnYtTracklistAuto.addEventListener('click', async () => {
    if (!activeTab?.id) return;
    try {
      await chrome.tabs.sendMessage(activeTab.id, { type: 'FL_YT_SELECT_TRACK', index: null });
      void refreshYtTracklist();
      setTimeout(() => void fetchAppState(), 300);
    } catch {
      // Ignore
    }
  });

  // Fix Song Title / Manual Search
  inpFixTitle.addEventListener('input', () => {
    userEditedFixFields = true;
  });
  inpFixArtist.addEventListener('input', () => {
    userEditedFixFields = true;
  });
  const submitFixTitle = () => {
    const t = (inpFixTitle.value || '').trim();
    const a = (inpFixArtist.value || '').trim();
    if (!t) return;
    userEditedFixFields = false;
    void sendAppControl({ overrideQueryTitle: t, overrideQueryArtist: a });
  };
  btnFixSearch.addEventListener('click', submitFixTitle);
  inpFixTitle.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') submitFixTitle();
  });
  inpFixArtist.addEventListener('keydown', (e) => {
    if (e.key === 'Enter') submitFixTitle();
  });
  btnFixClear.addEventListener('click', () => {
    userEditedFixFields = false;
    void sendAppControl({ action: 'clear_query_override' });
  });

  btnAppResyncCc.addEventListener('click', () => void sendAppControl({ action: 'resync_with_cc' }));
  btnAppRefetch.addEventListener('click', () => void sendAppControl({ action: 'refetch_lyrics' }));
  btnAppClearOverride.addEventListener('click', () =>
    void sendAppControl({ action: 'clear_override' }),
  );

  candidateList.addEventListener('click', (ev) => {
    const btn = ev.target.closest('.sync-line-item');
    if (!btn) return;
    const idx = Number(btn.dataset.candIdx);
    if (Number.isInteger(idx) && idx >= 0) {
      void sendAppControl({ selectCandidateIdx: idx });
    }
  });

  // Color swatches & free picker
  for (const btn of swatchButtons) {
    btn.addEventListener('click', () => {
      if (btn.dataset.theme) {
        void sendAppControl({ theme: btn.dataset.theme, customAccentColor: '' });
      } else if (btn.dataset.custom) {
        void sendAppControl({ customAccentColor: btn.dataset.custom });
      }
    });
  }

  bindLiveInput(
    appColorPicker,
    () => {
      const hex = appColorPicker.value.toLowerCase();
      document.documentElement.style.setProperty('--app-accent', hex);
      appColorHex.textContent = hex.toUpperCase();
    },
    (silent) => ({ customAccentColor: appColorPicker.value, silent }),
  );

  // Display modes
  for (const btn of modeButtons) {
    btn.addEventListener('click', () => {
      void sendAppControl({ displayMode: btn.dataset.mode });
    });
  }

  // Scale / Speed / Backdrop sliders
  bindLiveInput(
    appScaleRange,
    () => {
      appScaleLabel.textContent = `${Math.round(Number(appScaleRange.value) * 100)}%`;
    },
    (silent) => ({ bubbleScale: Number(appScaleRange.value), silent }),
  );

  bindLiveInput(
    appSpeedRange,
    () => {
      appSpeedLabel.textContent = `${Number(appSpeedRange.value).toFixed(2)}x`;
    },
    (silent) => ({ floatSpeed: Number(appSpeedRange.value), silent }),
  );

  bindLiveInput(
    appBgRange,
    () => {
      appBgLabel.textContent = `${Math.round(Number(appBgRange.value) * 100)}%`;
    },
    (silent) => ({ backdropOpacity: Number(appBgRange.value), silent }),
  );

  // Corner snap buttons
  for (const btn of cornerButtons) {
    btn.addEventListener('click', () => {
      void sendAppControl({ corner: btn.dataset.corner });
    });
  }

  // Behavior & Provider checkboxes
  const checkboxFieldMap = [
    [chkAppFx, 'fxEnabled'],
    [chkAppProsody, 'prosodyEnabled'],
    [chkAppTrans, 'showTranslation'],
    [chkAppHeader, 'showTrackHeader'],
    [chkAppAutoHide, 'autoHideWhenPaused'],
    [chkAppHoverFade, 'fadeOnHoverLocked'],
    [chkAppTopmost, 'alwaysOnTop'],
    [chkAppFullscreen, 'autoHideFullscreen'],
    [chkAppExcludeCap, 'excludeFromCapture'],
    [chkAppLowRam, 'lowRamMode'],
    [chkAppAutostart, 'autostart'],
    [chkAppAutoCheckUpdates, 'autoCheckUpdates'],
    [chkAutoSyncCc, 'autoSyncWithCc'],
    [chkAutoSyncAudio, 'autoSyncWithAudio'],
    [chkProvAmll, 'enableAmll'],
    [chkProvLrclib, 'enableLrclib'],
    [chkProvQq, 'enableQqmusic'],
    [chkProvNetease, 'enableNetease'],
    [chkProvKugou, 'enableKugou'],
  ];
  for (const [el, key] of checkboxFieldMap) {
    el.addEventListener('change', async () => {
      if (key === 'lowRamMode') {
        el.disabled = true;
        try {
          await sendAppControl({ [key]: el.checked });
        } finally {
          el.disabled = false;
        }
        return;
      }
      void sendAppControl({ [key]: el.checked });
    });
  }

  btnAppClearCache.addEventListener('click', () => void sendAppControl({ action: 'clear_cache' }));
  btnAppOpenDir.addEventListener('click', () => void sendAppControl({ action: 'open_data_dir' }));

  // Update Check & Tester Feedback controls
  const btnCaptureFeedback = document.getElementById('btnCaptureFeedback');
  const captureFeedbackStatus = document.getElementById('captureFeedbackStatus');
  document.getElementById('btnFeedbackHistory').addEventListener('click', () => {
    void chrome.tabs.create({ url: chrome.runtime.getURL('feedback.html') });
  });
  btnCaptureFeedback.addEventListener('click', async () => {
    if (btnCaptureFeedback.disabled) return;
    btnCaptureFeedback.disabled = true;
    captureFeedbackStatus.classList.add('hidden');
    try {
      const F = globalThis.FloatLyricFeedback;
      const now = Date.now();
      const [tab] = await chrome.tabs.query({active: true, currentWindow: true});
      // Request both snapshots in parallel before opening a new tab. Never use
      // the last polled popup state or URL t= as the actual playback position.
      const [player, app, stored] = await Promise.all([
        tab?.id !== undefined ? chrome.tabs.sendMessage(tab.id, {type: 'FL_YT_FEEDBACK_SNAPSHOT'}).catch(() => null) : null,
        fetch(`${BRIDGE_BASE}/state`, {cache: 'no-store', signal: AbortSignal.timeout(1800)})
          .then(r => r.ok ? r.json() : null).catch(() => null),
        chrome.storage.local.get(null),
      ]);
      if (F.listReports(stored).length >= F.MAX_REPORTS) throw new Error('Đã đủ 100 ghi nhận. Mở Đã lưu để copy và xóa bớt.');
      const id = crypto.randomUUID();
      const record = F.capture({ id, now, tab, player, app, extensionVersion: EXT_VERSION });
      await chrome.storage.local.set({[F.PREFIX + id]: record});
      await chrome.tabs.create({url: chrome.runtime.getURL(`feedback.html?id=${id}`)});
    } catch (err) {
      captureFeedbackStatus.textContent = err?.message || 'Không lưu được ghi nhận. Thử lại.';
      captureFeedbackStatus.classList.remove('hidden');
    } finally {
      btnCaptureFeedback.disabled = false;
    }
  });

  btnCheckUpdate.addEventListener('click', async () => {
    btnCheckUpdate.disabled = true;
    btnCheckUpdateLabel.textContent = 'Đang kiểm tra...';
    const result = await sendAppControl({ action: 'check_update' });
    if (!result.ok) {
      btnCheckUpdate.disabled = false;
      btnCheckUpdateLabel.textContent = 'Kiểm tra cập nhật';
      updateInlineMsg.style.color = '#fb7185';
      updateInlineMsg.textContent = result.error;
      updateInlineMsg.style.display = 'block';
    }
  });

  btnOpenRelease.addEventListener('click', () => {
    const raw = appState?.updateStatus?.releaseUrl || '';
    const url = isAllowedReleaseUrl(raw) ? raw.trim() : RELEASE_URL_FALLBACK;
    chrome.tabs.create({ url }).catch(() => {});
  });

  btnCopyFeedback.addEventListener('click', async () => {
    if (btnCopyFeedback.disabled) return;
    btnCopyFeedback.disabled = true;
    feedbackInlineMsg.style.display = 'none';
    try {
      const res = await fetch(`${BRIDGE_BASE}/diagnostics`, { cache: 'no-store' });
      let data = null;
      try {
        data = await res.json();
      } catch {
        data = null;
      }
      if (!res.ok) {
        const code = data && typeof data.error === 'string' ? ` (${data.error})` : '';
        throw new Error(`HTTP ${res.status}${code}`);
      }
      if (!data?.ok || !data.reportText) {
        throw new Error('Không lấy được thông tin chẩn đoán từ App');
      }
      await navigator.clipboard.writeText(data.reportText);
      feedbackInlineMsg.style.color = '#4ade80';
      feedbackInlineMsg.textContent =
        '✓ Đã copy báo cáo lỗi & thông tin bài hát! Hãy dán (Ctrl+V) gửi cho tác giả.';
      feedbackInlineMsg.style.display = 'block';
    } catch (err) {
      feedbackInlineMsg.style.color = '#fb7185';
      const detail = err?.message ? `: ${err.message}` : '';
      feedbackInlineMsg.textContent = `⚠ Không copy được báo cáo${detail} (kiểm tra App đang mở).`;
      feedbackInlineMsg.style.display = 'block';
    } finally {
      btnCopyFeedback.disabled = false;
    }
  });

  // ================================================================
  // Init
  // ================================================================

  async function init() {
    const [tabs, connected, savedPref] = await Promise.all([
      chrome.tabs.query({ active: true, currentWindow: true }),
      fetchAppState(),
      chrome.storage.local.get(PAGE_PREF_KEY).catch(() => ({})),
    ]);

    activeTab = tabs?.[0] || null;
    const isMediaSite = Boolean(
      activeTab?.url && /^https:\/\/(www\.|music\.)?youtube\.com\//i.test(activeTab.url),
    );
    const savedPage = savedPref?.[PAGE_PREF_KEY];

    // If the user opened a YouTube tab BEFORE enabling/reloading the extension,
    // opening the popup automatically re-attaches content.js + injected.js (no F5 required!)
    if (isMediaSite && activeTab?.id) {
      void sendMsg({ type: 'FL_ENSURE_YT_ATTACH', tabId: activeTab.id }).then(() => {
        setTimeout(() => {
          void refreshYtTracklist();
          void fetchAppState();
        }, 280);
      });
    }

    if (connected && isMediaSite) {
      setPage('music', false, true);
    } else if (savedPage === 'app' || VALID_PAGES.has(savedPage)) {
      setPage(normalizePage(savedPage), false, true);
    } else {
      setPage('music', false, true);
    }
  }

  window.addEventListener('unload', stopAppPolling);
  void init().catch(() => {});
})();
