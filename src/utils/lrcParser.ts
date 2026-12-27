import { LyricBubble } from '../types/lyrics';

interface ParsedLrcLine {
  time: number;
  rawText: string;
  secondaryText?: string;
}

const LANE_PATTERN = [-0.52, 0.42, -0.18, 0.58, -0.46, 0.14, -0.6, 0.48, -0.08, 0.34];
const CJK_OR_THAI_REGEX = /[\u3040-\u30ff\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff\uac00-\ud7af\u0e00-\u0e7f]/;

// Cache Intl.Segmenter once to avoid allocating on every line
const wordSegmenter: Intl.Segmenter | null =
  typeof Intl !== 'undefined' && typeof Intl.Segmenter === 'function'
    ? new Intl.Segmenter(undefined, { granularity: 'word' })
    : null;

export function pickLaneForIndex(index: number): number {
  const base = LANE_PATTERN[index % LANE_PATTERN.length];
  const jitter = Math.sin(index * 2.37) * 0.08;
  return Math.max(-0.72, Math.min(0.72, base + jitter));
}

function parseTimestampToSec(minsStr: string, secsStr: string, fracStr = '0'): number {
  const minutes = parseInt(minsStr, 10);
  const seconds = parseInt(secsStr, 10);
  const fraction =
    fracStr.length === 1
      ? parseInt(fracStr, 10) / 10
      : fracStr.length === 2
        ? parseInt(fracStr, 10) / 100
        : parseInt(fracStr, 10) / 1000;
  return minutes * 60 + seconds + fraction;
}

/**
 * Checks whether an LRC string contains Enhanced LRC inline word timestamps (<mm:ss.xx>).
 */
export function hasEnhancedWordTimestamps(lrcText: string): boolean {
  return /<\d{1,3}:\d{2}(?:\.\d{1,3})?>/.test(lrcText);
}

/**
 * Extracts LRC `[offset:±ms]` header tag (in milliseconds).
 * Per LRC spec, positive offset shifts lyrics earlier (subtracted from timestamps).
 */
export function extractLrcOffsetMs(lrcText: string): number {
  const match = lrcText.match(/^\s*\[offset:\s*([+-]?\d+)\s*\]/im);
  if (!match) return 0;
  const parsed = parseInt(match[1], 10);
  return Number.isFinite(parsed) ? parsed : 0;
}

/**
 * Splits any lyric line cleanly into individual words, supporting Latin/Vietnamese
 * as well as CJK (Japanese/Chinese/Korean) and Thai via Intl.Segmenter.
 */
