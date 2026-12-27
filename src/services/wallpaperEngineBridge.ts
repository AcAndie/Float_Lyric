import {
  AudioReactivityFrame,
  AuroraThemeId,
  BridgeConnectionStatus,
  ExternalMediaPacket,
  ExternalPlaybackState,
  InterpolatedClockState,
} from '../types/lyrics';

declare global {
  interface Window {
    wallpaperRegisterMediaPropertiesListener?: (
      cb: (event: {
        title?: string;
        artist?: string;
        albumTitle?: string;
        albumArtist?: string;
        contentType?: string;
        genres?: string;
      }) => void,
    ) => void;
    wallpaperRegisterMediaThumbnailListener?: (
      cb: (event: {
        thumbnail?: string;
        primaryColor?: string;
        secondaryColor?: string;
      }) => void,
    ) => void;
    wallpaperRegisterMediaPlaybackListener?: (
      cb: (event: { state?: number }) => void,
    ) => void;
    wallpaperRegisterMediaTimelineListener?: (
      cb: (event: { position?: number; duration?: number }) => void,
    ) => void;
    wallpaperRegisterAudioListener?: (cb: (audioArray: number[]) => void) => void;
    wallpaperPropertyListener?: {
      applyUserProperties?: (properties: Record<string, { value?: unknown }>) => void;
    };
  }
}

export function isWallpaperEngineEnvironment(): boolean {
  return (
    typeof window !== 'undefined' &&
    (typeof window.wallpaperRegisterMediaPropertiesListener === 'function' ||
      typeof window.wallpaperRegisterAudioListener === 'function')
  );
}

/**
 * 60fps Local Interpolated Clock:
 * Windows SMTC and browser bridges typically push `position` once per 0.5-1s or on seek,
 * often paired with an OS `LastUpdatedTime` timestamp.
 *
 * When `lastUpdatedUnixMs` is supplied while playing, we extrapolate:
 *   estimatedPos = positionSec + (Date.now() - lastUpdatedUnixMs) / 1000
 * and smoothly damp small jitter while snapping immediately on seeks or pause/resume.
 */
export class InterpolatedMediaClock {
  private state: InterpolatedClockState = {
    basePosition: 0,
    receivedAtMs: performance.now(),
    isPlaying: false,
    playbackRate: 1,
  };
  private duration = 0;

  public setDuration(dur: number) {
    if (Number.isFinite(dur) && dur > 0) {
      this.duration = dur;
    }
  }

  public getCurrentTime(nowMs = performance.now()): number {
    if (!this.state.isPlaying) {
      return this.state.basePosition;
    }
    const elapsedSec = Math.max(0, (nowMs - this.state.receivedAtMs) / 1000) * this.state.playbackRate;
    const interpolated = this.state.basePosition + elapsedSec;
    if (this.duration > 0) {
      return Math.min(this.duration, interpolated);
    }
    return interpolated;
  }

  public syncPosition(
    positionSec: number,
    forceSnap = false,
    nowMs = performance.now(),
    lastUpdatedUnixMs?: number,
    nowUnixMs = Date.now(),
  ) {
    if (!Number.isFinite(positionSec) || positionSec < 0) return;

    // Compensate for OS SMTC reporting age using LastUpdatedTime when actively playing
    let targetPos = positionSec;
    if (
      this.state.isPlaying &&
      typeof lastUpdatedUnixMs === 'number' &&
      Number.isFinite(lastUpdatedUnixMs) &&
      lastUpdatedUnixMs > 1_000_000_000_000
    ) {
      const lagSec = (nowUnixMs - lastUpdatedUnixMs) / 1000;
      // Guard against crazy clock skew; SMTC position timestamps can be stale up to ~120s on some players
      if (lagSec > 0 && lagSec < 180) {
        targetPos = positionSec + lagSec * this.state.playbackRate;
      }
    }
    if (this.duration > 0) {
      targetPos = Math.min(this.duration, targetPos);
    }

    const current = this.getCurrentTime(nowMs);
    const drift = Math.abs(targetPos - current);

    // Snap immediately if paused, forced (track change / seek), or drift exceeds 0.45s
    if (forceSnap || !this.state.isPlaying || drift > 0.45) {
      this.state.basePosition = targetPos;
      this.state.receivedAtMs = nowMs;
    } else if (drift > 0.09) {
      // Gentle micro-correction to stay phase-locked without visual stutter
      this.state.basePosition = current + (targetPos - current) * 0.35;
      this.state.receivedAtMs = nowMs;
    }
  }

