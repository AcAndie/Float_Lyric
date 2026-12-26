function triggerTextDownload(filename: string, content: string, mimeType = 'text/plain;charset=utf-8') {
  const blob = new Blob([content], { type: mimeType });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
}

/**
 * 1. Wallpaper Engine Web Wallpaper Manifest (project.json)
 * Enables native Windows SMTC media integration + WASAPI Loopback audio processing
 * and exposes desktop sidebar sliders for Aurora theme, float speed, orb intensity, and sync offset.
 */
export function downloadWallpaperProjectJson() {
  const manifest = {
    contentrating: 'Everyone',
    description:
      'LumiLyric — Hình nền động karaoke cực quang không khung, hỗ trợ Windows SMTC, WASAPI Audio, Enhanced LRC từng từ và Local WebSocket Bridge.',
    file: 'index.html',
    general: {
      supportsaudioprocessing: true,
      properties: {
        auroratheme: {
          order: 1,
          text: 'Sắc thái cực quang',
          type: 'combo',
          value: 'aurora_classic',
          options: [
            { label: 'Bắc Cực Quang', value: 'aurora_classic' },
            { label: 'Lam Ngọc Sâu', value: 'deep_teal' },
            { label: 'Hoàng Hôn Cực Quang', value: 'twilight_prism' },
          ],
        },
        floatspeed: {
          order: 2,
          text: 'Tốc độ trôi lời',
          type: 'slider',
          min: 0.6,
          max: 1.5,
          step: 0.1,
          value: 1.0,
        },
        orbintensity: {
          order: 3,
          text: 'Độ rực dải ánh sáng',
          type: 'slider',
          min: 0.5,
          max: 1.5,
          step: 0.1,
          value: 1.0,
        },
        syncoffsetms: {
          order: 4,
          text: 'Bù trễ lời (ms)',
          type: 'slider',
          min: -3000,
          max: 3000,
          step: 50,
          value: 0,
        },
      },
    },
    title: 'LumiLyric — Aurora Karaoke Wallpaper',
    type: 'web',
    version: 2,
  };

  triggerTextDownload('project.json', JSON.stringify(manifest, null, 2), 'application/json;charset=utf-8');
}

/**
 * 2. Local WebSocket Bridge Companion (Node.js ESM script)
 * Opens ws://127.0.0.1:8973 + POST http://127.0.0.1:8973/update
 * Relays real-time media packets from Browser Userscript / Spicetify / offline players
 * and automatically reads sibling `.lrc` files when `audioPath` is supplied.
 */
export function downloadLocalBridgeScript() {
  const script = `#!/usr/bin/env node
/**
 * LumiLyric Local WebSocket Bridge (ws://127.0.0.1:8973)
 *
 * Cách chạy:
 *   1. Cài 1 gói duy nhất: npm i ws
 *   2. Chạy cầu nối:       node lumilyric-bridge.mjs
 *
 * Tính năng:
 *   - Nhận gói JSON trạng thái nhạc qua WebSocket hoặc HTTP POST /update
 *   - Phát sóng thời gian thực tới tất cả cửa sổ LumiLyric / Wallpaper Engine đang kết nối
 *   - Tự động đọc file .lrc cùng thư mục nếu nhận được đường dẫn audioPath (nhạc offline)
 */

import http from 'http';
import fs from 'fs';
import path from 'path';
import { WebSocketServer, WebSocket } from 'ws';

const PORT = Number(process.env.LUMILYRIC_BRIDGE_PORT || 8973);
let lastPacket = null;

function enrichOfflineLrc(packet) {
  if (!packet || packet.rawLyrics || typeof packet.audioPath !== 'string') {
    return packet;
  }
  try {
    const parsed = path.parse(packet.audioPath);
    const lrcPath = path.join(parsed.dir, parsed.name + '.lrc');
    if (fs.existsSync(lrcPath)) {
      return {
        ...packet,
        rawLyrics: fs.readFileSync(lrcPath, 'utf8'),
      };
    }
  } catch {
    // Ignore local file read errors
  }
  return packet;
}

const server = http.createServer((req, res) => {
  res.setHeader('Access-Control-Allow-Origin', '*');
  res.setHeader('Access-Control-Allow-Methods', 'POST, GET, OPTIONS');
  res.setHeader('Access-Control-Allow-Headers', 'Content-Type');

  if (req.method === 'OPTIONS') {
    res.writeHead(204);
    res.end();
    return;
  }

  if (req.method === 'GET' && req.url === '/health') {
    res.writeHead(200, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify({ ok: true, clients: wss.clients.size, hasTrack: Boolean(lastPacket) }));
    return;
  }

  if (req.method === 'POST' && req.url === '/update') {
    let body = '';
    req.on('data', (chunk) => {
      body += chunk.toString();
      if (body.length > 2_000_000) req.destroy();
    });
    req.on('end', () => {
      try {
        const packet = enrichOfflineLrc(JSON.parse(body));
        lastPacket = packet;
        broadcast(packet);
        res.writeHead(200, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ ok: true }));
      } catch {
        res.writeHead(400, { 'Content-Type': 'application/json' });
        res.end(JSON.stringify({ error: 'Invalid JSON payload' }));
      }
    });
    return;
  }

  res.writeHead(404);
  res.end();
});

const wss = new WebSocketServer({ server });

function broadcast(packet, senderWs = null) {
  const serialized = JSON.stringify(packet);
  for (const client of wss.clients) {
    if (client !== senderWs && client.readyState === WebSocket.OPEN) {
      client.send(serialized);
    }
  }
}

wss.on('connection', (ws) => {
  if (lastPacket) {
    ws.send(JSON.stringify(lastPacket));
  }

  ws.on('message', (raw) => {
    try {
      const packet = enrichOfflineLrc(JSON.parse(raw.toString()));
      lastPacket = packet;
      broadcast(packet, ws);
    } catch {
      // Ignore malformed messages
    }
  });
});

server.listen(PORT, '127.0.0.1', () => {
  console.log('[LumiLyric Bridge] Đang lắng nghe tại ws://127.0.0.1:' + PORT);
});
`;

  triggerTextDownload('lumilyric-bridge.mjs', script, 'text/javascript;charset=utf-8');
}

