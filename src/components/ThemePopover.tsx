import React from 'react';
import { AURORA_PALETTES, AuroraThemeId, WallpaperSettings } from '../types/lyrics';
import { RotateCcw } from 'lucide-react';

interface ThemePopoverProps {
  open: boolean;
  settings: WallpaperSettings;
  onChange: (next: WallpaperSettings) => void;
  onReset: () => void;
}

export const ThemePopover: React.FC<ThemePopoverProps> = ({
  open,
  settings,
  onChange,
  onReset,
}) => {
  if (!open) return null;

  const themes = Object.values(AURORA_PALETTES);

  return (
    <div
      role="dialog"
      aria-label="Tùy chỉnh hình nền cực quang"
      className="absolute bottom-full right-0 mb-3 w-[320px] rounded-2xl border border-white/14 bg-[#060C1B]/92 p-5 text-slate-100 shadow-2xl backdrop-blur-2xl"
    >
      <div className="flex items-center justify-between">
        <h3 className="font-[family-name:var(--font-display)] text-sm font-semibold text-white">
          Tùy chỉnh chữ & ánh sáng
        </h3>
        <button
          type="button"
          onClick={onReset}
          className="flex items-center gap-1 rounded-lg px-2 py-1 text-xs text-slate-400 transition-colors hover:bg-white/10 hover:text-white"
        >
          <RotateCcw className="h-3 w-3" />
          <span>Mặc định</span>
        </button>
      </div>

      {/* Light Glow Palette Picker */}
      <div className="mt-4 space-y-2">
        <p className="text-xs font-medium text-slate-400">Sắc ánh sáng dẫn nhịp</p>
        <div className="grid grid-cols-1 gap-2">
          {themes.map((t) => {
            const active = settings.theme === t.id;
            return (
              <button
                key={t.id}
                type="button"
                onClick={() => onChange({ ...settings, theme: t.id as AuroraThemeId })}
                className={`flex items-center gap-3 rounded-xl border px-3 py-2.5 text-left transition-all ${
                  active
                    ? 'border-teal-400/50 bg-white/[0.09]'
                    : 'border-white/10 bg-white/[0.03] hover:bg-white/[0.06]'
                }`}
              >
                <span
                  aria-hidden="true"
                  className="h-7 w-7 shrink-0 rounded-full border border-white/20"
                  style={{
                    background: `radial-gradient(circle at 30% 30%, ${t.orbCore}, ${t.accentHex} 55%, ${t.bgBottom})`,
                  }}
                />
                <div className="min-w-0">
                  <p className="truncate text-xs font-semibold text-white">{t.name}</p>
                  <p className="truncate text-[11px] text-slate-400">{t.description}</p>
                </div>
              </button>
            );
          })}
        </div>
      </div>

      {/* Motion & Visual Sliders */}
      <div className="mt-4 space-y-3.5 border-t border-white/10 pt-4">
        <div className="space-y-1.5">
          <div className="flex items-center justify-between text-xs">
            <span className="text-slate-300">Tốc độ bay ra xa</span>
            <span className="font-[family-name:var(--font-mono)] text-slate-400 tabular-nums">
              {settings.floatSpeed.toFixed(1)}x
            </span>
          </div>
          <input
            type="range"
            min={0.6}
            max={1.5}
            step={0.1}
            value={settings.floatSpeed}
            onChange={(e) => onChange({ ...settings, floatSpeed: parseFloat(e.target.value) })}
            className="aurora-range w-full"
          />
        </div>

        <div className="space-y-1.5">
          <div className="flex items-center justify-between text-xs">
            <span className="text-slate-300">Độ rực đốm sáng</span>
            <span className="font-[family-name:var(--font-mono)] text-slate-400 tabular-nums">
              {Math.round(settings.orbIntensity * 100)}%
            </span>
          </div>
          <input
            type="range"
            min={0.5}
            max={1.5}
            step={0.1}
            value={settings.orbIntensity}
            onChange={(e) => onChange({ ...settings, orbIntensity: parseFloat(e.target.value) })}
            className="aurora-range w-full"
          />
        </div>

        <div className="space-y-1.5">
          <div className="flex items-center justify-between text-xs">
            <span className="text-slate-300">Cỡ chữ lời nhạc</span>
            <span className="font-[family-name:var(--font-mono)] text-slate-400 tabular-nums">
              {Math.round(settings.bubbleScale * 100)}%
            </span>
          </div>
          <input
            type="range"
            min={0.85}
            max={1.25}
            step={0.05}
            value={settings.bubbleScale}
            onChange={(e) => onChange({ ...settings, bubbleScale: parseFloat(e.target.value) })}
            className="aurora-range w-full"
          />
        </div>

        <label className="flex cursor-pointer items-center justify-between pt-1 text-xs text-slate-300">
          <span>Tự ẩn thanh điều khiển (Zen)</span>
          <input
            type="checkbox"
            checked={settings.autoHideHud}
            onChange={(e) => onChange({ ...settings, autoHideHud: e.target.checked })}
            className="h-4 w-4 accent-teal-400"
          />
        </label>
      </div>
    </div>
  );
};