  public setPlaybackState(playbackState: ExternalPlaybackState, nowMs = performance.now()) {
    const current = this.getCurrentTime(nowMs);
    if (playbackState === 'playing') {
      if (!this.state.isPlaying) {
        this.state.basePosition = current;
        this.state.receivedAtMs = nowMs;
        this.state.isPlaying = true;
      }
    } else if (playbackState === 'paused') {
      this.state.basePosition = current;
      this.state.receivedAtMs = nowMs;
      this.state.isPlaying = false;
    } else {
      this.state.basePosition = 0;
      this.state.receivedAtMs = nowMs;
      this.state.isPlaying = false;
    }
  }

  public reset(startPosition = 0, playing = false, nowMs = performance.now()) {
    this.state = {
      basePosition: Math.max(0, startPosition),
      receivedAtMs: nowMs,
      isPlaying: playing,
      playbackRate: 1,
    };
  }
}

export interface WallpaperEngineCallbacks {
  onMediaPacket: (packet: ExternalMediaPacket) => void;
  onUserPropertyChange?: (patch: {
    theme?: AuroraThemeId;
    floatSpeed?: number;
    orbIntensity?: number;
    syncOffsetMs?: number;
  }) => void;
}

/**
 * Registers Wallpaper Engine native SMTC listeners & WASAPI 128-band stereo audio FFT listener.
 */
export function attachWallpaperEngineListeners(
  audioFrameRef: { current: AudioReactivityFrame },
  callbacks: WallpaperEngineCallbacks,
): () => void {
  if (typeof window === 'undefined') return () => {};

  let prevBass = 0;

  if (typeof window.wallpaperRegisterMediaPropertiesListener === 'function') {
    window.wallpaperRegisterMediaPropertiesListener((ev) => {
      if (!ev || !ev.title) return;
      callbacks.onMediaPacket({
        source: 'smtc',
        title: ev.title.trim(),
        artist: (ev.artist || ev.albumArtist || '').trim(),
        album: (ev.albumTitle || '').trim(),
      });
    });
  }

  if (typeof window.wallpaperRegisterMediaThumbnailListener === 'function') {
    window.wallpaperRegisterMediaThumbnailListener((ev) => {
      if (ev?.thumbnail) {
        callbacks.onMediaPacket({
          source: 'smtc',
          thumbnail: ev.thumbnail,
        });
      }
    });
  }

  if (typeof window.wallpaperRegisterMediaPlaybackListener === 'function') {
    window.wallpaperRegisterMediaPlaybackListener((ev) => {
      const state: ExternalPlaybackState =
        ev?.state === 1 ? 'playing' : ev?.state === 2 ? 'paused' : 'stopped';
      callbacks.onMediaPacket({
        source: 'smtc',
        state,
      });
    });
  }

  if (typeof window.wallpaperRegisterMediaTimelineListener === 'function') {
    window.wallpaperRegisterMediaTimelineListener((ev) => {
      if (!ev) return;
      callbacks.onMediaPacket({
        source: 'smtc',
        position: typeof ev.position === 'number' ? ev.position : undefined,
        duration: typeof ev.duration === 'number' ? ev.duration : undefined,
      });
    });
  }

  if (typeof window.wallpaperRegisterAudioListener === 'function') {
    window.wallpaperRegisterAudioListener((audioArray) => {
      if (!Array.isArray(audioArray) || audioArray.length < 64) return;
      const half = Math.floor(audioArray.length / 2);

      let bassSum = 0;
      let midSum = 0;
      let trebSum = 0;

      for (let i = 0; i < 8; i++) {
        bassSum += (audioArray[i] + (audioArray[half + i] || 0)) * 0.5;
      }
      for (let i = 8; i < 28; i++) {
        midSum += (audioArray[i] + (audioArray[half + i] || 0)) * 0.5;
      }
      for (let i = 28; i < half; i++) {
        trebSum += (audioArray[i] + (audioArray[half + i] || 0)) * 0.5;
      }

      const bass = Math.min(1, (bassSum / 8) * 1.4);
      const mid = Math.min(1, (midSum / 20) * 1.6);
      const treble = Math.min(1, (trebSum / Math.max(1, half - 28)) * 1.8);

      const frame = audioFrameRef.current;
      frame.bass += (bass - frame.bass) * 0.35;
      frame.mid += (mid - frame.mid) * 0.3;
      frame.treble += (treble - frame.treble) * 0.3;
      frame.energy = frame.bass * 0.5 + frame.mid * 0.35 + frame.treble * 0.15;
      frame.isPlaying = frame.energy > 0.015 || frame.isPlaying;

      const onset = bass - prevBass;
      if (onset > 0.06) {
        frame.beatPulse = Math.min(1, frame.beatPulse + onset * 3.5);
      } else {
        frame.beatPulse = Math.max(0, frame.beatPulse * 0.88);
      }
      prevBass = bass;
    });
  }

  window.wallpaperPropertyListener = {
    applyUserProperties: (props) => {
      if (!callbacks.onUserPropertyChange) return;
      const patch: {
        theme?: AuroraThemeId;
        floatSpeed?: number;
        orbIntensity?: number;
        syncOffsetMs?: number;
      } = {};
      if (props.auroratheme?.value && typeof props.auroratheme.value === 'string') {
        const val = props.auroratheme.value as AuroraThemeId;
        if (val === 'aurora_classic' || val === 'deep_teal' || val === 'twilight_prism') {
          patch.theme = val;
        }
      }
      if (typeof props.floatspeed?.value === 'number') {
        patch.floatSpeed = props.floatspeed.value;
      }
      if (typeof props.orbintensity?.value === 'number') {
        patch.orbIntensity = props.orbintensity.value;
      }
      if (typeof props.syncoffsetms?.value === 'number') {
        patch.syncOffsetMs = props.syncoffsetms.value;
      }
      if (Object.keys(patch).length > 0) {
        callbacks.onUserPropertyChange(patch);
      }
    },
  };

  return () => {
    if (window.wallpaperPropertyListener) {
      window.wallpaperPropertyListener = undefined;
    }
  };
}