/**
 * 3. Browser Userscript (Tampermonkey / Violentmonkey)
 * Injects directly into YouTube, YouTube Music, SoundCloud, and Spotify Web
 * to read exact <video>/<audio> currentTime + MediaSession metadata at 250ms cadence
 * and stream to ws://127.0.0.1:8973.
 */
export function downloadBrowserUserscript() {
  const script = `// ==UserScript==
// @name         LumiLyric Media Bridge
// @namespace    https://lumilyric.local
// @version      1.0.0
// @description  Đọc trực tiếp metadata & currentTime (mili-giây) từ YouTube, YouTube Music, Spotify Web, SoundCloud gửi sang LumiLyric Local Bridge (ws://127.0.0.1:8973).
// @match        https://www.youtube.com/*
// @match        https://music.youtube.com/*
// @match        https://open.spotify.com/*
// @match        https://soundcloud.com/*
// @grant        none
// ==/UserScript==

(function () {
  'use strict';

  const BRIDGE_URL = 'ws://127.0.0.1:8973';
  let ws = null;
  let reconnectTimer = null;

  function connect() {
    if (ws && (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING)) return;
    try {
      ws = new WebSocket(BRIDGE_URL);
      ws.onclose = () => {
        ws = null;
        clearTimeout(reconnectTimer);
        reconnectTimer = setTimeout(connect, 2500);
      };
      ws.onerror = () => {};
    } catch {
      reconnectTimer = setTimeout(connect, 3000);
    }
  }

  function readActiveMedia() {
    const mediaEl = Array.from(document.querySelectorAll('video, audio')).find(
      (el) => Number.isFinite(el.duration) && el.duration > 5
    );
    const meta = navigator.mediaSession && navigator.mediaSession.metadata;

    let title = (meta && meta.title) || document.title.replace(/\\s*-\\s*(YouTube|YouTube Music|Spotify).*$/i, '').trim();
    let artist = (meta && meta.artist) || '';
    let album = (meta && meta.album) || '';
    let thumbnail =
      meta && Array.isArray(meta.artwork) && meta.artwork.length > 0
        ? meta.artwork[meta.artwork.length - 1].src
        : '';

    const position = mediaEl ? mediaEl.currentTime : 0;
    const duration = mediaEl ? mediaEl.duration : 0;
    const state = mediaEl ? (mediaEl.paused ? 'paused' : 'playing') : 'stopped';

    if (!title || duration <= 0) return null;

    return {
      title,
      artist,
      album,
      position,
      duration,
      state,
      thumbnail,
    };
  }

  connect();

  setInterval(() => {
    if (!ws || ws.readyState !== WebSocket.OPEN) return;
    const payload = readActiveMedia();
    if (payload) {
      ws.send(JSON.stringify(payload));
    }
  }, 250);
})();
`;

  triggerTextDownload('lumilyric-browser.user.js', script, 'text/javascript;charset=utf-8');
}
