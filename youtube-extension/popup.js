// Popup controller for Float Lyric:
// Page 1: Read Mode & Web Story TTS Reader
// Page 2: Live Remote Control & Settings for Float Lyric Windows Desktop App
(function () {
  'use strict';

  const BRIDGE_BASE = 'http://127.0.0.1:18973';
  const PAGE_PREF_KEY = 'floatLyricPopupPage';

  // Header & Navigation
  const bridgePill = document.getElementById('bridgePill');
  const bridgeText = document.getElementById('bridgeText');
  const tabReader = document.getElementById('tabReader');
  const tabApp = document.getElementById('tabApp');
  const tabAppDot = document.getElementById('tabAppDot');
  const pageReader = document.getElementById('pageReader');
  const pageApp = document.getElementById('pageApp');

  // Page 1 (TTS Reader) elements
  const statusTitle = document.getElementById('statusTitle');
  const statusSite = document.getElementById('statusSite');
  const statusProgress = document.getElementById('statusProgress');
  const errorMsg = document.getElementById('errorMsg');
  const btnPlayPause = document.getElementById('btnPlayPause');
  const btnNextChapter = document.getElementById('btnNextChapter');
  const btnPrev = document.getElementById('btnPrev');
  const btnNext = document.getElementById('btnNext');
  const btnStop = document.getElementById('btnStop');
  const voiceSelect = document.getElementById('voiceSelect');
  const voiceWarn = document.getElementById('voiceWarn');
  const rateRange = document.getElementById('rateRange');
  const rateLabel = document.getElementById('rateLabel');
  const chkHighlightPage = document.getElementById('chkHighlightPage');
  const chkReadMode = document.getElementById('chkReadMode');
  const chkAutoNext = document.getElementById('chkAutoNext');

  // Page 2 (Desktop App Controls) elements
  const appOfflineView = document.getElementById('appOfflineView');
  const appOfflineTitle = document.getElementById('appOfflineTitle');
  const appOfflineDesc = document.getElementById('appOfflineDesc');
  const btnRetryApp = document.getElementById('btnRetryApp');
  const appOnlineView = document.getElementById('appOnlineView');

  const appTrackTitle = document.getElementById('appTrackTitle');
  const appTrackArtist = document.getElementById('appTrackArtist');
  const appSourceBadge = document.getElementById('appSourceBadge');
  const appLyricHint = document.getElementById('appLyricHint');
  const btnAppLock = document.getElementById('btnAppLock');
  const btnAppVisible = document.getElementById('btnAppVisible');
  const btnAppPlayPause = document.getElementById('btnAppPlayPause');
  const btnAppShowcase = document.getElementById('btnAppShowcase');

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

  const chkProvAmll = document.getElementById('chkProvAmll');
  const chkProvLrclib = document.getElementById('chkProvLrclib');
  const chkProvQq = document.getElementById('chkProvQq');
  const chkProvNetease = document.getElementById('chkProvNetease');
  const chkProvKugou = document.getElementById('chkProvKugou');
  const btnAppClearCache = document.getElementById('btnAppClearCache');
  const btnAppOpenDir = document.getElementById('btnAppOpenDir');

  let currentTtsState = null;
  let activeTab = null;
  let currentPage = 'reader';
  let appConnected = false;
  let appState = null;
  let activeDragCount = 0;
  let controlInFlight = 0;
  let controlQueue = Promise.resolve();
  let appPollTimer = null;
  let lastRenderedSyncTrackKey = '';
  let lastAutoOpenedRemixTrack = '';
  let lastRenderedYtTracklistKey = '';
  let lastAutoOpenedTracklistVideo = '';

  // ================================================================
  // Page Navigation
  // ================================================================

  function setPage(page, persist = true) {
    currentPage = page === 'app' ? 'app' : 'reader';
    const isApp = currentPage === 'app';

    tabReader.classList.toggle('active', !isApp);
    tabReader.setAttribute('aria-selected', String(!isApp));
    tabApp.classList.toggle('active', isApp);
    tabApp.setAttribute('aria-selected', String(isApp));

    pageReader.classList.toggle('active', !isApp);
    pageApp.classList.toggle('active', isApp);

    if (persist) {
      try {
        chrome.storage.local.set({ [PAGE_PREF_KEY]: currentPage });
      } catch {
        // Ignore
      }
    }

    if (isApp) {
      void fetchAppState();
      startAppPolling();
    } else {
      stopAppPolling();
    }
  }

  tabReader.addEventListener('click', () => setPage('reader', true));
  tabApp.addEventListener('click', () => setPage('app', true));

  bridgePill.addEventListener('click', () => {
    if (appConnected) {
      setPage(currentPage === 'app' ? 'reader' : 'app', true);
    } else {
      setPage('app', true);
      void fetchAppState();
    }
  });

  // ================================================================
  // Desktop App Bridge Sync (/state & /control)
  // ================================================================

  function setConnectionVisual(online, legacyBuild = false) {
    appConnected = online;
    bridgePill.classList.toggle('online', online);
    tabAppDot.classList.toggle('online', online);
    bridgeText.textContent = online ? 'Đã kết nối App' : legacyBuild ? 'Cần bản App mới' : 'Chưa mở App';

    appOnlineView.classList.toggle('hidden', !online);
    appOfflineView.classList.toggle('hidden', online);

    if (!online && legacyBuild) {
      appOfflineTitle.textContent = 'App đang chạy phiên bản cũ';
      appOfflineDesc.innerHTML =
        'Đã kết nối với Float Lyric nhưng bản hiện tại chưa hỗ trợ chỉnh từ xa. Hãy khởi động lại file <strong>float-lyric.exe</strong> mới nhất.';
    } else if (!online) {
      appOfflineTitle.textContent = 'Chưa kết nối với Float Lyric Desktop';
      appOfflineDesc.innerHTML =
        'Hãy mở ứng dụng <strong>float-lyric.exe</strong> trên Windows để chỉnh trực tiếp bù trễ lời, màu sắc, cỡ chữ và các thông số khác ngay tại đây.';
    }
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
    appOffsetRange.value = String(Math.max(-30000, Math.min(30000, ms)));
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
        empty.className = 'hint';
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
    } else {
      remixStatusBadge.classList.add('hidden');
    }

    if (activeDragCount === 0) {
      appLyricRateLabel.textContent = `${rate.toFixed(2)}x`;
      appLyricRateRange.value = Math.max(0.7, Math.min(1.5, rate)).toFixed(2);
    }
    for (const btn of ratePresetButtons) {
      const presetVal = Number(btn.dataset.rate || 1.0);
      btn.classList.toggle('active-pill', Math.abs(rate - presetVal) < 0.015);
    }
    remixAnchorsLabel.textContent = `${anchors} neo`;

    const hasLines = Array.isArray(st.syncPreviewLines) && st.syncPreviewLines.length > 0;
    btnTapSyncFirst.disabled = !hasLines;
    btnSaveWarpedLrc.disabled = !hasLines || (anchors === 0 && Math.abs(rate - 1.0) < 0.01 && (st.currentOffsetMs || 0) === 0);
    btnResetTimeMap.disabled = anchors === 0 && Math.abs(rate - 1.0) < 0.01 && (st.currentOffsetMs || 0) === 0;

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
    if (!st.visible) {
      appLyricHint.textContent =
        'Khung lời đang bị ẩn — bấm "🙈 Đang ẩn lời" (hoặc Ctrl+Alt+H) để hiện lại.';
      appLyricHint.style.display = 'block';
    } else if (st.showcaseActive) {
      appLyricHint.textContent =
        'Đang ở chế độ Chạy thử — bấm "✨ Đang chạy thử" lần nữa để quay về lời nhạc thật.';
      appLyricHint.style.display = 'block';
    } else if (st.trackTitle && st.bubblesCount === 0 && st.statusHint) {
      appLyricHint.textContent = st.statusHint;
      appLyricHint.style.display = 'block';
    } else {
      appLyricHint.style.display = 'none';
    }

    // Quick action buttons
    btnAppLock.textContent = st.locked ? '🔒 Đang khóa khung' : '🔓 Đang mở khung';
    btnAppLock.classList.toggle('active-pill', Boolean(st.locked));

    btnAppVisible.textContent = st.visible ? '👁 Đang hiện lời' : '🙈 Đang ẩn lời';
    btnAppVisible.classList.toggle('active-pill', !st.visible);

    btnAppPlayPause.textContent = st.isPlaying ? '⏸ Tạm dừng' : '▶ Phát nhạc';
    btnAppShowcase.textContent = st.showcaseActive ? '✨ Đang chạy thử' : '✨ Chạy thử';
    btnAppShowcase.classList.toggle('active-pill', Boolean(st.showcaseActive));

    // Offset, Remix Tempo / Tap-Sync & override
    if (activeDragCount === 0) {
      renderOffsetUi(st.currentOffsetMs || 0);
    }
    renderRemixUi(st);
    const isTtsSource = Boolean(st.sourceBadge && st.sourceBadge.startsWith('TTS'));
    btnAppRefetch.disabled = !st.trackTitle || Boolean(st.showcaseActive) || isTtsSource;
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
    chkAppTrans.checked = Boolean(st.showTranslation);
    chkAppHeader.checked = Boolean(st.showTrackHeader);
    chkAppAutoHide.checked = Boolean(st.autoHideWhenPaused);
    chkAppHoverFade.checked = Boolean(st.fadeOnHoverLocked);
    chkAppTopmost.checked = Boolean(st.alwaysOnTop);
    chkAppFullscreen.checked = Boolean(st.autoHideFullscreen);
    chkAppExcludeCap.checked = Boolean(st.excludeFromCapture);
    chkAppLowRam.checked = Boolean(st.lowRamMode);
    chkAppAutostart.checked = Boolean(st.autostart);

    chkProvAmll.checked = Boolean(st.enableAmll);
    chkProvLrclib.checked = Boolean(st.enableLrclib);
    chkProvQq.checked = Boolean(st.enableQqmusic);
    chkProvNetease.checked = Boolean(st.enableNetease);
    chkProvKugou.checked = Boolean(st.enableKugou);
  }

  async function fetchAppState() {
    try {
      const res = await fetch(`${BRIDGE_BASE}/state`, { cache: 'no-store' });
      if (res.ok) {
        const data = await res.json();
        if (data && data.ok) {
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

  function sendAppControl(patch) {
    controlInFlight += 1;
    controlQueue = controlQueue
      .then(async () => {
        const res = await fetch(`${BRIDGE_BASE}/control`, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(patch),
        });
        if (res.ok) {
          const data = await res.json();
          if (data && data.ok) {
            appState = data;
            // Only repaint controls once all queued rapid clicks settle so UI never flickers stale states
            if (controlInFlight <= 1) {
              renderAppState(data);
            }
          }
        } else if (res.status === 404) {
          setConnectionVisual(false, true);
        }
      })
      .catch(() => {
        setConnectionVisual(false, false);
      })
      .finally(() => {
        controlInFlight = Math.max(0, controlInFlight - 1);
      });
    return controlQueue;
  }

  function renderYtTracklist(info) {
    if (!info || !info.ok || !Array.isArray(info.tracks) || info.tracks.length < 2) {
      ytTracklistDetails.classList.add('hidden');
      return;
    }

    ytTracklistDetails.classList.remove('hidden');
    const count = info.tracks.length;
    const isManual = info.manualIdx !== null && info.manualIdx !== undefined;
    ytTracklistTitle.textContent = `🎵 List nhạc mô tả (${count} bài)`;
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
      : 'Mô tả không có mốc giờ · Bấm tên bài đúng lúc bắt đầu hát!';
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
      for (const tr of info.tracks) {
        const btn = document.createElement('button');
        btn.type = 'button';
        btn.className = 'sync-line-item';
        btn.dataset.trackIdx = String(tr.idx);
        const ts = document.createElement('span');
        ts.className = 'sync-line-ts';
        ts.textContent = tr.startSec !== null ? formatMmSs(tr.startSec) : `#${tr.idx + 1}`;
        const txt = document.createElement('span');
        txt.className = 'sync-line-txt';
        txt.textContent = tr.label || '';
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
      if (currentPage === 'app' && activeDragCount === 0 && controlInFlight === 0) {
        void fetchAppState();
        void refreshYtTracklist();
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
    let isDragging = false;
    const isRange = el.type === 'range';

    const endDrag = () => {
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

  // Bind Page 2 Controls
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

  btnAppPlayPause.addEventListener('click', () => {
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

  btnAppRefetch.addEventListener('click', () => void sendAppControl({ action: 'refetch_lyrics' }));
  btnAppClearOverride.addEventListener('click', () => void sendAppControl({ action: 'clear_override' }));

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
    [chkAppTrans, 'showTranslation'],
    [chkAppHeader, 'showTrackHeader'],
    [chkAppAutoHide, 'autoHideWhenPaused'],
    [chkAppHoverFade, 'fadeOnHoverLocked'],
    [chkAppTopmost, 'alwaysOnTop'],
    [chkAppFullscreen, 'autoHideFullscreen'],
    [chkAppExcludeCap, 'excludeFromCapture'],
    [chkAppLowRam, 'lowRamMode'],
    [chkAppAutostart, 'autostart'],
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

  // ================================================================
  // Page 1: TTS Web Story Reader Logic (Preserved)
  // ================================================================

  function loadVoices(selectedVoiceName) {
    chrome.tts.getVoices((voices) => {
      void chrome.runtime.lastError;
      const list = Array.isArray(voices) ? voices.slice() : [];

      list.sort((a, b) => {
        const score = (v) => {
          const lang = (v.lang || '').toLowerCase();
          const name = v.voiceName || '';
          let s = 0;
          if (lang.startsWith('vi')) s += 100;
          else if (lang.startsWith('en')) s += 50;
          if (/natural|neural|hoaimy|namminh/i.test(name)) s += 20;
          return s;
        };
        return score(b) - score(a);
      });

      const hasVi = list.some((v) => (v.lang || '').toLowerCase().startsWith('vi'));
      voiceWarn.style.display = hasVi ? 'none' : 'block';

      voiceSelect.innerHTML = '';
      const autoOpt = document.createElement('option');
      autoOpt.value = '';
      autoOpt.textContent = 'Tự động theo ngôn ngữ trang';
      voiceSelect.appendChild(autoOpt);

      for (const v of list) {
        if (!v.voiceName) continue;
        const opt = document.createElement('option');
        opt.value = v.voiceName;
        const langTag = v.lang ? ` (${v.lang})` : '';
        opt.textContent = `${v.voiceName}${langTag}`;
        voiceSelect.appendChild(opt);
      }

      if (selectedVoiceName) {
        voiceSelect.value = selectedVoiceName;
      }
    });
  }

  function renderTtsState(st) {
    currentTtsState = st;
    if (!st) return;

    const isActive = st.status === 'playing' || st.status === 'paused';
    const sameTab = activeTab && st.tabId === activeTab.id;

    if (st.status === 'playing') {
      btnPlayPause.textContent = sameTab ? '⏸ Tạm dừng' : '▶ Đọc trang này';
    } else if (st.status === 'paused' && sameTab) {
      btnPlayPause.textContent = '▶ Tiếp tục đọc';
    } else {
      btnPlayPause.textContent = '▶ Đọc trang này';
    }

    btnPrev.disabled = !isActive || st.currentIdx <= 0;
    btnNext.disabled = !isActive || st.currentIdx + 1 >= st.total;
    btnStop.disabled = !isActive && !activeTab?.id;

    if (isActive) {
      statusTitle.textContent = st.title || 'Đang đọc trang web';
      statusSite.textContent =
        st.status === 'playing'
          ? `Đang đọc · ${st.hostname || 'Web'}`
          : `Đang tạm dừng · ${st.hostname || 'Web'}`;
      statusProgress.textContent = st.total > 0 ? `Câu ${st.currentIdx + 1}/${st.total}` : '';
      btnNextChapter.disabled = !st.nextUrl && !activeTab;
    } else {
      statusTitle.textContent = activeTab?.title || 'Sẵn sàng đọc trang hiện tại';
      try {
        statusSite.textContent = activeTab?.url
          ? new URL(activeTab.url).hostname
          : 'Mở trang truyện hoặc báo';
      } catch {
        statusSite.textContent = 'Mở trang truyện hoặc báo';
      }
      statusProgress.textContent = '';
      btnNextChapter.disabled = !activeTab?.id;
    }

    if (st.lastError) {
      errorMsg.textContent = st.lastError;
      errorMsg.style.display = 'block';
    } else {
      errorMsg.style.display = 'none';
    }

    rateRange.value = String(st.rate || 1.1);
    rateLabel.textContent = `${Number(st.rate || 1.1).toFixed(1)}x`;
    chkHighlightPage.checked = st.highlightPage !== false;
    chkReadMode.checked = Boolean(st.readMode);
    chkAutoNext.checked = Boolean(st.autoNext);
    if (voiceSelect.options.length > 1) {
      voiceSelect.value = st.voiceName || '';
    }
  }

  async function requestOriginPermissionForActiveTab() {
    if (!activeTab?.url) return true;
    try {
      const u = new URL(activeTab.url);
      if (u.protocol !== 'http:' && u.protocol !== 'https:') return false;
      const originPattern = `${u.origin}/*`;
      const already = await chrome.permissions.contains({ origins: [originPattern] });
      if (already) return true;
      return await chrome.permissions.request({ origins: [originPattern] });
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

  btnPlayPause.addEventListener('click', async () => {
    if (!activeTab?.id) return;
    const sameTab = currentTtsState && currentTtsState.tabId === activeTab.id;
    if (currentTtsState?.status === 'playing' && sameTab) {
      const r = await sendMsg({ type: 'FL_TTS_PAUSE' });
      if (r?.state) renderTtsState(r.state);
      return;
    }
    if (currentTtsState?.status === 'paused' && sameTab) {
      const r = await sendMsg({ type: 'FL_TTS_RESUME' });
      if (r?.state) renderTtsState(r.state);
      return;
    }
    btnPlayPause.disabled = true;
    btnPlayPause.textContent = 'Đang tách chữ...';
    const r = await sendMsg({ type: 'FL_TTS_START_TAB', tabId: activeTab.id, fromSelection: false });
    btnPlayPause.disabled = false;
    if (r?.state) {
      renderTtsState(r.state);
    } else if (r?.error) {
      errorMsg.textContent = r.error;
      errorMsg.style.display = 'block';
      btnPlayPause.textContent = '▶ Đọc trang này';
    }
  });

  btnNextChapter.addEventListener('click', async () => {
    if (!activeTab?.id || btnNextChapter.disabled) return;
    btnNextChapter.disabled = true;
    try {
      await requestOriginPermissionForActiveTab();
      const targetTabId =
        currentTtsState && (currentTtsState.status === 'playing' || currentTtsState.status === 'paused')
          ? currentTtsState.tabId
          : activeTab.id;
      const r = await sendMsg({ type: 'FL_TTS_NEXT_CHAPTER', tabId: targetTabId });
      if (r && !r.ok && r.error) {
        errorMsg.textContent = r.error;
        errorMsg.style.display = 'block';
      }
    } finally {
      btnNextChapter.disabled = false;
    }
  });

  btnPrev.addEventListener('click', async () => {
    const r = await sendMsg({ type: 'FL_TTS_PREV' });
    if (r?.state) renderTtsState(r.state);
  });

  btnNext.addEventListener('click', async () => {
    const r = await sendMsg({ type: 'FL_TTS_NEXT' });
    if (r?.state) renderTtsState(r.state);
  });

  btnStop.addEventListener('click', async () => {
    const r = await sendMsg({ type: 'FL_TTS_STOP', tabId: activeTab?.id ?? null });
    if (r?.state) renderTtsState(r.state);
  });

  chkHighlightPage.addEventListener('change', async () => {
    const r = await sendMsg({
      type: 'FL_TTS_UPDATE_SETTINGS',
      highlightPage: chkHighlightPage.checked,
      tabId: activeTab?.id ?? null,
    });
    if (r?.state) renderTtsState(r.state);
  });

  voiceSelect.addEventListener('change', async () => {
    const r = await sendMsg({ type: 'FL_TTS_UPDATE_SETTINGS', voiceName: voiceSelect.value });
    if (r?.state) renderTtsState(r.state);
  });

  rateRange.addEventListener('input', () => {
    rateLabel.textContent = `${Number(rateRange.value).toFixed(1)}x`;
  });

  rateRange.addEventListener('change', async () => {
    const r = await sendMsg({ type: 'FL_TTS_UPDATE_SETTINGS', rate: Number(rateRange.value) });
    if (r?.state) renderTtsState(r.state);
  });

  chkReadMode.addEventListener('change', async () => {
    const r = await sendMsg({ type: 'FL_TTS_UPDATE_SETTINGS', readMode: chkReadMode.checked });
    if (r?.state) renderTtsState(r.state);
  });

  chkAutoNext.addEventListener('change', async () => {
    if (chkAutoNext.checked) {
      const granted = await requestOriginPermissionForActiveTab();
      if (!granted) {
        chkAutoNext.checked = false;
        errorMsg.textContent = 'Cần cấp quyền cho trang truyện này để tự đọc khi chuyển chương.';
        errorMsg.style.display = 'block';
        return;
      }
    }
    const r = await sendMsg({ type: 'FL_TTS_UPDATE_SETTINGS', autoNext: chkAutoNext.checked });
    if (r?.state) renderTtsState(r.state);
  });

  chrome.runtime.onMessage.addListener((msg) => {
    if (msg?.type === 'FL_TTS_STATE' && msg.state) {
      renderTtsState(msg.state);
    }
  });

  // ================================================================
  // Init (Smart default tab selection)
  // ================================================================

  async function init() {
    const [tabs, ttsResp, connected, savedPref] = await Promise.all([
      chrome.tabs.query({ active: true, currentWindow: true }),
      sendMsg({ type: 'FL_TTS_GET_STATE' }),
      fetchAppState(),
      chrome.storage.local.get(PAGE_PREF_KEY).catch(() => ({})),
    ]);

    activeTab = tabs?.[0] || null;
    const st = ttsResp?.state || null;
    loadVoices(st?.voiceName || '');
    renderTtsState(st);

    const ttsBusy = st && (st.status === 'playing' || st.status === 'paused');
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

    if (ttsBusy) {
      setPage('reader', false);
    } else if (connected && isMediaSite) {
      setPage('app', false);
    } else if (savedPage === 'app' || savedPage === 'reader') {
      setPage(savedPage, false);
    } else {
      setPage('reader', false);
    }
  }

  window.addEventListener('unload', stopAppPolling);
  void init();
})();
