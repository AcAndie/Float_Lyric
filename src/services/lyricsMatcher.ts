import { LrclibResult, LyricsMatchResponse } from '../types/lyrics';
import { fetchLrclibViaTauri, isTauriEnvironment } from './tauriBridge';

const CACHE_STORAGE_KEY = 'floatlyric_lrclib_cache_v2';
const OFFSETS_STORAGE_KEY = 'floatlyric_track_offsets_v1';
const OVERRIDES_STORAGE_KEY = 'floatlyric_track_overrides_v1';
const MAX_CACHE_ENTRIES = 150;
const CACHE_TTL_MS = 14 * 24 * 60 * 60 * 1000; // 14 days
const FETCH_TIMEOUT_MS = 8000;

interface CachedEntry {
  key: string;
  response: LyricsMatchResponse;
  savedAt: number;
}

const memoryCache = new Map<string, LyricsMatchResponse>();

const VERSION_TAGS = [
  'remix',
  'live',
  'acoustic',
  'slowed',
  'sped up',
  'speed up',
  'nightcore',
  'karaoke',
  'instrumental',
  'cover',
  'lofi',
  'lo-fi',
  '8d',
  'piano version',
];

function normalizeForCompare(str: string): string {
  return str
    .normalize('NFD')
    .replace(/[\u0300-\u036f]/g, '')
    .replace(/đ/gi, 'd')
    .toLowerCase()
    .replace(/[^a-z0-9\u3040-\u30ff\u3400-\u9fff\uac00-\ud7af]+/g, ' ')
    .trim();
}

function tokenize(str: string): string[] {
  const norm = normalizeForCompare(str);
  return norm ? norm.split(/\s+/).filter((t) => t.length > 0) : [];
}

function tokenSimilarity(a: string, b: string): number {
  const tokensA = tokenize(a);
  const tokensB = tokenize(b);
  if (tokensA.length === 0 || tokensB.length === 0) return 0;

  const setA = new Set(tokensA);
  const setB = new Set(tokensB);
  let overlap = 0;
  for (const t of setA) {
    if (setB.has(t)) overlap++;
  }
  const union = new Set([...setA, ...setB]).size;
  return union > 0 ? overlap / union : 0;
}

function detectVersionTags(raw: string): Set<string> {
  const lower = raw.toLowerCase();
  const found = new Set<string>();
  for (const tag of VERSION_TAGS) {
    if (lower.includes(tag)) found.add(tag);
  }
  return found;
}

export function getTrackSignature(title: string, artist = ''): string {
  const cleaned = cleanMediaMetadata(title, artist);
  return `${normalizeForCompare(cleaned.artist)}|${normalizeForCompare(cleaned.title)}`;
}

// ================================================================
// Persistent Cache, Per-Track Offsets, and Manual LRC Overrides
// ================================================================

function hasLocalStorage(): boolean {
  try {
    return typeof localStorage !== 'undefined';
  } catch {
    return false;
  }
}

