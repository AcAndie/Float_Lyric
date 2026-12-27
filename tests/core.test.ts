import test from 'node:test';
import assert from 'node:assert/strict';
import {
  extractLrcOffsetMs,
  hasEnhancedWordTimestamps,
  parseLrcToBubbles,
  splitLineIntoWords,
} from '../src/utils/lrcParser.ts';
import { cleanMediaMetadata, pickBestCandidate } from '../src/services/lyricsMatcher.ts';
import { InterpolatedMediaClock, normalizeBridgePayload } from '../src/services/wallpaperEngineBridge.ts';
import type { LrclibResult } from '../src/types/lyrics.ts';

test('lrcParser applies [offset:±ms] header tag', () => {
  const lrc = `
[offset:+500]
[00:10.00] Hello world
`;
  assert.equal(extractLrcOffsetMs(lrc), 500);
  const bubbles = parseLrcToBubbles(lrc, 30);
  assert.equal(bubbles.length, 2);
  // +500ms shifts lyrics 0.5s earlier: 10.0 - 0.5 = 9.5s
  assert.ok(Math.abs(bubbles[0].startTime - 9.5) < 0.01);
});

test('lrcParser parses Enhanced LRC word timestamps accurately', () => {
  const lrc = '[00:01.00] <00:01.00> Đêm <00:01.65> buông <00:02.25> nhẹ';
  assert.equal(hasEnhancedWordTimestamps(lrc), true);
  const bubbles = parseLrcToBubbles(lrc, 20);
  assert.deepEqual(
    bubbles.map((b) => b.text),
    ['Đêm', 'buông', 'nhẹ'],
  );
  assert.ok(Math.abs(bubbles[1].startTime - 1.65) < 0.001);
});

test('lrcParser segments CJK text into multiple words instead of one block', () => {
  const words = splitLineIntoWords('夜に駆ける夢を見ていた');
  assert.ok(words.length >= 3, `Expected >=3 CJK words, got ${words.length}: ${words.join('|')}`);
});

test('lrcParser merges bilingual duplicate-timestamp lines cleanly', () => {
  const lrc = `
[00:10.00] Hello my friend
[00:10.00] Xin chào bạn tôi
[00:14.00] Next line
`;
  const bubbles = parseLrcToBubbles(lrc, 30);
  const firstLineWords = bubbles.filter((b) => b.lineIndex === 0);
  assert.deepEqual(
    firstLineWords.map((b) => b.text),
    ['Hello', 'my', 'friend'],
  );
  assert.equal(firstLineWords[0].secondaryText, 'Xin chào bạn tôi');
});

test('lyricsMatcher strips noisy suffixes and penalizes Remix/Karaoke mismatches', () => {
  const cleaned = cleanMediaMetadata('Sơn Tùng M-TP - Nơi Này Có Anh (Official MV) [4K]', 'YouTube');
  assert.equal(cleaned.artist, 'Sơn Tùng M-TP');
  assert.equal(cleaned.title, 'Nơi Này Có Anh');

  const candidates: LrclibResult[] = [
    {
      id: 1,
      trackName: 'Nơi Này Có Anh (Slowed + Reverb Remix)',
      artistName: 'Sơn Tùng M-TP',
      albumName: '',
      duration: 260,
      instrumental: false,
      syncedLyrics: '[00:01.00] remix',
      plainLyrics: null,
    },
    {
      id: 2,
      trackName: 'Nơi Này Có Anh',
      artistName: 'Sơn Tùng M-TP',
      albumName: 'm-tp M-TP',
      duration: 261,
      instrumental: false,
      syncedLyrics: '[00:01.00] original',
      plainLyrics: null,
    },
  ];

  const { best } = pickBestCandidate(candidates, 'Nơi Này Có Anh', 'Sơn Tùng M-TP', 260);
  assert.equal(best?.id, 2);
});

test('InterpolatedMediaClock extrapolates SMTC LastUpdatedTime lag and freezes on pause', () => {
  const clock = new InterpolatedMediaClock();
  clock.setDuration(200);
  clock.reset(10, true, 1000);

  // OS recorded position=12.0s exactly 0.8s ago -> true current position should be 12.8s
  clock.syncPosition(12.0, true, 2000, 1_700_000_000_000, 1_700_000_000_800);
  const tNow = clock.getCurrentTime(2000);
  assert.ok(Math.abs(tNow - 12.8) < 0.01, `Expected ~12.8s, got ${tNow}`);

  // 0.5s later -> 13.3s
  assert.ok(Math.abs(clock.getCurrentTime(2500) - 13.3) < 0.01);

  // Freeze on pause
  clock.setPlaybackState('paused', 2500);
  assert.ok(Math.abs(clock.getCurrentTime(5500) - 13.3) < 0.01);
});

test('normalizeBridgePayload handles millisecond fields and boolean isPlaying', () => {
  const pkt = normalizeBridgePayload({
    trackName: 'Lạc Trôi',
    artistName: 'Sơn Tùng M-TP',
    progress_ms: 42500,
    duration_ms: 233000,
    isPlaying: true,
  });
  assert.ok(pkt);
  assert.equal(pkt.title, 'Lạc Trôi');
  assert.equal(pkt.position, 42.5);
  assert.equal(pkt.duration, 233);
  assert.equal(pkt.state, 'playing');
});
