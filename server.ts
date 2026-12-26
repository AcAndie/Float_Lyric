import 'dotenv/config';
import express from 'express';
import http from 'http';
import path from 'path';
import { fileURLToPath } from 'url';
import { WebSocketServer, WebSocket } from 'ws';
import { GoogleGenAI, Modality, type LiveServerMessage } from '@google/genai';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);

const PORT = Number(process.env.PORT || 3000);
const IS_PROD = process.env.NODE_ENV === 'production';

// Shared Gemini clients (server-side only, with mandatory telemetry User-Agent)
const ai = new GoogleGenAI({
  apiKey: process.env.GEMINI_API_KEY,
  httpOptions: {
    headers: { 'User-Agent': 'aistudio-build' },
  },
});

const audioAi = new GoogleGenAI({
  apiKey: process.env.GEMINI_API_KEY,
  apiVersion: 'v1beta',
  httpOptions: {
    headers: { 'User-Agent': 'aistudio-build' },
  },
});

const liveAi = new GoogleGenAI({
  apiKey: process.env.GEMINI_API_KEY,
  apiVersion: 'v1beta',
  httpOptions: {
    headers: { 'User-Agent': 'aistudio-build' },
  },
});

/**
 * Strips noisy music-video tags from YouTube / SoundCloud titles so LRCLIB matches accurately.
 */
function cleanTrackQuery(rawTitle: string, fallbackAuthor = ''): { title: string; artist: string } {
  let cleaned = rawTitle
    .replace(/\[[^\]]*\]/g, ' ')
    .replace(/\((official|lyric|lyrics|mv|m\/v|audio|video|hd|4k|hq|visualizer|live|ver\.?|version|feat\.?[^)]*|ft\.?[^)]*)[^)]*\)/gi, ' ')
    .replace(/\b(official music video|official video|official audio|official mv|lyric video|lyrics video|full mv|m\/v|mv)\b/gi, ' ')
    .replace(/\s*\|\s*.*$/, '')
    .replace(/\s+/g, ' ')
    .trim();

  // Common pattern: "Artist - Song Title"
  const dashSplit = cleaned.split(/\s+[-–—]\s+/);
  if (dashSplit.length >= 2) {
    return {
      artist: dashSplit[0].trim(),
      title: dashSplit.slice(1).join(' - ').trim(),
    };
  }

  const cleanAuthor = fallbackAuthor
    .replace(/\s*-\s*Topic$/i, '')
    .replace(/VEVO$/i, '')
    .replace(/Official$/i, '')
    .trim();

  return {
    title: cleaned || rawTitle.trim(),
    artist: cleanAuthor,
  };
}

function extractYouTubeId(input: string): string | null {
  try {
    const parsed = new URL(input);
    const host = parsed.hostname.replace(/^www\./, '').toLowerCase();
    if (host === 'youtu.be') {
      const id = parsed.pathname.slice(1).split('/')[0];
      return /^[a-zA-Z0-9_-]{11}$/.test(id) ? id : null;
    }
    if (host === 'youtube.com' || host === 'm.youtube.com' || host === 'music.youtube.com') {
      const v = parsed.searchParams.get('v');
      if (v && /^[a-zA-Z0-9_-]{11}$/.test(v)) return v;
      const pathMatch = parsed.pathname.match(/^\/(embed|shorts|live)\/([a-zA-Z0-9_-]{11})/);
      if (pathMatch) return pathMatch[2];
    }
  } catch {
    return null;
  }
  return null;
}