function loadDiskCache(): CachedEntry[] {
  if (!hasLocalStorage()) return [];
  try {
    const raw = localStorage.getItem(CACHE_STORAGE_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as CachedEntry[];
    if (!Array.isArray(parsed)) return [];
    const now = Date.now();
    return parsed.filter((entry) => entry && entry.key && now - entry.savedAt < CACHE_TTL_MS);
  } catch {
    return [];
  }
}

function saveDiskCache(entries: CachedEntry[]) {
  if (!hasLocalStorage()) return;
  try {
    localStorage.setItem(CACHE_STORAGE_KEY, JSON.stringify(entries.slice(-MAX_CACHE_ENTRIES)));
  } catch {
    // Ignore quota errors
  }
}

function getFromPersistentCache(key: string): LyricsMatchResponse | null {
  const inMem = memoryCache.get(key);
  if (inMem) return inMem;

  const disk = loadDiskCache();
  const found = disk.find((e) => e.key === key);
  if (found) {
    memoryCache.set(key, found.response);
    return found.response;
  }
  return null;
}

function setPersistentCache(key: string, response: LyricsMatchResponse) {
  memoryCache.set(key, response);
  // Only persist positive matches (don't permanently cache transient network misses)
  if (!response.matched) return;
  const disk = loadDiskCache().filter((e) => e.key !== key);
  disk.push({ key, response, savedAt: Date.now() });
  saveDiskCache(disk);
}

export function getLyricsCacheStats(): { count: number; overrides: number; offsets: number } {
  const count = loadDiskCache().length;
  let overrides = 0;
  let offsets = 0;
  if (hasLocalStorage()) {
    try {
      const ov = JSON.parse(localStorage.getItem(OVERRIDES_STORAGE_KEY) || '{}') as Record<string, string>;
      overrides = Object.keys(ov).length;
    } catch {
      // Ignore
    }
    try {
      const off = JSON.parse(localStorage.getItem(OFFSETS_STORAGE_KEY) || '{}') as Record<string, number>;
      offsets = Object.keys(off).length;
    } catch {
      // Ignore
    }
  }
  return { count, overrides, offsets };
}

export function clearLyricsCache() {
  memoryCache.clear();
  if (hasLocalStorage()) {
    try {
      localStorage.removeItem(CACHE_STORAGE_KEY);
    } catch {
      // Ignore
    }
  }
}

export function getSavedTrackOffset(sig: string): number {
  if (!sig || !hasLocalStorage()) return 0;
  try {
    const map = JSON.parse(localStorage.getItem(OFFSETS_STORAGE_KEY) || '{}') as Record<string, number>;
    const val = map[sig];
    return typeof val === 'number' && Number.isFinite(val) ? val : 0;
  } catch {
    return 0;
  }
}

export function setSavedTrackOffset(sig: string, offsetMs: number) {
  if (!sig || !hasLocalStorage()) return;
  try {
    const map = JSON.parse(localStorage.getItem(OFFSETS_STORAGE_KEY) || '{}') as Record<string, number>;
    if (offsetMs === 0) {
      delete map[sig];
    } else {
      map[sig] = Math.max(-5000, Math.min(5000, Math.round(offsetMs)));
    }
    localStorage.setItem(OFFSETS_STORAGE_KEY, JSON.stringify(map));
  } catch {
    // Ignore
  }
}

export function getSavedTrackOverride(sig: string): string | null {
  if (!sig || !hasLocalStorage()) return null;
  try {
    const map = JSON.parse(localStorage.getItem(OVERRIDES_STORAGE_KEY) || '{}') as Record<string, string>;
    return typeof map[sig] === 'string' && map[sig].trim().length > 0 ? map[sig] : null;
  } catch {
    return null;
  }
}

export function setSavedTrackOverride(sig: string, rawLrc: string | null) {
  if (!sig || !hasLocalStorage()) return;
  try {
    const map = JSON.parse(localStorage.getItem(OVERRIDES_STORAGE_KEY) || '{}') as Record<string, string>;
    if (!rawLrc || !rawLrc.trim()) {
      delete map[sig];
    } else {
      map[sig] = rawLrc;
    }
    localStorage.setItem(OVERRIDES_STORAGE_KEY, JSON.stringify(map));
  } catch {
    // Ignore
  }
}

// ================================================================
// Metadata Cleaning & Smart Candidate Ranking
// ================================================================

/**
 * Cleans noisy suffixes from media player titles (SMTC / YouTube / Spotify) so LRCLIB matches accurately.
 */
export function cleanMediaMetadata(rawTitle: string, rawArtist = ''): { title: string; artist: string } {
  let title = rawTitle
    .replace(/\[[^\]]*\]/g, ' ')
    .replace(
      /\((official|lyric|lyrics|mv|m\/v|audio|video|hd|4k|hq|visualizer|remaster(?:ed)?|ver\.?|version|feat\.?[^)]*|ft\.?[^)]*)[^)]*\)/gi,
      ' ',
    )
    .replace(
      /\b(official music video|official video|official audio|official mv|lyric video|lyrics video|full mv|remastered \d{4}|m\/v|mv)\b/gi,
      ' ',
    )
    .replace(/\s*\|\s*.*$/, '')
    .replace(/\s+/g, ' ')
    .trim();

  let artist = rawArtist
    .replace(/\s*-\s*Topic$/i, '')
    .replace(/VEVO$/i, '')
    .replace(/Official$/i, '')
    .replace(/\b(feat\.?|ft\.?)\s+.*$/i, '')
    .replace(/\s+/g, ' ')
    .trim();

  // Handle "Artist - Track Title" embedded in title when artist is blank or generic
  if (!artist || /youtube|soundcloud|unknown|chrome|edge|firefox|brave/i.test(artist)) {
    const parts = title.split(/\s+[-–—]\s+/);
    if (parts.length >= 2) {
      artist = parts[0].trim();
      title = parts.slice(1).join(' - ').trim();
    }
  }

  return { title: title || rawTitle.trim(), artist };
}

