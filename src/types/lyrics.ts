export type AuroraThemeId = 'aurora_classic' | 'deep_teal' | 'twilight_prism';

export type CornerPosition = 'top-left' | 'top-right' | 'bottom-left' | 'bottom-right';

export interface AuroraPalette {
  id: AuroraThemeId;
  name: string;
  description: string;
  bgTop: string;
  bgBottom: string;
  ribbons: [string, string, string];
  orbCore: string;
  orbGlow: string;
  orbRgb: [number, number, number];
  accentRgb: [number, number, number];
  activeBorder: string;
  activeShadow: string;
  accentHex: string;
}

export interface LyricWord {
  text: string;
  startTime: number; // seconds
  endTime: number; // seconds
}

export interface LyricBubble {
  id: string;
  text: string;
  startTime: number; // seconds
  endTime: number; // seconds
  lane: number; // -1.0 to 1.0 horizontal anchor offset
  lineIndex: number;
  phraseIndexInLine: number;
  words?: LyricWord[]; // Populated when parsed from Enhanced LRC (<mm:ss.xx>)
  secondaryText?: string; // Optional bilingual translation/romaji on duplicate timestamp
  isInterim?: boolean;
  /** Used in live capture mode where items spawn relative to wall-clock time */
  spawnTimestamp?: number;
}

export type TrackSourceType =
  | 'showcase'
  | 'youtube'
  | 'spotify_sync'
  | 'audio_url'
  | 'local_file'
  | 'live_capture'
  | 'smtc'
  | 'tauri_smtc'
  | 'ws_bridge';

export interface TrackSession {
  id: string;
  title: string;
  artist: string;
  album?: string;
  sourceAppId?: string;
  sourceType: TrackSourceType;
  sourceUrl?: string;
  youtubeId?: string;
  showcaseKey?: string;
  thumbnailUrl?: string;
  duration: number;
  bubbles: LyricBubble[];
  rawLrc?: string;
  syncQuality: 'word_synced' | 'synced' | 'estimated' | 'live';
  matchTier?: 'override' | 'bridge_direct' | 'exact' | 'cleaned_duration' | 'broad' | 'none';
}

export interface WallpaperSettings {
  theme: AuroraThemeId;
  floatSpeed: number; // 0.6 to 1.5
  orbIntensity: number; // 0.5 to 1.5
  bubbleScale: number; // 0.75 to 1.4
  autoHideHud: boolean;
  syncOffsetMs: number; // -5000 to 5000
  corner: CornerPosition;
  alwaysOnTop: boolean;
  autoHideWhenPaused: boolean;
  backdropOpacity: number; // 0 (pure transparent) to 0.55
  showTrackHeader: boolean;
}

export interface BridgeConfig {
  enabled: boolean;
  url: string;
}

export type BridgeConnectionStatus =
  | 'disabled'
  | 'connecting'
  | 'connected'
  | 'reconnecting'
  | 'error';

export type ExternalPlaybackState = 'playing' | 'paused' | 'stopped';

export interface ExternalMediaPacket {
  source: 'smtc' | 'tauri_smtc' | 'ws_bridge';
  title?: string;
  artist?: string;
  album?: string;
  sourceAppId?: string;
  duration?: number; // seconds
  position?: number; // seconds
  lastUpdatedUnixMs?: number; // OS timestamp when SMTC recorded position
  state?: ExternalPlaybackState;
  thumbnail?: string;
  rawLyrics?: string; // Optional direct LRC / Enhanced LRC from Spicetify or local .lrc companion
}

export interface InterpolatedClockState {
  basePosition: number; // seconds at receivedAtMs
  receivedAtMs: number; // performance.now()
  isPlaying: boolean;
  playbackRate: number;
}

export interface AudioReactivityFrame {
  bass: number; // 0..1
  mid: number; // 0..1
  treble: number; // 0..1
  energy: number; // 0..1
  beatPulse: number; // 0..1 decaying spike
  isPlaying: boolean;
}