/**
 * Normalizes incoming Local WebSocket Bridge JSON payloads from LumiLyric Bridge,
 * Browser Userscript, Spicetify, or WebNowPlaying into a unified ExternalMediaPacket.
 */
export function normalizeBridgePayload(raw: Record<string, unknown>): ExternalMediaPacket | null {
  const title =
    typeof raw.title === 'string'
      ? raw.title
      : typeof raw.track === 'string'
        ? raw.track
        : typeof raw.trackName === 'string'
          ? raw.trackName
          : undefined;

  const artist =
    typeof raw.artist === 'string'
      ? raw.artist
      : typeof raw.artistName === 'string'
        ? raw.artistName
        : undefined;

  const album =
    typeof raw.album === 'string'
      ? raw.album
      : typeof raw.albumTitle === 'string'
        ? raw.albumTitle
        : undefined;

  let position: number | undefined;
  if (typeof raw.position === 'number' && Number.isFinite(raw.position)) {
    position = raw.position;
  } else if (typeof raw.progress === 'number' && Number.isFinite(raw.progress)) {
    position = raw.progress;
  } else if (typeof raw.positionMs === 'number' && Number.isFinite(raw.positionMs)) {
    position = raw.positionMs / 1000;
  } else if (typeof raw.progress_ms === 'number' && Number.isFinite(raw.progress_ms)) {
    position = raw.progress_ms / 1000;
  }

  let duration: number | undefined;
  if (typeof raw.duration === 'number' && Number.isFinite(raw.duration)) {
    duration = raw.duration;
  } else if (typeof raw.durationMs === 'number' && Number.isFinite(raw.durationMs)) {
    duration = raw.durationMs / 1000;
  } else if (typeof raw.duration_ms === 'number' && Number.isFinite(raw.duration_ms)) {
    duration = raw.duration_ms / 1000;
  }

  let state: ExternalPlaybackState | undefined;
  if (raw.state === 'playing' || raw.state === 'paused' || raw.state === 'stopped') {
    state = raw.state;
  } else if (typeof raw.isPlaying === 'boolean') {
    state = raw.isPlaying ? 'playing' : 'paused';
  } else if (typeof raw.status === 'string') {
    const s = raw.status.toLowerCase();
    if (s === 'playing') state = 'playing';
    else if (s === 'paused') state = 'paused';
    else if (s === 'stopped') state = 'stopped';
  } else if (typeof raw.state === 'number') {
    state = raw.state === 1 ? 'playing' : raw.state === 2 ? 'paused' : 'stopped';
  }

  const thumbnail =
    typeof raw.thumbnail === 'string'
      ? raw.thumbnail
      : typeof raw.cover === 'string'
        ? raw.cover
        : undefined;

  const rawLyrics =
    typeof raw.rawLyrics === 'string'
      ? raw.rawLyrics
      : typeof raw.syncedLyrics === 'string'
        ? raw.syncedLyrics
        : typeof raw.lyrics === 'string'
          ? raw.lyrics
          : undefined;

  const lastUpdatedUnixMs =
    typeof raw.lastUpdatedUnixMs === 'number' && Number.isFinite(raw.lastUpdatedUnixMs)
      ? raw.lastUpdatedUnixMs
      : undefined;

  if (
    title === undefined &&
    artist === undefined &&
    position === undefined &&
    duration === undefined &&
    state === undefined &&
    rawLyrics === undefined
  ) {
    return null;
  }

  return {
    source: 'ws_bridge',
    title: title?.trim(),
    artist: artist?.trim(),
    album: album?.trim(),
    duration,
    position,
    lastUpdatedUnixMs,
    state,
    thumbnail,
    rawLyrics,
  };
}