export function pickBestCandidate(
  items: LrclibResult[],
  queryTitle: string,
  queryArtist = '',
  targetDuration?: number,
  strictToleranceSec = 2.2,
): { best: LrclibResult | null; delta?: number; score?: number } {
  const usable = items.filter((item) => !item.instrumental && (item.syncedLyrics || item.plainLyrics));
  if (usable.length === 0) return { best: null };

  const hasDur = typeof targetDuration === 'number' && Number.isFinite(targetDuration) && targetDuration > 5;
  const cleanedQuery = cleanMediaMetadata(queryTitle, queryArtist);
  const queryTags = detectVersionTags(`${queryTitle} ${queryArtist}`);

  const scored = usable.map((item) => {
    const hasSynced = Boolean(item.syncedLyrics);
    const delta = hasDur ? Math.abs((item.duration || 0) - targetDuration) : 0;
    const withinStrict = hasDur ? delta <= strictToleranceSec : true;

    const titleSim = tokenSimilarity(cleanedQuery.title, item.trackName || '');
    const artistSim = cleanedQuery.artist
      ? tokenSimilarity(cleanedQuery.artist, item.artistName || '')
      : 0.5;

    let score = 0;
    if (hasSynced) score += 1000;
    if (withinStrict) score += 450;
    if (hasDur) score -= Math.min(350, delta * 14);

    // Reward title and artist similarity heavily
    score += titleSim * 520;
    score += artistSim * 340;

    // Penalize unwanted Remix / Live / Acoustic / Slowed / Karaoke variants unless user is actually playing one
    const candidateTags = detectVersionTags(`${item.trackName || ''} ${item.albumName || ''}`);
    for (const tag of candidateTags) {
      if (!queryTags.has(tag)) {
        score -= 550;
      }
    }

    return { item, score, delta: hasDur ? delta : undefined };
  });

  scored.sort((a, b) => b.score - a.score);
  return { best: scored[0].item, delta: scored[0].delta, score: scored[0].score };
}

// ================================================================
// Network Transport (Tauri Rust Reqwest -> Direct Fetch w/ Timeout)
// ================================================================

async function fetchJsonWithTimeout<T>(url: string): Promise<T | null> {
  const controller = new AbortController();
  const timer = globalThis.setTimeout(() => controller.abort(), FETCH_TIMEOUT_MS);
  try {
    const res = await fetch(url, {
      signal: controller.signal,
      headers: { Accept: 'application/json' },
    });
    if (!res.ok) return null;
    return (await res.json()) as T;
  } catch {
    return null;
  } finally {
    globalThis.clearTimeout(timer);
  }
}

async function lrclibGet(params: Record<string, string>): Promise<LrclibResult | null> {
  if (isTauriEnvironment()) {
    const text = await fetchLrclibViaTauri('get', params);
    if (!text) return null;
    try {
      return JSON.parse(text) as LrclibResult;
    } catch {
      return null;
    }
  }
  const qs = new URLSearchParams(params).toString();
  return fetchJsonWithTimeout<LrclibResult>(`https://lrclib.net/api/get?${qs}`);
}

export async function searchLrclib(query: string): Promise<LrclibResult[]> {
  const trimmed = query.trim();
  if (!trimmed) return [];

  let rawList: LrclibResult[] | null = null;
  if (isTauriEnvironment()) {
    const text = await fetchLrclibViaTauri('search', { q: trimmed });
    if (text) {
      try {
        rawList = JSON.parse(text) as LrclibResult[];
      } catch {
        rawList = null;
      }
    }
  } else {
    rawList = await fetchJsonWithTimeout<LrclibResult[]>(
      `https://lrclib.net/api/search?q=${encodeURIComponent(trimmed)}`,
    );
  }

  if (!Array.isArray(rawList)) return [];
  return rawList
    .filter((item) => !item.instrumental && (item.syncedLyrics || item.plainLyrics))
    .sort((a, b) => Number(Boolean(b.syncedLyrics)) - Number(Boolean(a.syncedLyrics)))
    .slice(0, 18);
}

