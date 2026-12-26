import React, { useCallback, useEffect, useRef, useState } from 'react';
import {
  Play,
  Pause,
  Volume2,
  VolumeX,
  SlidersHorizontal,
  Maximize,
  Minimize,
  EyeOff,
  Radio,
  ListMusic,
  Minus,
  Plus,
} from 'lucide-react';
import { LyricBubbleStage } from './components/LyricBubbleStage';
import { SourceDrawer } from './components/SourceDrawer';
import { ThemePopover } from './components/ThemePopover';
import { YouTubeMiniPlayer, YTPlayerInstance } from './components/YouTubeHiddenPlayer';
import { ShowcaseSynthEngine } from './audio/showcaseSynth';
import { LiveAudioBridge, LiveCaptureSource } from './audio/liveAudioBridge';
import { SHOWCASE_TRACKS } from './data/showcaseTracks';
import {
  AudioReactivityFrame,
  BridgeConfig,
  BridgeConnectionStatus,
  DEFAULT_BRIDGE_CONFIG,
  DEFAULT_WALLPAPER_SETTINGS,
  ExternalMediaPacket,
  LyricBubble,
  TrackSession,
  WallpaperSettings,
} from './types/lyrics';
import {
  formatTime,
  hasEnhancedWordTimestamps,
  parseLrcToBubbles,
  parsePlainLyricsToBubbles,
  pickLaneForIndex,
  splitLineIntoPhrases,
} from './utils/lrcParser';
import { matchLyricsForTrack } from './services/lyricsMatcher';
import {
  attachWallpaperEngineListeners,
  InterpolatedMediaClock,
  isWallpaperEngineEnvironment,
  LocalWsBridgeClient,
} from './services/wallpaperEngineBridge';

const SETTINGS_STORAGE_KEY = 'lumilyric_settings_v1';
const BRIDGE_STORAGE_KEY = 'lumilyric_bridge_v1';

function loadSavedSettings(): WallpaperSettings {
  try {
    const raw = localStorage.getItem(SETTINGS_STORAGE_KEY);
    if (!raw) return DEFAULT_WALLPAPER_SETTINGS;
    return { ...DEFAULT_WALLPAPER_SETTINGS, ...JSON.parse(raw) };
  } catch {
    return DEFAULT_WALLPAPER_SETTINGS;
  }
}

function loadSavedBridgeConfig(): BridgeConfig {
  try {
    const raw = localStorage.getItem(BRIDGE_STORAGE_KEY);
    if (!raw) return DEFAULT_BRIDGE_CONFIG;
    return { ...DEFAULT_BRIDGE_CONFIG, ...JSON.parse(raw) };
  } catch {
    return DEFAULT_BRIDGE_CONFIG;
  }
}