/**
 * Local WebSocket Bridge Client (ws://127.0.0.1:8973) with automatic exponential backoff reconnect.
 */
export class LocalWsBridgeClient {
  private ws: WebSocket | null = null;
  private reconnectTimer: number | null = null;
  private attempt = 0;
  private disposed = false;
  private url = 'ws://127.0.0.1:8973';

  public connect(
    url: string,
    onPacket: (packet: ExternalMediaPacket) => void,
    onStatus: (status: BridgeConnectionStatus, detail?: string) => void,
  ) {
    this.disconnect();
    this.disposed = false;
    this.url = url.trim() || 'ws://127.0.0.1:8973';
    this.attempt = 0;

    const openSocket = () => {
      if (this.disposed) return;

      if (!/^wss?:\/\//i.test(this.url)) {
        onStatus('error', 'Địa chỉ Bridge phải bắt đầu bằng ws:// hoặc wss://');
        return;
      }

      onStatus(this.attempt === 0 ? 'connecting' : 'reconnecting', `Đang kết nối ${this.url}...`);

      try {
        const socket = new WebSocket(this.url);
        this.ws = socket;

        socket.onopen = () => {
          if (this.disposed) {
            socket.close();
            return;
          }
          this.attempt = 0;
          onStatus('connected', `Đã kết nối cầu nối cục bộ (${this.url})`);
        };

        socket.onmessage = (event) => {
          if (this.disposed) return;
          try {
            const parsed = JSON.parse(String(event.data)) as Record<string, unknown>;
            const packet = normalizeBridgePayload(parsed);
            if (packet) onPacket(packet);
          } catch {
            // Ignore non-JSON bridge pings
          }
        };

        socket.onerror = () => {
          // Close event will handle clean backoff scheduling
        };

        socket.onclose = () => {
          if (this.disposed) return;
          this.ws = null;
          this.attempt++;
          const delayMs = Math.min(10000, 1500 * Math.pow(1.6, Math.min(this.attempt - 1, 5)));
          onStatus(
            'reconnecting',
            `Chưa thấy tiến trình Bridge tại ${this.url} — tự thử lại sau ${Math.round(delayMs / 1000)}s`,
          );
          this.reconnectTimer = window.setTimeout(openSocket, delayMs);
        };
      } catch {
        onStatus('error', `Không thể mở WebSocket tới ${this.url}`);
      }
    };

    openSocket();
  }

  public disconnect() {
    this.disposed = true;
    if (this.reconnectTimer !== null) {
      window.clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    if (this.ws) {
      try {
        this.ws.close();
      } catch {
        // Ignore
      }
      this.ws = null;
    }
  }
}