async function lrclibSearchParams(params: Record<string, string>): Promise<LrclibResult[]> {
  if (isTauriEnvironment()) {
    const text = await fetchLrclibViaTauri('search', params);
    if (!text) return [];
    try {
      const parsed = JSON.parse(text) as LrclibResult[];
      return Array.isArray(parsed) ? parsed : [];
    } catch {
      return [];
    }
  }
  const qs = new URLSearchParams(params).toString();
  const data = await fetchJsonWithTimeout<LrclibResult[]>(`https://lrclib.net/api/search?${qs}`);
  return Array.isArray(data) ? data : [];
}

/**
 * Multi-tier lyrics matcher (Local Override -> Persistent Cache -> LRCLIB 3-tier):
 * Works 100% standalone inside Tauri (via Rust reqwest) and in browser without Express backend.
 */
export async function matchLyricsForTrack(params: {
  title: string;
  artist?: string;
  album?: string;
  duration?: number;
}): Promise<LyricsMatchResponse> {
  const title = params.title.trim();
  const artist = (params.artist || '').trim();
  const album = (params.album || '').trim();
  const duration =
    params.duration && Number.isFinite(params.duration) && params.duration > 5
      ? Math.round(params.duration)
      : undefined;

  if (!title) return { matched: null, tier: 'none' };

  const sig = getTrackSignature(title, artist);

  // Tier 0: User manual LRC override saved locally
  const manualOverride = getSavedTrackOverride(sig);
  if (manualOverride) {
    const hasTimed = /\[\d{1,3}:\d{2}/.test(manualOverride);
    return {
      matched: {
        id: -1,
        trackName: title,
        artistName: artist,
        albumName: album,
        duration: duration || 180,
        instrumental: false,
        syncedLyrics: hasTimed ? manualOverride : null,
        plainLyrics: hasTimed ? null : manualOverride,
      },
      tier: 'override',
      durationDeltaSec: 0,
    };
  }

  const cacheKey = `${sig}|${duration ? Math.round(duration / 2) * 2 : 0}`;
  const cached = getFromPersistentCache(cacheKey);
  if (cached) return cached;

  // Tier 1: Exact /api/get
  if (title && artist) {
    const p: Record<string, string> = { track_name: title, artist_name: artist };
    if (album) p.album_name = album;
    if (duration) p.duration = String(duration);
    const exact = await lrclibGet(p);
    if (exact && !exact.instrumental && exact.syncedLyrics) {
      const response: LyricsMatchResponse = {
        matched: exact,
        tier: 'exact',
        durationDeltaSec: duration ? Math.abs((exact.duration || 0) - duration) : 0,
      };
      setPersistentCache(cacheKey, response);
      return response;
    }
  }

  // Tier 2: Cleaned title + artist + smart similarity & duration scoring
  const cleaned = cleanMediaMetadata(title, artist);
  const tier2Params: Record<string, string> = { track_name: cleaned.title };
  if (cleaned.artist) tier2Params.artist_name = cleaned.artist;

  const tier2Items = await lrclibSearchParams(tier2Params);
  if (tier2Items.length > 0) {
    const { best, delta } = pickBestCandidate(tier2Items, title, artist, duration, 2.2);
    if (best && best.syncedLyrics) {
      const response: LyricsMatchResponse = {
        matched: best,
        tier: 'cleaned_duration',
        durationDeltaSec: delta,
      };
      setPersistentCache(cacheKey, response);
      return response;
    }
  }

  // Tier 3: Broad keyword search fallback
  const broadQ = [cleaned.title, cleaned.artist].filter(Boolean).join(' ');
  const tier3Items = await lrclibSearchParams({ q: broadQ });
  if (tier3Items.length > 0) {
    const { best, delta } = pickBestCandidate(tier3Items, title, artist, duration, 3.0);
    if (best) {
      const response: LyricsMatchResponse = {
        matched: best,
        tier: 'broad',
        durationDeltaSec: delta,
      };
      setPersistentCache(cacheKey, response);
      return response;
    }
  }

  const miss: LyricsMatchResponse = { matched: null, tier: 'none' };
  memoryCache.set(cacheKey, miss);
  return miss;
}
