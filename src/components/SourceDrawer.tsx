import React, { useRef, useState } from 'react';
import {
  X,
  Search,
  Link2,
  Radio,
  Mic,
  MonitorSpeaker,
  Upload,
  FileText,
  Music2,
  Loader2,
  Sparkles,
  Check,
  AlertCircle,
  Download,
  Plug,
  PlayCircle,
  Monitor,
} from 'lucide-react';
import {
  BridgeConfig,
  BridgeConnectionStatus,
  LrclibResult,
  LyricBubble,
  ResolvedLinkInfo,
  TrackSession,
} from '../types/lyrics';
import {
  formatTime,
  hasEnhancedWordTimestamps,
  parseLrcToBubbles,
  parsePlainLyricsToBubbles,
  pickLaneForIndex,
} from '../utils/lrcParser';
import { SHOWCASE_TRACKS } from '../data/showcaseTracks';
import { LiveCaptureSource } from '../audio/liveAudioBridge';
import {
  downloadBrowserUserscript,
  downloadLocalBridgeScript,
  downloadWallpaperProjectJson,
} from '../utils/wallpaperExportKit';

type DrawerTab = 'wallpaper' | 'link' | 'file' | 'showcase';

interface SourceDrawerProps {
  open: boolean;
  onClose: () => void;
  currentTrack: TrackSession;
  liveStatus: 'idle' | 'connecting' | 'listening' | 'stopped' | 'error';
  liveMessage: string;
  isWallpaperEngine: boolean;
  bridgeConfig: BridgeConfig;
  bridgeStatus: BridgeConnectionStatus;
  bridgeDetail: string;
  onUpdateBridgeConfig: (next: BridgeConfig) => void;
  onSimulateSmtc: () => void;
  onSelectTrack: (track: TrackSession, autoPlay?: boolean) => void;
  onStartLiveCapture: (source: LiveCaptureSource) => void;
  onStopLiveCapture: () => void;
  onAttachAudioFile: (
    file: File,
    bubbles: LyricBubble[],
    title: string,
    artist: string,
    duration: number,
    syncQuality: 'word_synced' | 'synced' | 'estimated',
  ) => void;
}