export default function App() {
  const [settings, setSettings] = useState<WallpaperSettings>(loadSavedSettings);
  const [bridgeConfig, setBridgeConfig] = useState<BridgeConfig>(loadSavedBridgeConfig);
  const [bridgeStatus, setBridgeStatus] = useState<BridgeConnectionStatus>(
    loadSavedBridgeConfig().enabled ? 'connecting' : 'disabled',
  );
  const [bridgeDetail, setBridgeDetail] = useState('');
  const [isWallpaperEngine] = useState<boolean>(() => isWallpaperEngineEnvironment());

  const [track, setTrack] = useState<TrackSession>(SHOWCASE_TRACKS[0]);
  const [isPlaying, setIsPlaying] = useState(false);
  const [displayTime, setDisplayTime] = useState(0);
  const [duration, setDuration] = useState(SHOWCASE_TRACKS[0].duration);
  const [volume, setVolume] = useState(0.8);
  const [muted, setMuted] = useState(false);
  const [fetchingExternalLyrics, setFetchingExternalLyrics] = useState(false);

  const [drawerOpen, setDrawerOpen] = useState(false);
  const [themeOpen, setThemeOpen] = useState(false);
  const [hudVisible, setHudVisible] = useState(true);
  const [isFullscreen, setIsFullscreen] = useState(false);

  // Live Browser Audio Capture state
  const [liveStatus, setLiveStatus] = useState<'idle' | 'connecting' | 'listening' | 'stopped' | 'error'>('idle');
  const [liveMessage, setLiveMessage] = useState('');
  const [liveBubbles, setLiveBubbles] = useState<LyricBubble[]>([]);
  const liveBubbleSeqRef = useRef(0);

  // Audio & Clock Refs (60fps zero-re-render pipeline)
  const currentTimeRef = useRef(0);
  const externalClockRef = useRef<InterpolatedMediaClock>(new InterpolatedMediaClock());
  const externalTrackSigRef = useRef<string>('');
  const externalLookupTokenRef = useRef<number>(0);
  const smtcSimTimerRef = useRef<number | null>(null);

  const audioFrameRef = useRef<AudioReactivityFrame>({
    bass: 0,
    mid: 0,
    treble: 0,
    energy: 0,
    beatPulse: 0,
    isPlaying: false,
  });

  const synthRef = useRef<ShowcaseSynthEngine | null>(null);
  const liveBridgeRef = useRef<LiveAudioBridge | null>(null);
  const wsBridgeRef = useRef<LocalWsBridgeClient | null>(null);
  const htmlAudioRef = useRef<HTMLAudioElement | null>(null);
  const mediaCtxRef = useRef<AudioContext | null>(null);
  const mediaAnalyserRef = useRef<AnalyserNode | null>(null);
  const mediaConnectedElRef = useRef<HTMLAudioElement | null>(null);
  const ytPlayerRef = useRef<YTPlayerInstance | null>(null);
  const localObjectUrlRef = useRef<string | null>(null);

  const isPlayingRef = useRef(isPlaying);
  const trackRef = useRef(track);
  const durationRef = useRef(duration);
  const hudHideTimerRef = useRef<number | null>(null);

  useEffect(() => {
    isPlayingRef.current = isPlaying;
  }, [isPlaying]);

  useEffect(() => {
    trackRef.current = track;
  }, [track]);

  useEffect(() => {
    durationRef.current = duration;
  }, [duration]);

  useEffect(() => {
    try {
      localStorage.setItem(SETTINGS_STORAGE_KEY, JSON.stringify(settings));
    } catch {
      // Ignore
    }
  }, [settings]);

  useEffect(() => {
    try {
      localStorage.setItem(BRIDGE_STORAGE_KEY, JSON.stringify(bridgeConfig));
    } catch {
      // Ignore
    }
  }, [bridgeConfig]);

  const stopSmtcSimulator = useCallback(() => {
    if (smtcSimTimerRef.current !== null) {
      window.clearInterval(smtcSimTimerRef.current);
      smtcSimTimerRef.current = null;
    }
  }, []);

  const stopAllEngines = useCallback(() => {
    stopSmtcSimulator();
    synthRef.current?.pause();
    liveBridgeRef.current?.stop();
    if (htmlAudioRef.current) {
      htmlAudioRef.current.pause();
    }
    try {
      ytPlayerRef.current?.pauseVideo();
    } catch {
      // Ignore
    }
  }, [stopSmtcSimulator]);

  // Unified handler for incoming Stage 1 media packets (Wallpaper Engine SMTC or Local WebSocket Bridge)
  const handleExternalMediaPacket = useCallback(
    (packet: ExternalMediaPacket) => {
      const clock = externalClockRef.current;

      // 1. Update duration & interpolated timeline clock immediately (no re-fetch on position ticks)
      if (typeof packet.duration === 'number' && packet.duration > 0) {
        clock.setDuration(packet.duration);
        setDuration(packet.duration);
      }
      if (packet.state) {
        clock.setPlaybackState(packet.state);
        setIsPlaying(packet.state === 'playing');
      }
      if (typeof packet.position === 'number' && packet.position >= 0) {
        clock.syncPosition(packet.position);
      }

      // Update thumbnail passively if received separately from SMTC thumbnail listener
      if (packet.thumbnail && !packet.title) {
        setTrack((prev) =>
          prev.sourceType === 'smtc' || prev.sourceType === 'ws_bridge'
            ? { ...prev, thumbnailUrl: packet.thumbnail }
            : prev,
        );
      }

      // 2. Check if track metadata changed (triggers Stage 2 3-tier LRCLIB lookup or direct lyrics ingest)
      if (!packet.title) return;

      const cleanTitle = packet.title.trim();
      const cleanArtist = (packet.artist || '').trim();
      const cleanAlbum = (packet.album || '').trim();
      const trackDuration =
        typeof packet.duration === 'number' && packet.duration > 0 ? packet.duration : durationRef.current || 180;

      const sig = `${packet.source}|${cleanArtist.toLowerCase()}|${cleanTitle.toLowerCase()}|${
        packet.rawLyrics ? packet.rawLyrics.length : 0
      }`;

      if (sig === externalTrackSigRef.current && (trackRef.current.sourceType === 'smtc' || trackRef.current.sourceType === 'ws_bridge')) {
        return;
      }

      externalTrackSigRef.current = sig;
      const lookupId = ++externalLookupTokenRef.current;

      // Stop local browser playback so external Windows media controls the stage cleanly
      if (trackRef.current.sourceType !== 'smtc' && trackRef.current.sourceType !== 'ws_bridge') {
        synthRef.current?.pause();
        liveBridgeRef.current?.stop();
        htmlAudioRef.current?.pause();
        try {
          ytPlayerRef.current?.pauseVideo();
        } catch {
          // Ignore
        }
      }

      const startPos = typeof packet.position === 'number' ? packet.position : 0;
      const playingNow = packet.state ? packet.state === 'playing' : true;
      clock.reset(startPos, playingNow);
      clock.setDuration(trackDuration);
      currentTimeRef.current = startPos;
      setDisplayTime(startPos);
      setDuration(trackDuration);
      setIsPlaying(playingNow);

      // Direct lyrics injected from Spicetify / offline .lrc companion bridge
      if (packet.rawLyrics && packet.rawLyrics.trim().length > 0) {
        const isTimed = /\[\d{1,3}:\d{2}/.test(packet.rawLyrics);
        const isWordSynced = isTimed && hasEnhancedWordTimestamps(packet.rawLyrics);
        const bubbles = isTimed
          ? parseLrcToBubbles(packet.rawLyrics, trackDuration)
          : parsePlainLyricsToBubbles(packet.rawLyrics, trackDuration);

        setFetchingExternalLyrics(false);
        setTrack({
          id: `${packet.source}-${Date.now()}`,
          title: cleanTitle,
          artist: cleanArtist || (packet.source === 'smtc' ? 'Windows SMTC' : 'Local Bridge'),
          album: cleanAlbum,
          thumbnailUrl: packet.thumbnail,
          sourceType: packet.source,
          duration: trackDuration,
          bubbles,
          rawLrc: packet.rawLyrics,
          syncQuality: isWordSynced ? 'word_synced' : isTimed ? 'synced' : 'estimated',
          matchTier: 'bridge_direct',
        });
        return;
      }

      // Immediately switch track header while Stage 2 fetches 3-tier matched LRCLIB lyrics
      setFetchingExternalLyrics(true);
      setTrack({
        id: `${packet.source}-${Date.now()}`,
        title: cleanTitle,
        artist: cleanArtist || (packet.source === 'smtc' ? 'Windows SMTC' : 'Local Bridge'),
        album: cleanAlbum,
        thumbnailUrl: packet.thumbnail,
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
        setFetchingExternalLyrics(false);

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
      });
    },
    [],
  );

  // Initialize audio engines + native Wallpaper Engine SMTC / WASAPI listeners
  useEffect(() => {
    synthRef.current = new ShowcaseSynthEngine();
    liveBridgeRef.current = new LiveAudioBridge();
    wsBridgeRef.current = new LocalWsBridgeClient();

    const detachWallpaper = attachWallpaperEngineListeners(audioFrameRef, {
      onMediaPacket: handleExternalMediaPacket,
      onUserPropertyChange: (patch) => {
        setSettings((prev) => ({ ...prev, ...patch }));
      },
    });

    const onFsChange = () => {
      setIsFullscreen(Boolean(document.fullscreenElement));
    };
    document.addEventListener('fullscreenchange', onFsChange);

    return () => {
      detachWallpaper();
      stopSmtcSimulator();
      document.removeEventListener('fullscreenchange', onFsChange);
      synthRef.current?.dispose();
      liveBridgeRef.current?.stop();
      wsBridgeRef.current?.disconnect();
      if (localObjectUrlRef.current) {
        URL.revokeObjectURL(localObjectUrlRef.current);
      }
      if (mediaCtxRef.current) {
        void mediaCtxRef.current.close();
      }
    };
  }, [handleExternalMediaPacket, stopSmtcSimulator]);

  // Connect or disconnect Local WebSocket Bridge whenever config changes
  useEffect(() => {
    const client = wsBridgeRef.current;
    if (!client) return;

    if (!bridgeConfig.enabled) {
      client.disconnect();
      setBridgeStatus('disabled');
      setBridgeDetail('');
      return;
    }

    client.connect(
      bridgeConfig.url,
      handleExternalMediaPacket,
      (status, detail) => {
        setBridgeStatus(status);
        setBridgeDetail(detail || '');
      },
    );

    return () => {
      client.disconnect();
    };
  }, [bridgeConfig, handleExternalMediaPacket]);

  // Auto-hide HUD in Zen Wallpaper Mode after 3.6s of inactivity while playing
  const pokeHud = useCallback(() => {
    setHudVisible(true);
    if (hudHideTimerRef.current !== null) {
      window.clearTimeout(hudHideTimerRef.current);
      hudHideTimerRef.current = null;
    }
    if (settings.autoHideHud && isPlaying && !drawerOpen && !themeOpen) {
      hudHideTimerRef.current = window.setTimeout(() => {
        setHudVisible(false);
      }, 3600);
    }
  }, [settings.autoHideHud, isPlaying, drawerOpen, themeOpen]);

  useEffect(() => {
    pokeHud();
    const onMove = () => pokeHud();
    window.addEventListener('mousemove', onMove, { passive: true });
    window.addEventListener('touchstart', onMove, { passive: true });
    return () => {
      window.removeEventListener('mousemove', onMove);
      window.removeEventListener('touchstart', onMove);
      if (hudHideTimerRef.current !== null) {
        window.clearTimeout(hudHideTimerRef.current);
      }
    };
  }, [pokeHud]);

  const ensureMediaAudioAnalyser = useCallback(() => {
    const audioEl = htmlAudioRef.current;
    if (!audioEl) return;
    try {
      if (!mediaCtxRef.current) {
        const AudioCtx =
          window.AudioContext || (window as unknown as { webkitAudioContext: typeof AudioContext }).webkitAudioContext;
        mediaCtxRef.current = new AudioCtx();
      }
      if (mediaCtxRef.current.state === 'suspended') {
        void mediaCtxRef.current.resume();
      }
      if (mediaConnectedElRef.current !== audioEl) {
        const src = mediaCtxRef.current.createMediaElementSource(audioEl);
        const analyser = mediaCtxRef.current.createAnalyser();
        analyser.fftSize = 256;
        analyser.smoothingTimeConstant = 0.82;
        src.connect(analyser);
        analyser.connect(mediaCtxRef.current.destination);
        mediaAnalyserRef.current = analyser;
        mediaConnectedElRef.current = audioEl;
      }
    } catch {
      // Cross-origin fallback
    }
  }, []);

  useEffect(() => {
    const effectiveVol = muted ? 0 : volume;
    synthRef.current?.setVolume(effectiveVol);
    if (htmlAudioRef.current) {
      htmlAudioRef.current.volume = effectiveVol;
    }
  }, [volume, muted]);

  // Master 60fps Interpolated Clock & FFT Reactivity Loop
  useEffect(() => {
    let rafId = 0;
    let lastMs = performance.now();
    let lastUiSyncMs = 0;
    let prevBass = 0;
    const freqBuf = new Uint8Array(128);

    const tick = (nowMs: number) => {
      const dt = Math.min(0.05, (nowMs - lastMs) / 1000);
      lastMs = nowMs;

      const tSession = trackRef.current;
      const playing = isPlayingRef.current;

      // 1. Advance or interpolate playback clock
      if (tSession.sourceType === 'smtc' || tSession.sourceType === 'ws_bridge') {
        // Stage 3: Local 60fps Interpolated Clock (smoothly bridges coarse 1s SMTC / WS updates)
        currentTimeRef.current = externalClockRef.current.getCurrentTime(nowMs);
      } else if (playing) {
        if (tSession.sourceType === 'youtube' && ytPlayerRef.current) {
          try {
            const ytTime = ytPlayerRef.current.getCurrentTime();
            if (Number.isFinite(ytTime)) currentTimeRef.current = ytTime;
          } catch {
            // Ignore while buffering
          }
        } else if (
          (tSession.sourceType === 'audio_url' || tSession.sourceType === 'local_file') &&
          htmlAudioRef.current
        ) {
          currentTimeRef.current = htmlAudioRef.current.currentTime || 0;
        } else if (tSession.sourceType === 'showcase' || tSession.sourceType === 'spotify_sync') {
          currentTimeRef.current += dt;
          if (currentTimeRef.current >= durationRef.current) {
            currentTimeRef.current = 0;
            if (tSession.sourceType === 'showcase') {
              synthRef.current?.start(tSession.showcaseKey, 0);
            }
          }
        }
      }

      // 2. Audio FFT reactivity (WASAPI runs via callback inside Wallpaper Engine; browser uses AnalyserNode)
      let activeAnalyser: AnalyserNode | null = null;
      if (tSession.sourceType === 'live_capture') {
        activeAnalyser = liveBridgeRef.current?.getAnalyser() || null;
      } else if (tSession.sourceType === 'showcase' || smtcSimTimerRef.current !== null) {
        activeAnalyser = synthRef.current?.getAnalyser() || null;
      } else if (tSession.sourceType === 'audio_url' || tSession.sourceType === 'local_file') {
        activeAnalyser = mediaAnalyserRef.current;
      }

      const frame = audioFrameRef.current;
      frame.isPlaying = playing || tSession.sourceType === 'live_capture';

      if (activeAnalyser && frame.isPlaying) {
        activeAnalyser.getByteFrequencyData(freqBuf);
        let bassSum = 0;
        let midSum = 0;
        let trebSum = 0;
        for (let i = 0; i < 10; i++) bassSum += freqBuf[i];
        for (let i = 10; i < 44; i++) midSum += freqBuf[i];
        for (let i = 44; i < 96; i++) trebSum += freqBuf[i];

        const bass = bassSum / (10 * 255);
        const mid = midSum / (34 * 255);
        const treble = trebSum / (52 * 255);

        frame.bass += (bass - frame.bass) * Math.min(1, dt * 14);
        frame.mid += (mid - frame.mid) * Math.min(1, dt * 12);
        frame.treble += (treble - frame.treble) * Math.min(1, dt * 12);
        frame.energy = frame.bass * 0.5 + frame.mid * 0.35 + frame.treble * 0.15;

        const onset = bass - prevBass;
        if (onset > 0.065) {
          frame.beatPulse = Math.min(1, frame.beatPulse + onset * 3.8);
        } else {
          frame.beatPulse = Math.max(0, frame.beatPulse - dt * 2.4);
        }
        prevBass = bass;
      } else if (playing && !isWallpaperEngine) {
        // Smooth harmonic breath when external app audio isn't routed into browser AnalyserNode
        const sec = nowMs / 1000;
        const syntheticBeat = Math.pow(0.5 + 0.5 * Math.sin(sec * Math.PI * 1.45), 3);
        frame.bass = 0.24 + syntheticBeat * 0.36;
        frame.mid = 0.2 + (0.5 + 0.5 * Math.sin(sec * 2.3 + 1.2)) * 0.26;
        frame.treble = 0.16 + (0.5 + 0.5 * Math.cos(sec * 3.1)) * 0.22;
        frame.energy = 0.3 + syntheticBeat * 0.22;
        frame.beatPulse = syntheticBeat * 0.42;
      } else if (!playing && !isWallpaperEngine) {
        frame.bass *= 0.92;
        frame.mid *= 0.92;
        frame.treble *= 0.92;
        frame.energy *= 0.92;
        frame.beatPulse *= 0.9;
      }

      if (nowMs - lastUiSyncMs > 180) {
        lastUiSyncMs = nowMs;
        setDisplayTime(currentTimeRef.current);
      }

      rafId = window.requestAnimationFrame(tick);
    };

    rafId = window.requestAnimationFrame(tick);
    return () => window.cancelAnimationFrame(rafId);
  }, [isWallpaperEngine]);

  // Simulate realistic Windows SMTC coarse 1-second timeline ticks + Enhanced LRC word-by-word stream
  const handleSimulateSmtc = useCallback(() => {
    stopAllEngines();
    externalTrackSigRef.current = '';

    const demo = SHOWCASE_TRACKS[0];
    let simSeconds = 0;

    handleExternalMediaPacket({
      source: 'smtc',
      title: `${demo.title} (Mô phỏng SMTC)`,
      artist: 'Windows Media Overlay · Enhanced LRC',
      duration: demo.duration,
      position: 0,
      state: 'playing',
      rawLyrics: demo.rawLrc,
    });

    synthRef.current?.start(demo.showcaseKey, 0);

    // Emit coarse 1.0s integer position ticks just like Windows SMTC so user sees 60fps interpolation
    smtcSimTimerRef.current = window.setInterval(() => {
      if (!isPlayingRef.current) return;
      simSeconds = (simSeconds + 1) % demo.duration;
      if (simSeconds === 0) {
        synthRef.current?.start(demo.showcaseKey, 0);
      }
      handleExternalMediaPacket({
        source: 'smtc',
        position: simSeconds,
        duration: demo.duration,
        state: 'playing',
      });
    }, 1000);
  }, [stopAllEngines, handleExternalMediaPacket]);

  const handleTogglePlay = useCallback(() => {
    const t = trackRef.current;
    if (t.sourceType === 'live_capture') {
      if (liveStatus === 'listening') {
        liveBridgeRef.current?.stop();
        setLiveStatus('stopped');
        setLiveMessage('Đã tạm dừng lắng nghe âm thanh.');
        setIsPlaying(false);
      }
      return;
    }

    if (t.sourceType === 'smtc' || t.sourceType === 'ws_bridge') {
      const nextPlaying = !isPlayingRef.current;
      externalClockRef.current.setPlaybackState(nextPlaying ? 'playing' : 'paused');
      setIsPlaying(nextPlaying);
      if (smtcSimTimerRef.current !== null) {
        if (nextPlaying) synthRef.current?.start('midnight_aurora', currentTimeRef.current);
        else synthRef.current?.pause();
      }
      return;
    }

    if (isPlayingRef.current) {
      setIsPlaying(false);
      if (t.sourceType === 'showcase') {
        synthRef.current?.pause();
      } else if (t.sourceType === 'youtube') {
        ytPlayerRef.current?.pauseVideo();
      } else if (t.sourceType === 'audio_url' || t.sourceType === 'local_file') {
        htmlAudioRef.current?.pause();
      }
    } else {
      setIsPlaying(true);
      if (t.sourceType === 'showcase') {
        synthRef.current?.start(t.showcaseKey, currentTimeRef.current);
      } else if (t.sourceType === 'youtube') {
        ytPlayerRef.current?.playVideo();
      } else if (t.sourceType === 'audio_url' || t.sourceType === 'local_file') {
        ensureMediaAudioAnalyser();
        void htmlAudioRef.current?.play().catch(() => setIsPlaying(false));
      }
    }
  }, [ensureMediaAudioAnalyser, liveStatus]);

  const handleSeek = useCallback((targetSeconds: number) => {
    const clamped = Math.max(0, Math.min(durationRef.current, targetSeconds));
    currentTimeRef.current = clamped;
    setDisplayTime(clamped);

    const t = trackRef.current;
    if (t.sourceType === 'smtc' || t.sourceType === 'ws_bridge') {
      externalClockRef.current.syncPosition(clamped, true);
      if (smtcSimTimerRef.current !== null && isPlayingRef.current) {
        synthRef.current?.start('midnight_aurora', clamped);
      }
    } else if (t.sourceType === 'youtube') {
      try {
        ytPlayerRef.current?.seekTo(clamped, true);
      } catch {
        // Ignore
      }
    } else if ((t.sourceType === 'audio_url' || t.sourceType === 'local_file') && htmlAudioRef.current) {
      htmlAudioRef.current.currentTime = clamped;
    } else if (t.sourceType === 'showcase' && isPlayingRef.current) {
      synthRef.current?.start(t.showcaseKey, clamped);
    }
  }, []);

  const handleSelectTrack = useCallback(
    (nextTrack: TrackSession, autoPlay = true) => {
      stopAllEngines();
      externalTrackSigRef.current = '';
      setFetchingExternalLyrics(false);
      setLiveStatus('idle');
      setLiveMessage('');
      setLiveBubbles([]);

      currentTimeRef.current = 0;
      setDisplayTime(0);
      setDuration(nextTrack.duration);
      setTrack(nextTrack);
      setSettings((prev) => ({ ...prev, syncOffsetMs: 0 }));

      if (nextTrack.sourceType === 'audio_url' && nextTrack.sourceUrl && htmlAudioRef.current) {
        htmlAudioRef.current.crossOrigin = 'anonymous';
        htmlAudioRef.current.src = nextTrack.sourceUrl;
        htmlAudioRef.current.load();
      }

      if (autoPlay) {
        setIsPlaying(true);
        if (nextTrack.sourceType === 'showcase') {
          synthRef.current?.start(nextTrack.showcaseKey, 0);
        } else if (nextTrack.sourceType === 'audio_url' && htmlAudioRef.current) {
          ensureMediaAudioAnalyser();
          void htmlAudioRef.current.play().catch(() => setIsPlaying(false));
        }
      } else {
        setIsPlaying(false);
      }
    },
    [stopAllEngines, ensureMediaAudioAnalyser],
  );

  const handleAttachAudioFile = useCallback(
    (
      file: File,
      bubbles: LyricBubble[],
      title: string,
      artist: string,
      fileDuration: number,
      syncQuality: 'word_synced' | 'synced' | 'estimated',
    ) => {
      stopAllEngines();
      externalTrackSigRef.current = '';
      setLiveStatus('idle');
      setLiveMessage('');
      setLiveBubbles([]);

      if (localObjectUrlRef.current) {
        URL.revokeObjectURL(localObjectUrlRef.current);
      }
      const url = URL.createObjectURL(file);
      localObjectUrlRef.current = url;

      const localTrack: TrackSession = {
        id: `local-${Date.now()}`,
        title,
        artist,
        sourceType: 'local_file',
        sourceUrl: url,
        duration: fileDuration || 180,
        bubbles,
        syncQuality,
      };

      currentTimeRef.current = 0;
      setDisplayTime(0);
      setDuration(localTrack.duration);
      setTrack(localTrack);

      if (htmlAudioRef.current) {
        htmlAudioRef.current.removeAttribute('crossorigin');
        htmlAudioRef.current.src = url;
        htmlAudioRef.current.load();
        ensureMediaAudioAnalyser();
        setIsPlaying(true);
        void htmlAudioRef.current.play().catch(() => setIsPlaying(false));
      }
    },
    [stopAllEngines, ensureMediaAudioAnalyser],
  );

  const handleStartLiveCapture = useCallback(
    (source: LiveCaptureSource) => {
      stopAllEngines();
      externalTrackSigRef.current = '';
      setLiveBubbles([]);
      liveBubbleSeqRef.current = 0;

      const liveTrack: TrackSession = {
        id: `live-${Date.now()}`,
        title: source === 'tab' ? 'Bắt âm thanh Tab / Hệ thống' : 'Lắng nghe qua Micro',
        artist: 'Chế độ Hình Nền Động trực tiếp',
        sourceType: 'live_capture',
        duration: 0,
        bubbles: [],
        syncQuality: 'live',
      };
      setTrack(liveTrack);
      setDuration(0);
      currentTimeRef.current = 0;
      setDisplayTime(0);

      void liveBridgeRef.current?.start(source, {
        onStatus: (status, msg) => {
          setLiveStatus(status);
          setLiveMessage(msg || '');
          setIsPlaying(status === 'listening');
        },
        onInterimText: (text) => {
          const clean = text.trim();
          if (!clean) return;
          const phrases = splitLineIntoPhrases(clean);
          const latest = phrases[phrases.length - 1] || clean;
          const nowSec = performance.now() / 1000;

          setLiveBubbles((prev) => {
            const withoutInterim = prev.filter((b) => !b.isInterim);
            const idx = liveBubbleSeqRef.current;
            return [
              ...withoutInterim.slice(-26),
              {
                id: 'live-interim',
                text: latest,
                startTime: nowSec,
                endTime: nowSec + 3,
                lane: pickLaneForIndex(idx),
                lineIndex: idx,
                phraseIndexInLine: 0,
                isInterim: true,
                spawnTimestamp: nowSec,
              },
            ];
          });
        },
        onFinalText: (text) => {
          const phrases = splitLineIntoPhrases(text);
          if (phrases.length === 0) return;
          const nowSec = performance.now() / 1000;

          setLiveBubbles((prev) => {
            const withoutInterim = prev.filter((b) => !b.isInterim);
            const newItems: LyricBubble[] = phrases.map((p, offset) => {
              const seq = liveBubbleSeqRef.current++;
              return {
                id: `live-final-${seq}`,
                text: p,
                startTime: nowSec + offset * 0.22,
                endTime: nowSec + 4,
                lane: pickLaneForIndex(seq),
                lineIndex: seq,
                phraseIndexInLine: offset,
                isInterim: false,
                spawnTimestamp: nowSec + offset * 0.18,
              };
            });
            return [...withoutInterim, ...newItems].slice(-28);
          });
        },
      });
    },
    [stopAllEngines],
  );

  const handleStopLiveCapture = useCallback(() => {
    liveBridgeRef.current?.stop();
    setLiveStatus('idle');
    setLiveMessage('');
    setIsPlaying(false);
    handleSelectTrack(SHOWCASE_TRACKS[0], false);
  }, [handleSelectTrack]);

  const toggleFullscreen = useCallback(() => {
    if (!document.fullscreenElement) {
      void document.documentElement.requestFullscreen?.().catch(() => {});
    } else {
      void document.exitFullscreen?.().catch(() => {});
    }
  }, []);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      if (target && (target.tagName === 'INPUT' || target.tagName === 'TEXTAREA')) return;

      if (e.code === 'Space') {
        e.preventDefault();
        handleTogglePlay();
      } else if (e.key === 'f' || e.key === 'F') {
        e.preventDefault();
        toggleFullscreen();
      } else if (e.key === 'h' || e.key === 'H') {
        e.preventDefault();
        setHudVisible((v) => !v);
      } else if (e.key === 'ArrowRight' && trackRef.current.sourceType !== 'live_capture') {
        e.preventDefault();
        handleSeek(currentTimeRef.current + 5);
      } else if (e.key === 'ArrowLeft' && trackRef.current.sourceType !== 'live_capture') {
        e.preventDefault();
        handleSeek(currentTimeRef.current - 5);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [handleTogglePlay, handleSeek, toggleFullscreen]);

  const activeBubbles = track.sourceType === 'live_capture' ? liveBubbles : track.bubbles;
  const isLiveMode = track.sourceType === 'live_capture';

  const syncModeLabel =
    track.sourceType === 'smtc'
      ? 'SMTC Nội suy 60fps'
      : track.sourceType === 'ws_bridge'
        ? 'Local Bridge'
        : track.syncQuality === 'word_synced'
          ? 'Enhanced LRC từng từ'
          : '';

  return (
    <div className="relative h-screen w-screen overflow-hidden bg-transparent">
      <audio
        ref={htmlAudioRef}
        onLoadedMetadata={(e) => {
          const d = e.currentTarget.duration;
          if (Number.isFinite(d) && d > 0) setDuration(d);
        }}
        onEnded={() => setIsPlaying(false)}
        className="hidden"
      />

      {/* Pure Transparent Screen Overlay: Individual Words Shooting Upward & Receding + Sliding Light */}
      <LyricBubbleStage
        bubbles={activeBubbles}
        isLiveMode={isLiveMode}
        currentTimeRef={currentTimeRef}
        audioFrameRef={audioFrameRef}
        settings={settings}
        onSeekToBubble={(t) => handleSeek(t)}
        isPlaying={isPlaying}
        trackTitle={track.title}
      />

      {track.sourceType === 'youtube' && track.youtubeId && (
        <YouTubeMiniPlayer
          videoId={track.youtubeId}
          isPlaying={isPlaying}
          volume={muted ? 0 : volume}
          hudVisible={hudVisible}
          playerRef={ytPlayerRef}
          onStateChange={(playing) => setIsPlaying(playing)}
          onDurationReady={(dur) => setDuration(dur)}
        />
      )}

      {/* Fetching indicator when SMTC / Bridge switches to a new song and queries LRCLIB */}
      {fetchingExternalLyrics && (
        <div className="pointer-events-none fixed inset-0 z-20 flex items-center justify-center px-6">
          <div className="text-center">
            <p className="font-[family-name:var(--font-display)] text-2xl font-semibold text-white/95 drop-shadow-[0_2px_18px_rgba(2,6,23,0.85)]">
              {track.title}
            </p>
            <p className="mt-1.5 text-xs text-slate-300">
              {track.artist} · Đang đối khớp lời đồng bộ trên LRCLIB...
            </p>
          </div>
        </div>
      )}

      {/* Initial Gentle Play Callout when showcase is loaded and paused */}
      {!isPlaying && !isLiveMode && !drawerOpen && !fetchingExternalLyrics && displayTime === 0 && (
        <div className="pointer-events-none fixed inset-0 z-20 flex flex-col items-center justify-center px-6 text-center">
          <div className="pointer-events-auto flex flex-col items-center">
            <h1 className="max-w-2xl text-balance font-[family-name:var(--font-display)] text-4xl sm:text-5xl font-semibold tracking-tight text-white drop-shadow-[0_3px_18px_rgba(0,0,0,0.92)]">
              {track.title}
            </h1>
            <p className="mt-2.5 text-sm font-medium text-white/90 drop-shadow-[0_2px_12px_rgba(0,0,0,0.9)]">
              {track.artist}
              {track.bubbles.length > 0 && (
                <>
                  <span className="mx-2 text-white/60" aria-hidden="true">·</span>
                  <span>{track.bubbles.length} từ đồng bộ</span>
                </>
              )}
            </p>
            <div className="mt-7 flex flex-wrap items-center justify-center gap-3">
              <button
                type="button"
                onClick={handleTogglePlay}
                className="flex items-center gap-2.5 rounded-full bg-teal-400 px-7 py-3 text-sm font-semibold text-slate-950 shadow-[0_6px_28px_rgba(0,0,0,0.45)] transition-transform duration-200 hover:scale-[1.03] hover:bg-teal-300 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-teal-200"
              >
                <Play className="h-4 w-4 fill-current" />
                <span>Bắt đầu nghe</span>
              </button>
              <button
                type="button"
                onClick={() => setDrawerOpen(true)}
                className="flex items-center gap-2 rounded-full border border-white/20 bg-[#081022]/80 px-5 py-3 text-sm font-medium text-white shadow-lg backdrop-blur-xl transition-colors hover:bg-[#0D1A34]/90"
              >
                <Radio className="h-4 w-4 text-teal-300" />
                <span>Wallpaper Engine & Nguồn nhạc</span>
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Layer 4A: Auto-Hiding Top Bar */}
      <header
        className={`fixed inset-x-0 top-0 z-40 flex items-center justify-between gap-6 px-6 py-4 transition-all duration-300 ${
          hudVisible ? 'opacity-100 translate-y-0' : 'opacity-0 pointer-events-none -translate-y-3'
        }`}
      >
        <div className="flex min-w-0 items-center gap-4 drop-shadow-[0_2px_10px_rgba(0,0,0,0.88)]">
          <span className="font-[family-name:var(--font-display)] text-lg font-bold tracking-tight text-white whitespace-nowrap shrink-0">
            LumiLyric
          </span>
          <span className="hidden h-4 w-px bg-white/30 sm:block" aria-hidden="true" />
          <div className="hidden min-w-0 items-center gap-2 text-xs text-white/90 sm:flex">
            <span className="truncate max-w-[230px] font-medium text-white">{track.title}</span>
            <span className="text-white/50" aria-hidden="true">·</span>
            <span className="truncate max-w-[170px] text-slate-200">{track.artist}</span>
            {syncModeLabel && (
              <>
                <span className="text-white/50 hidden md:inline" aria-hidden="true">·</span>
                <span className="hidden text-teal-300 whitespace-nowrap md:inline">{syncModeLabel}</span>
              </>
            )}
          </div>
        </div>

        <div className="flex items-center gap-2.5 shrink-0">
          {isLiveMode && (
            <button
              type="button"
              onClick={handleStopLiveCapture}
              className="rounded-xl border border-amber-400/30 bg-amber-500/15 px-3.5 py-2 text-xs font-medium text-amber-200 whitespace-nowrap transition-colors hover:bg-amber-500/25"
            >
              Dừng bắt nhạc
            </button>
          )}
          <button
            type="button"
            onClick={() => setDrawerOpen(true)}
            className="flex items-center gap-2 rounded-xl border border-white/16 bg-[#081022]/70 px-4 py-2 text-xs font-medium text-white whitespace-nowrap backdrop-blur-xl transition-colors hover:border-teal-300/40 hover:bg-[#0C1830]/85"
          >
            <ListMusic className="h-3.5 w-3.5 text-teal-300" />
            <span>Nguồn nhạc</span>
          </button>
        </div>
      </header>

      {isLiveMode && liveStatus === 'error' && liveMessage && (
        <div className="fixed left-1/2 top-20 z-40 max-w-md -translate-x-1/2 rounded-xl border border-amber-400/30 bg-[#0A1020]/90 px-4 py-2.5 text-center text-xs text-amber-200 backdrop-blur-xl">
          {liveMessage}
        </div>
      )}

      {/* Layer 4B: Floating Dark Frosted Bottom Dock */}
      <footer
        className={`fixed inset-x-0 bottom-5 z-40 flex justify-center px-4 transition-all duration-300 ${
          hudVisible ? 'opacity-100 translate-y-0' : 'opacity-0 pointer-events-none translate-y-4'
        }`}
      >
        <div className="relative flex w-full max-w-[880px] flex-wrap items-center gap-3 rounded-2xl border border-white/14 bg-[#060C1B]/72 px-4 py-2.5 shadow-2xl backdrop-blur-2xl sm:flex-nowrap sm:gap-4">
          {isLiveMode ? (
            <button
              type="button"
              onClick={() => setDrawerOpen(true)}
              aria-label="Chuyển nguồn bắt âm thanh"
              className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-teal-400/20 text-teal-200 transition-colors hover:bg-teal-400/30"
            >
              <Radio className="h-4 w-4" />
            </button>
          ) : (
            <button
              type="button"
              onClick={handleTogglePlay}
              aria-label={isPlaying ? 'Tạm dừng' : 'Phát nhạc'}
              className="flex h-10 w-10 shrink-0 items-center justify-center rounded-xl bg-teal-400 text-slate-950 transition-transform hover:scale-[1.04] hover:bg-teal-300"
            >
              {isPlaying ? <Pause className="h-4 w-4 fill-current" /> : <Play className="h-4 w-4 fill-current ml-0.5" />}
            </button>
          )}

          {isLiveMode ? (
            <div className="flex min-w-0 flex-1 flex-col justify-center">
              <span className="truncate text-xs font-medium text-teal-200">
                {liveStatus === 'listening'
                  ? 'Đang bắt nhịp nhạc & tạo lời trực tiếp'
                  : liveMessage || 'Chế độ Hình Nền Động'}
              </span>
              <span className="text-[11px] text-slate-400">
                Cực quang và dải ánh sáng phản ứng trực tiếp theo âm thanh thực tế
              </span>
            </div>
          ) : (
            <div className="flex min-w-[180px] flex-1 items-center gap-3">
              <span className="w-10 text-right font-[family-name:var(--font-mono)] text-xs text-slate-300 tabular-nums">
                {formatTime(displayTime)}
              </span>
              <input
                type="range"
                aria-label="Tiến độ bài hát"
                min={0}
                max={Math.max(1, duration)}
                step={0.1}
                value={Math.min(displayTime, duration)}
                onChange={(e) => handleSeek(parseFloat(e.target.value))}
                className="aurora-range flex-1"
              />
              <span className="w-10 font-[family-name:var(--font-mono)] text-xs text-slate-400 tabular-nums">
                {formatTime(duration)}
              </span>
            </div>
          )}

          {!isLiveMode && (
            <div
              className="hidden items-center gap-1 rounded-xl border border-white/10 bg-white/[0.04] px-1.5 py-1 md:flex"
              title="Căn chỉnh sớm/trễ lời bài hát"
            >
              <button
                type="button"
                onClick={() =>
                  setSettings((s) => ({ ...s, syncOffsetMs: Math.max(-5000, s.syncOffsetMs - 250) }))
                }
                aria-label="Lùi lời 0.25 giây"
                className="rounded-md p-1 text-slate-300 transition-colors hover:bg-white/10 hover:text-white"
              >
                <Minus className="h-3 w-3" />
              </button>
              <button
                type="button"
                onClick={() => setSettings((s) => ({ ...s, syncOffsetMs: 0 }))}
                className="min-w-[46px] text-center font-[family-name:var(--font-mono)] text-[11px] text-slate-300 tabular-nums hover:text-teal-200"
              >
                {settings.syncOffsetMs >= 0 ? '+' : ''}
                {(settings.syncOffsetMs / 1000).toFixed(2)}s
              </button>
              <button
                type="button"
                onClick={() =>
                  setSettings((s) => ({ ...s, syncOffsetMs: Math.min(5000, s.syncOffsetMs + 250) }))
                }
                aria-label="Đẩy lời sớm 0.25 giây"
                className="rounded-md p-1 text-slate-300 transition-colors hover:bg-white/10 hover:text-white"
              >
                <Plus className="h-3 w-3" />
              </button>
            </div>
          )}

          {!isLiveMode && (
            <div className="hidden items-center gap-2 sm:flex">
              <button
                type="button"
                onClick={() => setMuted((m) => !m)}
                aria-label={muted ? 'Bật tiếng' : 'Tắt tiếng'}
                className="rounded-lg p-2 text-slate-300 transition-colors hover:bg-white/10 hover:text-white"
              >
                {muted || volume === 0 ? <VolumeX className="h-4 w-4" /> : <Volume2 className="h-4 w-4" />}
              </button>
              <input
                type="range"
                aria-label="Âm lượng"
                min={0}
                max={1}
                step={0.02}
                value={muted ? 0 : volume}
                onChange={(e) => {
                  setMuted(false);
                  setVolume(parseFloat(e.target.value));
                }}
                className="aurora-range w-16"
              />
            </div>
          )}

          <div className="flex items-center gap-1 border-l border-white/10 pl-2">
            <button
              type="button"
              onClick={() => setThemeOpen((o) => !o)}
              aria-label="Tùy chỉnh hình nền cực quang"
              className={`rounded-lg p-2 transition-colors ${
                themeOpen
                  ? 'bg-teal-400/20 text-teal-200'
                  : 'text-slate-300 hover:bg-white/10 hover:text-white'
              }`}
            >
              <SlidersHorizontal className="h-4 w-4" />
            </button>
            <button
              type="button"
              onClick={() => {
                setThemeOpen(false);
                setHudVisible(false);
              }}
              aria-label="Ẩn thanh điều khiển (Phím H)"
              title="Ẩn thanh điều khiển (Phím H)"
              className="rounded-lg p-2 text-slate-300 transition-colors hover:bg-white/10 hover:text-white"
            >
              <EyeOff className="h-4 w-4" />
            </button>
            <button
              type="button"
              onClick={toggleFullscreen}
              aria-label={isFullscreen ? 'Thoát toàn màn hình' : 'Chế độ toàn màn hình'}
              title="Toàn màn hình (Phím F)"
              className="rounded-lg p-2 text-slate-300 transition-colors hover:bg-white/10 hover:text-white"
            >
              {isFullscreen ? <Minimize className="h-4 w-4" /> : <Maximize className="h-4 w-4" />}
            </button>
          </div>

          <ThemePopover
            open={themeOpen}
            settings={settings}
            onChange={setSettings}
            onReset={() => setSettings(DEFAULT_WALLPAPER_SETTINGS)}
          />
        </div>
      </footer>

      {/* Slide-over Source & Wallpaper Engine Drawer */}
      <SourceDrawer
        open={drawerOpen}
        onClose={() => setDrawerOpen(false)}
        currentTrack={track}
        liveStatus={liveStatus}
        liveMessage={liveMessage}
        isWallpaperEngine={isWallpaperEngine}
        bridgeConfig={bridgeConfig}
        bridgeStatus={bridgeStatus}
        bridgeDetail={bridgeDetail}
        onUpdateBridgeConfig={setBridgeConfig}
        onSimulateSmtc={handleSimulateSmtc}
        onSelectTrack={handleSelectTrack}
        onStartLiveCapture={handleStartLiveCapture}
        onStopLiveCapture={handleStopLiveCapture}
        onAttachAudioFile={handleAttachAudioFile}
      />
    </div>
  );
}
