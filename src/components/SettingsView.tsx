import React, { useEffect, useRef, useState } from 'react';
import {
  Search,
  Lock,
  Unlock,
  Pin,
  RotateCcw,
  Trash2,
  Loader2,
  Play,
  FileText,
  SlidersHorizontal,
  Music2,
  Keyboard,
  Minus,
  Plus,
  Check,
  Radio,
} from 'lucide-react';
import {
  AURORA_PALETTES,
  AuroraThemeId,
  CornerPosition,
  DEFAULT_WALLPAPER_SETTINGS,
  LrclibResult,
  WallpaperSettings,
} from '../types/lyrics';
import {
  broadcastManualLyrics,
  broadcastOffsetUpdate,
  broadcastSettingsUpdate,
  broadcastShowcaseCommand,
  getClickThroughState,
  isTauriEnvironment,
  requestSmtcSnapshot,
  setAlwaysOnTop,
  setClickThrough,
  snapToCorner,
  tauriListen,
  TauriSmtcUpdate,
} from '../services/tauriBridge';
import {
  clearLyricsCache,
  getLyricsCacheStats,
  getSavedTrackOffset,
  getTrackSignature,
  searchLrclib,
  setSavedTrackOffset,
  setSavedTrackOverride,
} from '../services/lyricsMatcher';
import { formatTime, hasEnhancedWordTimestamps } from '../utils/lrcParser';

const SETTINGS_STORAGE_KEY = 'lumilyric_settings_v1';

function loadSavedSettings(): WallpaperSettings {
  try {
    const raw = localStorage.getItem(SETTINGS_STORAGE_KEY);
    if (!raw) return DEFAULT_WALLPAPER_SETTINGS;
    return { ...DEFAULT_WALLPAPER_SETTINGS, ...JSON.parse(raw) };
  } catch {
    return DEFAULT_WALLPAPER_SETTINGS;
  }
}

type SettingsTab = 'display' | 'lyrics' | 'shortcuts';

