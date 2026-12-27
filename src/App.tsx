import React, { useCallback, useEffect, useRef, useState } from 'react';
import {
  Play,
  Pause,
  Settings,
  Lock,
  Unlock,
  Minus,
  Plus,
  GripHorizontal,
  Radio,
} from 'lucide-react';
import { LyricBubbleStage } from './components/LyricBubbleStage';
import { SettingsView } from './components/SettingsView';
import { SHOWCASE_TRACKS } from './data/showcaseTracks';
import {
  AudioReactivityFrame,
  DEFAULT_WALLPAPER_SETTINGS,
  ExternalMediaPacket,
  TrackSession,
  WallpaperSettings,
} from './types/lyrics';
import {
  hasEnhancedWordTimestamps,
  parseLrcToBubbles,
  parsePlainLyricsToBubbles,
} from './utils/lrcParser';
import {
  getSavedTrackOffset,
  getTrackSignature,
  matchLyricsForTrack,
  setSavedTrackOffset,
} from './services/lyricsMatcher';
import {
  attachWallpaperEngineListeners,
  InterpolatedMediaClock,
} from './services/wallpaperEngineBridge';
import {
  broadcastOffsetUpdate,
  getClickThroughState,
  isTauriEnvironment,
  openSettingsWindow,
  requestSmtcSnapshot,
  sendSmtcControl,
  setClickThrough,
  startWindowDragging,
  tauriListen,
  TauriManualLyricsEvent,
  TauriOffsetEvent,
  TauriShowcaseEvent,
  TauriSmtcUpdate,
} from './services/tauriBridge';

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

const EMPTY_TRACK: TrackSession = {
  id: 'idle',
  title: '',
  artist: '',
  sourceType: 'tauri_smtc',
  duration: 0,
  bubbles: [],
  syncQuality: 'synced',
  matchTier: 'none',
};

