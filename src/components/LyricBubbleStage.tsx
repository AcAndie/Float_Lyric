import React, { useEffect, useMemo, useRef } from 'react';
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
  onSeekToBubble: (time: number) => void;
  isPlaying: boolean;
  trackTitle: string;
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

  // Alternate left/right organically using golden-ratio phase
  const goldenPhase = Math.sin(index * 2.3999632297);
  const laneX = Math.max(-0.85, Math.min(0.85, goldenPhase * 0.72 + (r1 - 0.5) * 0.28));

  return {
    laneX,
    focalLift: r2,
    driftSpeed: 0.78 + r3 * 0.68,
    fanDir: laneX * 0.75 + (r1 - 0.5) * 0.5,
    tiltDeg: (r2 - 0.5) * 7,
    sizeWeight: 0.94 + r3 * 0.2,
  };
}

function easeOutExpo(t: number): number {
  return t >= 1 ? 1 : 1 - Math.pow(2, -10 * t);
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
}) => {
  const orbCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const wordNodesRef = useRef<Map<string, HTMLButtonElement>>(new Map());
  const glowTextNodesRef = useRef<Map<string, HTMLSpanElement>>(new Map());

  const bubblesRef = useRef(bubbles);
  const settingsRef = useRef(settings);
  const isLiveRef = useRef(isLiveMode);
  const isPlayingRef = useRef(isPlaying);

  useEffect(() => {
    bubblesRef.current = bubbles;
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

  const palette = AURORA_PALETTES[settings.theme];

  const renderedWords = useMemo(() => {
    if (isLiveMode) return bubbles.slice(-48);
    return bubbles;
  }, [bubbles, isLiveMode]);

  const seeds = useMemo(() => {
    return renderedWords.map((_, idx) => getLaunchSeed(idx));
  }, [renderedWords]);
  const seedsRef = useRef(seeds);
  useEffect(() => {
    seedsRef.current = seeds;
  }, [seeds]);

  useEffect(() => {
    const canvas = orbCanvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    const prefersReducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    let width = window.innerWidth;
    let height = window.innerHeight;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);

    const resize = () => {
      width = window.innerWidth;
      height = window.innerHeight;
      canvas.width = Math.floor(width * dpr);
      canvas.height = Math.floor(height * dpr);
      canvas.style.width = `${width}px`;
      canvas.style.height = `${height}px`;
      ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    };
    resize();
    window.addEventListener('resize', resize);

    let rafId = 0;
    let lastFrameMs = performance.now();

    let orbX = width * 0.5;
    let orbY = height * 0.68;
    let lastActiveId: string | null = null;
    let slideFrom = { x: width * 0.5, y: height * 0.68 };
    let slideProgress = 1;

    const trail: TrailPoint[] = [];
    const sparks: BurstSpark[] = [];
    const ripples: BurstRipple[] = [];

    const triggerLaunchFx = (x: number, y: number, intensity: number) => {
      ripples.push({
        x,
        y,
        radius: 6,
        maxRadius: 42 + intensity * 22,
        alpha: 0.72,
      });

      if (!prefersReducedMotion) {
        const count = 9;
        for (let i = 0; i < count; i++) {
          const angle = -Math.PI * 0.5 + (Math.random() - 0.5) * Math.PI * 1.4;
          const speed = 38 + Math.random() * 92;
          sparks.push({
            x,
            y,
            vx: Math.cos(angle) * speed,
            vy: Math.sin(angle) * speed - 24,
            life: 0,
            maxLife: 0.45 + Math.random() * 0.45,
            size: 1.4 + Math.random() * 2.1,
          });
        }
      }
    };

    const renderFrame = (nowMs: number) => {
      const dt = Math.min(0.05, (nowMs - lastFrameMs) / 1000);
      lastFrameMs = nowMs;
      const nowSec = nowMs / 1000;

      const list = isLiveRef.current ? bubblesRef.current.slice(-48) : bubblesRef.current;
      const wordSeeds = seedsRef.current;
      const cfg = settingsRef.current;
      const live = isLiveRef.current;
      const audio = audioFrameRef.current;
      const activePalette = AURORA_PALETTES[cfg.theme];

      const effectiveTime = currentTimeRef.current + cfg.syncOffsetMs / 1000;
      const centerX = width * 0.5;
      const spreadX = Math.min(width * 0.34, 380);
      const launchStartY = height + 36;
      const baseFocalY = height * 0.64; // Foreground apex right after shooting up from bottom
      const motionMult = prefersReducedMotion ? 0.25 : 1;

      let activeIdx = -1;
      let nextIdx = -1;

      if (live) {
        if (list.length > 0) activeIdx = list.length - 1;
      } else {
        for (let i = 0; i < list.length; i++) {
          const w = list[i];
          if (effectiveTime >= w.startTime && effectiveTime < w.endTime) {
            activeIdx = i;
            nextIdx = i + 1 < list.length ? i + 1 : -1;
            break;
          }
          if (effectiveTime < w.startTime) {
            nextIdx = i;
            if (i > 0 && effectiveTime - list[i - 1].endTime < 1.6) {
              activeIdx = i - 1;
            }
            break;
          }
        }
        if (activeIdx === -1 && nextIdx === -1 && list.length > 0 && effectiveTime >= list[list.length - 1].startTime) {
          activeIdx = list.length - 1;
        }
      }

      const positions = new Map<
        string,
        { x: number; y: number; opacity: number; scale: number; rot: number; isActive: boolean }
      >();

      // Long graceful receding distance drift ("trôi dần dần dần ra xa")
      const recedeDuration = 5.2 / cfg.floatSpeed;

      for (let i = 0; i < list.length; i++) {
        const w = list[i];
        const node = wordNodesRef.current.get(w.id);
        if (!node) continue;

        const seed = wordSeeds[i] || getLaunchSeed(i);
        const launchX = centerX + seed.laneX * spreadX;
        const focalY = baseFocalY - seed.focalLift * Math.min(110, height * 0.14);

        const age = live
          ? nowSec - (w.spawnTimestamp ?? nowSec)
          : effectiveTime - w.startTime;

        const wordDur = live ? 0.48 : Math.max(0.18, w.endTime - w.startTime);

        // Hide words that haven't launched yet or have drifted completely into the distance
        if (age < -0.02 || age > wordDur + recedeDuration) {
          node.style.opacity = '0';
          node.style.pointerEvents = 'none';
          node.style.transform = 'translate3d(-9999px, -9999px, 0)';
          continue;
        }

        const safeAge = Math.max(0, age);
        const isActive = live
          ? i === activeIdx
          : i === activeIdx && effectiveTime >= w.startTime && effectiveTime <= w.endTime + 0.1;

        // 1. Snappy upward shot from bottom edge -> foreground focal zone ("bắn từ dưới lên")
        const launchSpan = Math.min(0.34, Math.max(0.18, wordDur * 0.78));
        const launchT = easeOutExpo(Math.min(1, safeAge / launchSpan));
        const shotY = launchStartY + (focalY - launchStartY) * launchT;

        // 2. Continuous perspective recession into the far upper distance ("trôi dần dần dần ra xa")
        const driftAge = Math.max(0, safeAge - launchSpan * 0.65);
        const driftNorm = Math.min(1, driftAge / recedeDuration);

        // Decelerating rise as perspective depth z increases (moves quickly near foreground, slows in far distance)
        const depthZ = driftAge * (0.95 * seed.driftSpeed * cfg.floatSpeed) * motionMult;
        const perspectiveScale = 1 / (1 + depthZ * 0.56); // 1.0 -> ~0.35 as it recedes far away
        const riseDist =
          Math.pow(driftAge, 0.78) * (155 * seed.driftSpeed * cfg.floatSpeed) * motionMult;

        // Gentle fan-out + airy horizontal sway as word floats farther away
        const fanOffset =
          Math.pow(driftAge, 0.85) * (64 * seed.fanDir * seed.driftSpeed) * motionMult;
        const sway =
          Math.sin(nowSec * (0.9 + seed.driftSpeed * 0.45) + i * 1.4) * 8 * driftNorm * motionMult;

        const x = launchX + fanOffset + sway;
        const y = shotY - riseDist;

        // Scale: crisp foreground pop on launch, then continuously shrinking as it drifts into the distance
        const launchPop = Math.sin(Math.min(1, safeAge / 0.24) * Math.PI) * 0.14;
        const activeBoost = isActive ? 0.1 + audio.beatPulse * 0.07 : 0;
        const scale =
          Math.max(0.28, (0.85 + launchT * 0.22 + launchPop + activeBoost) * perspectiveScale) *
          seed.sizeWeight *
          cfg.bubbleScale;

        // Opacity: crisp instant appearance on bottom shot, then gradual atmospheric fade into distance
        const fadeIn = Math.min(1, safeAge / 0.12);
        const distanceFade = Math.pow(1 - driftNorm, 1.45);
        const topEdgeFade = Math.max(0, Math.min(1, (y + 30) / 110));
        const opacity = isActive
          ? Math.max(0.92, fadeIn)
          : fadeIn * distanceFade * topEdgeFade * 0.86;

        const rot = seed.tiltDeg * (1 - launchT * 0.7 + driftNorm * 0.45) * motionMult;

        positions.set(w.id, { x, y, opacity, scale, rot, isActive });
      }

      // Apply GPU transforms to all visible words
      for (const [id, pos] of positions.entries()) {
        const node = wordNodesRef.current.get(id);
        if (!node) continue;

        const w = node.offsetWidth || 80;
        const h = node.offsetHeight || 42;

        node.style.opacity = pos.opacity.toFixed(3);
        node.style.pointerEvents = pos.opacity > 0.2 && !live ? 'auto' : 'none';
        node.style.transform = `translate3d(${(pos.x - w * 0.5).toFixed(1)}px, ${(pos.y - h * 0.5).toFixed(1)}px, 0) scale(${pos.scale.toFixed(3)}) rotate(${pos.rot.toFixed(2)}deg)`;
        // Closer foreground words sit naturally in front of farther receding words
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

      const activeWord = activeIdx >= 0 && activeIdx < list.length ? list[activeIdx] : null;
      const activePos = activeWord ? positions.get(activeWord.id) : undefined;

      if (activeWord && activeWord.id !== lastActiveId) {
        if (activePos) {
          slideFrom = { x: orbX, y: orbY };
          slideProgress = 0;
          triggerLaunchFx(activePos.x, activePos.y, cfg.orbIntensity);
        }
        lastActiveId = activeWord.id;
      }

      if (activePos) {
        slideProgress = Math.min(1, slideProgress + dt * 6.0);
        const easedSlide = easeOutExpo(slideProgress);
        if (slideProgress < 0.99) {
          orbX = slideFrom.x + (activePos.x - slideFrom.x) * easedSlide;
          orbY = slideFrom.y + (activePos.y - slideFrom.y) * easedSlide;
        } else {
          orbX += (activePos.x - orbX) * Math.min(1, dt * 18);
          orbY += (activePos.y - orbY) * Math.min(1, dt * 18);
        }
      } else {
        const idleX = centerX + Math.sin(nowSec * 0.9) * 44;
        const idleY = baseFocalY + Math.cos(nowSec * 1.1) * 14;
        orbX += (idleX - orbX) * Math.min(1, dt * 3);
        orbY += (idleY - orbY) * Math.min(1, dt * 3);
      }

      trail.push({ x: orbX, y: orbY, age: 0 });
      for (let i = trail.length - 1; i >= 0; i--) {
        trail[i].age += dt;
        if (trail[i].age > 0.38 || trail.length > 24) {
          trail.splice(i, 1);
        }
      }

      ctx.save();
      ctx.globalCompositeOperation = 'lighter';

      // 1. Straight luminous thread linking recent launched words as they drift away
      if (activeIdx > 0) {
        const startChain = Math.max(0, activeIdx - 3);
        for (let k = startChain; k < activeIdx; k++) {
          const pA = positions.get(list[k].id);
          const pB = positions.get(list[k + 1].id);
          if (!pA || !pB) continue;

          const recency = (k + 1 - startChain) / Math.max(1, activeIdx - startChain);
          const lineAlpha = Math.min(pA.opacity, pB.opacity) * recency * 0.42 * cfg.orbIntensity;
          if (lineAlpha <= 0.01) continue;

          const segGrad = ctx.createLinearGradient(pA.x, pA.y, pB.x, pB.y);
          segGrad.addColorStop(0, activePalette.orbGlow.replace(/0\.\d+\)/, `${(lineAlpha * 0.3).toFixed(3)})`));
          segGrad.addColorStop(1, activePalette.orbGlow.replace(/0\.\d+\)/, `${lineAlpha.toFixed(3)})`));

          ctx.strokeStyle = segGrad;
          ctx.lineWidth = k === activeIdx - 1 ? 1.8 : 1.1;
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
          const lifeRatio = Math.max(0, 1 - p1.age / 0.38);
          ctx.strokeStyle = activePalette.orbGlow.replace(
            /0\.\d+\)/,
            `${(lifeRatio * lifeRatio * 0.65 * cfg.orbIntensity).toFixed(3)})`,
          );
          ctx.lineWidth = Math.max(1, lifeRatio * 5.0 * cfg.orbIntensity);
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
        r.radius += (r.maxRadius - r.radius) * Math.min(1, dt * 6.5) + dt * 20;
        r.alpha -= dt * 1.45;
        if (r.alpha <= 0.01) {
          ripples.splice(i, 1);
          continue;
        }
        ctx.strokeStyle = activePalette.orbGlow.replace(/0\.\d+\)/, `${(r.alpha * 0.48).toFixed(3)})`);
        ctx.lineWidth = 1.3;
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
      if (activePos || isPlayingRef.current) {
        const pulse = 1 + audio.beatPulse * 0.34 + Math.sin(nowSec * 4.5) * 0.06;
        const haloR = 36 * cfg.orbIntensity * pulse;
        const orbGrad = ctx.createRadialGradient(orbX, orbY, 0, orbX, orbY, haloR);
        orbGrad.addColorStop(0, activePalette.orbCore);
        orbGrad.addColorStop(0.25, activePalette.orbGlow);
        orbGrad.addColorStop(0.6, activePalette.orbGlow.replace(/0\.\d+\)/, '0.22)'));
        orbGrad.addColorStop(1, 'rgba(0,0,0,0)');

        ctx.fillStyle = orbGrad;
        ctx.beginPath();
        ctx.arc(orbX, orbY, haloR, 0, Math.PI * 2);
        ctx.fill();

        ctx.fillStyle = '#FFFFFF';
        ctx.beginPath();
        ctx.arc(orbX, orbY, 4.2 * pulse, 0, Math.PI * 2);
        ctx.fill();
      }

      ctx.restore();

      rafId = window.requestAnimationFrame(renderFrame);
    };

    rafId = window.requestAnimationFrame(renderFrame);
    return () => {
      window.cancelAnimationFrame(rafId);
      window.removeEventListener('resize', resize);
    };
  }, [audioFrameRef, currentTimeRef]);

  return (
    <div className="fixed inset-0 z-10 overflow-hidden pointer-events-none bg-transparent">
      {/* Transparent Overlay Light Thread & Sliding Orb Canvas */}
      <canvas
        ref={orbCanvasRef}
        aria-hidden="true"
        className="pointer-events-none fixed inset-0 z-10 h-full w-full"
      />

      {/* Frameless Individual Words shooting up from bottom and drifting away into distance */}
      <div
        className="relative z-20 h-full w-full"
        aria-live="polite"
        aria-label={`Lời bài hát: ${trackTitle}`}
      >
        {renderedWords.map((word) => (
          <button
            key={word.id}
            type="button"
            ref={(el) => {
              if (el) wordNodesRef.current.set(word.id, el);
              else wordNodesRef.current.delete(word.id);
            }}
            onClick={() => {
              if (!isLiveMode) onSeekToBubble(word.startTime);
            }}
            style={{
              opacity: 0,
              transform: 'translate3d(-9999px, -9999px, 0)',
              willChange: 'transform, opacity',
            }}
            className={`group absolute top-0 left-0 border-0 bg-transparent p-0 whitespace-nowrap focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-teal-300/70 ${
              isLiveMode ? 'cursor-default' : 'cursor-pointer'
            }`}
          >
            <span className="relative inline-block font-[family-name:var(--font-display)] text-[1.85rem] sm:text-[2.45rem] md:text-[3rem] font-semibold tracking-[0.015em] leading-none">
              {/* Crisp dark shadow halo guarantees legibility overlaid over ANY light or dark screen */}
              <span
                style={{
                  textShadow:
                    '0 2px 14px rgba(0, 0, 0, 0.88), 0 0 28px rgba(0, 0, 0, 0.55)',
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
                  textShadow: `0 0 24px ${palette.accentHex}F2, 0 0 48px ${palette.accentHex}99, 0 2px 16px rgba(0, 0, 0, 0.92)`,
                }}
                className="pointer-events-none absolute inset-0 block transition-opacity duration-150"
              >
                {word.text}
              </span>
            </span>
          </button>
        ))}

        {isLiveMode && renderedWords.length === 0 && (
          <div className="pointer-events-none absolute inset-0 flex items-center justify-center px-6">
            <div className="text-center">
              <p
                style={{ textShadow: '0 2px 18px rgba(0,0,0,0.9)' }}
                className="font-[family-name:var(--font-display)] text-2xl sm:text-3xl font-medium tracking-wide text-white"
              >
                Đang lắng nghe giai điệu...
              </p>
              <p
                style={{ textShadow: '0 2px 12px rgba(0,0,0,0.85)' }}
                className="mt-2 text-sm text-slate-200/90"
              >
                Bật nhạc trên máy — từng từ hát sẽ bắn từ dưới lên rồi trôi dần ra xa
              </p>
            </div>
          </div>
        )}
      </div>
    </div>
  );
};
