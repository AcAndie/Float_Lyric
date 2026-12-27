import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  AURORA_PALETTES,
  AudioReactivityFrame,
  LyricBubble,
  WallpaperSettings,
} from '../types/lyrics';

interface LyricBubbleStageProps {
  bubbles: LyricBubble[];
  isLiveMode: boolean;
  currentTimeRef: React.MutableRefObject<number>;
  audioFrameRef: React.MutableRefObject<AudioReactivityFrame>;
  settings: WallpaperSettings;
  onSeekToBubble?: (time: number) => void;
  isPlaying: boolean;
  trackTitle: string;
  interactive?: boolean;
  /** Increment to wake idle rAF loop immediately (e.g. after seek or SMTC update) */
  wakeSignal?: number;
}

interface TrailPoint {
  x: number;
  y: number;
  age: number;
}

interface BurstSpark {
  x: number;
  y: number;
  vx: number;
  vy: number;
  life: number;
  maxLife: number;
  size: number;
}

interface BurstRipple {
  x: number;
  y: number;
  radius: number;
  maxRadius: number;
  alpha: number;
}

interface LaunchSeed {
  laneX: number; // -1..1 horizontal spread across bottom launch zone
  focalLift: number; // 0..1 varied apex height when shot up from bottom
  driftSpeed: number; // 0.78..1.45 non-uniform receding speed into distance
  fanDir: number; // -1..1 gentle horizontal fan-out while drifting away
  tiltDeg: number; // subtle tilt on launch
  sizeWeight: number; // 0.94..1.14 organic scale variety
}

function hashFloat(n: number): number {
  const x = Math.sin(n * 127.1 + 311.7) * 43758.5453123;
  return x - Math.floor(x);
}

/**
 * Deterministic per-word launch seed:
 * Words shoot up from staggered bottom-zone positions so consecutive words
 * never collide, then fan gently and recede into the upper distance at varied speeds.
 */
function getLaunchSeed(index: number): LaunchSeed {
  const r1 = hashFloat(index * 1.37 + 5);
  const r2 = hashFloat(index * 2.91 + 17);
  const r3 = hashFloat(index * 4.23 + 31);

  const goldenPhase = Math.sin(index * 2.3999632297);
  const laneX = Math.max(-0.82, Math.min(0.82, goldenPhase * 0.7 + (r1 - 0.5) * 0.26));

  return {
    laneX,
    focalLift: r2,
    driftSpeed: 0.78 + r3 * 0.64,
    fanDir: laneX * 0.72 + (r1 - 0.5) * 0.45,
    tiltDeg: (r2 - 0.5) * 6.5,
    sizeWeight: 0.94 + r3 * 0.18,
  };
}

function easeOutExpo(t: number): number {
  return t >= 1 ? 1 : 1 - Math.pow(2, -10 * t);
}

