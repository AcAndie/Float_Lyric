import { LyricBubble } from '../types/lyrics';

interface ParsedLrcLine {
  time: number;
  rawText: string;
}

const LANE_PATTERN = [-0.52, 0.42, -0.18, 0.58, -0.46, 0.14, -0.6, 0.48, -0.08, 0.34];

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
 * Splits any lyric line cleanly into individual words (từng từ), stripping stray music symbols.
 */
export function splitLineIntoWords(line: string): string[] {
  const cleaned = line
    .replace(/<\d{1,3}:\d{2}(?:\.\d{1,3})?>/g, ' ')
    .replace(/[♪♫•]/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();

  if (!cleaned) return [];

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
): Array<{ text: string; startTime: number; endTime: number }> {
  const wordRegex = /<(\d{1,3}):(\d{2})(?:\.(\d{1,3}))?>\s*([^<]+)/g;
  const rawSegments: Array<{ startTime: number; text: string }> = [];

  for (const match of rawLineText.matchAll(wordRegex)) {
    const t = parseTimestampToSec(match[1], match[2], match[3] || '0');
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

    // If a single <mm:ss.xx> tag wraps multiple words, subdivide proportionally by character length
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
 * directly into INDIVIDUAL WORD LyricBubbles (từng từ một) for kinetic bursting lyrics.
 */
export function parseLrcToBubbles(lrcText: string, totalDurationHint?: number): LyricBubble[] {
  const lines = lrcText.split(/\r?\n/);
  const parsed: ParsedLrcLine[] = [];
  const lineTimeRegex = /\[(\d{1,3}):(\d{2})(?:\.(\d{1,3}))?\]/g;

  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    if (!trimmed) continue;
    if (/^\[(ar|ti|al|by|offset|re|ve):/i.test(trimmed)) continue;

    const matches = [...trimmed.matchAll(lineTimeRegex)];
    if (matches.length === 0) continue;

    const text = trimmed.replace(lineTimeRegex, '').trim();
    if (!text) continue;

    for (const m of matches) {
      parsed.push({
        time: parseTimestampToSec(m[1], m[2], m[3] || '0'),
        rawText: text,
      });
    }
  }

  parsed.sort((a, b) => a.time - b.time);

  const wordItems: LyricBubble[] = [];
  let globalIndex = 0;

  for (let i = 0; i < parsed.length; i++) {
    const current = parsed[i];
    const next = parsed[i + 1];
    const rawGap = next
      ? next.time - current.time
      : Math.max(2.4, Math.min((totalDurationHint || current.time + 4.5) - current.time, 6.0));
    // Keep vocal delivery energetic and natural (don't stretch 4 words over an 8-second instrumental gap)
    const lineVocalSpan = Math.max(0.65, Math.min(rawGap * 0.92, 5.6));
    const lineEndTime = current.time + lineVocalSpan;

    // 1. Enhanced LRC exact word-by-word branch
    if (hasEnhancedWordTimestamps(current.rawText)) {
      const exactWords = parseEnhancedWordItems(current.rawText, lineEndTime);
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
      const pauseBonus = /[,;.!?—–]$/.test(w) ? 2.4 : 0;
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

  const weights = allWords.map((w) => Math.max(2.5, w.text.length + 1.5 + (/[,;.!?]$/.test(w.text) ? 2 : 0)));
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