export const SettingsView: React.FC = () => {
  const [tab, setTab] = useState<SettingsTab>('display');
  const [settings, setSettings] = useState<WallpaperSettings>(loadSavedSettings);
  const [locked, setLocked] = useState<boolean>(false);
  const [smtc, setSmtc] = useState<TauriSmtcUpdate | null>(null);
  const [trackOffsetMs, setTrackOffsetMs] = useState<number>(0);

  // Manual LRCLIB search & LRC override
  const [searchQuery, setSearchQuery] = useState('');
  const [searching, setSearching] = useState(false);
  const [results, setResults] = useState<LrclibResult[]>([]);
  const [customLrc, setCustomLrc] = useState('');
  const [feedback, setFeedback] = useState('');
  const [cacheStats, setCacheStats] = useState(() => getLyricsCacheStats());
  const lrcFileInputRef = useRef<HTMLInputElement | null>(null);

  const inTauri = isTauriEnvironment();
  const currentSig = smtc?.title ? getTrackSignature(smtc.title, smtc.artist) : '';

  useEffect(() => {
    document.documentElement.style.backgroundColor = '#070D1B';
    document.body.style.backgroundColor = '#070D1B';

    let unlistenLock = () => {};
    let unlistenSmtc = () => {};
    let unlistenCorner = () => {};
    let unlistenOffset = () => {};

    void (async () => {
      const initialLocked = await getClickThroughState();
      setLocked(initialLocked);
      const snap = await requestSmtcSnapshot();
      if (snap) {
        setSmtc(snap);
        const sig = getTrackSignature(snap.title, snap.artist);
        setTrackOffsetMs(getSavedTrackOffset(sig));
        setSearchQuery([snap.title, snap.artist].filter(Boolean).join(' '));
      }

      unlistenLock = await tauriListen<boolean>('widget://lock-changed', (val) => setLocked(val));
      unlistenCorner = await tauriListen<string>('widget://corner-changed', (corner) => {
        setSettings((prev) => ({ ...prev, corner: corner as CornerPosition }));
      });
      unlistenOffset = await tauriListen<string>('widget://offset-changed', (raw) => {
        try {
          const payload = JSON.parse(raw) as { signature: string; offsetMs: number };
          setTrackOffsetMs(payload.offsetMs);
        } catch {
          // Ignore
        }
      });
      unlistenSmtc = await tauriListen<TauriSmtcUpdate>('smtc://update', (payload) => {
        setSmtc((prev) => {
          const changed = !prev || prev.title !== payload.title || prev.artist !== payload.artist;
          if (changed) {
            const sig = getTrackSignature(payload.title, payload.artist);
            setTrackOffsetMs(getSavedTrackOffset(sig));
            setSearchQuery([payload.title, payload.artist].filter(Boolean).join(' '));
          }
          return payload;
        });
        setCacheStats(getLyricsCacheStats());
      });
    })();

    return () => {
      unlistenLock();
      unlistenSmtc();
      unlistenCorner();
      unlistenOffset();
    };
  }, []);

  const updateSettings = (patch: Partial<WallpaperSettings>) => {
    setSettings((prev) => {
      const next = { ...prev, ...patch };
      try {
        localStorage.setItem(SETTINGS_STORAGE_KEY, JSON.stringify(next));
      } catch {
        // Ignore
      }
      void broadcastSettingsUpdate(next);
      return next;
    });
  };

  const handleToggleLock = async () => {
    const next = await setClickThrough(!locked);
    setLocked(next);
  };

  const handleSnapCorner = async (corner: CornerPosition) => {
    updateSettings({ corner });
    await snapToCorner(corner);
  };

  const handleToggleAlwaysOnTop = async (enabled: boolean) => {
    updateSettings({ alwaysOnTop: enabled });
    await setAlwaysOnTop(enabled);
  };

  const handleAdjustOffset = (nextOffset: number) => {
    const clamped = Math.max(-5000, Math.min(5000, Math.round(nextOffset)));
    setTrackOffsetMs(clamped);
    if (currentSig) {
      setSavedTrackOffset(currentSig, clamped);
      void broadcastOffsetUpdate({ signature: currentSig, offsetMs: clamped });
    } else {
      updateSettings({ syncOffsetMs: clamped });
    }
    setCacheStats(getLyricsCacheStats());
  };

  const handleSearchLyrics = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!searchQuery.trim()) return;
    setSearching(true);
    setFeedback('');
    const list = await searchLrclib(searchQuery);
    setResults(list);
    if (list.length === 0) {
      setFeedback('Không tìm thấy lời trên LRCLIB. Hãy thử gõ ngắn gọn tên bài + ca sĩ.');
    }
    setSearching(false);
  };

  const handleApplyLrclibResult = (item: LrclibResult) => {
    const rawLrc = item.syncedLyrics || item.plainLyrics || '';
    if (!rawLrc) return;
    const sig = currentSig || getTrackSignature(item.trackName, item.artistName);
    setSavedTrackOverride(sig, rawLrc);
    void broadcastManualLyrics({
      signature: sig,
      title: smtc?.title || item.trackName,
      artist: smtc?.artist || item.artistName,
      duration: smtc?.duration || item.duration || 180,
      rawLrc,
    });
    setCacheStats(getLyricsCacheStats());
    setFeedback(`Đã áp dụng & lưu lời cho "${smtc?.title || item.trackName}".`);
  };

  const handleApplyCustomLrc = () => {
    const trimmed = customLrc.trim();
    if (!trimmed) return;
    const title = smtc?.title || 'Lời tùy chỉnh';
    const artist = smtc?.artist || 'Local LRC';
    const sig = currentSig || getTrackSignature(title, artist);
    setSavedTrackOverride(sig, trimmed);
    void broadcastManualLyrics({
      signature: sig,
      title,
      artist,
      duration: smtc?.duration || 180,
      rawLrc: trimmed,
    });
    setCacheStats(getLyricsCacheStats());
    setFeedback(`Đã lưu lời .lrc riêng cho "${title}".`);
  };

  const handleLrcFileUpload = async (file: File) => {
    const text = await file.text();
    setCustomLrc(text);
  };

  const handleClearCache = () => {
    clearLyricsCache();
    setCacheStats(getLyricsCacheStats());
    setFeedback('Đã xóa bộ nhớ đệm lời LRCLIB (giữ nguyên offset & lời bạn đã tự gán).');
  };

  const corners: Array<{ id: CornerPosition; label: string }> = [
    { id: 'top-left', label: 'Góc trên trái' },
    { id: 'top-right', label: 'Góc trên phải' },
    { id: 'bottom-left', label: 'Góc dưới trái' },
    { id: 'bottom-right', label: 'Góc dưới phải' },
  ];

  return (
    <div className="flex h-screen w-screen flex-col bg-[#070D1B] text-slate-100 select-none">
      {/* Header + Now Playing Bar */}
      <header className="border-b border-white/10 bg-[#0A1326] px-5 py-4">
        <div className="flex items-center justify-between gap-3">
          <div>
            <h1 className="font-[family-name:var(--font-display)] text-base font-bold tracking-tight text-white">
              Float Lyric
            </h1>
            <p className="text-[11px] text-slate-400">
              Widget lời nhạc góc màn hình · Windows SMTC
            </p>
          </div>
          <button
            type="button"
            onClick={() => void handleToggleLock()}
            className={`flex items-center gap-1.5 rounded-xl px-3 py-1.5 text-xs font-semibold transition-colors ${
              locked
                ? 'border border-teal-400/40 bg-teal-400/15 text-teal-200 hover:bg-teal-400/25'
                : 'border border-amber-400/40 bg-amber-400/15 text-amber-200 hover:bg-amber-400/25'
            }`}
          >
            {locked ? <Lock className="h-3.5 w-3.5" /> : <Unlock className="h-3.5 w-3.5" />}
            <span>{locked ? 'Đang khóa xuyên chuột' : 'Đang mở để kéo'}</span>
          </button>
        </div>

        {/* Live SMTC status */}
        <div className="mt-3 flex items-center justify-between gap-3 rounded-xl border border-white/10 bg-white/[0.03] px-3 py-2">
          <div className="flex min-w-0 items-center gap-2.5">
            <Radio
              className={`h-4 w-4 shrink-0 ${
                smtc?.state === 'playing' ? 'text-teal-300' : 'text-slate-500'
              }`}
            />
            <div className="min-w-0">
              <p className="truncate text-xs font-semibold text-white">
                {smtc?.title || 'Chưa phát hiện nhạc đang phát'}
              </p>
              <p className="truncate text-[11px] text-slate-400">
                {smtc?.title
                  ? `${smtc.artist || 'Không rõ nghệ sĩ'} · ${smtc.state === 'playing' ? 'Đang phát' : 'Tạm dừng'}${
                      smtc.sourceAppId ? ` · ${smtc.sourceAppId.split('!')[0]}` : ''
                    }`
                  : 'Mở Spotify, YouTube (Chrome/Edge), Apple Music hoặc VLC để tự động đồng bộ'}
              </p>
            </div>
          </div>
        </div>
      </header>

      {/* Tabs */}
      <div className="px-5 pt-3">
        <div className="grid grid-cols-3 gap-1 rounded-xl bg-white/[0.05] p-1">
          {(
            [
              { id: 'display', label: 'Góc & Hiệu ứng', icon: SlidersHorizontal },
              { id: 'lyrics', label: 'Lời & Đồng bộ', icon: Music2 },
              { id: 'shortcuts', label: 'Thử & Phím tắt', icon: Keyboard },
            ] as const
          ).map((item) => {
            const Icon = item.icon;
            const active = tab === item.id;
            return (
              <button
                key={item.id}
                type="button"
                onClick={() => setTab(item.id)}
                className={`flex items-center justify-center gap-1.5 rounded-lg py-2 text-xs font-medium transition-all ${
                  active
                    ? 'bg-teal-400/20 text-teal-200'
                    : 'text-slate-400 hover:bg-white/[0.05] hover:text-slate-200'
                }`}
              >
                <Icon className="h-3.5 w-3.5" />
                <span>{item.label}</span>
              </button>
            );
          })}
        </div>
      </div>

      {/* Body */}
      <main className="aurora-scroll flex-1 overflow-y-auto px-5 py-4 space-y-5">
        {tab === 'display' && (
          <>
            {/* Corner Snapping */}
            <section className="space-y-2">
              <div className="flex items-center justify-between">
                <h2 className="text-xs font-semibold uppercase tracking-wider text-slate-400">
                  Vị trí góc màn hình
                </h2>
                <span className="text-[11px] text-slate-500">Hoặc mở khóa để kéo tự do</span>
              </div>
              <div className="grid grid-cols-2 gap-2">
                {corners.map((c) => {
                  const active = settings.corner === c.id;
                  return (
                    <button
                      key={c.id}
                      type="button"
                      onClick={() => void handleSnapCorner(c.id)}
                      className={`flex items-center justify-center gap-1.5 rounded-xl border px-3 py-2 text-xs font-medium transition-colors ${
                        active
                          ? 'border-teal-400/50 bg-teal-400/15 text-teal-200'
                          : 'border-white/10 bg-white/[0.03] text-slate-300 hover:bg-white/[0.07]'
                      }`}
                    >
                      <Pin className="h-3.5 w-3.5" />
                      <span>{c.label}</span>
                    </button>
                  );
                })}
              </div>
            </section>

            {/* Theme Palette */}
            <section className="space-y-2 border-t border-white/10 pt-4">
              <h2 className="text-xs font-semibold uppercase tracking-wider text-slate-400">
                Sắc ánh sáng cực quang
              </h2>
              <div className="grid grid-cols-3 gap-2">
                {Object.values(AURORA_PALETTES).map((p) => {
                  const active = settings.theme === p.id;
                  return (
                    <button
                      key={p.id}
                      type="button"
                      onClick={() => updateSettings({ theme: p.id as AuroraThemeId })}
                      className={`flex flex-col items-center gap-2 rounded-xl border p-2.5 text-center transition-all ${
                        active
                          ? 'border-teal-400/55 bg-white/[0.09]'
                          : 'border-white/10 bg-white/[0.03] hover:bg-white/[0.06]'
                      }`}
                    >
                      <span
                        className="h-6 w-6 rounded-full border border-white/25"
                        style={{
                          background: `radial-gradient(circle at 30% 30%, ${p.orbCore}, ${p.accentHex} 55%, ${p.bgBottom})`,
                        }}
                      />
                      <span className="text-[11px] font-medium text-white leading-tight">{p.name}</span>
                    </button>
                  );
                })}
              </div>
            </section>

            {/* Motion & Scale Sliders */}
            <section className="space-y-3.5 border-t border-white/10 pt-4">
              <div className="flex items-center justify-between">
                <h2 className="text-xs font-semibold uppercase tracking-wider text-slate-400">
                  Tỷ lệ & chuyển động bắn chữ
                </h2>
                <button
                  type="button"
                  onClick={() => updateSettings(DEFAULT_WALLPAPER_SETTINGS)}
                  className="flex items-center gap-1 rounded-lg px-2 py-1 text-[11px] text-slate-400 hover:bg-white/10 hover:text-white"
                >
                  <RotateCcw className="h-3 w-3" />
                  <span>Mặc định</span>
                </button>
              </div>

              <div className="space-y-1">
                <div className="flex justify-between text-xs">
                  <span className="text-slate-300">Cỡ chữ lời nhạc</span>
                  <span className="font-[family-name:var(--font-mono)] text-slate-400">
                    {Math.round(settings.bubbleScale * 100)}%
                  </span>
                </div>
                <input
                  type="range"
                  min={0.75}
                  max={1.4}
                  step={0.05}
                  value={settings.bubbleScale}
                  onChange={(e) => updateSettings({ bubbleScale: parseFloat(e.target.value) })}
                  className="aurora-range w-full"
                />
              </div>

              <div className="space-y-1">
                <div className="flex justify-between text-xs">
                  <span className="text-slate-300">Tốc độ bay lên & trôi xa</span>
                  <span className="font-[family-name:var(--font-mono)] text-slate-400">
                    {settings.floatSpeed.toFixed(1)}x
                  </span>
                </div>
                <input
                  type="range"
                  min={0.6}
                  max={1.5}
                  step={0.1}
                  value={settings.floatSpeed}
                  onChange={(e) => updateSettings({ floatSpeed: parseFloat(e.target.value) })}
                  className="aurora-range w-full"
                />
              </div>

              <div className="space-y-1">
                <div className="flex justify-between text-xs">
                  <span className="text-slate-300">Độ rực đốm sáng & tia nối</span>
                  <span className="font-[family-name:var(--font-mono)] text-slate-400">
                    {Math.round(settings.orbIntensity * 100)}%
                  </span>
                </div>
                <input
                  type="range"
                  min={0.5}
                  max={1.5}
                  step={0.1}
                  value={settings.orbIntensity}
                  onChange={(e) => updateSettings({ orbIntensity: parseFloat(e.target.value) })}
                  className="aurora-range w-full"
                />
              </div>

              <div className="space-y-1">
                <div className="flex justify-between text-xs">
                  <span className="text-slate-300">Nền mờ nhẹ phía sau khung</span>
                  <span className="font-[family-name:var(--font-mono)] text-slate-400">
                    {settings.backdropOpacity === 0
                      ? 'Trong suốt 100%'
                      : `${Math.round(settings.backdropOpacity * 100)}%`}
                  </span>
                </div>
                <input
                  type="range"
                  min={0}
                  max={0.55}
                  step={0.05}
                  value={settings.backdropOpacity}
                  onChange={(e) => updateSettings({ backdropOpacity: parseFloat(e.target.value) })}
                  className="aurora-range w-full"
                />
              </div>
            </section>

            {/* Behavior Toggles */}
            <section className="space-y-2.5 border-t border-white/10 pt-4">
              <label className="flex cursor-pointer items-center justify-between text-xs text-slate-200">
                <span>Luôn nổi trên các cửa sổ khác (Always on Top)</span>
                <input
                  type="checkbox"
                  checked={settings.alwaysOnTop}
                  onChange={(e) => void handleToggleAlwaysOnTop(e.target.checked)}
                  className="h-4 w-4 accent-teal-400"
                />
              </label>
              <label className="flex cursor-pointer items-center justify-between text-xs text-slate-200">
                <span>Tự mờ ẩn hoàn toàn khi tạm dừng nhạc</span>
                <input
                  type="checkbox"
                  checked={settings.autoHideWhenPaused}
                  onChange={(e) => updateSettings({ autoHideWhenPaused: e.target.checked })}
                  className="h-4 w-4 accent-teal-400"
                />
              </label>
              <label className="flex cursor-pointer items-center justify-between text-xs text-slate-200">
                <span>Hiện tên bài hát mờ nhỏ ở cạnh dưới</span>
                <input
                  type="checkbox"
                  checked={settings.showTrackHeader}
                  onChange={(e) => updateSettings({ showTrackHeader: e.target.checked })}
                  className="h-4 w-4 accent-teal-400"
                />
              </label>
            </section>
          </>
        )}

        {tab === 'lyrics' && (
          <>
            {/* Per-Track Sync Offset */}
            <section className="space-y-2.5 rounded-xl border border-white/10 bg-white/[0.03] p-3.5">
              <div className="flex items-center justify-between">
                <span className="text-xs font-semibold text-white">
                  Bù trễ lời (lưu riêng từng bài)
                </span>
                <span className="font-[family-name:var(--font-mono)] text-xs text-teal-300">
                  {trackOffsetMs >= 0 ? '+' : ''}
                  {(trackOffsetMs / 1000).toFixed(2)}s
                </span>
              </div>
              <div className="flex items-center gap-1.5">
                {[-250, -50].map((delta) => (
                  <button
                    key={delta}
                    type="button"
                    onClick={() => handleAdjustOffset(trackOffsetMs + delta)}
                    className="flex items-center gap-0.5 rounded-lg border border-white/10 bg-white/[0.05] px-2.5 py-1.5 text-[11px] text-slate-200 hover:bg-white/10"
                  >
                    <Minus className="h-3 w-3" />
                    <span>{Math.abs(delta)}ms</span>
                  </button>
                ))}
                <button
                  type="button"
                  onClick={() => handleAdjustOffset(0)}
                  className="flex-1 rounded-lg border border-white/10 bg-white/[0.04] py-1.5 text-[11px] text-slate-300 hover:bg-white/10"
                >
                  Đặt về 0
                </button>
                {[50, 250].map((delta) => (
                  <button
                    key={delta}
                    type="button"
                    onClick={() => handleAdjustOffset(trackOffsetMs + delta)}
                    className="flex items-center gap-0.5 rounded-lg border border-white/10 bg-white/[0.05] px-2.5 py-1.5 text-[11px] text-slate-200 hover:bg-white/10"
                  >
                    <Plus className="h-3 w-3" />
                    <span>{delta}ms</span>
                  </button>
                ))}
              </div>
            </section>

            {/* Manual LRCLIB Search & Override */}
            <section className="space-y-2.5">
              <h2 className="text-xs font-semibold uppercase tracking-wider text-slate-400">
                Tìm & chọn lại bản lời trên LRCLIB
              </h2>
              <form onSubmit={(e) => void handleSearchLyrics(e)} className="flex gap-2">
                <input
                  type="text"
                  value={searchQuery}
                  onChange={(e) => setSearchQuery(e.target.value)}
                  placeholder="Tên bài hát + ca sĩ..."
                  className="flex-1 rounded-xl border border-white/14 bg-white/[0.05] px-3 py-2 text-xs text-white placeholder:text-slate-500 focus:border-teal-400/60 focus:outline-none"
                />
                <button
                  type="submit"
                  disabled={searching || !searchQuery.trim()}
                  className="flex items-center gap-1.5 rounded-xl bg-teal-400 px-3.5 py-2 text-xs font-semibold text-slate-950 hover:bg-teal-300 disabled:opacity-50"
                >
                  {searching ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Search className="h-3.5 w-3.5" />}
                  <span>Tìm</span>
                </button>
              </form>

              {feedback && (
                <p className="flex items-center gap-1.5 rounded-lg border border-teal-400/25 bg-teal-500/10 px-3 py-2 text-[11px] text-teal-200">
                  <Check className="h-3.5 w-3.5 shrink-0" />
                  <span>{feedback}</span>
                </p>
              )}

              {results.length > 0 && (
                <div className="max-h-44 overflow-y-auto divide-y divide-white/[0.07] rounded-xl border border-white/10 bg-white/[0.03] aurora-scroll">
                  {results.map((item) => {
                    const hasSynced = Boolean(item.syncedLyrics);
                    const wordSynced = hasSynced && hasEnhancedWordTimestamps(item.syncedLyrics!);
                    return (
                      <button
                        key={item.id}
                        type="button"
                        onClick={() => handleApplyLrclibResult(item)}
                        className="flex w-full items-center justify-between gap-2 px-3 py-2.5 text-left hover:bg-white/[0.07]"
                      >
                        <div className="min-w-0">
                          <p className="truncate text-xs font-medium text-white">{item.trackName}</p>
                          <p className="truncate text-[11px] text-slate-400">
                            {item.artistName} · {formatTime(item.duration)} ·{' '}
                            <span className={hasSynced ? 'text-teal-300' : 'text-slate-400'}>
                              {wordSynced ? 'Enhanced từng từ' : hasSynced ? 'Đồng bộ chuẩn' : 'Lời thường'}
                            </span>
                          </p>
                        </div>
                        <span className="shrink-0 text-[11px] font-semibold text-teal-300">Dùng</span>
                      </button>
                    );
                  })}
                </div>
              )}
            </section>

            {/* Custom LRC Paste / File */}
            <section className="space-y-2 border-t border-white/10 pt-4">
              <div className="flex items-center justify-between">
                <h2 className="text-xs font-semibold uppercase tracking-wider text-slate-400">
                  Gán file .lrc thủ công cho bài hiện tại
                </h2>
                <button
                  type="button"
                  onClick={() => lrcFileInputRef.current?.click()}
                  className="flex items-center gap-1 rounded-lg border border-white/12 bg-white/[0.05] px-2.5 py-1 text-[11px] text-slate-200 hover:bg-white/10"
                >
                  <FileText className="h-3 w-3" />
                  <span>Chọn file .lrc</span>
                </button>
                <input
                  ref={lrcFileInputRef}
                  type="file"
                  accept=".lrc,.txt"
                  className="hidden"
                  onChange={(e) => {
                    const f = e.target.files?.[0];
                    if (f) void handleLrcFileUpload(f);
                  }}
                />
              </div>
              <textarea
                rows={4}
                value={customLrc}
                onChange={(e) => setCustomLrc(e.target.value)}
                placeholder="[00:12.40] Dán nội dung .lrc hoặc Enhanced LRC (<mm:ss.xx>) vào đây..."
                className="w-full rounded-xl border border-white/12 bg-white/[0.04] p-2.5 font-[family-name:var(--font-mono)] text-[11px] text-slate-100 placeholder:text-slate-500 focus:border-teal-400/50 focus:outline-none"
              />
              <button
                type="button"
                disabled={!customLrc.trim()}
                onClick={handleApplyCustomLrc}
                className="w-full rounded-xl bg-white/10 py-2 text-xs font-semibold text-white hover:bg-white/15 disabled:opacity-40"
              >
                Áp dụng & lưu lời .lrc cho bài này
              </button>
            </section>

            {/* Local Cache */}
            <section className="flex items-center justify-between border-t border-white/10 pt-4">
              <div className="text-[11px] text-slate-400">
                Bộ nhớ đệm cục bộ: <strong className="text-slate-200">{cacheStats.count}</strong> bài ·{' '}
                <strong className="text-slate-200">{cacheStats.offsets}</strong> offset ·{' '}
                <strong className="text-slate-200">{cacheStats.overrides}</strong> lời tùy chỉnh
              </div>
              <button
                type="button"
                onClick={handleClearCache}
                className="flex items-center gap-1 rounded-lg border border-white/10 bg-white/[0.04] px-2.5 py-1.5 text-[11px] text-slate-300 hover:bg-white/10 hover:text-white"
              >
                <Trash2 className="h-3 w-3" />
                <span>Xóa cache</span>
              </button>
            </section>
          </>
        )}

        {tab === 'shortcuts' && (
          <>
            <section className="space-y-2.5">
              <h2 className="text-xs font-semibold uppercase tracking-wider text-slate-400">
                Chạy thử hiệu ứng ở góc màn hình
              </h2>
              <p className="text-xs leading-relaxed text-slate-400">
                Bật chế độ giả lập để xem trước chữ bắn từ dưới lên và căn chỉnh cỡ chữ/vị trí góc mà không cần mở Spotify hay YouTube.
              </p>
              <div className="flex gap-2">
                <button
                  type="button"
                  onClick={() => void broadcastShowcaseCommand({ action: 'simulate_smtc' })}
                  className="flex flex-1 items-center justify-center gap-2 rounded-xl bg-teal-400 py-2.5 text-xs font-semibold text-slate-950 hover:bg-teal-300"
                >
                  <Play className="h-3.5 w-3.5 fill-current" />
                  <span>Chạy thử bắn chữ (Enhanced LRC)</span>
                </button>
                <button
                  type="button"
                  onClick={() => void broadcastShowcaseCommand({ action: 'resume_smtc' })}
                  className="rounded-xl border border-white/12 bg-white/[0.05] px-3.5 py-2.5 text-xs font-medium text-slate-200 hover:bg-white/10"
                >
                  Quay lại SMTC
                </button>
              </div>
            </section>

            <section className="space-y-2 border-t border-white/10 pt-4">
              <h2 className="text-xs font-semibold uppercase tracking-wider text-slate-400">
                Phím tắt toàn cục (hoạt động cả khi đang chơi game / làm việc)
              </h2>
              <div className="divide-y divide-white/[0.07] rounded-xl border border-white/10 bg-white/[0.03] text-xs">
                <div className="flex items-center justify-between px-3.5 py-2.5">
                  <span className="text-slate-300">Khóa / Mở khóa xuyên chuột (Click-through)</span>
                  <kbd className="rounded-md border border-white/15 bg-white/10 px-2 py-0.5 font-[family-name:var(--font-mono)] text-[11px] text-teal-200">
                    Ctrl + Alt + L
                  </kbd>
                </div>
                <div className="flex items-center justify-between px-3.5 py-2.5">
                  <span className="text-slate-300">Hiện / Ẩn khung lời nhạc</span>
                  <kbd className="rounded-md border border-white/15 bg-white/10 px-2 py-0.5 font-[family-name:var(--font-mono)] text-[11px] text-teal-200">
                    Ctrl + Alt + H
                  </kbd>
                </div>
                <div className="flex items-center justify-between px-3.5 py-2.5">
                  <span className="text-slate-300">Menu nhanh & thoát ứng dụng</span>
                  <span className="text-[11px] text-slate-400">Khay hệ thống (System Tray)</span>
                </div>
              </div>
            </section>

            {!inTauri && (
              <p className="rounded-xl border border-amber-400/25 bg-amber-500/10 p-3 text-[11px] text-amber-200">
                Đang mở trên trình duyệt web — phím tắt toàn cục, xuyên chuột và đọc nhạc Windows SMTC sẽ tự động kích hoạt khi chạy bản ứng dụng desktop Tauri.
              </p>
            )}
          </>
        )}
      </main>
    </div>
  );
};