/** Binary search: first index with bubble.endTime >= minTime */
function findWindowStart(list: LyricBubble[], minTime: number): number {
  let lo = 0;
  let hi = list.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (list[mid].endTime < minTime) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

/** Binary search: first index with bubble.startTime > maxTime */
function findWindowEnd(list: LyricBubble[], maxTime: number): number {
  let lo = 0;
  let hi = list.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (list[mid].startTime <= maxTime) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

export const LyricBubbleStage: React.FC<LyricBubbleStageProps> = ({
  bubbles,
  isLiveMode,
  currentTimeRef,
  audioFrameRef,
  settings,
  onSeekToBubble,
  isPlaying,
  trackTitle,
  interactive = false,
  wakeSignal = 0,
}) => {
  const containerRef = useRef<HTMLDivElement | null>(null);
  const orbCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const wordNodesRef = useRef<Map<string, HTMLButtonElement>>(new Map());
  const glowTextNodesRef = useRef<Map<string, HTMLSpanElement>>(new Map());

  const bubblesRef = useRef(bubbles);
  const settingsRef = useRef(settings);
  const isLiveRef = useRef(isLiveMode);
  const isPlayingRef = useRef(isPlaying);
  const interactiveRef = useRef(interactive);

  const [windowSlice, setWindowSlice] = useState<{ start: number; end: number }>({ start: 0, end: 32 });
  const windowSliceRef = useRef(windowSlice);
  const [containerSize, setContainerSize] = useState<{ width: number; height: number }>({
    width: typeof window !== 'undefined' ? window.innerWidth : 380,
    height: typeof window !== 'undefined' ? window.innerHeight : 240,
  });

  useEffect(() => {
    bubblesRef.current = bubbles;
    // Reset slice safely on track change
    const next = { start: 0, end: Math.min(bubbles.length, 36) };
    windowSliceRef.current = next;
    setWindowSlice(next);
  }, [bubbles]);

  useEffect(() => {
    settingsRef.current = settings;
  }, [settings]);

  useEffect(() => {
    isLiveRef.current = isLiveMode;
  }, [isLiveMode]);

  useEffect(() => {
    isPlayingRef.current = isPlaying;
  }, [isPlaying]);

  useEffect(() => {
    interactiveRef.current = interactive;
  }, [interactive]);

  const palette = AURORA_PALETTES[settings.theme];

  // Pre-compute deterministic seeds once per track
  const seeds = useMemo(() => bubbles.map((_, idx) => getLaunchSeed(idx)), [bubbles]);
  const seedsRef = useRef(seeds);
  useEffect(() => {
    seedsRef.current = seeds;
  }, [seeds]);

  // Sliding-window DOM virtualization: mount ONLY ~12-36 nearby words instead of 600+
  const visibleItems = useMemo(() => {
    if (isLiveMode) {
      const start = Math.max(0, bubbles.length - 36);
      return bubbles.slice(start).map((word, offset) => ({ word, absIndex: start + offset }));
    }
    const start = Math.max(0, Math.min(windowSlice.start, bubbles.length));
    const end = Math.max(start, Math.min(windowSlice.end, bubbles.length));
    const result: Array<{ word: LyricBubble; absIndex: number }> = [];
    for (let i = start; i < end; i++) {
      result.push({ word: bubbles[i], absIndex: i });
    }
    return result;
  }, [bubbles, isLiveMode, windowSlice]);

  const visibleItemsRef = useRef(visibleItems);
  useEffect(() => {
    visibleItemsRef.current = visibleItems;
  }, [visibleItems]);

  // Responsive font size tuned for both small corner widgets (e.g. 340x200) and larger windows
  const baseFontPx = useMemo(() => {
    const { width, height } = containerSize;
    return Math.max(15, Math.min(44, Math.min(width * 0.068, height * 0.125)));
  }, [containerSize]);

  // Wake hook exposed to effect via ref
  const wakeLoopRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    wakeLoopRef.current?.();
  }, [isPlaying, bubbles, settings, wakeSignal, containerSize]);

  useEffect(() => {
    const container = containerRef.current;
    const canvas = orbCanvasRef.current;
    if (!container || !canvas) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    const prefersReducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    let width = container.clientWidth || window.innerWidth;
    let height = container.clientHeight || window.innerHeight;
    let dpr = Math.min(window.devicePixelRatio || 1, 1.25);

    const resize = () => {
      width = Math.max(120, container.clientWidth || window.innerWidth);
      height = Math.max(90, container.clientHeight || window.innerHeight);
      dpr = Math.min(window.devicePixelRatio || 1, 1.25);
      canvas.width = Math.floor(width * dpr);
      canvas.height = Math.floor(height * dpr);
      canvas.style.width = `${width}px`;
      canvas.style.height = `${height}px`;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
      setContainerSize((prev) =>
        prev.width === width && prev.height === height ? prev : { width, height },
      );
      wakeLoopRef.current?.();
    };

    resize();
    const ro = new ResizeObserver(resize);
    ro.observe(container);

    let rafId = 0;
    let running = false;
    let lastFrameMs = performance.now();
    let idleFramesWhenPaused = 0;
    let lastWindowSyncMs = 0;

    let orbX = width * 0.5;
    let orbY = height * 0.72;
    let lastActiveId: string | null = null;
    let slideFrom = { x: width * 0.5, y: height * 0.72 };
    let slideProgress = 1;

    const trail: TrailPoint[] = [];
    const sparks: BurstSpark[] = [];
    const ripples: BurstRipple[] = [];

    const triggerLaunchFx = (x: number, y: number, intensity: number, fxScale: number) => {
      ripples.push({
        x,
        y,
        radius: 4 * fxScale,
        maxRadius: (36 + intensity * 20) * fxScale,
        alpha: 0.72,
      });

      if (!prefersReducedMotion) {
        const count = fxScale < 0.7 ? 6 : 9;
        for (let i = 0; i < count; i++) {
          const angle = -Math.PI * 0.5 + (Math.random() - 0.5) * Math.PI * 1.35;
          const speed = (32 + Math.random() * 78) * fxScale;
          sparks.push({
            x,
            y,
            vx: Math.cos(angle) * speed,
            vy: Math.sin(angle) * speed - 18 * fxScale,
            life: 0,
            maxLife: 0.42 + Math.random() * 0.4,
            size: (1.2 + Math.random() * 1.9) * Math.max(0.65, fxScale),
          });
        }
      }
    };

    const scheduleNext = () => {
      if (!running) {
        running = true;
        lastFrameMs = performance.now();
        rafId = window.requestAnimationFrame(renderFrame);
      }
    };

    wakeLoopRef.current = () => {
      idleFramesWhenPaused = 0;
      if (!document.hidden) {
        scheduleNext();
      }
    };

    const onVisibilityChange = () => {
      if (document.hidden) {
        running = false;
        if (rafId) {
          window.cancelAnimationFrame(rafId);
          rafId = 0;
        }
      } else {
        idleFramesWhenPaused = 0;
        scheduleNext();
      }
    };
    document.addEventListener('visibilitychange', onVisibilityChange);

    const renderFrame = (nowMs: number) => {
      running = false;
      if (document.hidden) return;

      const dt = Math.min(0.05, Math.max(0.001, (nowMs - lastFrameMs) / 1000));
      lastFrameMs = nowMs;
      const nowSec = nowMs / 1000;

      const allBubbles = bubblesRef.current;
      const wordSeeds = seedsRef.current;
      const cfg = settingsRef.current;
      const live = isLiveRef.current;
      const playing = isPlayingRef.current;
      const audio = audioFrameRef.current;
      const activePalette = AURORA_PALETTES[cfg.theme];
      const [orbR, orbG, orbB] = activePalette.orbRgb;

      const effectiveTime = currentTimeRef.current + cfg.syncOffsetMs / 1000;
      const recedeDuration = 4.8 / cfg.floatSpeed;

      // Update sliding DOM window cleanly at low frequency (~5Hz) using O(log N) binary search
      if (!live && allBubbles.length > 0 && nowMs - lastWindowSyncMs > 160) {
        lastWindowSyncMs = nowMs;
        const rawStart = findWindowStart(allBubbles, effectiveTime - recedeDuration - 1.2);
        const rawEnd = findWindowEnd(allBubbles, effectiveTime + 1.8);
        const nextStart = Math.max(0, rawStart - 3);
        const nextEnd = Math.min(allBubbles.length, Math.max(rawEnd + 4, nextStart + 12));
        const cur = windowSliceRef.current;
        if (Math.abs(cur.start - nextStart) >= 2 || Math.abs(cur.end - nextEnd) >= 2 || cur.end === 0) {
          const updated = { start: nextStart, end: nextEnd };
          windowSliceRef.current = updated;
          setWindowSlice(updated);
        }
      }

      const mounted = visibleItemsRef.current;

      // Proportional stage geometry so the exact same shooting-upward kinetic effect
      // fits gracefully inside a compact corner overlay (e.g. 340x200) or a large window
      const fxScale = Math.max(0.52, Math.min(1.0, Math.min(width / 560, height / 340)));
      const centerX = width * 0.5;
      const spreadX = Math.min(width * 0.28, 320);
      const launchStartY = height + Math.max(20, height * 0.12);
      const baseFocalY = height * 0.74;
      const focalLiftMax = Math.min(height * 0.13, 88);
      const risePerUnit = Math.min(height * 0.23, 155);
      const fanPerUnit = Math.min(width * 0.055, 58);
      const motionMult = prefersReducedMotion ? 0.25 : 1;

      let activeMountIdx = -1;
      let activeWord: LyricBubble | null = null;

      if (live) {
        if (mounted.length > 0) {
          activeMountIdx = mounted.length - 1;
          activeWord = mounted[activeMountIdx].word;
        }
      } else {
        for (let m = 0; m < mounted.length; m++) {
          const w = mounted[m].word;
          if (effectiveTime >= w.startTime && effectiveTime < w.endTime) {
            activeMountIdx = m;
            activeWord = w;
            break;
          }
          if (effectiveTime < w.startTime) {
            if (m > 0 && effectiveTime - mounted[m - 1].word.endTime < 1.35) {
              activeMountIdx = m - 1;
              activeWord = mounted[m - 1].word;
            }
            break;
          }
        }
        if (
          activeMountIdx === -1 &&
          mounted.length > 0 &&
          effectiveTime >= mounted[mounted.length - 1].word.startTime &&
          effectiveTime - mounted[mounted.length - 1].word.endTime < 1.8
        ) {
          activeMountIdx = mounted.length - 1;
          activeWord = mounted[activeMountIdx].word;
        }
      }

      const positions = new Map<
        string,
        { x: number; y: number; opacity: number; scale: number; rot: number; isActive: boolean }
      >();

      let anyVisibleWord = false;

      for (let m = 0; m < mounted.length; m++) {
        const { word: w, absIndex } = mounted[m];
        const node = wordNodesRef.current.get(w.id);
        if (!node) continue;

        const seed = wordSeeds[absIndex] || getLaunchSeed(absIndex);
        const launchX = centerX + seed.laneX * spreadX;
        const focalY = baseFocalY - seed.focalLift * focalLiftMax;

        const age = live
          ? nowSec - (w.spawnTimestamp ?? nowSec)
          : effectiveTime - w.startTime;

        const wordDur = live ? 0.48 : Math.max(0.18, w.endTime - w.startTime);

        if (age < -0.02 || age > wordDur + recedeDuration) {
          node.style.opacity = '0';
          node.style.pointerEvents = 'none';
          node.style.transform = 'translate3d(-9999px, -9999px, 0)';
          continue;
        }

        const safeAge = Math.max(0, age);
        const isActive = live
          ? m === activeMountIdx
          : m === activeMountIdx && effectiveTime >= w.startTime && effectiveTime <= w.endTime + 0.1;

        // 1. Snappy upward shot from bottom edge -> foreground focal zone
        const launchSpan = Math.min(0.32, Math.max(0.16, wordDur * 0.78));
        const launchT = easeOutExpo(Math.min(1, safeAge / launchSpan));
        const shotY = launchStartY + (focalY - launchStartY) * launchT;

        // 2. Continuous perspective recession into the far upper distance
        const driftAge = Math.max(0, safeAge - launchSpan * 0.65);
        const driftNorm = Math.min(1, driftAge / recedeDuration);

        const depthZ = driftAge * (0.95 * seed.driftSpeed * cfg.floatSpeed) * motionMult;
        const perspectiveScale = 1 / (1 + depthZ * 0.58);
        const riseDist =
          Math.pow(driftAge, 0.78) * (risePerUnit * seed.driftSpeed * cfg.floatSpeed) * motionMult;

        const fanOffset =
          Math.pow(driftAge, 0.85) * (fanPerUnit * seed.fanDir * seed.driftSpeed) * motionMult;
        const sway =
          Math.sin(nowSec * (0.9 + seed.driftSpeed * 0.45) + absIndex * 1.4) *
          (6.5 * fxScale) *
          driftNorm *
          motionMult;

        // Clamp horizontally inside container bounds with soft padding so words stay legible in small corners
        const padX = Math.max(36, width * 0.13);
        const x = Math.max(padX, Math.min(width - padX, launchX + fanOffset + sway));
        const y = shotY - riseDist;

        const launchPop = Math.sin(Math.min(1, safeAge / 0.22) * Math.PI) * 0.13;
        const activeBoost = isActive ? 0.1 + audio.beatPulse * 0.06 : 0;
        const scale =
          Math.max(0.3, (0.86 + launchT * 0.2 + launchPop + activeBoost) * perspectiveScale) *
          seed.sizeWeight *
          cfg.bubbleScale;

        const fadeIn = Math.min(1, safeAge / 0.11);
        const distanceFade = Math.pow(1 - driftNorm, 1.45);
        const topFadeBand = Math.max(36, height * 0.24);
        const topEdgeFade = Math.max(0, Math.min(1, (y + 10) / topFadeBand));
        const opacity = isActive
          ? Math.max(0.94, fadeIn)
          : fadeIn * distanceFade * topEdgeFade * 0.86;

        if (opacity <= 0.008) {
          node.style.opacity = '0';
          node.style.pointerEvents = 'none';
          node.style.transform = 'translate3d(-9999px, -9999px, 0)';
          continue;
        }

        anyVisibleWord = true;
        const rot = seed.tiltDeg * (1 - launchT * 0.7 + driftNorm * 0.45) * motionMult;
        positions.set(w.id, { x, y, opacity, scale, rot, isActive });
      }

      // Apply GPU transforms ONLY (ZERO offsetWidth/offsetHeight DOM reads -> zero layout thrashing!)
      const allowSeekClick = interactiveRef.current && !live && Boolean(onSeekToBubble);
      for (const [id, pos] of positions.entries()) {
        const node = wordNodesRef.current.get(id);
        if (!node) continue;

        node.style.opacity = pos.opacity.toFixed(3);
        node.style.pointerEvents = allowSeekClick && pos.opacity > 0.25 ? 'auto' : 'none';
        node.style.transform = `translate3d(${pos.x.toFixed(1)}px, ${pos.y.toFixed(1)}px, 0) translate(-50%, -50%) scale(${pos.scale.toFixed(3)}) rotate(${pos.rot.toFixed(2)}deg)`;
        node.style.zIndex = pos.isActive ? '28' : String(Math.max(10, Math.round(pos.scale * 22)));

        const glowSpan = glowTextNodesRef.current.get(id);
        if (glowSpan) {
          glowSpan.style.opacity = pos.isActive ? '1' : '0';
        }
      }

      // ================================================================
      // TRANSPARENT OVERLAY CANVAS: STRAIGHT SLIDING LIGHT & LAUNCH SPARKS
      // ================================================================
      ctx.clearRect(0, 0, width, height);

      const activePos = activeWord ? positions.get(activeWord.id) : undefined;

      if (activeWord && activeWord.id !== lastActiveId) {
        if (activePos) {
          slideFrom = { x: orbX, y: orbY };
          slideProgress = 0;
          triggerLaunchFx(activePos.x, activePos.y, cfg.orbIntensity, fxScale);
        }
        lastActiveId = activeWord.id;
      }

      if (activePos) {
        slideProgress = Math.min(1, slideProgress + dt * 6.2);
        const easedSlide = easeOutExpo(slideProgress);
        if (slideProgress < 0.99) {
          orbX = slideFrom.x + (activePos.x - slideFrom.x) * easedSlide;
          orbY = slideFrom.y + (activePos.y - slideFrom.y) * easedSlide;
        } else {
          orbX += (activePos.x - orbX) * Math.min(1, dt * 18);
          orbY += (activePos.y - orbY) * Math.min(1, dt * 18);
        }
      } else if (playing) {
        const idleX = centerX + Math.sin(nowSec * 0.9) * (30 * fxScale);
        const idleY = baseFocalY + Math.cos(nowSec * 1.1) * (10 * fxScale);
        orbX += (idleX - orbX) * Math.min(1, dt * 3);
        orbY += (idleY - orbY) * Math.min(1, dt * 3);
      }

      if (playing || activePos) {
        trail.push({ x: orbX, y: orbY, age: 0 });
      }
      for (let i = trail.length - 1; i >= 0; i--) {
        trail[i].age += dt;
        if (trail[i].age > 0.36 || trail.length > 22) {
          trail.splice(i, 1);
        }
      }

      ctx.save();
      ctx.globalCompositeOperation = 'lighter';

      // 1. Straight luminous thread linking recent launched words as they drift away
      if (activeMountIdx > 0) {
        const startChain = Math.max(0, activeMountIdx - 3);
        for (let k = startChain; k < activeMountIdx; k++) {
          const pA = positions.get(mounted[k].word.id);
          const pB = positions.get(mounted[k + 1].word.id);
          if (!pA || !pB) continue;

          const recency = (k + 1 - startChain) / Math.max(1, activeMountIdx - startChain);
          const lineAlpha = Math.min(pA.opacity, pB.opacity) * recency * 0.42 * cfg.orbIntensity;
          if (lineAlpha <= 0.01) continue;

          const segGrad = ctx.createLinearGradient(pA.x, pA.y, pB.x, pB.y);
          segGrad.addColorStop(0, `rgba(${orbR},${orbG},${orbB},${(lineAlpha * 0.3).toFixed(3)})`);
          segGrad.addColorStop(1, `rgba(${orbR},${orbG},${orbB},${lineAlpha.toFixed(3)})`);

          ctx.strokeStyle = segGrad;
          ctx.lineWidth = (k === activeMountIdx - 1 ? 1.7 : 1.0) * Math.max(0.7, fxScale);
          ctx.beginPath();
          ctx.moveTo(pA.x, pA.y);
          ctx.lineTo(pB.x, pB.y);
          ctx.stroke();
        }
      }

      // 2. Straight comet streak behind the sliding orb
      if (trail.length > 2) {
        for (let i = 1; i < trail.length; i++) {
          const p0 = trail[i - 1];
          const p1 = trail[i];
          const lifeRatio = Math.max(0, 1 - p1.age / 0.36);
          const alpha = lifeRatio * lifeRatio * 0.62 * cfg.orbIntensity;
          ctx.strokeStyle = `rgba(${orbR},${orbG},${orbB},${alpha.toFixed(3)})`;
          ctx.lineWidth = Math.max(0.9, lifeRatio * 4.4 * fxScale * cfg.orbIntensity);
          ctx.lineCap = 'round';
          ctx.beginPath();
          ctx.moveTo(p0.x, p0.y);
          ctx.lineTo(p1.x, p1.y);
          ctx.stroke();
        }
      }

      // 3. Arrival ripples
      for (let i = ripples.length - 1; i >= 0; i--) {
        const r = ripples[i];
        r.radius += (r.maxRadius - r.radius) * Math.min(1, dt * 6.5) + dt * 16 * fxScale;
        r.alpha -= dt * 1.5;
        if (r.alpha <= 0.01) {
          ripples.splice(i, 1);
          continue;
        }
        ctx.strokeStyle = `rgba(${orbR},${orbG},${orbB},${(r.alpha * 0.46).toFixed(3)})`;
        ctx.lineWidth = 1.2 * Math.max(0.75, fxScale);
        ctx.beginPath();
        ctx.arc(r.x, r.y, r.radius, 0, Math.PI * 2);
        ctx.stroke();
      }

      // 4. Launch sparks
      for (let i = sparks.length - 1; i >= 0; i--) {
        const sp = sparks[i];
        sp.life += dt;
        if (sp.life >= sp.maxLife) {
          sparks.splice(i, 1);
          continue;
        }
        sp.vx *= 0.96;
        sp.vy *= 0.96;
        sp.x += sp.vx * dt;
        sp.y += sp.vy * dt;
        const alpha = (1 - sp.life / sp.maxLife) * 0.85 * cfg.orbIntensity;
        ctx.fillStyle = `rgba(240, 253, 250, ${alpha.toFixed(3)})`;
        ctx.beginPath();
        ctx.arc(sp.x, sp.y, sp.size * (1 - (sp.life / sp.maxLife) * 0.5), 0, Math.PI * 2);
        ctx.fill();
      }

      // 5. Radiant sliding light orb
      if (activePos || playing) {
        const pulse = 1 + audio.beatPulse * 0.3 + Math.sin(nowSec * 4.5) * 0.05;
        const haloR = 32 * fxScale * cfg.orbIntensity * pulse;
        const orbGrad = ctx.createRadialGradient(orbX, orbY, 0, orbX, orbY, haloR);
        orbGrad.addColorStop(0, activePalette.orbCore);
        orbGrad.addColorStop(0.25, `rgba(${orbR},${orbG},${orbB},0.92)`);
        orbGrad.addColorStop(0.6, `rgba(${orbR},${orbG},${orbB},0.20)`);
        orbGrad.addColorStop(1, 'rgba(0,0,0,0)');

        ctx.fillStyle = orbGrad;
        ctx.beginPath();
        ctx.arc(orbX, orbY, haloR, 0, Math.PI * 2);
        ctx.fill();

        ctx.fillStyle = '#FFFFFF';
        ctx.beginPath();
        ctx.arc(orbX, orbY, 3.6 * fxScale * pulse, 0, Math.PI * 2);
        ctx.fill();
      }

      ctx.restore();

      // True Idle Sleep: stop rAF completely once paused & all particles/trails have finished fading
      const hasLiveParticles = trail.length > 0 || ripples.length > 0 || sparks.length > 0;
      if (!playing && !live && !hasLiveParticles) {
        idleFramesWhenPaused++;
        if (idleFramesWhenPaused > 8 || !anyVisibleWord) {
          return; // Goes to sleep at ~0% CPU until woken by play/seek/settings/resize
        }
      } else {
        idleFramesWhenPaused = 0;
      }

      scheduleNext();
    };

    scheduleNext();

    return () => {
      running = false;
      wakeLoopRef.current = null;
      if (rafId) window.cancelAnimationFrame(rafId);
      ro.disconnect();
      document.removeEventListener('visibilitychange', onVisibilityChange);
    };
  }, [audioFrameRef, currentTimeRef, onSeekToBubble]);

  return (
    <div
      ref={containerRef}
      className="relative h-full w-full overflow-hidden pointer-events-none bg-transparent"
    >
      {/* Transparent Overlay Light Thread & Sliding Orb Canvas */}
      <canvas
        ref={orbCanvasRef}
        aria-hidden="true"
        className="pointer-events-none absolute inset-0 z-10 h-full w-full"
      />

      {/* Frameless Individual Words shooting up from bottom and receding into distance */}
      <div
        className="relative z-20 h-full w-full"
        aria-live="polite"
        aria-label={`Lời bài hát: ${trackTitle}`}
      >
        {visibleItems.map(({ word }) => (
          <button
            key={word.id}
            type="button"
            ref={(el) => {
              if (el) wordNodesRef.current.set(word.id, el);
              else wordNodesRef.current.delete(word.id);
            }}
            onClick={() => {
              if (interactive && !isLiveMode && onSeekToBubble) {
                onSeekToBubble(word.startTime);
              }
            }}
            style={{
              opacity: 0,
              transform: 'translate3d(-9999px, -9999px, 0)',
              willChange: 'transform, opacity',
              fontSize: `${baseFontPx}px`,
            }}
            className={`group absolute top-0 left-0 border-0 bg-transparent p-0 whitespace-nowrap focus-visible:outline-none ${
              interactive && !isLiveMode ? 'cursor-pointer' : 'cursor-default'
            }`}
          >
            <span className="relative inline-block font-[family-name:var(--font-display)] font-semibold tracking-[0.015em] leading-none">
              <span
                style={{
                  textShadow:
                    '0 2px 10px rgba(0, 0, 0, 0.92), 0 0 20px rgba(0, 0, 0, 0.62)',
                }}
                className="block text-white/90 transition-colors duration-200 group-hover:text-white"
              >
                {word.text}
              </span>
              <span
                ref={(el) => {
                  if (el) glowTextNodesRef.current.set(word.id, el);
                  else glowTextNodesRef.current.delete(word.id);
                }}
                aria-hidden="true"
                style={{
                  opacity: 0,
                  color: '#FFFFFF',
                  textShadow: `0 0 18px ${palette.accentHex}F2, 0 0 36px ${palette.accentHex}99, 0 2px 12px rgba(0, 0, 0, 0.94)`,
                }}
                className="pointer-events-none absolute inset-0 block transition-opacity duration-150"
              >
                {word.text}
              </span>
            </span>
          </button>
        ))}
      </div>
    </div>
  );
};