export const SourceDrawer: React.FC<SourceDrawerProps> = ({
  open,
  onClose,
  currentTrack,
  liveStatus,
  liveMessage,
  isWallpaperEngine,
  bridgeConfig,
  bridgeStatus,
  bridgeDetail,
  onUpdateBridgeConfig,
  onSimulateSmtc,
  onSelectTrack,
  onStartLiveCapture,
  onStopLiveCapture,
  onAttachAudioFile,
}) => {
  const [activeTab, setActiveTab] = useState<DrawerTab>('wallpaper');
  const [bridgeUrlDraft, setBridgeUrlDraft] = useState(bridgeConfig.url);
  const [queryInput, setQueryInput] = useState('');
  const [searching, setSearching] = useState(false);
  const [searchError, setSearchError] = useState('');
  const [resolvedLink, setResolvedLink] = useState<ResolvedLinkInfo | null>(null);
  const [results, setResults] = useState<LrclibResult[]>([]);

  // Local file & LRC tab state
  const [selectedFile, setSelectedFile] = useState<File | null>(null);
  const [selectedFileDuration, setSelectedFileDuration] = useState<number>(180);
  const [customLrcText, setCustomLrcText] = useState('');
  const [transcribing, setTranscribing] = useState(false);
  const [fileError, setFileError] = useState('');
  const audioInputRef = useRef<HTMLInputElement | null>(null);
  const lrcInputRef = useRef<HTMLInputElement | null>(null);

  if (!open) return null;

  const isUrlLike = (val: string) => /^https?:\/\//i.test(val.trim());

  const handleLinkOrSearch = async (e: React.FormEvent) => {
    e.preventDefault();
    const raw = queryInput.trim();
    if (!raw) return;

    setSearching(true);
    setSearchError('');
    setResolvedLink(null);
    setResults([]);

    try {
      let searchTerm = raw;
      let linkData: ResolvedLinkInfo | null = null;

      if (isUrlLike(raw)) {
        const res = await fetch(`/api/resolve-link?url=${encodeURIComponent(raw)}`);
        const data = (await res.json()) as ResolvedLinkInfo & { error?: string };
        if (!res.ok || data.error) {
          setSearchError(data.error || 'Không thể phân tích liên kết này.');
          setSearching(false);
          return;
        }
        linkData = data;
        setResolvedLink(data);
        searchTerm = [data.title, data.artist].filter(Boolean).join(' ');
      }

      const lrcRes = await fetch(`/api/lyrics/search?q=${encodeURIComponent(searchTerm)}`);
      const lrcJson = (await lrcRes.json()) as { results?: LrclibResult[]; error?: string };

      if (!lrcRes.ok) {
        setSearchError(lrcJson.error || 'Không thể tìm kiếm kho lời bài hát.');
      } else {
        const list = lrcJson.results || [];
        setResults(list);
        if (list.length === 0) {
          setSearchError(
            linkData
              ? `Đã nhận diện "${linkData.title}", nhưng chưa tìm thấy lời khớp trên LRCLIB. Bạn có thể gõ lại tên bài ngắn gọn hơn hoặc dùng chế độ Bắt nhạc trực tiếp.`
              : 'Không tìm thấy bài hát phù hợp. Hãy thử gõ ngắn gọn hơn (tên bài + tên ca sĩ).',
          );
        }
      }
    } catch {
      setSearchError('Lỗi kết nối tới máy chủ. Vui lòng thử lại.');
    } finally {
      setSearching(false);
    }
  };

  const handlePickSearchResult = (item: LrclibResult) => {
    const hasSynced = Boolean(item.syncedLyrics);
    const isWordSynced = hasSynced && hasEnhancedWordTimestamps(item.syncedLyrics!);
    const bubbles = hasSynced
      ? parseLrcToBubbles(item.syncedLyrics!, item.duration)
      : parsePlainLyricsToBubbles(item.plainLyrics || '', item.duration);
    const syncQuality = isWordSynced ? 'word_synced' : hasSynced ? 'synced' : 'estimated';

    if (resolvedLink?.platform === 'youtube' && resolvedLink.youtubeId) {
      onSelectTrack(
        {
          id: `yt-${resolvedLink.youtubeId}-${item.id}`,
          title: item.trackName || resolvedLink.title,
          artist: item.artistName || resolvedLink.artist,
          sourceType: 'youtube',
          youtubeId: resolvedLink.youtubeId,
          sourceUrl: resolvedLink.originalUrl,
          duration: item.duration || 210,
          bubbles,
          rawLrc: item.syncedLyrics || item.plainLyrics || undefined,
          syncQuality,
        },
        true,
      );
      onClose();
      return;
    }

    if (resolvedLink?.platform === 'audio' && resolvedLink.audioUrl) {
      onSelectTrack(
        {
          id: `url-${item.id}-${Date.now()}`,
          title: item.trackName || resolvedLink.title,
          artist: item.artistName || resolvedLink.artist,
          sourceType: 'audio_url',
          sourceUrl: resolvedLink.audioUrl,
          duration: item.duration || 210,
          bubbles,
          rawLrc: item.syncedLyrics || item.plainLyrics || undefined,
          syncQuality,
        },
        true,
      );
      onClose();
      return;
    }

    onSelectTrack(
      {
        id: `sync-${item.id}-${Date.now()}`,
        title: item.trackName,
        artist: item.artistName,
        sourceType: 'spotify_sync',
        sourceUrl: resolvedLink?.originalUrl,
        duration: item.duration || 210,
        bubbles,
        rawLrc: item.syncedLyrics || item.plainLyrics || undefined,
        syncQuality,
      },
      true,
    );
    onClose();
  };

  const handlePlayDirectAudioWithoutLyrics = () => {
    if (!resolvedLink) return;
    if (resolvedLink.platform === 'youtube' && resolvedLink.youtubeId) {
      onSelectTrack(
        {
          id: `yt-only-${resolvedLink.youtubeId}`,
          title: resolvedLink.title,
          artist: resolvedLink.artist || 'YouTube',
          sourceType: 'youtube',
          youtubeId: resolvedLink.youtubeId,
          sourceUrl: resolvedLink.originalUrl,
          duration: 240,
          bubbles: [],
          syncQuality: 'estimated',
        },
        true,
      );
      onClose();
    } else if (resolvedLink.audioUrl) {
      onSelectTrack(
        {
          id: `audio-only-${Date.now()}`,
          title: resolvedLink.title,
          artist: resolvedLink.artist || 'Audio Stream',
          sourceType: 'audio_url',
          sourceUrl: resolvedLink.audioUrl,
          duration: 240,
          bubbles: [],
          syncQuality: 'estimated',
        },
        true,
      );
      onClose();
    }
  };

  const handleAudioFilePicked = (file: File) => {
    setSelectedFile(file);
    setFileError('');
    const tempUrl = URL.createObjectURL(file);
    const probe = new Audio();
    probe.preload = 'metadata';
    probe.src = tempUrl;
    probe.onloadedmetadata = () => {
      if (Number.isFinite(probe.duration) && probe.duration > 0) {
        setSelectedFileDuration(probe.duration);
      }
      URL.revokeObjectURL(tempUrl);
    };
    probe.onerror = () => {
      URL.revokeObjectURL(tempUrl);
    };
  };

  const handleLrcFilePicked = async (file: File) => {
    const text = await file.text();
    setCustomLrcText(text);
  };

  const handleApplyLocalFile = () => {
    if (!selectedFile) {
      setFileError('Vui lòng chọn tệp nhạc (MP3, WAV, M4A, OGG) trước.');
      return;
    }
    const cleanName = selectedFile.name.replace(/\.[^.]+$/, '').replace(/[_-]+/g, ' ').trim();
    const trimmedLrc = customLrcText.trim();
    const isTimedLrc = /\[\d{1,3}:\d{2}/.test(trimmedLrc);
    const isWordSynced = isTimedLrc && hasEnhancedWordTimestamps(trimmedLrc);
    const bubbles = trimmedLrc
      ? isTimedLrc
        ? parseLrcToBubbles(trimmedLrc, selectedFileDuration)
        : parsePlainLyricsToBubbles(trimmedLrc, selectedFileDuration)
      : [];

    onAttachAudioFile(
      selectedFile,
      bubbles,
      cleanName || 'Bản nhạc cục bộ',
      'Tệp nhạc trên máy',
      selectedFileDuration,
      isWordSynced ? 'word_synced' : isTimedLrc ? 'synced' : 'estimated',
    );
    onClose();
  };

  const handleAiTranscribeFile = async () => {
    if (!selectedFile) {
      setFileError('Vui lòng chọn tệp nhạc trước khi tách lời tự động.');
      return;
    }
    if (selectedFile.size > 16 * 1024 * 1024) {
      setFileError('Tệp vượt quá 16MB. Vui lòng chọn tệp nhạc nhẹ hơn để AI xử lý nhanh.');
      return;
    }

    setTranscribing(true);
    setFileError('');

    try {
      const base64 = await new Promise<string>((resolve, reject) => {
        const reader = new FileReader();
        reader.onload = () => {
          const result = String(reader.result || '');
          const commaIdx = result.indexOf(',');
          resolve(commaIdx >= 0 ? result.slice(commaIdx + 1) : result);
        };
        reader.onerror = () => reject(new Error('Không đọc được tệp âm thanh.'));
        reader.readAsDataURL(selectedFile);
      });

      const res = await fetch('/api/lyrics/transcribe', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          audioBase64: base64,
          mimeType: selectedFile.type || 'audio/mp3',
          duration: selectedFileDuration,
        }),
      });

      const data = (await res.json()) as {
        phrases?: Array<{ text: string; startTime: number; endTime: number }>;
        error?: string;
      };

      if (!res.ok || data.error) {
        setFileError(data.error || 'Không thể tách lời tự động từ tệp này.');
        setTranscribing(false);
        return;
      }

      const aiBubbles: LyricBubble[] = (data.phrases || [])
        .filter((p) => p.text && p.text.trim().length > 0)
        .map((p, idx) => ({
          id: `ai-${idx}-${Date.now()}`,
          text: p.text.trim(),
          startTime: Math.max(0, Number(p.startTime) || 0),
          endTime: Math.max((Number(p.startTime) || 0) + 0.5, Number(p.endTime) || 1),
          lane: pickLaneForIndex(idx),
          lineIndex: idx,
          phraseIndexInLine: 0,
        }));

      if (aiBubbles.length === 0) {
        setFileError('AI chưa nhận diện được cụm lời hát rõ ràng trong đoạn nhạc này.');
        setTranscribing(false);
        return;
      }

      const cleanName = selectedFile.name.replace(/\.[^.]+$/, '').replace(/[_-]+/g, ' ').trim();
      onAttachAudioFile(
        selectedFile,
        aiBubbles,
        cleanName || 'Bản nhạc cục bộ',
        'Tách lời tự động',
        selectedFileDuration,
        'synced',
      );
      onClose();
    } catch {
      setFileError('Đã xảy ra lỗi khi gửi tệp nhạc lên máy chủ.');
    } finally {
      setTranscribing(false);
    }
  };

  const bridgeStatusLabel: Record<BridgeConnectionStatus, string> = {
    disabled: 'Đang tắt',
    connecting: 'Đang kết nối...',
    connected: 'Đã kết nối Bridge',
    reconnecting: 'Đang chờ Bridge...',
    error: 'Lỗi địa chỉ kết nối',
  };

  return (
    <div
      className="fixed inset-0 z-50 flex justify-end bg-black/50 backdrop-blur-sm transition-opacity"
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <aside
        role="dialog"
        aria-modal="true"
        aria-label="Chọn nguồn nhạc và cấu hình hình nền"
        className="flex h-full w-full max-w-[475px] flex-col border-l border-white/12 bg-[#060C1B]/94 text-slate-100 shadow-2xl backdrop-blur-2xl"
      >
        {/* Drawer Header */}
        <div className="flex items-center justify-between border-b border-white/10 px-6 py-5">
          <div>
            <h2 className="font-[family-name:var(--font-display)] text-lg font-semibold tracking-tight text-white">
              Nguồn nhạc & Hình nền động
            </h2>
            <p className="mt-0.5 text-xs text-slate-400">
              SMTC, WebSocket Bridge, dán link hoặc tải tệp nhạc
            </p>
          </div>
          <button
            type="button"
            onClick={onClose}
            aria-label="Đóng bảng nguồn nhạc"
            className="flex h-9 w-9 items-center justify-center rounded-xl border border-white/10 bg-white/5 text-slate-300 transition-colors hover:bg-white/12 hover:text-white"
          >
            <X className="h-4 w-4" />
          </button>
        </div>

        {/* 4 Clean Single-Line Segmented Tabs */}
        <div className="px-6 pt-4">
          <div className="grid grid-cols-4 gap-1 rounded-xl bg-white/[0.05] p-1">
            {(
              [
                { id: 'wallpaper', label: 'Hình Nền', icon: Monitor },
                { id: 'link', label: 'Dán Link', icon: Link2 },
                { id: 'file', label: 'File / LRC', icon: Upload },
                { id: 'showcase', label: 'Bài Mẫu', icon: Music2 },
              ] as const
            ).map((tab) => {
              const Icon = tab.icon;
              const active = activeTab === tab.id;
              return (
                <button
                  key={tab.id}
                  type="button"
                  onClick={() => setActiveTab(tab.id)}
                  className={`flex items-center justify-center gap-1.5 rounded-lg px-2 py-2 text-xs font-medium whitespace-nowrap transition-all ${
                    active
                      ? 'bg-teal-400/20 text-teal-200 shadow-sm'
                      : 'text-slate-400 hover:bg-white/[0.05] hover:text-slate-200'
                  }`}
                >
                  <Icon className="h-3.5 w-3.5 shrink-0" />
                  <span>{tab.label}</span>
                </button>
              );
            })}
          </div>
        </div>

        {/* Scrollable Tab Content */}
        <div className="aurora-scroll flex-1 overflow-y-auto px-6 py-5">
          {/* TAB 1: WALLPAPER ENGINE SMTC + LOCAL WEBSOCKET BRIDGE + LIVE CAPTURE */}
          {activeTab === 'wallpaper' && (
            <div className="space-y-6">
              {/* Section A: Windows SMTC Native Detection */}
              <div className="space-y-2.5">
                <div className="flex items-center justify-between">
                  <h3 className="text-sm font-semibold text-white">
                    1. Wallpaper Engine (Windows SMTC & WASAPI)
                  </h3>
                </div>
                <div className="rounded-xl border border-white/10 bg-white/[0.03] p-4">
                  <p className="text-xs font-medium text-slate-200">
                    {isWallpaperEngine
                      ? 'Đã phát hiện môi trường Wallpaper Engine — SMTC và sóng nhạc WASAPI đang tự động hoạt động.'
                      : 'Đang chạy trên trình duyệt — các listener SMTC và WASAPI sẽ tự động kích hoạt ngay khi nạp vào Wallpaper Engine.'}
                  </p>
                  <p className="mt-1.5 text-xs leading-relaxed text-slate-400">
                    Tự động đối khớp LRCLIB 3 tầng (ưu tiên sai số thời lượng ≤ 2 giây) và tự nội suy đồng hồ 60fps để lời chạy mượt dù SMTC cập nhật theo từng giây.
                  </p>
                  <button
                    type="button"
                    onClick={() => {
                      onSimulateSmtc();
                      onClose();
                    }}
                    className="mt-3 flex items-center gap-2 rounded-lg border border-teal-400/35 bg-teal-400/12 px-3.5 py-2 text-xs font-medium text-teal-200 transition-colors hover:bg-teal-400/20"
                  >
                    <PlayCircle className="h-4 w-4 shrink-0" />
                    <span>Chạy thử giả lập SMTC (xung 1s) + Enhanced LRC từng từ</span>
                  </button>
                </div>
              </div>

              {/* Section B: Local WebSocket Bridge (Spicetify / WebNowPlaying / Userscript) */}
              <div className="space-y-2.5 border-t border-white/10 pt-5">
                <div className="flex items-center justify-between">
                  <h3 className="text-sm font-semibold text-white">
                    2. Local WebSocket Bridge
                  </h3>
                  <span
                    className={`text-xs font-medium ${
                      bridgeStatus === 'connected'
                        ? 'text-teal-300'
                        : bridgeStatus === 'error'
                          ? 'text-amber-300'
                          : 'text-slate-400'
                    }`}
                  >
                    {bridgeStatusLabel[bridgeStatus]}
                  </span>
                </div>
                <p className="text-xs leading-relaxed text-slate-400">
                  Nhận trực tiếp thời gian mili-giây, metadata và lời bài hát nội bộ (Spicetify, WebNowPlaying hoặc Userscript trình duyệt).
                </p>

                <div className="flex gap-2">
                  <input
                    type="text"
                    value={bridgeUrlDraft}
                    onChange={(e) => setBridgeUrlDraft(e.target.value)}
                    placeholder="ws://127.0.0.1:8973"
                    className="flex-1 rounded-xl border border-white/14 bg-white/[0.05] px-3.5 py-2 font-[family-name:var(--font-mono)] text-xs text-white placeholder:text-slate-500 focus:border-teal-400/60 focus:outline-none"
                  />
                  <button
                    type="button"
                    onClick={() =>
                      onUpdateBridgeConfig({
                        enabled: !bridgeConfig.enabled || bridgeUrlDraft.trim() !== bridgeConfig.url,
                        url: bridgeUrlDraft.trim() || 'ws://127.0.0.1:8973',
                      })
                    }
                    className={`flex items-center gap-1.5 rounded-xl px-4 py-2 text-xs font-semibold whitespace-nowrap transition-colors ${
                      bridgeConfig.enabled && bridgeUrlDraft.trim() === bridgeConfig.url
                        ? 'border border-white/15 bg-white/10 text-white hover:bg-white/15'
                        : 'bg-teal-400 text-slate-950 hover:bg-teal-300'
                    }`}
                  >
                    <Plug className="h-3.5 w-3.5" />
                    <span>
                      {bridgeConfig.enabled && bridgeUrlDraft.trim() === bridgeConfig.url
                        ? 'Ngắt kết nối'
                        : 'Kết nối'}
                    </span>
                  </button>
                </div>

                {bridgeDetail && bridgeConfig.enabled && (
                  <p className="text-[11px] leading-relaxed text-slate-400">{bridgeDetail}</p>
                )}
              </div>

              {/* Section C: Export Ready-to-Run Wallpaper Engine & Bridge Kit */}
              <div className="space-y-3 border-t border-white/10 pt-5">
                <div>
                  <h3 className="text-sm font-semibold text-white">
                    3. Tải gói cài đặt Wallpaper Engine & Cầu nối cục bộ
                  </h3>
                  <p className="mt-1 text-xs leading-relaxed text-slate-400">
                    Tải sẵn tệp cấu hình và mã nguồn cầu nối để dùng ngay trên Windows cùng Spotify, YouTube, Apple Music hoặc nhạc offline kèm file `.lrc`.
                  </p>
                </div>

                <div className="divide-y divide-white/[0.08] rounded-xl border border-white/10 bg-white/[0.03]">
                  <div className="flex items-center justify-between gap-3 px-4 py-3">
                    <div className="min-w-0">
                      <p className="truncate text-xs font-semibold text-white">project.json</p>
                      <p className="mt-0.5 text-[11px] text-slate-400">
                        Manifest Wallpaper Engine (bật sẵn SMTC & WASAPI Audio)
                      </p>
                    </div>
                    <button
                      type="button"
                      onClick={downloadWallpaperProjectJson}
                      className="flex shrink-0 items-center gap-1.5 rounded-lg border border-white/15 bg-white/[0.06] px-3 py-1.5 text-xs font-medium text-teal-200 transition-colors hover:bg-white/[0.12]"
                    >
                      <Download className="h-3.5 w-3.5" />
                      <span>Tải</span>
                    </button>
                  </div>

                  <div className="flex items-center justify-between gap-3 px-4 py-3">
                    <div className="min-w-0">
                      <p className="truncate text-xs font-semibold text-white">lumilyric-bridge.mjs</p>
                      <p className="mt-0.5 text-[11px] text-slate-400">
                        Cầu nối WebSocket :8973 (tự đọc file .lrc cạnh file nhạc offline)
                      </p>
                    </div>
                    <button
                      type="button"
                      onClick={downloadLocalBridgeScript}
                      className="flex shrink-0 items-center gap-1.5 rounded-lg border border-white/15 bg-white/[0.06] px-3 py-1.5 text-xs font-medium text-teal-200 transition-colors hover:bg-white/[0.12]"
                    >
                      <Download className="h-3.5 w-3.5" />
                      <span>Tải</span>
                    </button>
                  </div>

                  <div className="flex items-center justify-between gap-3 px-4 py-3">
                    <div className="min-w-0">
                      <p className="truncate text-xs font-semibold text-white">lumilyric-browser.user.js</p>
                      <p className="mt-0.5 text-[11px] text-slate-400">
                        Userscript đọc currentTime từ YouTube / Spotify Web / SoundCloud
                      </p>
                    </div>
                    <button
                      type="button"
                      onClick={downloadBrowserUserscript}
                      className="flex shrink-0 items-center gap-1.5 rounded-lg border border-white/15 bg-white/[0.06] px-3 py-1.5 text-xs font-medium text-teal-200 transition-colors hover:bg-white/[0.12]"
                    >
                      <Download className="h-3.5 w-3.5" />
                      <span>Tải</span>
                    </button>
                  </div>
                </div>
              </div>

              {/* Section D: Browser Audio Capture Fallback (Tab / Mic) */}
              <div className="space-y-3 border-t border-white/10 pt-5">
                <div>
                  <h3 className="text-sm font-semibold text-white">
                    4. Bắt âm thanh trực tiếp trên trình duyệt (Không cần cài Bridge)
                  </h3>
                  <p className="mt-1 text-xs leading-relaxed text-slate-400">
                    Thu luồng âm thanh tab hoặc micro để cực quang nhảy theo nhạc và AI nhận diện giọng hát trực tiếp.
                  </p>
                </div>

                <div className="grid grid-cols-2 gap-2.5">
                  <button
                    type="button"
                    onClick={() => {
                      onStartLiveCapture('tab');
                      onClose();
                    }}
                    className="flex items-center gap-2.5 rounded-xl border border-white/12 bg-white/[0.04] px-3.5 py-3 text-left transition-colors hover:border-teal-400/40 hover:bg-white/[0.08]"
                  >
                    <MonitorSpeaker className="h-4 w-4 shrink-0 text-teal-300" />
                    <span className="text-xs font-medium text-white">Âm thanh Tab</span>
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      onStartLiveCapture('mic');
                      onClose();
                    }}
                    className="flex items-center gap-2.5 rounded-xl border border-white/12 bg-white/[0.04] px-3.5 py-3 text-left transition-colors hover:border-teal-400/40 hover:bg-white/[0.08]"
                  >
                    <Mic className="h-4 w-4 shrink-0 text-teal-300" />
                    <span className="text-xs font-medium text-white">Qua Micro</span>
                  </button>
                </div>

                {liveStatus !== 'idle' && (
                  <div
                    className={`rounded-xl border p-3.5 text-xs leading-relaxed ${
                      liveStatus === 'error'
                        ? 'border-amber-400/30 bg-amber-500/10 text-amber-200'
                        : 'border-teal-400/25 bg-teal-500/10 text-teal-100'
                    }`}
                  >
                    <p className="font-medium">{liveMessage}</p>
                    {liveStatus === 'listening' && (
                      <button
                        type="button"
                        onClick={onStopLiveCapture}
                        className="mt-2.5 rounded-lg border border-white/20 bg-white/10 px-3 py-1.5 text-xs font-medium text-white hover:bg-white/15"
                      >
                        Dừng bắt âm thanh
                      </button>
                    )}
                  </div>
                )}
              </div>
            </div>
          )}

          {/* TAB 2: PASTE LINK OR SEARCH SONG */}
          {activeTab === 'link' && (
            <div className="space-y-5">
              <form onSubmit={handleLinkOrSearch} className="space-y-3">
                <label htmlFor="lumilyric-link-input" className="block text-xs font-medium text-slate-300">
                  Link YouTube, Spotify, MP3 hoặc tên bài hát
                </label>
                <div className="flex gap-2">
                  <input
                    id="lumilyric-link-input"
                    type="text"
                    value={queryInput}
                    onChange={(e) => setQueryInput(e.target.value)}
                    placeholder="Dán link YouTube/Spotify hoặc gõ tên bài..."
                    className="flex-1 rounded-xl border border-white/14 bg-white/[0.05] px-3.5 py-2.5 text-sm text-white placeholder:text-slate-500 focus:border-teal-400/60 focus:outline-none"
                  />
                  <button
                    type="submit"
                    disabled={searching || !queryInput.trim()}
                    className="flex items-center gap-1.5 rounded-xl bg-teal-400 px-4 py-2.5 text-sm font-semibold text-slate-950 whitespace-nowrap transition-colors hover:bg-teal-300 disabled:opacity-45"
                  >
                    {searching ? <Loader2 className="h-4 w-4 animate-spin" /> : <Search className="h-4 w-4" />}
                    <span>Tìm</span>
                  </button>
                </div>
                <p className="text-xs leading-relaxed text-slate-400">
                  Dán link YouTube để tự phát nhạc kèm lời đồng bộ từng giây, hoặc tìm trực tiếp bất kỳ bài hát nào từ kho LRCLIB.
                </p>
              </form>

              {resolvedLink && (
                <div className="rounded-xl border border-white/10 bg-white/[0.04] p-3.5">
                  <div className="flex items-center justify-between gap-3">
                    <div className="min-w-0">
                      <p className="truncate text-sm font-semibold text-white">{resolvedLink.title}</p>
                      <p className="mt-0.5 truncate text-xs text-slate-400">
                        {resolvedLink.artist || 'Không rõ nghệ sĩ'} ·{' '}
                        {resolvedLink.platform === 'youtube'
                          ? 'YouTube đồng bộ trực tiếp'
                          : resolvedLink.platform === 'spotify'
                            ? 'Spotify (Đồng bộ lời LRC)'
                            : resolvedLink.platform === 'audio'
                              ? 'Liên kết âm thanh trực tiếp'
                              : 'Liên kết nhạc'}
                      </p>
                    </div>
                    {(resolvedLink.platform === 'youtube' || resolvedLink.platform === 'audio') &&
                      results.length === 0 && (
                        <button
                          type="button"
                          onClick={handlePlayDirectAudioWithoutLyrics}
                          className="shrink-0 rounded-lg border border-white/15 bg-white/10 px-3 py-1.5 text-xs font-medium text-white hover:bg-white/15"
                        >
                          Phát nhạc ngay
                        </button>
                      )}
                  </div>
                </div>
              )}

              {searchError && (
                <div className="flex items-start gap-2.5 rounded-xl border border-amber-400/25 bg-amber-500/10 p-3.5 text-xs leading-relaxed text-amber-200">
                  <AlertCircle className="mt-0.5 h-4 w-4 shrink-0 text-amber-300" />
                  <span>{searchError}</span>
                </div>
              )}

              {results.length > 0 && (
                <div className="space-y-2">
                  <p className="text-xs font-medium text-slate-400">
                    Chọn bản lời karaoke ({results.length} kết quả)
                  </p>
                  <div className="divide-y divide-white/[0.07] rounded-xl border border-white/10 bg-white/[0.03]">
                    {results.map((item) => {
                      const hasSynced = Boolean(item.syncedLyrics);
                      const wordSynced = hasSynced && hasEnhancedWordTimestamps(item.syncedLyrics!);
                      return (
                        <button
                          key={item.id}
                          type="button"
                          onClick={() => handlePickSearchResult(item)}
                          className="flex w-full items-center justify-between gap-3 px-4 py-3 text-left transition-colors hover:bg-white/[0.06]"
                        >
                          <div className="min-w-0">
                            <p className="truncate text-sm font-medium text-white">{item.trackName}</p>
                            <p className="mt-0.5 flex items-center gap-1.5 truncate text-xs text-slate-400">
                              <span className="truncate">{item.artistName}</span>
                              <span aria-hidden="true">·</span>
                              <span className="font-[family-name:var(--font-mono)] tabular-nums">
                                {formatTime(item.duration)}
                              </span>
                              <span aria-hidden="true">·</span>
                              <span className={hasSynced ? 'text-teal-300' : 'text-slate-400'}>
                                {wordSynced ? 'Enhanced từng từ' : hasSynced ? 'Đồng bộ chuẩn' : 'Ước lượng nhịp'}
                              </span>
                            </p>
                          </div>
                          <span className="shrink-0 text-xs font-medium text-teal-300">Chọn</span>
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}

              {!searching && results.length === 0 && !searchError && (
                <div className="space-y-2 pt-2">
                  <p className="text-xs font-medium text-slate-400">Gợi ý tìm nhanh</p>
                  <div className="flex flex-wrap gap-2">
                    {[
                      'Nơi Này Có Anh Sơn Tùng',
                      'Lạc Trôi Sơn Tùng',
                      'Die With A Smile Lady Gaga',
                      'Birds of a Feather Billie Eilish',
                      'Waiting For You MONO',
                    ].map((sample) => (
                      <button
                        key={sample}
                        type="button"
                        onClick={() => setQueryInput(sample)}
                        className="rounded-lg border border-white/10 bg-white/[0.04] px-3 py-1.5 text-xs text-slate-300 transition-colors hover:border-teal-400/40 hover:bg-white/[0.08] hover:text-white"
                      >
                        {sample}
                      </button>
                    ))}
                  </div>
                </div>
              )}
            </div>
          )}

          {/* TAB 3: LOCAL AUDIO FILE + ENHANCED LRC / AI TRANSCRIBE */}
          {activeTab === 'file' && (
            <div className="space-y-5">
              <div className="space-y-2">
                <label className="block text-xs font-medium text-slate-300">
                  1. Chọn tệp nhạc trên máy (MP3, WAV, M4A, OGG)
                </label>
                <input
                  ref={audioInputRef}
                  type="file"
                  accept="audio/*"
                  className="hidden"
                  onChange={(e) => {
                    const f = e.target.files?.[0];
                    if (f) handleAudioFilePicked(f);
                  }}
                />
                <button
                  type="button"
                  onClick={() => audioInputRef.current?.click()}
                  className="flex w-full items-center justify-between rounded-xl border border-dashed border-white/20 bg-white/[0.03] px-4 py-3.5 text-left transition-colors hover:border-teal-400/50 hover:bg-white/[0.06]"
                >
                  <div className="flex min-w-0 items-center gap-3">
                    <Upload className="h-4 w-4 shrink-0 text-teal-300" />
                    <span className="truncate text-sm text-slate-200">
                      {selectedFile ? selectedFile.name : 'Nhấn để chọn tệp nhạc...'}
                    </span>
                  </div>
                  {selectedFile && (
                    <span className="shrink-0 font-[family-name:var(--font-mono)] text-xs text-slate-400 tabular-nums">
                      {formatTime(selectedFileDuration)}
                    </span>
                  )}
                </button>
              </div>

              <div className="space-y-2">
                <div className="flex items-center justify-between">
                  <label htmlFor="custom-lrc-textarea" className="text-xs font-medium text-slate-300">
                    2. Lời bài hát (.lrc hoặc Enhanced LRC &lt;mm:ss.xx&gt;)
                  </label>
                  <input
                    ref={lrcInputRef}
                    type="file"
                    accept=".lrc,.txt"
                    className="hidden"
                    onChange={(e) => {
                      const f = e.target.files?.[0];
                      if (f) void handleLrcFilePicked(f);
                    }}
                  />
                  <button
                    type="button"
                    onClick={() => lrcInputRef.current?.click()}
                    className="flex items-center gap-1 text-xs text-teal-300 hover:text-teal-200"
                  >
                    <FileText className="h-3.5 w-3.5" />
                    <span>Tải file .lrc</span>
                  </button>
                </div>
                <textarea
                  id="custom-lrc-textarea"
                  rows={6}
                  value={customLrcText}
                  onChange={(e) => setCustomLrcText(e.target.value)}
                  placeholder={'[00:12.40] <00:12.40> Hỗ <00:12.80> trợ <00:13.20> Enhanced <00:13.70> LRC\n[00:16.80] Hoặc dán LRC thường / để trống để AI tự tách lời'}
                  className="aurora-scroll w-full rounded-xl border border-white/14 bg-white/[0.04] p-3 font-[family-name:var(--font-mono)] text-xs leading-relaxed text-slate-200 placeholder:text-slate-500 focus:border-teal-400/60 focus:outline-none"
                />
              </div>

              {fileError && (
                <div className="flex items-start gap-2 rounded-xl border border-amber-400/25 bg-amber-500/10 p-3 text-xs text-amber-200">
                  <AlertCircle className="mt-0.5 h-4 w-4 shrink-0" />
                  <span>{fileError}</span>
                </div>
              )}

              <div className="flex flex-col gap-2.5">
                <button
                  type="button"
                  disabled={!selectedFile || transcribing}
                  onClick={handleApplyLocalFile}
                  className="w-full rounded-xl bg-teal-400 px-4 py-2.5 text-sm font-semibold text-slate-950 transition-colors hover:bg-teal-300 disabled:opacity-45"
                >
                  Phát tệp nhạc với lời đã nhập
                </button>
                <button
                  type="button"
                  disabled={!selectedFile || transcribing}
                  onClick={handleAiTranscribeFile}
                  className="flex w-full items-center justify-center gap-2 rounded-xl border border-white/15 bg-white/[0.06] px-4 py-2.5 text-sm font-medium text-white transition-colors hover:bg-white/[0.11] disabled:opacity-45"
                >
                  {transcribing ? (
                    <>
                      <Loader2 className="h-4 w-4 animate-spin text-teal-300" />
                      <span>Đang tách lời tự động...</span>
                    </>
                  ) : (
                    <>
                      <Sparkles className="h-4 w-4 text-teal-300" />
                      <span>AI Tự tách lời từ file nhạc</span>
                    </>
                  )}
                </button>
              </div>
            </div>
          )}

          {/* TAB 4: BUILT-IN SHOWCASE TRACKS */}
          {activeTab === 'showcase' && (
            <div className="space-y-4">
              <p className="text-xs leading-relaxed text-slate-400">
                Các bản nhạc tích hợp sẵn âm thanh tổng hợp và mốc Enhanced LRC từng từ để kiểm chứng hiệu ứng dải sáng trượt thẳng ngay lập tức.
              </p>
              <div className="space-y-2.5">
                {SHOWCASE_TRACKS.map((track) => {
                  const isCurrent = currentTrack.id === track.id;
                  return (
                    <button
                      key={track.id}
                      type="button"
                      onClick={() => {
                        onSelectTrack(track, true);
                        onClose();
                      }}
                      className={`flex w-full items-center justify-between gap-3 rounded-xl border p-4 text-left transition-all ${
                        isCurrent
                          ? 'border-teal-400/45 bg-teal-400/12'
                          : 'border-white/10 bg-white/[0.04] hover:border-white/20 hover:bg-white/[0.08]'
                      }`}
                    >
                      <div className="min-w-0">
                        <p className="truncate text-sm font-semibold text-white">{track.title}</p>
                        <p className="mt-0.5 text-xs text-slate-400">
                          {track.artist} ·{' '}
                          <span className="font-[family-name:var(--font-mono)] tabular-nums">
                            {formatTime(track.duration)}
                          </span>
                          {track.syncQuality === 'word_synced' && (
                            <>
                              {' · '}
                              <span className="text-teal-300">Sáng từng từ</span>
                            </>
                          )}
                        </p>
                      </div>
                      {isCurrent ? (
                        <Check className="h-4 w-4 shrink-0 text-teal-300" />
                      ) : (
                        <span className="shrink-0 text-xs font-medium text-teal-300">Phát</span>
                      )}
                    </button>
                  );
                })}
              </div>
            </div>
          )}
        </div>
      </aside>
    </div>
  );
};