function CornerOverlayApp() {
  const inTauri = isTauriEnvironment();
  const [settings, setSettings] = useState<WallpaperSettings>(loadSavedSettings);
  const [isLocked, setIsLocked] = useState<boolean>(false);
  const [track, setTrack] = useState<TrackSession>(inTauri ? EMPTY_TRACK : SHOWCASE_TRACKS[0]);
  const [isPlaying, setIsPlaying] = useState<boolean>(false);
  const [fetchingLyrics, setFetchingLyrics] = useState<boolean>(false);
  const [toastText, setToastText] = useState<string>('');
  const [pausedLongEnough, setPausedLongEnough] = useState<boolean>(false);
  const [wakeSignal, setWakeSignal] = useState<number>(0);

  // Zero-re-render 60fps clock & reactivity refs
  const currentTimeRef = useRef<number>(0);
  const externalClockRef = useRef<InterpolatedMediaClock>(new InterpolatedMediaClock());
  const externalTrackSigRef = useRef<string>('');
  const externalLookupTokenRef = useRef<number>(0);
  const showcaseSimTimerRef = useRef<number | null>(null);
  const toastTimerRef = useRef<number | null>(null);
  const isPlayingRef = useRef<boolean>(isPlaying);
  const trackRef = useRef<TrackSession>(track);

  const audioFrameRef = useRef<AudioReactivityFrame>({
    bass: 0,
    mid: 0,
    treble: 0,
    energy: 0,
    beatPulse: 0,
    isPlaying: false,
  });

  useEffect(() => {
    isPlayingRef.current = isPlaying;
  }, [isPlaying]);

  useEffect(() => {
    trackRef.current = track;
  }, [track]);

  const showToast = useCallback((msg: string) => {
    setToastText(msg);
    if (toastTimerRef.current !== null) {
      window.clearTimeout(toastTimerRef.current);
    }
    toastTimerRef.current = window.setTimeout(() => {
      setToastText('');
    }, 2200);
  }, []);

  const stopShowcaseSimulator = useCallback(() => {
    if (showcaseSimTimerRef.current !== null) {
      window.clearInterval(showcaseSimTimerRef.current);
      showcaseSimTimerRef.current = null;
    }
  }, []);

  // Unified handler for incoming Windows SMTC (Tauri Rust) or Wallpaper Engine SMTC packets
  const handleExternalMediaPacket = useCallback(
    (packet: ExternalMediaPacket) => {
      const clock = externalClockRef.current;

      if (typeof packet.duration === 'number' && packet.duration > 0) {
        clock.setDuration(packet.duration);
      }
      if (packet.state) {
        clock.setPlaybackState(packet.state);
        setIsPlaying(packet.state === 'playing');
      }
      if (typeof packet.position === 'number' && packet.position >= 0) {
        clock.syncPosition(packet.position, false, performance.now(), packet.lastUpdatedUnixMs);
      }
      setWakeSignal((n) => n + 1);

      if (!packet.title) return;

      const cleanTitle = packet.title.trim();
      const cleanArtist = (packet.artist || '').trim();
      const cleanAlbum = (packet.album || '').trim();
      const trackDuration =
        typeof packet.duration === 'number' && packet.duration > 5 ? packet.duration : 180;
      const trackSig = getTrackSignature(cleanTitle, cleanArtist);

      if (
        trackSig === externalTrackSigRef.current &&
        (trackRef.current.sourceType === 'tauri_smtc' || trackRef.current.sourceType === 'smtc')
      ) {
        return;
      }

      externalTrackSigRef.current = trackSig;
      const lookupId = ++externalLookupTokenRef.current;

      // Load saved per-song offset (resets cleanly to 0 for songs without custom offset — never leaks from prior song!)
      const savedOffset = getSavedTrackOffset(trackSig);
      setSettings((prev) =>
        prev.syncOffsetMs === savedOffset ? prev : { ...prev, syncOffsetMs: savedOffset },
      );

      const playingNow = packet.state ? packet.state === 'playing' : true;
      const startPos = typeof packet.position === 'number' ? packet.position : 0;
      clock.reset(startPos, playingNow);
      clock.setDuration(trackDuration);
      if (typeof packet.position === 'number' && playingNow && packet.lastUpdatedUnixMs) {
        clock.syncPosition(packet.position, true, performance.now(), packet.lastUpdatedUnixMs);
      }
      currentTimeRef.current = clock.getCurrentTime();
      setIsPlaying(playingNow);
      setWakeSignal((n) => n + 1);

      // Direct LRC injected (e.g., simulator or local bridge)
      if (packet.rawLyrics && packet.rawLyrics.trim().length > 0) {
        const isTimed = /\[\d{1,3}:\d{2}/.test(packet.rawLyrics);
        const isWordSynced = isTimed && hasEnhancedWordTimestamps(packet.rawLyrics);
        const bubbles = isTimed
          ? parseLrcToBubbles(packet.rawLyrics, trackDuration)
          : parsePlainLyricsToBubbles(packet.rawLyrics, trackDuration);

        setFetchingLyrics(false);
        setTrack({
          id: `${packet.source}-${Date.now()}`,
          title: cleanTitle,
          artist: cleanArtist,
          album: cleanAlbum,
          sourceAppId: packet.sourceAppId,
          sourceType: packet.source,
          duration: trackDuration,
          bubbles,
          rawLrc: packet.rawLyrics,
          syncQuality: isWordSynced ? 'word_synced' : isTimed ? 'synced' : 'estimated',
          matchTier: 'bridge_direct',
        });
        return;
      }

      setFetchingLyrics(true);
      setTrack({
        id: `${packet.source}-${Date.now()}`,
        title: cleanTitle,
        artist: cleanArtist,
        album: cleanAlbum,
        sourceAppId: packet.sourceAppId,
        sourceType: packet.source,
        duration: trackDuration,
        bubbles: [],
        syncQuality: 'synced',
        matchTier: 'none',
      });

      void matchLyricsForTrack({
        title: cleanTitle,
        artist: cleanArtist,
        album: cleanAlbum,
        duration: trackDuration,
      }).then((res) => {
        if (lookupId !== externalLookupTokenRef.current) return;
        setFetchingLyrics(false);

        if (!res.matched) return;
        const matched = res.matched;
        const hasSynced = Boolean(matched.syncedLyrics);
        const isWordSynced = hasSynced && hasEnhancedWordTimestamps(matched.syncedLyrics!);
        const finalDur = matched.duration > 5 ? matched.duration : trackDuration;
        const bubbles = hasSynced
          ? parseLrcToBubbles(matched.syncedLyrics!, finalDur)
          : parsePlainLyricsToBubbles(matched.plainLyrics || '', finalDur);

        setTrack((prev) => ({
          ...prev,
          duration: prev.duration > 5 ? prev.duration : finalDur,
          bubbles,
          rawLrc: matched.syncedLyrics || matched.plainLyrics || undefined,
          syncQuality: isWordSynced ? 'word_synced' : hasSynced ? 'synced' : 'estimated',
          matchTier: res.tier,
        }));
        setWakeSignal((n) => n + 1);
      });
    },
    [],
  );

  // Preview/test shooting-word effect even without Spotify open
  const startShowcaseSimulation = useCallback(() => {
    stopShowcaseSimulator();
    externalTrackSigRef.current = '';
    const demo = SHOWCASE_TRACKS[0];
    let simSeconds = 0;

    handleExternalMediaPacket({
      source: 'smtc',
      title: demo.title,
      artist: 'Chế độ chạy thử · Enhanced LRC',
      duration: demo.duration,
      position: 0,
      state: 'playing',
      rawLyrics: demo.rawLrc,
    });

    showcaseSimTimerRef.current = window.setInterval(() => {
      if (!isPlayingRef.current) return;
      simSeconds = (simSeconds + 1) % demo.duration;
      handleExternalMediaPacket({
        source: 'smtc',
        position: simSeconds,
        duration: demo.duration,
        state: 'playing',
      });
    }, 1000);
  }, [handleExternalMediaPacket, stopShowcaseSimulator]);

  // Attach Tauri Rust SMTC + cross-window listeners + Wallpaper Engine fallback
  useEffect(() => {
    let unlistenSmtc = () => {};
    let unlistenLock = () => {};
    let unlistenSettings = () => {};
    let unlistenManual = () => {};
    let unlistenOffset = () => {};
    let unlistenShowcase = () => {};

    const detachWallpaper = attachWallpaperEngineListeners(audioFrameRef, {
      onMediaPacket: handleExternalMediaPacket,
      onUserPropertyChange: (patch) => setSettings((prev) => ({ ...prev, ...patch })),
    });

    if (inTauri) {
      void (async () => {
        const lockedInit = await getClickThroughState();
        setIsLocked(lockedInit);

        const snap = await requestSmtcSnapshot();
        if (snap && snap.title) {
          handleExternalMediaPacket({
            source: 'tauri_smtc',
            title: snap.title,
            artist: snap.artist,
            album: snap.album,
            sourceAppId: snap.sourceAppId,
            state: snap.state,
            position: snap.position,
            duration: snap.duration,
            lastUpdatedUnixMs: snap.lastUpdatedUnixMs,
          });
        }

        unlistenSmtc = await tauriListen<TauriSmtcUpdate>('smtc://update', (payload) => {
          // Ignore real SMTC ticks while user is explicitly running the preview simulator
          if (showcaseSimTimerRef.current !== null) return;
          handleExternalMediaPacket({
            source: 'tauri_smtc',
            title: payload.title,
            artist: payload.artist,
            album: payload.album,
            sourceAppId: payload.sourceAppId,
            state: payload.state,
            position: payload.position,
            duration: payload.duration,
            lastUpdatedUnixMs: payload.lastUpdatedUnixMs,
          });
        });

        unlistenLock = await tauriListen<boolean>('widget://lock-changed', (locked) => {
          setIsLocked(locked);
          showToast(
            locked
              ? 'Đã khóa xuyên chuột · Ctrl+Alt+L để mở'
              : 'Đã mở khóa — Kéo khung để đổi góc',
          );
        });

        unlistenSettings = await tauriListen<string>('widget://settings-changed', (raw) => {
          try {
            const parsed = JSON.parse(raw) as WallpaperSettings;
            setSettings((prev) => ({ ...prev, ...parsed }));
            setWakeSignal((n) => n + 1);
          } catch {
            // Ignore
          }
        });

        unlistenManual = await tauriListen<string>('widget://manual-lyrics', (raw) => {
          try {
            const payload = JSON.parse(raw) as TauriManualLyricsEvent;
            const isTimed = /\[\d{1,3}:\d{2}/.test(payload.rawLrc);
            const isWordSynced = isTimed && hasEnhancedWordTimestamps(payload.rawLrc);
            const bubbles = isTimed
              ? parseLrcToBubbles(payload.rawLrc, payload.duration || 180)
              : parsePlainLyricsToBubbles(payload.rawLrc, payload.duration || 180);

            setTrack((prev) => ({
              ...prev,
              title: prev.title || payload.title,
              artist: prev.artist || payload.artist,
              bubbles,
              rawLrc: payload.rawLrc,
              syncQuality: isWordSynced ? 'word_synced' : isTimed ? 'synced' : 'estimated',
              matchTier: 'override',
            }));
            setWakeSignal((n) => n + 1);
          } catch {
            // Ignore
          }
        });

        unlistenOffset = await tauriListen<string>('widget://offset-changed', (raw) => {
          try {
            const payload = JSON.parse(raw) as TauriOffsetEvent;
            setSettings((prev) => ({ ...prev, syncOffsetMs: payload.offsetMs }));
            setWakeSignal((n) => n + 1);
          } catch {
            // Ignore
          }
        });

        unlistenShowcase = await tauriListen<string>('widget://showcase-command', (raw) => {
          try {
            const cmd = JSON.parse(raw) as TauriShowcaseEvent;
            if (cmd.action === 'simulate_smtc' || cmd.action === 'play_showcase') {
              startShowcaseSimulation();
            } else if (cmd.action === 'resume_smtc') {
              stopShowcaseSimulator();
              externalTrackSigRef.current = '';
              void requestSmtcSnapshot().then((s) => {
                if (s && s.title) {
                  handleExternalMediaPacket({
                    source: 'tauri_smtc',
                    title: s.title,
                    artist: s.artist,
                    album: s.album,
                    sourceAppId: s.sourceAppId,
                    state: s.state,
                    position: s.position,
                    duration: s.duration,
                    lastUpdatedUnixMs: s.lastUpdatedUnixMs,
                  });
                } else {
                  setTrack(EMPTY_TRACK);
                  setIsPlaying(false);
                }
              });
            }
          } catch {
            // Ignore
          }
        });
      })();
    }

    return () => {
      detachWallpaper();
      stopShowcaseSimulator();
      unlistenSmtc();
      unlistenLock();
      unlistenSettings();
      unlistenManual();
      unlistenOffset();
      unlistenShowcase();
      if (toastTimerRef.current !== null) window.clearTimeout(toastTimerRef.current);
    };
  }, [handleExternalMediaPacket, inTauri, showToast, startShowcaseSimulation, stopShowcaseSimulator]);

  // Auto-fade out gently when paused/stopped for 2.2s so the corner stays clean
  useEffect(() => {
    if (isPlaying) {
      setPausedLongEnough(false);
      return;
    }
    const timer = window.setTimeout(() => setPausedLongEnough(true), 2200);
    return () => window.clearTimeout(timer);
  }, [isPlaying]);

  // Low-power 60fps clock loop: ONLY runs while playing (0% CPU when paused!)
  useEffect(() => {
    if (!isPlaying) {
      audioFrameRef.current.isPlaying = false;
      audioFrameRef.current.beatPulse = 0;
      return;
    }

    let rafId = 0;
    const tick = (nowMs: number) => {
      const tSession = trackRef.current;
      if (
        tSession.sourceType === 'tauri_smtc' ||
        tSession.sourceType === 'smtc' ||
        tSession.sourceType === 'ws_bridge'
      ) {
        currentTimeRef.current = externalClockRef.current.getCurrentTime(nowMs);
      }

      // Gentle harmonic breath for subtle orb pulse when WASAPI isn't attached
      const sec = nowMs / 1000;
      const syntheticBeat = Math.pow(0.5 + 0.5 * Math.sin(sec * Math.PI * 1.45), 3);
      const frame = audioFrameRef.current;
      frame.isPlaying = true;
      frame.bass = 0.22 + syntheticBeat * 0.34;
      frame.energy = 0.28 + syntheticBeat * 0.2;
      frame.beatPulse = syntheticBeat * 0.38;

      rafId = window.requestAnimationFrame(tick);
    };

    rafId = window.requestAnimationFrame(tick);
    return () => window.cancelAnimationFrame(rafId);
  }, [isPlaying]);

  const handleTogglePlay = () => {
    if (showcaseSimTimerRef.current !== null) {
      const next = !isPlayingRef.current;
      externalClockRef.current.setPlaybackState(next ? 'playing' : 'paused');
      setIsPlaying(next);
      return;
    }
    if (inTauri && track.title) {
      void sendSmtcControl('toggle');
      return;
    }
    // Browser preview quick start
    startShowcaseSimulation();
  };

  const handleStepOffset = (deltaMs: number) => {
    const nextOffset = Math.max(-5000, Math.min(5000, settings.syncOffsetMs + deltaMs));
    setSettings((prev) => ({ ...prev, syncOffsetMs: nextOffset }));
    if (track.title) {
      const sig = getTrackSignature(track.title, track.artist);
      setSavedTrackOffset(sig, nextOffset);
      void broadcastOffsetUpdate({ signature: sig, offsetMs: nextOffset });
    }
    setWakeSignal((n) => n + 1);
  };

  const handleToggleLock = async () => {
    if (inTauri) {
      const next = await setClickThrough(!isLocked);
      setIsLocked(next);
    } else {
      setIsLocked((v) => !v);
    }
  };

  const shouldFadeWhenIdle = isLocked && settings.autoHideWhenPaused && !isPlaying && pausedLongEnough;
  const hasLyrics = track.bubbles.length > 0;

  const widgetContent = (
    <div
      style={{
        backgroundColor:
          !isLocked
            ? `rgba(6, 12, 27, ${Math.max(0.32, settings.backdropOpacity)})`
            : settings.backdropOpacity > 0
              ? `rgba(6, 12, 27, ${settings.backdropOpacity})`
              : 'transparent',
      }}
      className={`relative flex h-full w-full flex-col overflow-hidden rounded-2xl transition-all duration-300 ${
        !isLocked ? 'border border-white/20 backdrop-blur-md' : 'border border-transparent'
      } ${shouldFadeWhenIdle ? 'opacity-0' : 'opacity-100'}`}
    >
      {/* Unlocked Mini Top Control Strip (Drag region + Quick Controls) */}
      {!isLocked && (
        <div
          onMouseDown={(e) => {
            if ((e.target as HTMLElement).closest('button')) return;
            void startWindowDragging();
          }}
          className="relative z-40 flex items-center justify-between gap-1.5 border-b border-white/10 bg-[#050B18]/75 px-2.5 py-1.5 cursor-grab active:cursor-grabbing"
        >
          <div className="flex min-w-0 items-center gap-1.5">
            <GripHorizontal className="h-3.5 w-3.5 shrink-0 text-slate-400" />
            <span className="truncate text-[11px] font-medium text-white/90">
              {track.title || 'Float Lyric'}
            </span>
          </div>

          <div className="flex shrink-0 items-center gap-0.5">
            <button
              type="button"
              onClick={handleTogglePlay}
              title={isPlaying ? 'Tạm dừng' : 'Phát / Chạy thử'}
              className="rounded-md p-1 text-slate-200 hover:bg-white/12 hover:text-teal-200"
            >
              {isPlaying ? <Pause className="h-3 w-3" /> : <Play className="h-3 w-3" />}
            </button>

            <button
              type="button"
              onClick={() => handleStepOffset(-100)}
              title="Lùi lời 0.1s"
              className="rounded-md p-1 text-slate-300 hover:bg-white/12 hover:text-white"
            >
              <Minus className="h-3 w-3" />
            </button>
            <span
              title="Bù trễ lời bài hát này"
              className="min-w-[34px] text-center font-[family-name:var(--font-mono)] text-[10px] text-slate-300 tabular-nums"
            >
              {settings.syncOffsetMs >= 0 ? '+' : ''}
              {(settings.syncOffsetMs / 1000).toFixed(1)}s
            </span>
            <button
              type="button"
              onClick={() => handleStepOffset(100)}
              title="Đẩy lời sớm 0.1s"
              className="rounded-md p-1 text-slate-300 hover:bg-white/12 hover:text-white"
            >
              <Plus className="h-3 w-3" />
            </button>

            <button
              type="button"
              onClick={() => void openSettingsWindow()}
              title="Cài đặt & Tìm lời"
              className="rounded-md p-1 text-slate-300 hover:bg-white/12 hover:text-white"
            >
              <Settings className="h-3 w-3" />
            </button>

            <button
              type="button"
              onClick={() => void handleToggleLock()}
              title="Khóa xuyên chuột (Ctrl+Alt+L)"
              className="ml-0.5 flex items-center gap-1 rounded-md bg-teal-400/90 px-2 py-0.5 text-[10px] font-semibold text-slate-950 hover:bg-teal-300"
            >
              <Lock className="h-2.5 w-2.5" />
              <span>Khóa</span>
            </button>
          </div>
        </div>
      )}

      {/* Main Kinetic Shooting-Upward Words Stage */}
      <div className="relative flex-1 overflow-hidden">
        <LyricBubbleStage
          bubbles={track.bubbles}
          isLiveMode={false}
          currentTimeRef={currentTimeRef}
          audioFrameRef={audioFrameRef}
          settings={settings}
          isPlaying={isPlaying}
          trackTitle={track.title || 'Float Lyric'}
          interactive={false}
          wakeSignal={wakeSignal}
        />

        {/* Polite compact empty/fetching hint when unlocked */}
        {!isLocked && !hasLyrics && (
          <div className="absolute inset-0 z-30 flex flex-col items-center justify-center px-4 text-center">
            <Radio className="h-5 w-5 text-teal-300/80" />
            <p className="mt-1.5 text-xs font-medium text-white/95">
              {fetchingLyrics
                ? `Đang tìm lời cho "${track.title}"...`
                : track.title
                  ? `Chưa tìm thấy lời khớp cho "${track.title}"`
                  : 'Đang chờ nhạc từ Spotify / YouTube...'}
            </p>
            <div className="mt-2.5 flex items-center gap-2">
              <button
                type="button"
                onClick={startShowcaseSimulation}
                className="rounded-lg bg-teal-400 px-3 py-1 text-[11px] font-semibold text-slate-950 hover:bg-teal-300"
              >
                Chạy thử hiệu ứng
              </button>
              <button
                type="button"
                onClick={() => void openSettingsWindow()}
                className="rounded-lg border border-white/15 bg-white/10 px-3 py-1 text-[11px] font-medium text-white hover:bg-white/15"
              >
                Cài đặt
              </button>
            </div>
          </div>
        )}

        {/* Subtle fading track whisper at bottom edge when playing & locked */}
        {settings.showTrackHeader && track.title && (isPlaying || !isLocked) && (
          <div className="pointer-events-none absolute inset-x-3 bottom-1.5 z-30 flex justify-center">
            <span
              style={{ textShadow: '0 1px 8px rgba(0,0,0,0.95)' }}
              className="truncate max-w-full text-[10px] font-medium tracking-wide text-white/55"
            >
              {track.title}
              {track.artist ? ` · ${track.artist}` : ''}
            </span>
          </div>
        )}

        {/* Brief Lock/Unlock feedback toast */}
        {toastText && (
          <div className="pointer-events-none absolute inset-x-3 top-2 z-50 flex justify-center">
            <div className="rounded-full border border-teal-300/30 bg-[#050B18]/88 px-3 py-1 text-[10px] font-medium text-teal-100 shadow-lg backdrop-blur-md">
              {toastText}
            </div>
          </div>
        )}
      </div>
    </div>
  );

  // Inside Tauri desktop app: fill the exact transparent corner window
  if (inTauri) {
    return <div className="h-screen w-screen overflow-hidden bg-transparent">{widgetContent}</div>;
  }

  // Browser preview fallback: visualize the exact 380x230 corner overlay at bottom-right
  return (
    <div className="relative h-screen w-screen overflow-hidden bg-[#0B1220]">
      <div className="p-6 text-slate-300 max-w-md space-y-2">
        <h1 className="font-[family-name:var(--font-display)] text-lg font-bold text-white">
          Float Lyric — Xem trước khung góc (380 × 230px)
        </h1>
        <p className="text-xs text-slate-400">
          Khi chạy bản desktop Tauri, chỉ khung góc dưới bên phải xuất hiện trong suốt nổi lên trên mọi ứng dụng khác và hỗ trợ xuyên chuột (<code className="text-teal-300">Ctrl+Alt+L</code>).
        </p>
        <div className="flex gap-2 pt-1">
          <button
            type="button"
            onClick={startShowcaseSimulation}
            className="rounded-lg bg-teal-400 px-3 py-1.5 text-xs font-semibold text-slate-950 hover:bg-teal-300"
          >
            Chạy thử bắn chữ
          </button>
          <button
            type="button"
            onClick={() => setIsLocked((v) => !v)}
            className="flex items-center gap-1 rounded-lg border border-white/15 bg-white/10 px-3 py-1.5 text-xs text-white hover:bg-white/15"
          >
            {isLocked ? <Unlock className="h-3.5 w-3.5" /> : <Lock className="h-3.5 w-3.5" />}
            <span>{isLocked ? 'Mở khóa khung' : 'Xem khi đã khóa'}</span>
          </button>
        </div>
      </div>

      <div className="fixed bottom-5 right-5 h-[230px] w-[380px]">{widgetContent}</div>
    </div>
  );
}

export default function App() {
  const isSettingsWindow =
    typeof window !== 'undefined' &&
    new URLSearchParams(window.location.search).get('window') === 'settings';

  if (isSettingsWindow) {
    return <SettingsView />;
  }

  return <CornerOverlayApp />;
}
