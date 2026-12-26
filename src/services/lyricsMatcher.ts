import { LrclibResult, LyricsMatchResponse } from '../types/lyrics';

const matchCache = new Map<string, LyricsMatchResponse>();

/**
 * Cleans noisy suffixes from media player titles (SMTC / YouTube / Spotify) so LRCLIB matches accurately.
 */
export function cleanMediaMetadata(rawTitle: string, rawArtist = ''): { title: string; artist: string } {
  let title = rawTitle
    .replace(/\[[^\]]*\]/g, ' ')
    .replace(
      /\((official|lyric|lyrics|mv|m\/v|audio|video|hd|4k|hq|visualizer|live|remaster(?:ed)?|ver\.?|version|feat\.?[^)]*|ft\.?[^)]*)[^)]*\)/gi,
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
    .replace(/\b(feat\.?|ft\.?)\s+.*$/i, '')
    .replace(/\s+/g, ' ')
    .trim();

  // Handle "Artist - Track Title" embedded in title when artist is blank or generic
  if (!artist || /youtube|soundcloud|unknown/i.test(artist)) {
    const parts = title.split(/\s+[-–—]\s+/);
    if (parts.length >= 2) {
      artist = parts[0].trim();
      title = parts.slice(1).join(' - ').trim();
    }
  }

  return { title: title || rawTitle.trim(), artist };
}

function pickBestCandidate(
  items: LrclibResult[],
  targetDuration?: number,
  strictToleranceSec = 2.2,
): { best: LrclibResult | null; delta?: number } {
  const usable = items.filter((item) => !item.instrumental && (item.syncedLyrics || item.plainLyrics));
  if (usable.length === 0) return { best: null };

  const hasDur = typeof targetDuration === 'number' && Number.isFinite(targetDuration) && targetDuration > 5;

  const scored = usable.map((item) => {
    const hasSynced = Boolean(item.syncedLyrics);
    const delta = hasDur ? Math.abs((item.duration || 0) - targetDuration) : 0;
    const withinStrict = hasDur ? delta <= strictToleranceSec : true;

    let score = 0;
    if (hasSynced) score += 1000;
    if (withinStrict) score += 500;
    if (hasDur) score -= Math.min(300, delta * 12);
    return { item, score, delta: hasDur ? delta : undefined };
  });

  scored.sort((a, b) => b.score - a.score);
  return { best: scored[0].item, delta: scored[0].delta };
}

async function fetchDirectLrclibFallback(
  title: string,
  artist: string,
  album: string,
  duration?: number,
): Promise<LyricsMatchResponse> {
  const safeDur = typeof duration === 'number' && duration > 5 ? Math.round(duration) : undefined;

  // Tier 1: Exact /api/get
  if (title && artist) {
    try {
      const p = new URLSearchParams({ track_name: title, artist_name: artist });
      if (album) p.set('album_name', album);
      if (safeDur) p.set('duration', String(safeDur));
      const res = await fetch(`https://lrclib.net/api/get?${p.toString()}`);
      if (res.ok) {
        const data = (await res.json()) as LrclibResult;
        if (!data.instrumental && data.syncedLyrics) {
          return {
            matched: data,
            tier: 'exact',
            durationDeltaSec: safeDur ? Math.abs((data.duration || 0) - safeDur) : 0,
          };
        }
      }
    } catch {
      // Proceed to Tier 2
    }
  }

  // Tier 2: Cleaned title + artist with <= 2s duration matching
  const cleaned = cleanMediaMetadata(title, artist);
  try {
    const p = new URLSearchParams();
    p.set('track_name', cleaned.title);
    if (cleaned.artist) p.set('artist_name', cleaned.artist);
    const res = await fetch(`https://lrclib.net/api/search?${p.toString()}`);
    if (res.ok) {
      const items = (await res.json()) as LrclibResult[];
      const { best, delta } = pickBestCandidate(items, safeDur, 2.2);
      if (best && (best.syncedLyrics || items.length > 0)) {
        return { matched: best, tier: 'cleaned_duration', durationDeltaSec: delta };
      }
    }
  } catch {
    // Proceed to Tier 3
  }

  // Tier 3: Broad keyword search fallback
  try {
    const q = [cleaned.title, cleaned.artist].filter(Boolean).join(' ');
    const res = await fetch(`https://lrclib.net/api/search?q=${encodeURIComponent(q)}`);
    if (res.ok) {
      const items = (await res.json()) as LrclibResult[];
      const { best, delta } = pickBestCandidate(items, safeDur, 3.0);
      if (best) {
        return { matched: best, tier: 'broad', durationDeltaSec: delta };
      }
    }
  } catch {
    // Ignore
  }

  return { matched: null, tier: 'none' };
}

/**
 * Multi-tier lyrics matcher:
 * - Uses Express `/api/lyrics/match` when hosted on web server
 * - Automatically falls back to direct `https://lrclib.net/api/*` when running standalone inside Wallpaper Engine
 * - Caches track matches to prevent redundant lookups on pause/resume/seek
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
  const duration = params.duration && Number.isFinite(params.duration) ? Math.round(params.duration) : undefined;

  if (!title) return { matched: null, tier: 'none' };

  const cacheKey = `${artist.toLowerCase()}|${title.toLowerCase()}|${duration || 0}`;
  const cached = matchCache.get(cacheKey);
  if (cached) return cached;

  let result: LyricsMatchResponse | null = null;

  // Try full-stack backend proxy first if running over http/https
  if (window.location.protocol === 'http:' || window.location.protocol === 'https:') {
    try {
      const query = new URLSearchParams({ title });
      if (artist) query.set('artist', artist);
      if (album) query.set('album', album);
      if (duration) query.set('duration', String(duration));

      const res = await fetch(`/api/lyrics/match?${query.toString()}`);
      if (res.ok) {
        result = (await res.json()) as LyricsMatchResponse;
      }
    } catch {
      // Fall through to standalone direct LRCLIB fetch
    }
  }

  if (!result) {
    result = await fetchDirectLrclibFallback(title, artist, album, duration);
  }

  matchCache.set(cacheKey, result);
  return result;
}