async function startServer() {
  const app = express();
  app.use(express.json({ limit: '25mb' }));

  // Health check
  app.get('/api/health', (_req, res) => {
    res.json({ ok: true, geminiConfigured: Boolean(process.env.GEMINI_API_KEY) });
  });

  // Resolve YouTube, Spotify, SoundCloud, or direct audio links safely via official oEmbed endpoints
  app.get('/api/resolve-link', async (req, res) => {
    const rawUrl = typeof req.query.url === 'string' ? req.query.url.trim() : '';
    if (!rawUrl) {
      res.status(400).json({ error: 'Vui lòng nhập liên kết hợp lệ.' });
      return;
    }

    let parsedUrl: URL;
    try {
      parsedUrl = new URL(rawUrl);
      if (parsedUrl.protocol !== 'http:' && parsedUrl.protocol !== 'https:') {
        res.status(400).json({ error: 'Chỉ hỗ trợ liên kết http/https.' });
        return;
      }
    } catch {
      res.status(400).json({ error: 'Liên kết không đúng định dạng URL.' });
      return;
    }

    const host = parsedUrl.hostname.replace(/^www\./, '').toLowerCase();

    // 1. YouTube / YouTube Music
    const ytId = extractYouTubeId(rawUrl);
    if (ytId) {
      try {
        const canonical = `https://www.youtube.com/watch?v=${ytId}`;
        const oembedRes = await fetch(
          `https://www.youtube.com/oembed?url=${encodeURIComponent(canonical)}&format=json`,
          { headers: { 'User-Agent': 'LumiLyric/1.0' } },
        );
        if (oembedRes.ok) {
          const data = (await oembedRes.json()) as {
            title?: string;
            author_name?: string;
            thumbnail_url?: string;
          };
          const cleaned = cleanTrackQuery(data.title || 'YouTube Track', data.author_name || '');
          res.json({
            platform: 'youtube',
            title: cleaned.title,
            artist: cleaned.artist,
            youtubeId: ytId,
            originalUrl: rawUrl,
            thumbnailUrl: data.thumbnail_url,
          });
          return;
        }
      } catch {
        // Fallback with videoId only
      }
      res.json({
        platform: 'youtube',
        title: 'YouTube Video',
        artist: '',
        youtubeId: ytId,
        originalUrl: rawUrl,
      });
      return;
    }

    // 2. Spotify link via official Spotify oEmbed
    if (host === 'open.spotify.com' || host === 'spotify.com') {
      try {
        const oembedRes = await fetch(
          `https://open.spotify.com/oembed?url=${encodeURIComponent(rawUrl)}`,
          { headers: { 'User-Agent': 'LumiLyric/1.0' } },
        );
        if (oembedRes.ok) {
          const data = (await oembedRes.json()) as {
            title?: string;
            thumbnail_url?: string;
          };
          const cleaned = cleanTrackQuery(data.title || 'Spotify Track');
          res.json({
            platform: 'spotify',
            title: cleaned.title,
            artist: cleaned.artist,
            originalUrl: rawUrl,
            thumbnailUrl: data.thumbnail_url,
          });
          return;
        }
      } catch {
        // Fall through
      }
      res.status(422).json({
        error: 'Không đọc được thông tin từ link Spotify này. Hãy thử gõ trực tiếp tên bài hát để tìm lời.',
      });
      return;
    }

    // 3. SoundCloud link via official SoundCloud oEmbed
    if (host === 'soundcloud.com' || host === 'm.soundcloud.com') {
      try {
        const oembedRes = await fetch(
          `https://soundcloud.com/oembed?format=json&url=${encodeURIComponent(rawUrl)}`,
          { headers: { 'User-Agent': 'LumiLyric/1.0' } },
        );
        if (oembedRes.ok) {
          const data = (await oembedRes.json()) as {
            title?: string;
            author_name?: string;
            thumbnail_url?: string;
          };
          const cleaned = cleanTrackQuery(data.title || 'SoundCloud Track', data.author_name || '');
          res.json({
            platform: 'soundcloud',
            title: cleaned.title,
            artist: cleaned.artist,
            originalUrl: rawUrl,
            thumbnailUrl: data.thumbnail_url,
          });
          return;
        }
      } catch {
        // Fall through
      }
    }

    // 4. Direct audio file URL (.mp3, .wav, .ogg, .m4a, .aac, .flac)
    if (/\.(mp3|wav|ogg|m4a|aac|flac|opus)(\?.*)?$/i.test(parsedUrl.pathname)) {
      const filename = decodeURIComponent(parsedUrl.pathname.split('/').pop() || 'Audio Track').replace(
        /\.[^.]+$/,
        '',
      );
      const cleaned = cleanTrackQuery(filename.replace(/[_-]+/g, ' '));
      res.json({
        platform: 'audio',
        title: cleaned.title,
        artist: cleaned.artist,
        audioUrl: rawUrl,
        originalUrl: rawUrl,
      });
      return;
    }

    res.json({
      platform: 'unknown',
      title: parsedUrl.pathname.split('/').filter(Boolean).pop() || rawUrl,
      artist: '',
      audioUrl: rawUrl,
      originalUrl: rawUrl,
    });
  });

  // Search synced timestamped LRC lyrics via LRCLIB public API
  app.get('/api/lyrics/search', async (req, res) => {
    const q = typeof req.query.q === 'string' ? req.query.q.trim() : '';
    const trackName = typeof req.query.track === 'string' ? req.query.track.trim() : '';
    const artistName = typeof req.query.artist === 'string' ? req.query.artist.trim() : '';

    if (!q && !trackName) {
      res.status(400).json({ error: 'Thiếu từ khóa tìm lời bài hát.' });
      return;
    }

    try {
      const params = new URLSearchParams();
      if (q) {
        params.set('q', q);
      } else {
        params.set('track_name', trackName);
        if (artistName) params.set('artist_name', artistName);
      }

      const lrcRes = await fetch(`https://lrclib.net/api/search?${params.toString()}`, {
        headers: {
          'User-Agent': 'LumiLyric/1.0 (https://github.com/lumilyric)',
          Accept: 'application/json',
        },
      });

      if (!lrcRes.ok) {
        res.status(502).json({ error: 'Không thể kết nối kho lời bài hát LRCLIB.' });
        return;
      }

      const items = (await lrcRes.json()) as Array<{
        id: number;
        trackName?: string;
        artistName?: string;
        albumName?: string;
        duration?: number;
        instrumental?: boolean;
        syncedLyrics?: string | null;
        plainLyrics?: string | null;
      }>;

      const normalized = items
        .filter((item) => !item.instrumental && (item.syncedLyrics || item.plainLyrics))
        .map((item) => ({
          id: item.id,
          trackName: item.trackName || 'Không rõ tên',
          artistName: item.artistName || 'Không rõ nghệ sĩ',
          albumName: item.albumName || '',
          duration: item.duration || 180,
          instrumental: Boolean(item.instrumental),
          syncedLyrics: item.syncedLyrics || null,
          plainLyrics: item.plainLyrics || null,
        }))
        // Prioritize entries with timestamped syncedLyrics
        .sort((a, b) => Number(Boolean(b.syncedLyrics)) - Number(Boolean(a.syncedLyrics)))
        .slice(0, 15);

      res.json({ results: normalized });
    } catch (error) {
      console.error('[lyrics/search] Error:', error);
      res.status(500).json({ error: 'Đã xảy ra lỗi khi tìm kiếm lời bài hát.' });
    }
  });

  // 3-Tier Smart LRCLIB Matcher for Wallpaper Engine SMTC & Local WebSocket Bridge:
  // Tier 1: Exact /api/get (track + artist + album + duration)
  // Tier 2: Cleaned title/artist + strict <=2s duration matching to avoid remix/live mismatches
  // Tier 3: Broad keyword search fallback prioritizing syncedLyrics closest in duration
  app.get('/api/lyrics/match', async (req, res) => {
    const rawTitle = typeof req.query.title === 'string' ? req.query.title.trim() : '';
    const rawArtist = typeof req.query.artist === 'string' ? req.query.artist.trim() : '';
    const rawAlbum = typeof req.query.album === 'string' ? req.query.album.trim() : '';
    const rawDur = typeof req.query.duration === 'string' ? Number(req.query.duration) : NaN;
    const duration = Number.isFinite(rawDur) && rawDur > 5 ? Math.round(rawDur) : undefined;

    if (!rawTitle) {
      res.status(400).json({ error: 'Thiếu tên bài hát để đối khớp lời.' });
      return;
    }

    type RawLrclib = {
      id: number;
      trackName?: string;
      artistName?: string;
      albumName?: string;
      duration?: number;
      instrumental?: boolean;
      syncedLyrics?: string | null;
      plainLyrics?: string | null;
    };

    const normalize = (item: RawLrclib) => ({
      id: item.id,
      trackName: item.trackName || rawTitle,
      artistName: item.artistName || rawArtist,
      albumName: item.albumName || rawAlbum,
      duration: item.duration || duration || 180,
      instrumental: Boolean(item.instrumental),
      syncedLyrics: item.syncedLyrics || null,
      plainLyrics: item.plainLyrics || null,
    });

    const pickBest = (items: RawLrclib[], toleranceSec = 2.2) => {
      const valid = items.filter((it) => !it.instrumental && (it.syncedLyrics || it.plainLyrics));
      if (valid.length === 0) return null;

      const ranked = valid.map((it) => {
        const delta = duration ? Math.abs((it.duration || 0) - duration) : 0;
        let score = it.syncedLyrics ? 1000 : 0;
        if (!duration || delta <= toleranceSec) score += 500;
        if (duration) score -= Math.min(300, delta * 12);
        return { it, score, delta: duration ? delta : undefined };
      });
      ranked.sort((a, b) => b.score - a.score);
      return ranked[0];
    };

    const headers = {
      'User-Agent': 'LumiLyric/2.0 (https://github.com/lumilyric)',
      Accept: 'application/json',
    };

    try {
      // Tier 1: Exact /api/get
      if (rawArtist) {
        const p = new URLSearchParams({ track_name: rawTitle, artist_name: rawArtist });
        if (rawAlbum) p.set('album_name', rawAlbum);
        if (duration) p.set('duration', String(duration));

        const exactRes = await fetch(`https://lrclib.net/api/get?${p.toString()}`, { headers });
        if (exactRes.ok) {
          const item = (await exactRes.json()) as RawLrclib;
          if (!item.instrumental && item.syncedLyrics) {
            res.json({
              matched: normalize(item),
              tier: 'exact',
              durationDeltaSec: duration ? Math.abs((item.duration || 0) - duration) : 0,
            });
            return;
          }
        }
      }

      // Tier 2: Cleaned metadata + duration tolerance <= 2.2s
      const cleaned = cleanTrackQuery(rawTitle, rawArtist);
      const tier2Params = new URLSearchParams({ track_name: cleaned.title });
      if (cleaned.artist) tier2Params.set('artist_name', cleaned.artist);

      const tier2Res = await fetch(`https://lrclib.net/api/search?${tier2Params.toString()}`, { headers });
      if (tier2Res.ok) {
        const list = (await tier2Res.json()) as RawLrclib[];
        const picked = pickBest(list, 2.2);
        if (picked && picked.it.syncedLyrics) {
          res.json({
            matched: normalize(picked.it),
            tier: 'cleaned_duration',
            durationDeltaSec: picked.delta,
          });
          return;
        }
      }

      // Tier 3: Broad keyword search fallback
      const broadQ = [cleaned.title, cleaned.artist].filter(Boolean).join(' ');
      const tier3Res = await fetch(
        `https://lrclib.net/api/search?q=${encodeURIComponent(broadQ)}`,
        { headers },
      );
      if (tier3Res.ok) {
        const list = (await tier3Res.json()) as RawLrclib[];
        const picked = pickBest(list, 3.0);
        if (picked) {
          res.json({
            matched: normalize(picked.it),
            tier: 'broad',
            durationDeltaSec: picked.delta,
          });
          return;
        }
      }

      res.json({ matched: null, tier: 'none' });
    } catch (error) {
      console.error('[lyrics/match] Error:', error);
      res.status(502).json({ error: 'Không thể kết nối kho lời bài hát LRCLIB.' });
    }
  });

  // Transcribe uploaded audio file into timestamped karaoke bubbles using Gemini 3.5 Transcribe + Gemini Helium
  app.post('/api/lyrics/transcribe', async (req, res) => {
    if (!process.env.GEMINI_API_KEY) {
      res.status(503).json({
        error: 'Chưa cấu hình GEMINI_API_KEY trên máy chủ để tách lời tự động.',
      });
      return;
    }

    const { audioBase64, mimeType, duration } = req.body as {
      audioBase64?: string;
      mimeType?: string;
      duration?: number;
    };

    if (!audioBase64 || typeof audioBase64 !== 'string') {
      res.status(400).json({ error: 'Thiếu dữ liệu tệp âm thanh.' });
      return;
    }

    const safeMime =
      typeof mimeType === 'string' && /^audio\/(mpeg|mp3|wav|webm|ogg|mp4|m4a|aac|flac)$/i.test(mimeType)
        ? mimeType === 'audio/mpeg'
          ? 'audio/mp3'
          : mimeType
        : 'audio/mp3';

    try {
      const transcribeInteraction = await audioAi.interactions.create({
        model: 'gemini-3.5-transcribe',
        input: [
          {
            type: 'audio',
            data: audioBase64,
            mime_type: safeMime,
          },
          {
            type: 'text',
            text: 'Transcribe the sung lyrics in this audio accurately in their original language, keeping natural line breaks between lyric phrases.',
          },
        ],
        store: false,
      });

      const rawTranscript = transcribeInteraction.output_text?.trim() || '';
      if (!rawTranscript) {
        res.status(422).json({
          error: 'Không phát hiện thấy giọng hát rõ ràng trong đoạn nhạc này.',
        });
        return;
      }

      // Segment the transcribed lyrics into individual timed karaoke words
      const totalSeconds = Number.isFinite(duration) && duration && duration > 5 ? duration : 120;
      const chunkInteraction = await ai.interactions.create({
        model: 'gemini-helium',
        input: `Song duration: ${totalSeconds.toFixed(1)} seconds.\nRaw transcribed lyrics:\n${rawTranscript}\n\nSplit these lyrics into INDIVIDUAL single words (exactly 1 word per item) with realistic chronological startTime and endTime in seconds spanning within 0 to ${totalSeconds.toFixed(1)} seconds. Keep the original language verbatim.`,
        system_instruction:
          'You format song lyrics into individual single words (exactly 1 word per entry) with non-overlapping chronological startTime and endTime in seconds. Preserve original Vietnamese/English/multilingual lyrics faithfully without translating.',
        generation_config: { thinking_level: 'low' },
        response_format: {
          type: 'text',
          mime_type: 'application/json',
          schema: {
            type: 'object',
            properties: {
              phrases: {
                type: 'array',
                items: {
                  type: 'object',
                  properties: {
                    text: { type: 'string' },
                    startTime: { type: 'number' },
                    endTime: { type: 'number' },
                  },
                  required: ['text', 'startTime', 'endTime'],
                },
              },
            },
            required: ['phrases'],
          },
        },
        store: false,
      });

      const parsed = JSON.parse(chunkInteraction.output_text?.trim() || '{"phrases":[]}') as {
        phrases?: Array<{ text: string; startTime: number; endTime: number }>;
      };

      res.json({
        transcript: rawTranscript,
        phrases: Array.isArray(parsed.phrases) ? parsed.phrases : [],
      });
    } catch (error) {
      console.error('[lyrics/transcribe] Error:', error);
      res.status(500).json({
        error: 'Không thể tách lời từ tệp âm thanh lúc này. Vui lòng thử file ngắn hơn hoặc tìm lời trực tiếp.',
      });
    }
  });

  const server = http.createServer(app);

  // WebSocket bridge for Wallpaper Engine Live Audio Detection -> gemini-3.5-transcribe-live
  const wss = new WebSocketServer({ noServer: true });

  server.on('upgrade', (request, socket, head) => {
    const reqUrl = new URL(request.url || '/', `http://${request.headers.host || 'localhost'}`);
    if (reqUrl.pathname === '/ws/live') {
      wss.handleUpgrade(request, socket, head, (ws) => {
        wss.emit('connection', ws, request);
      });
    }
  });

  wss.on('connection', async (clientWs: WebSocket) => {
    if (!process.env.GEMINI_API_KEY) {
      clientWs.send(
        JSON.stringify({
          type: 'error',
          message: 'Chưa cấu hình GEMINI_API_KEY cho chế độ nhận diện lời trực tiếp.',
        }),
      );
      clientWs.close();
      return;
    }

    let closed = false;
    let session: Awaited<ReturnType<typeof liveAi.live.connect>> | null = null;

    try {
      session = await liveAi.live.connect({
        model: 'gemini-3.5-transcribe-live',
        config: {
          responseModalities: [Modality.TEXT],
          inputAudioTranscription: {
            languageCodes: [],
          },
        },
        callbacks: {
          onopen: () => {
            if (!closed && clientWs.readyState === WebSocket.OPEN) {
              clientWs.send(JSON.stringify({ type: 'ready' }));
            }
          },
          onmessage: (message: LiveServerMessage) => {
            if (closed || clientWs.readyState !== WebSocket.OPEN) return;
            const content = message.serverContent;
            if (content?.interimInputTranscription?.text) {
              clientWs.send(
                JSON.stringify({
                  type: 'interim',
                  text: content.interimInputTranscription.text,
                }),
              );
            }
            if (content?.inputTranscription?.text) {
              clientWs.send(
                JSON.stringify({
                  type: 'final',
                  text: content.inputTranscription.text,
                }),
              );
            }
          },
          onerror: (err: unknown) => {
            console.error('[ws/live] Gemini Live error:', err);
            if (!closed && clientWs.readyState === WebSocket.OPEN) {
              clientWs.send(
                JSON.stringify({
                  type: 'error',
                  message: 'Kết nối nhận diện lời trực tiếp gặp gián đoạn.',
                }),
              );
            }
          },
          onclose: () => {
            if (!closed && clientWs.readyState === WebSocket.OPEN) {
              clientWs.send(JSON.stringify({ type: 'closed' }));
            }
          },
        },
      });
    } catch (error) {
      console.error('[ws/live] Failed to connect Gemini Live:', error);
      if (clientWs.readyState === WebSocket.OPEN) {
        clientWs.send(
          JSON.stringify({
            type: 'error',
            message: 'Không thể khởi tạo phiên nhận diện lời trực tiếp.',
          }),
        );
        clientWs.close();
      }
      return;
    }

    clientWs.on('message', (raw) => {
      if (closed || !session) return;
      try {
        const payload = JSON.parse(raw.toString()) as { audio?: string };
        if (payload.audio && typeof payload.audio === 'string') {
          session.sendRealtimeInput({
            audio: {
              data: payload.audio,
              mimeType: 'audio/pcm;rate=16000',
            },
          });
        }
      } catch {
        // Ignore malformed audio frames
      }
    });

    clientWs.on('close', () => {
      closed = true;
      try {
        session?.close();
      } catch {
        // Ignore cleanup errors
      }
    });
  });

  if (!IS_PROD) {
    const { createServer: createViteServer } = await import('vite');
    const vite = await createViteServer({
      server: { middlewareMode: true },
      appType: 'spa',
    });
    app.use(vite.middlewares);
  } else {
    const distDir = path.resolve(__dirname, 'dist');
    app.use(express.static(distDir));
    app.get('/{*splat}', (_req, res) => {
      res.sendFile(path.join(distDir, 'index.html'));
    });
  }

  server.listen(PORT, '0.0.0.0', () => {
    console.log(`LumiLyric server listening on http://0.0.0.0:${PORT}`);
  });
}

startServer().catch((err) => {
  console.error('Failed to start LumiLyric server:', err);
  process.exit(1);
});
