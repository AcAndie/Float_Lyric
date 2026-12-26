import React, { useEffect, useRef } from 'react';
import { AURORA_PALETTES, AudioReactivityFrame, AuroraThemeId } from '../types/lyrics';

interface AuroraCanvasProps {
  theme: AuroraThemeId;
  audioFrameRef: React.MutableRefObject<AudioReactivityFrame>;
  orbIntensity: number;
}

interface StarParticle {
  x: number;
  y: number;
  r: number;
  phase: number;
  speed: number;
}

interface FloatingMote {
  x: number;
  y: number;
  radius: number;
  vy: number;
  vx: number;
  alpha: number;
  tintIdx: number;
}

export const AuroraCanvas: React.FC<AuroraCanvasProps> = ({ theme, audioFrameRef, orbIntensity }) => {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const themeRef = useRef(theme);
  const intensityRef = useRef(orbIntensity);

  useEffect(() => {
    themeRef.current = theme;
  }, [theme]);

  useEffect(() => {
    intensityRef.current = orbIntensity;
  }, [orbIntensity]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext('2d', { alpha: false });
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

    // Subtle distant stars
    const stars: StarParticle[] = Array.from({ length: 78 }, () => ({
      x: Math.random(),
      y: Math.random() * 0.72,
      r: 0.6 + Math.random() * 1.4,
      phase: Math.random() * Math.PI * 2,
      speed: 0.4 + Math.random() * 1.2,
    }));

    // Floating translucent light motes drifting upward from bottom
    const motes: FloatingMote[] = Array.from({ length: 42 }, () => ({
      x: Math.random() * width,
      y: Math.random() * height,
      radius: 1.5 + Math.random() * 3.8,
      vy: 14 + Math.random() * 28,
      vx: (Math.random() - 0.5) * 14,
      alpha: 0.08 + Math.random() * 0.28,
      tintIdx: Math.floor(Math.random() * 3),
    }));

    let rafId = 0;
    let lastTime = performance.now();
    let elapsed = 0;

    const render = (now: number) => {
      const dt = Math.min(0.05, (now - lastTime) / 1000);
      lastTime = now;

      const audio = audioFrameRef.current;
      const palette = AURORA_PALETTES[themeRef.current];
      const energyBoost = audio.isPlaying ? 0.35 + audio.bass * 0.95 + audio.beatPulse * 0.55 : 0.25;
      const motionMult = prefersReducedMotion ? 0.25 : 1;
      elapsed += dt * (0.45 + energyBoost * 0.65) * motionMult;

      // 1. Deep night sky gradient
      const bgGrad = ctx.createLinearGradient(0, 0, 0, height);
      bgGrad.addColorStop(0, palette.bgTop);
      bgGrad.addColorStop(0.6, palette.bgBottom);
      bgGrad.addColorStop(1, '#02050E');
      ctx.globalCompositeOperation = 'source-over';
      ctx.fillStyle = bgGrad;
      ctx.fillRect(0, 0, width, height);

      // 2. Subtle atmospheric starfield
      for (const s of stars) {
        const twinkle = 0.22 + 0.55 * (0.5 + 0.5 * Math.sin(elapsed * s.speed + s.phase));
        ctx.fillStyle = `rgba(226, 238, 255, ${(twinkle * 0.55).toFixed(3)})`;
        ctx.beginPath();
        ctx.arc(s.x * width, s.y * height, s.r, 0, Math.PI * 2);
        ctx.fill();
      }

      // 3. Layered flowing Aurora silk curtains
      ctx.save();
      ctx.globalCompositeOperation = 'screen';

      const ribbonConfigs = [
        { baseY: height * 0.32, amp: 58, freq: 0.0024, speed: 0.55, spread: height * 0.36, color: palette.ribbons[0] },
        { baseY: height * 0.48, amp: 74, freq: 0.0019, speed: -0.42, spread: height * 0.42, color: palette.ribbons[1] },
        { baseY: height * 0.62, amp: 64, freq: 0.0028, speed: 0.35, spread: height * 0.38, color: palette.ribbons[2] },
      ];

      ribbonConfigs.forEach((rc, rIdx) => {
        const audioLift =
          (rIdx === 0 ? audio.treble : rIdx === 1 ? audio.mid : audio.bass) * 70 * intensityRef.current;
        const dynamicSpread = rc.spread * (0.9 + audio.bass * 0.35 + audio.beatPulse * 0.22);

        const grad = ctx.createLinearGradient(0, rc.baseY - dynamicSpread * 0.65, 0, rc.baseY + dynamicSpread * 0.55);
        grad.addColorStop(0, 'rgba(0,0,0,0)');
        grad.addColorStop(0.35, rc.color);
        grad.addColorStop(0.65, rc.color);
        grad.addColorStop(1, 'rgba(0,0,0,0)');

        ctx.fillStyle = grad;
        ctx.beginPath();
        const stepX = Math.max(24, Math.floor(width / 36));
        const topPoints: Array<[number, number]> = [];
        const bottomPoints: Array<[number, number]> = [];

        for (let x = -stepX; x <= width + stepX; x += stepX) {
          const w1 = Math.sin(x * rc.freq + elapsed * rc.speed + rIdx * 1.9);
          const w2 = Math.cos(x * rc.freq * 1.65 - elapsed * rc.speed * 0.7 + rIdx);
          const waveY = rc.baseY + (w1 * rc.amp + w2 * (rc.amp * 0.45)) - audioLift * 0.45;
          const localThickness = dynamicSpread * (0.55 + 0.3 * Math.sin(x * 0.003 + elapsed * 0.8 + rIdx));

          topPoints.push([x, waveY - localThickness * 0.55]);
          bottomPoints.push([x, waveY + localThickness * 0.45]);
        }

        ctx.moveTo(topPoints[0][0], topPoints[0][1]);
        for (let i = 1; i < topPoints.length; i++) {
          ctx.lineTo(topPoints[i][0], topPoints[i][1]);
        }
        for (let i = bottomPoints.length - 1; i >= 0; i--) {
          ctx.lineTo(bottomPoints[i][0], bottomPoints[i][1]);
        }
        ctx.closePath();
        ctx.fill();
      });

      // Soft central breath glow reacting to bass energy
      const breathRadius = Math.max(width, height) * (0.38 + audio.bass * 0.14 + audio.beatPulse * 0.08);
      const centerGlow = ctx.createRadialGradient(
        width * 0.5,
        height * 0.52,
        10,
        width * 0.5,
        height * 0.52,
        breathRadius,
      );
      centerGlow.addColorStop(0, palette.ribbons[1].replace(/0\.\d+\)/, `${(0.16 + audio.energy * 0.18).toFixed(2)})`));
      centerGlow.addColorStop(1, 'rgba(0,0,0,0)');
      ctx.fillStyle = centerGlow;
      ctx.fillRect(0, 0, width, height);

      // 4. Rising atmospheric light motes
      const moteSpeedBoost = 1 + audio.bass * 1.2 + audio.beatPulse * 0.8;
      for (const m of motes) {
        m.y -= m.vy * dt * moteSpeedBoost * motionMult;
        m.x += (m.vx + Math.sin(elapsed + m.y * 0.01) * 10) * dt * motionMult;

        if (m.y < -20) {
          m.y = height + 20;
          m.x = Math.random() * width;
        }
        if (m.x < -20) m.x = width + 20;
        if (m.x > width + 20) m.x = -20;

        const r = m.radius * (1 + audio.beatPulse * 0.35);
        const moteGrad = ctx.createRadialGradient(m.x, m.y, 0, m.x, m.y, r * 3.2);
        const alpha = Math.min(0.65, m.alpha * (0.85 + audio.energy * 0.8) * intensityRef.current);
        moteGrad.addColorStop(0, `rgba(235, 250, 255, ${alpha.toFixed(3)})`);
        moteGrad.addColorStop(0.45, palette.ribbons[m.tintIdx]);
        moteGrad.addColorStop(1, 'rgba(0,0,0,0)');

        ctx.fillStyle = moteGrad;
        ctx.beginPath();
        ctx.arc(m.x, m.y, r * 3.2, 0, Math.PI * 2);
        ctx.fill();
      }

      ctx.restore();

      rafId = window.requestAnimationFrame(render);
    };

    rafId = window.requestAnimationFrame(render);
    return () => {
      window.cancelAnimationFrame(rafId);
      window.removeEventListener('resize', resize);
    };
  }, [audioFrameRef]);

  return (
    <canvas
      ref={canvasRef}
      aria-hidden="true"
      className="fixed inset-0 z-0 h-full w-full pointer-events-none"
    />
  );
};