export function splitLineIntoWords(line: string): string[] {
  const cleaned = line
    .replace(/<\d{1,3}:\d{2}(?:\.\d{1,3})?>/g, ' ')
    .replace(/[♪♫•]/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();

  if (!cleaned) return [];

  if (CJK_OR_THAI_REGEX.test(cleaned) && wordSegmenter) {
    const tokens: string[] = [];
    for (const seg of wordSegmenter.segment(cleaned)) {
      const piece = seg.segment.trim();
      if (!piece) continue;
      if (seg.isWordLike) {
        tokens.push(piece);
      } else if (tokens.length > 0 && /^[,;.!?，。！？、…]+$/.test(piece)) {
        // Attach trailing punctuation to previous token cleanly
        tokens[tokens.length - 1] += piece;
      }
    }
    if (tokens.length > 0) return tokens;
  }

  return cleaned
    .split(/\s+/)
    .map((w) => w.replace(/^["'“”‘’(\[]+|["'“”‘’)\]]+$/g, '').trim())
    .filter((w) => w.length > 0 && !/^[-–—/]+$/.test(w));
}

/** Kept as alias for callers expecting word segmentation */
export const splitLineIntoPhrases = splitLineIntoWords;

/**
 * Parses an Enhanced LRC line (`<01:12.45> Câu <01:12.90> hát ...`) into individual word timings.
 */
function parseEnhancedWordItems(
  rawLineText: string,
  lineEndTime: number,
  offsetSec: number,
): Array<{ text: string; startTime: number; endTime: number }> {
  const wordRegex = /<(\d{1,3}):(\d{2})(?:\.(\d{1,3}))?>\s*([^<]+)/g;
  const rawSegments: Array<{ startTime: number; text: string }> = [];

  for (const match of rawLineText.matchAll(wordRegex)) {
    const t = Math.max(0, parseTimestampToSec(match[1], match[2], match[3] || '0') - offsetSec);
    const seg = match[4].replace(/\s+/g, ' ').trim();
    if (!seg) continue;
    rawSegments.push({ startTime: t, text: seg });
  }

  if (rawSegments.length === 0) return [];

  const result: Array<{ text: string; startTime: number; endTime: number }> = [];

  for (let i = 0; i < rawSegments.length; i++) {
    const seg = rawSegments[i];
    const nextStart = rawSegments[i + 1]?.startTime;
    const segEnd = nextStart
      ? Math.max(seg.startTime + 0.14, nextStart)
      : Math.max(seg.startTime + 0.45, lineEndTime);

    const subWords = splitLineIntoWords(seg.text);
    if (subWords.length <= 1) {
      if (subWords[0]) {
        result.push({ text: subWords[0], startTime: seg.startTime, endTime: segEnd });
      }
      continue;
    }

    const weights = subWords.map((w) => Math.max(2, w.length + 1));
    const totalW = weights.reduce((a, b) => a + b, 0);
    const span = segEnd - seg.startTime;
    let cursor = seg.startTime;

    subWords.forEach((w, idx) => {
      const dur = Math.max(0.12, (weights[idx] / totalW) * span);
      result.push({ text: w, startTime: cursor, endTime: cursor + dur });
      cursor += dur;
    });
  }

  return result;
}

/**
 * Parses both Enhanced LRC (`<mm:ss.xx>`) and standard LRC (`[mm:ss.xx]`)
 * into INDIVIDUAL WORD LyricBubbles for kinetic bursting lyrics.
 * - Applies `[offset:±ms]` header tag automatically
 * - Merges duplicate-timestamp bilingual/translation lines cleanly (prevents colliding bursts)
 * - Supports CJK/Thai/Vietnamese word segmentation
 */
export function parseLrcToBubbles(lrcText: string, totalDurationHint?: number): LyricBubble[] {
  const offsetSec = extractLrcOffsetMs(lrcText) / 1000;
  const lines = lrcText.split(/\r?\n/);
  const rawParsed: ParsedLrcLine[] = [];
  const lineTimeRegex = /\[(\d{1,3}):(\d{2})(?:\.(\d{1,3}))?\]/g;

  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    if (!trimmed) continue;
    if (/^\[(ar|ti|al|by|offset|re|ve|length):/i.test(trimmed)) continue;

    const matches = [...trimmed.matchAll(lineTimeRegex)];
    if (matches.length === 0) continue;

    const text = trimmed.replace(lineTimeRegex, '').trim();
    if (!text) continue;

    for (const m of matches) {
      const adjustedTime = Math.max(0, parseTimestampToSec(m[1], m[2], m[3] || '0') - offsetSec);
      rawParsed.push({
        time: adjustedTime,
        rawText: text,
      });
    }
  }

  rawParsed.sort((a, b) => a.time - b.time);

  // Merge lines sharing essentially the same timestamp (< 50ms) so bilingual translations don't burst on top of primary lyrics
  const parsed: ParsedLrcLine[] = [];
  for (const item of rawParsed) {
    const prev = parsed[parsed.length - 1];
    if (prev && Math.abs(item.time - prev.time) < 0.05) {
      if (!prev.secondaryText && item.rawText !== prev.rawText) {
        prev.secondaryText = item.rawText.replace(/<\d{1,3}:\d{2}(?:\.\d{1,3})?>/g, '').trim();
      }
      continue;
    }
    parsed.push(item);
  }

  const wordItems: LyricBubble[] = [];
  let globalIndex = 0;

  for (let i = 0; i < parsed.length; i++) {
    const current = parsed[i];
    const next = parsed[i + 1];
    const rawGap = next
      ? Math.max(0.35, next.time - current.time)
      : Math.max(2.4, Math.min((totalDurationHint || current.time + 4.5) - current.time, 6.0));
    const lineVocalSpan = Math.max(0.65, Math.min(rawGap * 0.92, 5.6));
    const lineEndTime = current.time + lineVocalSpan;

    // 1. Enhanced LRC exact word-by-word branch
    if (hasEnhancedWordTimestamps(current.rawText)) {
      const exactWords = parseEnhancedWordItems(current.rawText, lineEndTime, offsetSec);
      if (exactWords.length > 0) {
        exactWords.forEach((w, wIdx) => {
          wordItems.push({
            id: `ew-${i}-${wIdx}-${globalIndex}`,
            text: w.text,
            startTime: w.startTime,
            endTime: w.endTime,
            lane: pickLaneForIndex(globalIndex),
            lineIndex: i,
            phraseIndexInLine: wIdx,
            secondaryText: wIdx === 0 ? current.secondaryText : undefined,
          });
          globalIndex++;
        });
        continue;
      }
    }

    // 2. Standard LRC branch -> split into individual words with organic syllable/punctuation pacing
    const words = splitLineIntoWords(current.rawText);
    if (words.length === 0) continue;

    const weights = words.map((w) => {
      const pauseBonus = /[,;.!?—–，。！？]$/.test(w) ? 2.4 : 0;
      return Math.max(2.2, w.length * 0.85 + 1.5 + pauseBonus);
    });
    const totalWeight = weights.reduce((acc, w) => acc + w, 0);

    let cursorTime = current.time;
    for (let wIdx = 0; wIdx < words.length; wIdx++) {
      const share = (weights[wIdx] / totalWeight) * lineVocalSpan;
      const startTime = cursorTime;
      const endTime = cursorTime + Math.max(0.18, share);
      cursorTime = endTime;

      wordItems.push({
        id: `w-${i}-${wIdx}-${globalIndex}`,
        text: words[wIdx],
        startTime,
        endTime,
        lane: pickLaneForIndex(globalIndex),
        lineIndex: i,
        phraseIndexInLine: wIdx,
        secondaryText: wIdx === 0 ? current.secondaryText : undefined,
      });
      globalIndex++;
    }
  }

  return wordItems;
}

/**
 * Fallback parser for plain (unsynced) lyrics: splits into individual words across track duration.
 */
export function parsePlainLyricsToBubbles(plainText: string, duration = 180): LyricBubble[] {
  const lines = plainText
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l.length > 0 && !/^\[.*\]$/.test(l));

  if (lines.length === 0) return [];

  const allWords: Array<{ text: string; lineIndex: number; wordIndex: number }> = [];
  lines.forEach((line, lineIndex) => {
    const words = splitLineIntoWords(line);
    words.forEach((text, wordIndex) => {
      allWords.push({ text, lineIndex, wordIndex });
    });
  });

  if (allWords.length === 0) return [];

  const introPad = Math.min(5, duration * 0.04);
  const outroPad = Math.min(5, duration * 0.04);
  const activeSpan = Math.max(20, duration - introPad - outroPad);

  const weights = allWords.map((w) =>
    Math.max(2.5, w.text.length + 1.5 + (/[,;.!?，。！？]$/.test(w.text) ? 2 : 0)),
  );
  const totalWeight = weights.reduce((a, b) => a + b, 0);

  let cursor = introPad;
  return allWords.map((item, idx) => {
    const segDuration = Math.max(0.2, (weights[idx] / totalWeight) * activeSpan);
    const startTime = cursor;
    const endTime = cursor + segDuration;
    cursor = endTime;
    return {
      id: `pw-${idx}`,
      text: item.text,
      startTime,
      endTime,
      lane: pickLaneForIndex(idx),
      lineIndex: item.lineIndex,
      phraseIndexInLine: item.wordIndex,
    };
  });
}

export function formatTime(seconds: number): string {
  if (!Number.isFinite(seconds) || seconds < 0) return '0:00';
  const mins = Math.floor(seconds / 60);
  const secs = Math.floor(seconds % 60);
  return `${mins}:${secs.toString().padStart(2, '0')}`;
}