export interface LrclibResult {
  id: number;
  trackName: string;
  artistName: string;
  albumName: string;
  duration: number;
  instrumental: boolean;
  syncedLyrics: string | null;
  plainLyrics: string | null;
}

export interface LyricsMatchResponse {
  matched: LrclibResult | null;
  tier: 'override' | 'bridge_direct' | 'exact' | 'cleaned_duration' | 'broad' | 'none';
  durationDeltaSec?: number;
}

export interface ResolvedLinkInfo {
  platform: 'youtube' | 'spotify' | 'soundcloud' | 'audio' | 'unknown';
  title: string;
  artist: string;
  youtubeId?: string;
  audioUrl?: string;
  originalUrl: string;
  thumbnailUrl?: string;
}

export const AURORA_PALETTES: Record<AuroraThemeId, AuroraPalette> = {
  aurora_classic: {
    id: 'aurora_classic',
    name: 'Bắc Cực Quang',
    description: 'Xanh ngọc lục bảo và chàm tím huyền ảo',
    bgTop: '#030712',
    bgBottom: '#071326',
    ribbons: ['rgba(16, 185, 129, 0.36)', 'rgba(20, 184, 166, 0.32)', 'rgba(99, 102, 241, 0.28)'],
    orbCore: '#F0FDFA',
    orbGlow: 'rgba(94, 234, 212, 0.92)',
    orbRgb: [94, 234, 212],
    accentRgb: [94, 234, 212],
    activeBorder: 'rgba(127, 255, 212, 0.55)',
    activeShadow: '0 0 42px -6px rgba(45, 212, 191, 0.48), inset 0 1px 0 rgba(255,255,255,0.45)',
    accentHex: '#5EEAD4',
  },
  deep_teal: {
    id: 'deep_teal',
    name: 'Lam Ngọc Sâu',
    description: 'Đại dương băng giá và ánh lam băng tinh khiết',
    bgTop: '#020912',
    bgBottom: '#061A2B',
    ribbons: ['rgba(6, 182, 212, 0.36)', 'rgba(56, 189, 248, 0.30)', 'rgba(45, 212, 191, 0.26)'],
    orbCore: '#F0F9FF',
    orbGlow: 'rgba(125, 211, 252, 0.95)',
    orbRgb: [125, 211, 252],
    accentRgb: [125, 211, 252],
    activeBorder: 'rgba(125, 211, 252, 0.58)',
    activeShadow: '0 0 42px -6px rgba(56, 189, 248, 0.50), inset 0 1px 0 rgba(255,255,255,0.45)',
    accentHex: '#7DD3FC',
  },
  twilight_prism: {
    id: 'twilight_prism',
    name: 'Hoàng Hôn Cực Quang',
    description: 'Tím oải hương, lam đêm và ánh hồng ngọc dịu',
    bgTop: '#070516',
    bgBottom: '#140B29',
    ribbons: ['rgba(139, 92, 246, 0.36)', 'rgba(236, 72, 153, 0.24)', 'rgba(56, 189, 248, 0.28)'],
    orbCore: '#FAF5FF',
    orbGlow: 'rgba(196, 181, 253, 0.95)',
    orbRgb: [196, 181, 253],
    accentRgb: [196, 181, 253],
    activeBorder: 'rgba(216, 180, 254, 0.55)',
    activeShadow: '0 0 42px -6px rgba(167, 139, 250, 0.52), inset 0 1px 0 rgba(255,255,255,0.45)',
    accentHex: '#C4B5FD',
  },
};

export const DEFAULT_WALLPAPER_SETTINGS: WallpaperSettings = {
  theme: 'aurora_classic',
  floatSpeed: 1.0,
  orbIntensity: 1.0,
  bubbleScale: 1.0,
  autoHideHud: true,
  syncOffsetMs: 0,
  corner: 'bottom-right',
  alwaysOnTop: true,
  autoHideWhenPaused: true,
  backdropOpacity: 0,
  showTrackHeader: true,
};

export const DEFAULT_BRIDGE_CONFIG: BridgeConfig = {
  enabled: false,
  url: 'ws://127.0.0.1:8973',
};
