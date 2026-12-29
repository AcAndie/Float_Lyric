// Popup controller for Float Lyric:
// 4-Tab Architecture: Music & Sync, Appearance, Web Story Reader (TTS), App Settings
(function () {
  'use strict';

  const BRIDGE_BASE = 'http://127.0.0.1:18973';
  const PAGE_PREF_KEY = 'floatLyricPopupPage';
  const PENDING_EXT_RELOAD_KEY = 'floatLyricPendingExtReload';
  const VALID_PAGES = new Set(['music', 'style', 'reader', 'settings']);

  // Header & 4-Tab Navigation
  const bridgePill = document.getElementById('bridgePill');
  const bridgeText = document.getElementById('bridgeText');
  const contentScroll = document.querySelector('.content-scroll');
  const tabButtons = Array.from(document.querySelectorAll('.tab-btn'));
  const tabMusicDot = document.getElementById('tabMusicDot');
  const tabReaderDot = document.getElementById('tabReaderDot');
  const tabSettingsDot = document.getElementById('tabSettingsDot');
  const pages = {
    music: document.getElementById('pageMusic'),
    style: document.getElementById('pageStyle'),
    reader: document.getElementById('pageReader'),
    settings: document.getElementById('pageSettings'),
  };

  // Reader (TTS) elements
  const statusTitle = document.getElementById('statusTitle');
  const statusSite = document.getElementById('statusSite');
  const statusProgress = document.getElementById('statusProgress');
  const errorMsg = document.getElementById('errorMsg');
  const btnPlayPause = document.getElementById('btnPlayPause');
  const btnPlayPauseLabel = document.getElementById('btnPlayPauseLabel');
  const icReaderPlayUse = document.getElementById('icReaderPlayUse');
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
  const appAiPlanBox = document.getElementById('appAiPlanBox');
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

  // Fix Song Title / Manual Search & AI Trigger elements
  const fixTitleBadge = document.getElementById('fixTitleBadge');
  const inpFixTitle = document.getElementById('inpFixTitle');
  const inpFixArtist = document.getElementById('inpFixArtist');
  const btnFixSearch = document.getElementById('btnFixSearch');
  const btnAiIdentify = document.getElementById('btnAiIdentify');
  const btnAiIdentifyLabel = document.getElementById('btnAiIdentifyLabel');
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
  const btnYtAiTracklist = document.getElementById('btnYtAiTracklist');
  const btnYtAiTracklistLabel = document.getElementById('btnYtAiTracklistLabel');
  const btnYtTracklistAuto = document.getElementById('btnYtTracklistAuto');
  const ytTracklistError = document.getElementById('ytTracklistError');
  const ytTracklistList = document.getElementById('ytTracklistList');

  // Optional AI settings elements
  const aiStatusBadge = document.getElementById('aiStatusBadge');
  const selAiPreset = document.getElementById('selAiPreset');
  const aiKeyField = document.getElementById('aiKeyField');
  const aiKeyState = document.getElementById('aiKeyState');
  const inpAiApiKey = document.getElementById('inpAiApiKey');
  const aiModelField = document.getElementById('aiModelField');
  const selAiModel = document.getElementById('selAiModel');
  const btnLoadAiModels = document.getElementById('btnLoadAiModels');
  const btnLoadAiModelsLabel = btnLoadAiModels ? btnLoadAiModels.querySelector('span') : null;
  const inpAiModelCustom = document.getElementById('inpAiModelCustom');
  const aiModelsOk = document.getElementById('aiModelsOk');
  const aiModelsErr = document.getElementById('aiModelsErr');
  const aiBaseUrlField = document.getElementById('aiBaseUrlField');
  const inpAiBaseUrl = document.getElementById('inpAiBaseUrl');
  const aiOptionsField = document.getElementById('aiOptionsField');
  const chkAiAutoVerify = document.getElementById('chkAiAutoVerify');
  const chkAiSendImages = document.getElementById('chkAiSendImages');
  const btnSaveAiSettings = document.getElementById('btnSaveAiSettings');

  const AI_PRESETS = {
    disabled: { provider: 'disabled', baseUrl: '', needsKey: false, showUrl: false, models: [] },
    gemini: {
      provider: 'gemini',
      baseUrl: '',
      needsKey: true,
      showUrl: false,
      models: [
        { id: 'gemini-2.5-flash-lite', label: 'Gemini 2.5 Flash-Lite (Nhanh nhất · Khuyên dùng)' },
        { id: 'gemini-2.5-flash', label: 'Gemini 2.5 Flash (Thông minh · Cân bằng)' },
        { id: 'gemini-2.0-flash', label: 'Gemini 2.0 Flash (Ổn định)' },
      ],
    },
    groq: {
      provider: 'open_ai_compatible',
      baseUrl: 'https://api.groq.com/openai/v1',
      needsKey: true,
      showUrl: false,
      models: [
        { id: 'meta-llama/llama-4-scout-17b-16e-instruct', label: 'Llama 4 Scout (Đọc ảnh Vision · Khuyên dùng)' },
        { id: 'llama-3.3-70b-versatile', label: 'Llama 3.3 70B (Chỉ đọc chữ · Chuẩn)' },
        { id: 'llama-3.1-8b-instant', label: 'Llama 3.1 8B Instant (Siêu nhanh)' },
        { id: 'qwen/qwen3-32b', label: 'Qwen 3 32B (Mạnh tiếng Trung/Nhật/Việt)' },
      ],
    },
    openai: {
      provider: 'open_ai_compatible',
      baseUrl: 'https://api.openai.com/v1',
      needsKey: true,
      showUrl: false,
      models: [
        { id: 'gpt-4o-mini', label: 'GPT-4o mini (Rẻ · Nhanh · Khuyên dùng)' },
        { id: 'gpt-4.1-mini', label: 'GPT-4.1 mini (Chuẩn xác cao)' },
        { id: 'gpt-4.1-nano', label: 'GPT-4.1 nano (Siêu nhẹ)' },
      ],
    },
    deepseek: {
      provider: 'open_ai_compatible',
      baseUrl: 'https://api.deepseek.com/v1',
      needsKey: true,
      showUrl: false,
      models: [
        { id: 'deepseek-chat', label: 'DeepSeek V3 Chat (Mạnh nhạc Hoa/Việt)' },
      ],
    },
    openrouter: {
      provider: 'open_ai_compatible',
      baseUrl: 'https://openrouter.ai/api/v1',
      needsKey: true,
      showUrl: false,
      models: [
        { id: 'google/gemini-2.5-flash-lite', label: 'Gemini 2.5 Flash-Lite' },
        { id: 'deepseek/deepseek-chat-v3-0324:free', label: 'DeepSeek V3 (Miễn phí)' },
        { id: 'meta-llama/llama-3.3-70b-instruct:free', label: 'Llama 3.3 70B (Miễn phí)' },
      ],
    },
    ollama: {
      provider: 'open_ai_compatible',
      baseUrl: 'http://localhost:11434/v1',
      needsKey: false,
      showUrl: true,
      models: [
        { id: 'gemma3:4b', label: 'Gemma 3 4B (Đọc ảnh Vision · Khuyên dùng)' },
        { id: 'qwen2.5vl:7b', label: 'Qwen 2.5 VL 7B (Vision · Mạnh Việt/Trung)' },
        { id: 'qwen2.5:7b', label: 'Qwen 2.5 7B (Chỉ đọc chữ · Việt/Trung)' },
        { id: 'qwen2.5:3b', label: 'Qwen 2.5 3B (Nhẹ cho máy yếu)' },
      ],
    },
    custom: {
      provider: 'open_ai_compatible',
      baseUrl: '',
      needsKey: true,
      showUrl: true,
      models: [],
    },
  };

  const PROVIDER_DISPLAY_NAMES = {
    amll: 'AMLL',
    lrclib: 'LRCLIB',
    qqmusic: 'QQ Music',
    netease: 'NetEase',
    kugou: 'Kugou',
    youtube_cc: 'YouTube CC',
  };

  function detectAiPresetFromState(provider, baseUrl) {
    if (!provider || provider === 'disabled') return 'disabled';
    if (provider === 'gemini') return 'gemini';
    const low = (baseUrl || '').toLowerCase();
    if (low.includes('groq.com')) return 'groq';
    if (low.includes('deepseek.com')) return 'deepseek';
    if (low.includes('openrouter.ai')) return 'openrouter';
    if (low.includes('localhost') || low.includes('127.0.0.1')) return 'ollama';
    if (!low || low.includes('api.openai.com')) return 'openai';
    return 'custom';
  }

  function populateAiModelSelect(presetKey, selectedModel, liveModels = []) {
    const preset = AI_PRESETS[presetKey] || AI_PRESETS.custom;
    selAiModel.innerHTML = '';
    const seen = new Set();
    const addOpt = (id, label) => {
      if (!id || seen.has(id)) return;
      seen.add(id);
      const opt = document.createElement('option');
      opt.value = id;
      opt.textContent = label || id;
      selAiModel.appendChild(opt);
    };

    for (const m of preset.models) {
      addOpt(m.id, m.label);
    }
    for (const liveId of liveModels) {
      addOpt(liveId, `${liveId} (Khả dụng)`);
    }
    if (selectedModel && !seen.has(selectedModel)) {
      addOpt(selectedModel, `${selectedModel} (Đang dùng)`);
    }
    const customOpt = document.createElement('option');
    customOpt.value = '__custom__';
    customOpt.textContent = '✏️ Tự nhập tên model khác...';
    selAiModel.appendChild(customOpt);

    if (selectedModel && seen.has(selectedModel)) {
      selAiModel.value = selectedModel;
      inpAiModelCustom.classList.add('hidden');
    } else if (selAiModel.options.length > 1) {
      selAiModel.selectedIndex = 0;
      inpAiModelCustom.classList.add('hidden');
    } else {
      selAiModel.value = '__custom__';
      inpAiModelCustom.value = selectedModel || '';
      inpAiModelCustom.classList.remove('hidden');
    }
  }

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

  // Auto-Updater & Tester Feedback elements
  const updateBanner = document.getElementById('updateBanner');
  const updateBannerTitle = document.getElementById('updateBannerTitle');
  const updateBannerTag = document.getElementById('updateBannerTag');
  const updateBannerNotes = document.getElementById('updateBannerNotes');
  const btnInstallUpdate = document.getElementById('btnInstallUpdate');
  const btnInstallUpdateLabel = document.getElementById('btnInstallUpdateLabel');
  const btnReloadExt = document.getElementById('btnReloadExt');
  const btnOpenRelease = document.getElementById('btnOpenRelease');
  const appVersionMeta = document.getElementById('appVersionMeta');
  const chkAppAutoCheckUpdates = document.getElementById('chkAppAutoCheckUpdates');
  const btnCheckUpdate = document.getElementById('btnCheckUpdate');
  const btnCheckUpdateLabel = document.getElementById('btnCheckUpdateLabel');
  const btnCopyFeedback = document.getElementById('btnCopyFeedback');
  const updateInlineMsg = document.getElementById('updateInlineMsg');
  const feedbackInlineMsg = document.getElementById('feedbackInlineMsg');

  let currentTtsState = null;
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
  let lastYtRawMeta = null;
  let aiSettingsSyncedOnce = false;
  let lastPrefilledTrackTitle = '';
  let lastPrefilledResolvedKey = '';
  let userEditedFixFields = false;
  let aiIdentifyPending = false;
  let aiIdentifySent = false;
  let aiIdentifyTimer = null;
  let pendingExtReloadTarget = '';

  const EXT_VERSION = chrome.runtime.getManifest?.().version || '';

  function presetMatchesSavedKey(presetKey) {
    if (!appState?.aiHasApiKey) return false;
    const savedPreset = detectAiPresetFromState(appState.aiProvider, appState.aiBaseUrl);
    return presetKey === savedPreset;
  }

  // ================================================================
  // 4-Tab Page Navigation
  // ================================================================

  function normalizePage(page) {
    if (page === 'app') return 'music';
    return VALID_PAGES.has(page) ? page : 'music';
  }

  function syncVisiblePage() {
    const isReader = currentPage === 'reader';
    const showOffline = !isReader && !appConnected;

    for (const btn of tabButtons) {
      const isMatch = btn.dataset.page === currentPage;
      btn.classList.toggle('active', isMatch);
      btn.setAttribute('aria-selected', String(isMatch));
    }

    appOfflineView.classList.toggle('hidden', !showOffline);

    for (const [key, el] of Object.entries(pages)) {
      if (!el) continue;
      const shouldShow = key === currentPage && (key === 'reader' || appConnected);
      el.classList.toggle('active', shouldShow);
    }

    // Keep update banner hidden on offline or reader tab (unless post-update extension reload is pending)
    if (updateBanner && !pendingExtReloadTarget) {
      if (isReader || !appConnected) {
        updateBanner.classList.add('hidden');
      } else if (appState?.updateStatus) {
        renderUpdateUi(appState.updateStatus, appState.appVersion || '');
      }
    }
  }

  function setPage(page, persist = true) {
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

    if (currentPage !== 'reader') {
      void fetchAppState();
      if (currentPage === 'music') {
        void refreshYtTracklist();
      }
      startAppPolling();
    } else {
      stopAppPolling();
    }
  }

  for (const btn of tabButtons) {
    btn.addEventListener('click', () => setPage(btn.dataset.page, true));
  }

  bridgePill.addEventListener('click', () => {
    if (currentPage === 'reader') {
      setPage('music', true);
    } else {
      void fetchAppState();
    }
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
      appLyricRateRange.value = Math.max(0.55, Math.min(1.85, rate)).toFixed(2);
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
          txt.textContent = c.consensusCount > 0 ? `${labelTitle} (${c.consensusCount + 1} nguồn)` : labelTitle;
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

    // AI execution plan transparency box (OCR from image + keywords + platform order + Vietnamese reason)
    const hasAiPlan =
      !st.showcaseActive &&
      (Boolean(st.aiOcrText) ||
        Boolean(st.aiReason) ||
        (st.resolvedSource && st.resolvedSource.startsWith('AI')) ||
        (Array.isArray(st.resolvedKeywords) && st.resolvedKeywords.length > 0));
    if (hasAiPlan) {
      appAiPlanBox.innerHTML = '';
      const appendRow = (lbl, val) => {
        if (!val) return;
        const row = document.createElement('div');
        row.className = 'ai-plan-row';
        const spanLbl = document.createElement('span');
        spanLbl.className = 'ai-plan-lbl';
        spanLbl.textContent = lbl;
        row.appendChild(spanLbl);
        row.appendChild(document.createTextNode(val));
        appAiPlanBox.appendChild(row);
      };
      if (st.aiOcrText) {
        appendRow('Đọc từ ảnh: ', st.aiOcrText);
      }
      if (Array.isArray(st.resolvedKeywords) && st.resolvedKeywords.length > 0) {
        appendRow('Từ khóa AI: ', st.resolvedKeywords.join(' · '));
      }
      if (Array.isArray(st.resolvedProviders) && st.resolvedProviders.length > 0) {
        const prettyProvs = st.resolvedProviders
          .map((p) => PROVIDER_DISPLAY_NAMES[p] || p)
          .join(' → ');
        appendRow('Nền tảng: ', prettyProvs);
      }
      if (st.aiReason) {
        appendRow('AI chọn vì: ', st.aiReason);
      }
      appAiPlanBox.style.display = appAiPlanBox.childNodes.length > 0 ? 'block' : 'none';
    } else {
      appAiPlanBox.style.display = 'none';
    }

    // Manual fix title box + AI trigger state
    const aiEnabled = st.aiProvider && st.aiProvider !== 'disabled';
    fixTitleBadge.classList.toggle('hidden', !st.hasQueryOverride);
    btnFixClear.classList.toggle('hidden', !st.hasQueryOverride);
    const isTts = Boolean(st.sourceBadge && st.sourceBadge.startsWith('TTS'));
    const aiRunningHint = Boolean(
      st.statusHint &&
        (st.statusHint.includes('AI đang nhận diện') || st.statusHint.includes('AI đang phân tích')),
    );
    if (
      aiIdentifyPending &&
      aiIdentifySent &&
      !aiRunningHint &&
      (st.matchedTitle || st.aiReason || st.statusHint)
    ) {
      aiIdentifyPending = false;
      aiIdentifySent = false;
      if (aiIdentifyTimer !== null) {
        clearTimeout(aiIdentifyTimer);
        aiIdentifyTimer = null;
      }
    }
    const aiBusy = aiIdentifyPending || aiRunningHint;
    btnFixSearch.disabled = !st.trackTitle || Boolean(st.showcaseActive) || isTts;
    btnAiIdentify.disabled =
      aiBusy || !aiEnabled || !st.trackTitle || Boolean(st.showcaseActive) || isTts;
    btnAiIdentifyLabel.textContent = aiBusy ? 'Đang phân tích...' : 'Dùng AI';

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

    // AI settings UI sync (avoid overwriting while user is editing!)
    const detectedPreset = detectAiPresetFromState(st.aiProvider, st.aiBaseUrl);
    const presetBadgeNames = {
      disabled: 'Đang tắt',
      gemini: st.aiHasApiKey ? 'Gemini' : 'Thiếu key',
      groq: st.aiHasApiKey ? 'Groq' : 'Thiếu key',
      openai: st.aiHasApiKey ? 'OpenAI' : 'Thiếu key',
      deepseek: st.aiHasApiKey ? 'DeepSeek' : 'Thiếu key',
      openrouter: st.aiHasApiKey ? 'OpenRouter' : 'Thiếu key',
      ollama: 'Ollama',
      custom: 'Tùy chỉnh',
    };
    const aiBadgeText = presetBadgeNames[detectedPreset] || 'Đang tắt';
    aiStatusBadge.textContent = aiBadgeText;
    aiStatusBadge.classList.remove('badge-muted', 'badge-accent', 'badge-warn');
    if (detectedPreset === 'disabled') {
      aiStatusBadge.classList.add('badge-muted');
    } else if (aiBadgeText === 'Thiếu key') {
      aiStatusBadge.classList.add('badge-warn');
    } else {
      aiStatusBadge.classList.add('badge-accent');
    }
    if (!aiSettingsSyncedOnce) {
      aiSettingsSyncedOnce = true;
      selAiPreset.value = detectedPreset;
      inpAiBaseUrl.value = st.aiBaseUrl || AI_PRESETS[detectedPreset]?.baseUrl || '';
      updateAiPresetUi(detectedPreset, Boolean(st.aiHasApiKey), st.aiModel || '');
    } else {
      const sameVendorKey = presetMatchesSavedKey(selAiPreset.value);
      aiKeyState.textContent = sameVendorKey ? 'Đã lưu key' : '';
    }
    chkAiAutoVerify.checked = st.aiAutoVerify !== false;
    chkAiSendImages.checked = Boolean(st.aiSendImages);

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

    // Quick action dock buttons (icons + concise labels)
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
    const isTtsSource = Boolean(st.sourceBadge && st.sourceBadge.startsWith('TTS'));
    const isCcSource = Boolean(st.sourceBadge && st.sourceBadge.startsWith('YouTube CC'));
    btnAppResyncCc.disabled =
      !st.trackTitle ||
      Boolean(st.showcaseActive) ||
      isTtsSource ||
      isCcSource ||
      st.bubblesCount === 0;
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

    // Auto-Updater & Version info
    const curAppVer = st.appVersion || '';
    appVersionMeta.textContent = EXT_VERSION
      ? `App v${curAppVer} · Ext v${EXT_VERSION}`
      : `App v${curAppVer}`;
    renderUpdateUi(st.updateStatus, curAppVer);
  }

  function renderUpdateUi(up, curAppVer) {
    const stage = up?.stage || 'idle';
    const latest = up?.latestVersion || '';
    const notes = (up?.releaseNotes || '').trim();
    const canSelf = up?.canSelfUpdate !== false;
    const extUpdated = up?.extensionUpdated === true;
    const hideBannerOnReader = currentPage === 'reader';

    // Clear stale reload banner once Extension has actually reloaded to match the App version!
    if (pendingExtReloadTarget && EXT_VERSION && curAppVer && EXT_VERSION === curAppVer) {
      pendingExtReloadTarget = '';
      chrome.storage.local.remove(PENDING_EXT_RELOAD_KEY).catch(() => {});
    }

    // Record reload target ONLY when the updater confirms `extensionUpdated === true`
    if (
      stage === 'ready_to_restart' &&
      extUpdated &&
      latest &&
      latest !== EXT_VERSION &&
      pendingExtReloadTarget !== latest
    ) {
      pendingExtReloadTarget = latest;
      chrome.storage.local.set({ [PENDING_EXT_RELOAD_KEY]: latest }).catch(() => {});
    }

    // Offer 1-click Extension reload ONLY when extension files were actually updated AND versions still differ
    const extNeedsReload =
      Boolean(curAppVer) &&
      (!EXT_VERSION || EXT_VERSION !== curAppVer) &&
      ((extUpdated && stage !== 'available' && stage !== 'downloading' && stage !== 'ready_to_restart') ||
        (Boolean(pendingExtReloadTarget) && curAppVer === pendingExtReloadTarget));

    if (extNeedsReload) {
      updateBanner.classList.remove('hidden');
      tabSettingsDot.classList.add('live');
      updateBannerTitle.textContent = `App đã cập nhật lên v${curAppVer}`;
      updateBannerTag.textContent = 'Cần nạp lại Ext';
      updateBannerNotes.textContent =
        'Bấm "Nạp lại Extension" bên dưới để tải bản Extension mới nhất (không cần mở chrome://extensions).';
      updateBannerNotes.classList.remove('hidden');
      btnInstallUpdate.classList.add('hidden');
      btnOpenRelease.classList.add('hidden');
      btnReloadExt.classList.remove('hidden');
      btnCheckUpdate.disabled = false;
      updateInlineMsg.style.display = 'none';
      return;
    }

    if (stage === 'error' && pendingExtReloadTarget) {
      pendingExtReloadTarget = '';
      chrome.storage.local.remove(PENDING_EXT_RELOAD_KEY).catch(() => {});
    }

    if (stage === 'available' || stage === 'downloading' || stage === 'ready_to_restart') {
      tabSettingsDot.classList.add('live');
      updateBanner.classList.toggle('hidden', hideBannerOnReader || !appConnected);
      btnReloadExt.classList.add('hidden');
      btnInstallUpdate.classList.remove('hidden');
      btnOpenRelease.classList.remove('hidden');
      updateBannerTag.textContent = latest ? `v${latest}` : '';

      if (stage === 'available') {
        updateBannerTitle.textContent = `Có bản Float Lyric mới v${latest}`;
        btnInstallUpdate.disabled = false;
        btnInstallUpdateLabel.textContent = canSelf ? 'Cập nhật 1-click' : 'Tải trên GitHub';
      } else if (stage === 'downloading') {
        updateBannerTitle.textContent = `Đang tải & cài v${latest}...`;
        btnInstallUpdate.disabled = true;
        btnInstallUpdateLabel.textContent = 'Đang cập nhật...';
      } else {
        updateBannerTitle.textContent = `Đã cài v${latest} · Đang khởi động lại...`;
        btnInstallUpdate.disabled = true;
        btnInstallUpdateLabel.textContent = 'Đang khởi động lại...';
      }

      if (notes) {
        updateBannerNotes.textContent = notes;
        updateBannerNotes.classList.remove('hidden');
      } else {
        updateBannerNotes.classList.add('hidden');
      }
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
          // Ignore stale poll responses if the user started dragging a slider or queued a control patch in-flight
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
          appState = data;
          // Only repaint controls once all queued rapid clicks settle so UI never flickers stale states
          if (controlInFlight <= 1) {
            renderAppState(data);
          }
          return { ok: true, state: data, status: res.status, error: '' };
        }
        if (res.status === 404) {
          setConnectionVisual(false, true);
        }
        const errMsg =
          (data && typeof data.error === 'string' && data.error) ||
          `Float Lyric Desktop từ chối yêu cầu (HTTP ${res.status}).`;
        return { ok: false, state: null, status: res.status, error: errMsg };
      } catch {
        setConnectionVisual(false, false);
        return {
          ok: false,
          state: null,
          status: 0,
          error: 'Không kết nối được Float Lyric Desktop (hãy kiểm tra app đang chạy).',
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

  function updateAiPresetUi(presetKey, hasKey, preferredModel = '', liveModels = []) {
    const preset = AI_PRESETS[presetKey] || AI_PRESETS.disabled;
    const on = presetKey !== 'disabled';
    aiKeyField.classList.toggle('hidden', !preset.needsKey);
    aiModelField.classList.toggle('hidden', !on);
    aiBaseUrlField.classList.toggle('hidden', !preset.showUrl);
    aiOptionsField.classList.toggle('hidden', !on);
    aiKeyState.textContent = hasKey ? 'Đã lưu key' : '';
    inpAiApiKey.placeholder = hasKey
      ? 'Đã lưu key (nhập mới để thay đổi)'
      : presetKey === 'gemini'
        ? 'Dán Google AI Studio API key'
        : 'Dán API key vào đây';
    if (preset.baseUrl && presetKey !== 'custom') {
      if (presetKey !== 'ollama' || !inpAiBaseUrl.value.trim()) {
        inpAiBaseUrl.value = preset.baseUrl;
      }
    }
    if (on) {
      populateAiModelSelect(presetKey, preferredModel, liveModels);
    }
    aiModelsOk.style.display = 'none';
    aiModelsErr.style.display = 'none';
  }

  function renderYtTracklist(info) {
    lastYtRawMeta = info?.rawMeta || null;
    const count = Array.isArray(info?.tracks) ? info.tracks.length : 0;
    const aiEnabled = Boolean(appState?.aiProvider && appState.aiProvider !== 'disabled');
    const isLongVideo = Number(info?.duration || 0) >= 600;
    const hasDescText = Boolean(info?.rawMeta?.description && info.rawMeta.description.length > 40);

    if (!info || !info.ok || (count < 2 && !(isLongVideo && hasDescText && aiEnabled))) {
      ytTracklistDetails.classList.add('hidden');
      return;
    }

    ytTracklistDetails.classList.remove('hidden');
    const isManual = info.manualIdx !== null && info.manualIdx !== undefined;
    ytTracklistTitle.textContent =
      count >= 2
        ? info.aiExtracted
          ? `AI List nhạc (${count} bài)`
          : `List nhạc mô tả (${count} bài)`
        : 'Video dài — Tách List nhạc bằng AI';
    ytTracklistBadge.textContent = isManual
      ? 'Đang chọn tay'
      : info.aiExtracted
        ? 'AI đã tách'
        : info.autoEnabled
          ? 'Tự đổi theo mốc'
          : count >= 2
            ? info.hasTimestamps
              ? 'Bấm để chọn'
              : 'Không có mốc giờ'
            : 'Chưa tách';
    ytTracklistHint.textContent =
      count < 2
        ? 'Video dài chưa tách được list tự động · Bấm "AI tách list" để đọc mô tả'
        : info.hasTimestamps
          ? info.autoEnabled
            ? 'Tự tìm lời từng bài theo mốc giờ · Bấm bài khác để đổi nhanh'
            : 'Video có mốc chương · Bấm tên bài nếu muốn tìm lời theo bài đó'
          : 'List không có mốc giờ · Bấm tên bài đúng lúc bắt đầu hát!';
    btnYtTracklistAuto.classList.toggle('hidden', !isManual);
    btnYtAiTracklist.classList.toggle('hidden', !aiEnabled || !lastYtRawMeta);

    if (info.autoEnabled && info.videoId && info.videoId !== lastAutoOpenedTracklistVideo) {
      lastAutoOpenedTracklistVideo = info.videoId;
      ytTracklistDetails.open = true;
    }

    const listKey = `${info.videoId || ''}|${count}|${info.hasTimestamps}|${Boolean(info.aiExtracted)}`;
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
      if (currentPage !== 'reader' && activeDragCount === 0 && controlInFlight === 0) {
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

  btnAppPlayPause.addEventListener('click', async () => {
    const src = String(appState?.sourceBadge || '');
    const appPlayingYoutube =
      !src || /youtube|list \(/i.test(src);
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

  // AI 1-hour compilation tracklist extractor (`POST /ai-tracklist`)
  btnYtAiTracklist.addEventListener('click', async () => {
    if (!activeTab?.id || !lastYtRawMeta || btnYtAiTracklist.disabled) return;
    btnYtAiTracklist.disabled = true;
    btnYtAiTracklistLabel.textContent = 'Đang tách...';
    ytTracklistError.style.display = 'none';
    try {
      const res = await fetch(`${BRIDGE_BASE}/ai-tracklist`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(lastYtRawMeta),
      });
      const data = await res.json();
      if (!data?.ok || !Array.isArray(data.tracks) || data.tracks.length === 0) {
        ytTracklistError.textContent =
          data?.error || 'AI không tìm thấy danh sách bài hát trong mô tả video này.';
        ytTracklistError.style.display = 'block';
      } else {
        await chrome.tabs.sendMessage(activeTab.id, {
          type: 'FL_YT_APPLY_AI_TRACKLIST',
          tracks: data.tracks,
        });
        lastRenderedYtTracklistKey = '';
        await refreshYtTracklist();
        setTimeout(() => void fetchAppState(), 350);
      }
    } catch {
      ytTracklistError.textContent = 'Không kết nối được Float Lyric Desktop để gọi AI.';
      ytTracklistError.style.display = 'block';
    } finally {
      btnYtAiTracklist.disabled = false;
      btnYtAiTracklistLabel.textContent = 'AI tách list';
    }
  });

  // Fix Song Title / Manual Search & AI Trigger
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
  btnAiIdentify.addEventListener('click', async () => {
    if (btnAiIdentify.disabled) return;
    aiIdentifyPending = true;
    aiIdentifySent = false;
    btnAiIdentify.disabled = true;
    btnAiIdentifyLabel.textContent = 'Đang phân tích...';
    if (aiIdentifyTimer !== null) clearTimeout(aiIdentifyTimer);
    aiIdentifyTimer = setTimeout(() => {
      aiIdentifyPending = false;
      aiIdentifySent = false;
      aiIdentifyTimer = null;
      if (appState) renderAppState(appState);
    }, 11000);
    // Grab a fresh live video frame right now (especially useful on 1-hour mixes or after dark MV intros!)
    let freshFrame = '';
    if (
      appState?.aiSendImages &&
      activeTab?.id &&
      activeTab?.url &&
      /^https:\/\/(www\.|music\.)?youtube\.com\//i.test(activeTab.url)
    ) {
      try {
        const cap = await Promise.race([
          chrome.tabs.sendMessage(activeTab.id, { type: 'FL_YT_CAPTURE_FRAME' }),
          new Promise((resolve) => setTimeout(() => resolve(null), 300)),
        ]);
        if (cap?.ok && typeof cap.videoFrameJpeg === 'string') {
          freshFrame = cap.videoFrameJpeg;
        }
      } catch {
        // Ignore if content script not ready
      }
    }
    const patch = { action: 'trigger_ai_identify' };
    if (freshFrame) patch.videoFrameJpeg = freshFrame;
    aiIdentifySent = true;
    void sendAppControl(patch);
  });

  // Optional AI Settings panel (Preset + Model Dropdown + Live Model Loader)
  selAiPreset.addEventListener('change', () => {
    const key = selAiPreset.value;
    const preset = AI_PRESETS[key] || AI_PRESETS.disabled;
    if (key === 'custom') {
      const curUrl = (inpAiBaseUrl.value || '').trim().toLowerCase();
      const isPresetUrl = Object.values(AI_PRESETS).some(
        (p) => p.baseUrl && curUrl === p.baseUrl.toLowerCase(),
      );
      if (isPresetUrl) {
        inpAiBaseUrl.value = '';
      }
    } else if (preset.baseUrl) {
      inpAiBaseUrl.value = preset.baseUrl;
    }
    inpAiApiKey.value = '';
    updateAiPresetUi(key, presetMatchesSavedKey(key), '');
  });

  selAiModel.addEventListener('change', () => {
    const isCustom = selAiModel.value === '__custom__';
    inpAiModelCustom.classList.toggle('hidden', !isCustom);
    if (isCustom) inpAiModelCustom.focus();
  });

  btnLoadAiModels.addEventListener('click', async () => {
    const key = selAiPreset.value;
    const preset = AI_PRESETS[key];
    if (!preset || preset.provider === 'disabled' || btnLoadAiModels.disabled) return;
    btnLoadAiModels.disabled = true;
    if (btnLoadAiModelsLabel) btnLoadAiModelsLabel.textContent = '...';
    aiModelsOk.style.display = 'none';
    aiModelsErr.style.display = 'none';
    try {
      const baseUrl = preset.showUrl
        ? (inpAiBaseUrl.value || '').trim() || preset.baseUrl
        : preset.baseUrl;
      const res = await fetch(`${BRIDGE_BASE}/ai-models`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          provider: preset.provider,
          apiKey: (inpAiApiKey.value || '').trim(),
          baseUrl,
        }),
      });
      const data = await res.json();
      if (!data?.ok || !Array.isArray(data.models) || data.models.length === 0) {
        aiModelsErr.textContent = data?.error || 'Không tìm thấy model khả dụng nào.';
        aiModelsErr.style.display = 'block';
      } else {
        const curModel =
          selAiModel.value === '__custom__' ? inpAiModelCustom.value.trim() : selAiModel.value;
        populateAiModelSelect(key, curModel, data.models);
        aiModelsOk.textContent = `✓ Đã tải ${data.models.length} model khả dụng!`;
        aiModelsOk.style.display = 'block';
      }
    } catch {
      aiModelsErr.textContent = 'Không kết nối được Float Lyric Desktop để tải model.';
      aiModelsErr.style.display = 'block';
    } finally {
      btnLoadAiModels.disabled = false;
      if (btnLoadAiModelsLabel) btnLoadAiModelsLabel.textContent = 'Tải';
    }
  });

  btnSaveAiSettings.addEventListener('click', async () => {
    const key = selAiPreset.value;
    const preset = AI_PRESETS[key] || AI_PRESETS.disabled;
    const chosenModel =
      selAiModel.value === '__custom__'
        ? (inpAiModelCustom.value || '').trim()
        : (selAiModel.value || '').trim();
    const baseUrl = preset.showUrl
      ? (inpAiBaseUrl.value || '').trim() || preset.baseUrl
      : preset.baseUrl;
    const patch = {
      aiProvider: preset.provider,
      aiModel: chosenModel,
      aiBaseUrl: baseUrl,
      aiAutoVerify: chkAiAutoVerify.checked,
      aiSendImages: chkAiSendImages.checked,
    };
    const typedKey = (inpAiApiKey.value || '').trim();
    if (typedKey) {
      patch.aiApiKey = typedKey;
    } else if (key === 'ollama') {
      patch.aiApiKey = '';
    }
    btnSaveAiSettings.disabled = true;
    try {
      const result = await sendAppControl(patch);
      if (!result?.ok || !result.state) {
        // Preserve the user's typed API key & show actual failure instead of a false green success!
        aiModelsOk.style.display = 'none';
        aiModelsErr.textContent =
          result?.error || 'Lưu cài đặt AI thất bại — kiểm tra kết nối Float Lyric Desktop.';
        aiModelsErr.style.display = 'block';
        return;
      }

      const normUrl = (u) => String(u || '').trim().replace(/\/+$/, '');
      if (
        preset.provider === 'open_ai_compatible' &&
        normUrl(baseUrl) &&
        normUrl(result.state.aiBaseUrl) !== normUrl(baseUrl)
      ) {
        aiModelsOk.style.display = 'none';
        aiModelsErr.textContent =
          'Endpoint URL không hợp lệ hoặc bị chặn bởi bộ lọc chống SSRF (chỉ chấp nhận HTTPS hoặc http://localhost cho Ollama).';
        aiModelsErr.style.display = 'block';
        return;
      }
      if (
        preset.provider === 'gemini' &&
        chosenModel &&
        result.state.aiModel !== chosenModel
      ) {
        aiModelsOk.style.display = 'none';
        aiModelsErr.textContent = 'Tên model Gemini không hợp lệ (chỉ chứa chữ, số, ".", "_" hoặc "-").';
        aiModelsErr.style.display = 'block';
        return;
      }

      inpAiApiKey.value = '';
      const hasSaved = Boolean(result.state.aiHasApiKey);
      aiKeyState.textContent = hasSaved ? 'Đã lưu key' : '';
      aiModelsErr.style.display = 'none';
      aiModelsOk.textContent =
        key === 'disabled'
          ? '✓ Đã tắt chế độ AI.'
          : preset.needsKey && !hasSaved
            ? '⚠️ Đã đổi hãng — hãy dán API key mới cho hãng này'
            : `✓ Đã lưu: ${chosenModel || 'mặc định'}`;
      aiModelsOk.style.display = 'block';
      void refreshYtTracklist();
    } finally {
      btnSaveAiSettings.disabled = false;
    }
  });

  btnAppResyncCc.addEventListener('click', () => void sendAppControl({ action: 'resync_with_cc' }));
  btnAppRefetch.addEventListener('click', () => void sendAppControl({ action: 'refetch_lyrics' }));
  btnAppClearOverride.addEventListener('click', () => void sendAppControl({ action: 'clear_override' }));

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
    [chkAiAutoVerify, 'aiAutoVerify'],
    [chkAiSendImages, 'aiSendImages'],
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

  // Auto-Updater & Tester Feedback controls
  btnCheckUpdate.addEventListener('click', () => {
    btnCheckUpdate.disabled = true;
    btnCheckUpdateLabel.textContent = 'Đang kiểm tra...';
    void sendAppControl({ action: 'check_update' });
  });

  btnInstallUpdate.addEventListener('click', () => {
    btnInstallUpdate.disabled = true;
    btnInstallUpdateLabel.textContent = 'Đang tải...';
    void sendAppControl({ action: 'install_update' });
  });

  btnReloadExt.addEventListener('click', async () => {
    pendingExtReloadTarget = '';
    try {
      await chrome.storage.local.remove(PENDING_EXT_RELOAD_KEY);
    } catch {
      // Ignore
    }
    chrome.runtime.reload();
  });

  btnOpenRelease.addEventListener('click', () => {
    void sendAppControl({ action: 'open_release_page' });
  });

  btnCopyFeedback.addEventListener('click', async () => {
    if (btnCopyFeedback.disabled) return;
    btnCopyFeedback.disabled = true;
    feedbackInlineMsg.style.display = 'none';
    try {
      const res = await fetch(`${BRIDGE_BASE}/diagnostics`, { cache: 'no-store' });
      const data = await res.json();
      if (!data?.ok || !data.reportText) {
        throw new Error('Không lấy được thông tin chẩn đoán từ App');
      }
      await navigator.clipboard.writeText(data.reportText);
      feedbackInlineMsg.style.color = '#4ade80';
      feedbackInlineMsg.textContent =
        '✓ Đã copy báo cáo lỗi & thông tin bài hát! Hãy dán (Ctrl+V) gửi cho tác giả.';
      feedbackInlineMsg.style.display = 'block';
    } catch {
      feedbackInlineMsg.style.color = '#fb7185';
      feedbackInlineMsg.textContent = '⚠ Không copy được báo cáo (kiểm tra App đang mở).';
      feedbackInlineMsg.style.display = 'block';
    } finally {
      btnCopyFeedback.disabled = false;
    }
  });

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

    tabReaderDot.classList.toggle('live', isActive);

    if (st.status === 'playing' && sameTab) {
      icReaderPlayUse.setAttribute('href', '#ic-pause');
      btnPlayPauseLabel.textContent = 'Tạm dừng';
    } else if (st.status === 'paused' && sameTab) {
      icReaderPlayUse.setAttribute('href', '#ic-play');
      btnPlayPauseLabel.textContent = 'Tiếp tục đọc';
    } else {
      icReaderPlayUse.setAttribute('href', '#ic-play');
      btnPlayPauseLabel.textContent = 'Đọc trang này';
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
      if (st.total > 0) {
        statusProgress.textContent = `Câu ${st.currentIdx + 1}/${st.total}`;
        statusProgress.classList.remove('hidden');
      } else {
        statusProgress.textContent = '';
        statusProgress.classList.add('hidden');
      }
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
      statusProgress.classList.add('hidden');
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
    btnPlayPauseLabel.textContent = 'Đang tách chữ...';
    const r = await sendMsg({ type: 'FL_TTS_START_TAB', tabId: activeTab.id, fromSelection: false });
    btnPlayPause.disabled = false;
    if (r?.state) {
      renderTtsState(r.state);
    } else {
      if (r?.error) {
        errorMsg.textContent = r.error;
        errorMsg.style.display = 'block';
      }
      if (currentTtsState) {
        renderTtsState(currentTtsState);
      } else {
        icReaderPlayUse.setAttribute('href', '#ic-play');
        btnPlayPauseLabel.textContent = 'Đọc trang này';
      }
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
    const savedReload = await chrome.storage.local
      .get(PENDING_EXT_RELOAD_KEY)
      .catch(() => ({}));
    if (savedReload && typeof savedReload[PENDING_EXT_RELOAD_KEY] === 'string') {
      pendingExtReloadTarget = savedReload[PENDING_EXT_RELOAD_KEY];
    }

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
      setPage('music', false);
    } else if (savedPage === 'app' || VALID_PAGES.has(savedPage)) {
      setPage(normalizePage(savedPage), false);
    } else if (connected) {
      setPage('music', false);
    } else {
      setPage('reader', false);
    }
  }

  window.addEventListener('unload', stopAppPolling);
  void init().catch(() => {});
})();
