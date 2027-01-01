pub mod karaoke;
pub mod kinetic;
pub mod scroll;
pub mod text_cache;

use crate::config::{AppConfig, DisplayMode, ThemePalette};
use crate::logger;
use crate::lrc::{LyricWordBubble, SyncedLine};
use kinetic::KineticState;
use scroll::ScrollState;
use std::time::{Duration, Instant};
use text_cache::{TextLayoutCache, TextStyleKind};
use windows::core::Interface;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND};

const D2DERR_TARGET_NOT_SET: windows::core::HRESULT =
    windows::core::HRESULT(0x8899_0025_u32 as i32);
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
    D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory, ID2D1Factory1,
    ID2D1RadialGradientBrush, ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle,
    D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
    D2D1_CAP_STYLE_ROUND, D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2, D2D1_PRIMITIVE_BLEND_SOURCE_OVER,
    D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_0,
    D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_SINGLETHREADED, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIDevice3, IDXGIFactory2, IDXGISurface, IDXGISwapChain1,
    DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
    DXGI_ERROR_DRIVER_INTERNAL_ERROR, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};

/// Hard cap on Direct2D's internal texture / glyph-atlas cache (6 MB) so continuously scaling
/// kinetic lyrics never balloon System RAM on integrated GPUs.
const MAX_D2D_TEXTURE_MEMORY_BYTES: u64 = 6 * 1024 * 1024;

use crate::prosody::ProsodySnapshot;
fn smooth_prosody_step(a: ProsodySnapshot, b: ProsodySnapshot, dt: f32) -> ProsodySnapshot {
    let alpha = 1. - (-22. * dt.clamp(0.001, 0.05)).exp();
    let mix = |x: f32, y: f32| x + (y - x) * alpha;
    ProsodySnapshot {
        speech_energy: mix(a.speech_energy, b.speech_energy),
        stress: mix(a.stress, b.stress),
        pitch_rel: mix(a.pitch_rel, b.pitch_rel),
        onset_pulse: mix(a.onset_pulse, b.onset_pulse),
    }
}
pub(super) fn hold_glow(p: ProsodySnapshot, dur: f32, frac: f32) -> f32 {
    ((dur - 0.45) / 0.85).clamp(0., 1.) * ((frac - 0.15) / 0.35).clamp(0., 1.) * p.speech_energy
}
pub struct RenderSnapshot<'a> {
    pub bubbles: &'a [LyricWordBubble],
    pub lines: &'a [SyncedLine],
    pub is_live_wall_mode: bool,
    pub track_title: &'a str,
    pub track_artist: &'a str,
    pub source_badge: &'a str,
    pub status_hint: &'a str,
    pub toast_text: &'a str,
    pub effective_time: f64,
    pub now_sec: f64,
    pub dt: f32,
    pub is_playing: bool,
    pub paused_fade_alpha: f32,
    pub paused_fade_target: f32,
    /// Smooth 0.16..1.0 dim factor when cursor hovers over a locked click-through overlay
    pub hover_dim_alpha: f32,
    pub hover_dim_target: f32,
    pub prosody: ProsodySnapshot,
    pub prosody_active: bool,
    pub cfg: &'a AppConfig,
}

pub(crate) fn is_alpha_fading(current: f32, target: f32) -> bool {
    (current - target).abs() > 0.005
}

pub(crate) fn identity_matrix() -> Matrix3x2 {
    Matrix3x2 {
        M11: 1.0,
        M12: 0.0,
        M21: 0.0,
        M22: 1.0,
        M31: 0.0,
        M32: 0.0,
    }
}

/// Combined Direct2D transform: center(-cx, -cy) -> scale(s) -> rotate(deg) -> translate(tx, ty)
pub(crate) fn word_transform(cx: f32, cy: f32, scale: f32, deg: f32, tx: f32, ty: f32) -> Matrix3x2 {
    let rad = deg.to_radians();
    let c = rad.cos() * scale;
    let s = rad.sin() * scale;
    Matrix3x2 {
        M11: c,
        M12: s,
        M21: -s,
        M22: c,
        M31: tx - cx * c + cy * s,
        M32: ty - cx * s - cy * c,
    }
}

pub(crate) fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

pub(crate) fn find_active_line_idx(lines: &[SyncedLine], t: f64) -> Option<usize> {
    if lines.is_empty() {
        return None;
    }
    let next = lines.partition_point(|l| l.start_time <= t);
    if next == 0 {
        Some(0)
    } else {
        Some(next - 1)
    }
}

/// Returns `Some(remaining_sec)` if playback is inside a >7s silent/instrumental gap before the next line.
pub(crate) fn instrumental_break_remaining(lines: &[SyncedLine], t: f64) -> Option<f64> {
    if lines.is_empty() {
        return None;
    }
    let next_idx = lines.partition_point(|l| l.start_time <= t);
    if next_idx == 0 {
        let gap = lines[0].start_time - t;
        if gap > 2.5 {
            return Some(gap);
        }
        return None;
    }
    let prev = &lines[next_idx - 1];
    if let Some(next) = lines.get(next_idx) {
        let total_gap = next.start_time - prev.end_time;
        if total_gap > 7.0 && t > prev.end_time + 1.0 && t < next.start_time - 0.5 {
            return Some(next.start_time - t);
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn draw_breathing_dots(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    cx: f32,
    cy: f32,
    now_sec: f32,
    accent_rgb: [f32; 3],
    master_alpha: f32,
) {
    let [ar, ag, ab] = accent_rgb;
    for i in 0..3 {
        let phase = (now_sec * 2.6 - i as f32 * 0.55).sin() * 0.5 + 0.5;
        let r = 3.2 + phase * 2.0;
        let x = cx + (i as f32 - 1.0) * 16.0;
        brush.SetColor(&rgba(ar, ag, ab, (0.35 + phase * 0.60) * master_alpha));
        ctx.FillEllipse(
            &D2D1_ELLIPSE {
                point: D2D_POINT_2F { x, y: cy },
                radiusX: r,
                radiusY: r,
            },
            brush,
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn draw_sub_line_cached(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    text_cache: &mut TextLayoutCache,
    text: &str,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: D2D1_COLOR_F,
) {
    if let Some(cached) =
        text_cache.get_or_create(TextStyleKind::SubLine, text, w.max(40.0), h.max(16.0))
    {
        let opts = D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP;
        brush.SetColor(&rgba(0.0, 0.0, 0.0, color.a * 0.82));
        for &(ox, oy) in &[(-0.9, 1.0), (0.9, 1.5)] {
            ctx.DrawTextLayout(
                D2D_POINT_2F {
                    x: x + ox,
                    y: y + oy,
                },
                &cached.layout,
                brush,
                opts,
            );
        }
        brush.SetColor(&color);
        ctx.DrawTextLayout(D2D_POINT_2F { x, y }, &cached.layout, brush, opts);
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_ui_cached(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    text_cache: &mut TextLayoutCache,
    text: &str,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: D2D1_COLOR_F,
    centered: bool,
) {
    let style = if centered {
        TextStyleKind::UiCenter
    } else {
        TextStyleKind::UiLeading
    };
    if let Some(cached) = text_cache.get_or_create(style, text, w.max(20.0), h.max(12.0)) {
        let opts = D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP;
        brush.SetColor(&rgba(0.0, 0.0, 0.0, color.a * 0.82));
        ctx.DrawTextLayout(
            D2D_POINT_2F {
                x: x + 0.8,
                y: y + 1.0,
            },
            &cached.layout,
            brush,
            opts,
        );
        brush.SetColor(&color);
        ctx.DrawTextLayout(D2D_POINT_2F { x, y }, &cached.layout, brush, opts);
    }
}

/// Ordered strictly child-first -> parent-last so Rust's top-to-bottom drop order
/// releases brushes, visuals, swap chain, and D2D context BEFORE DXGI/D3D11 devices.
struct GpuPipeline {
    brush: ID2D1SolidColorBrush,
    round_stroke: ID2D1StrokeStyle,
    dcomp_visual: IDCompositionVisual,
    dcomp_target: IDCompositionTarget,
    dcomp_device: IDCompositionDevice,
    swap_chain: IDXGISwapChain1,
    d2d_context: ID2D1DeviceContext,
    d2d_device: ID2D1Device,
    dxgi_device: IDXGIDevice,
    d3d_device: ID3D11Device,
    using_warp: bool,
}

fn is_device_lost_hr(hr: windows::core::HRESULT) -> bool {
    hr == D2DERR_RECREATE_TARGET
        || hr == D2DERR_TARGET_NOT_SET
        || hr == DXGI_ERROR_DEVICE_REMOVED
        || hr == DXGI_ERROR_DEVICE_RESET
        || hr == DXGI_ERROR_DEVICE_HUNG
        || hr == DXGI_ERROR_DRIVER_INTERNAL_ERROR
}

pub struct Direct2DRenderer {
    hwnd: HWND,
    low_ram_mode: bool,
    // Child GPU resources declared BEFORE `gpu` so drop order is always child -> parent
    target_bitmap: Option<ID2D1Bitmap1>,
    orb_brush: Option<ID2D1RadialGradientBrush>,
    orb_brush_key: Option<[u8; 3]>,
    gpu: Option<GpuPipeline>,
    last_recreate_attempt: Option<Instant>,
    recreate_failures: u32,
    text_cache: TextLayoutCache,
    width: u32,
    height: u32,
    dpi: f32,
    kinetic: KineticState,
    smoothed_prosody: ProsodySnapshot,
    scroll: ScrollState,
    karaoke_hit_cache: karaoke::KaraokeHitCache,
    cached_whisper_key: (String, String),
    cached_whisper_text: String,
}

impl Drop for Direct2DRenderer {
    fn drop(&mut self) {
        unsafe {
            self.release_gpu_pipeline();
        }
    }
}

impl Direct2DRenderer {
    unsafe fn create_d3d_device(driver: D3D_DRIVER_TYPE) -> windows::core::Result<ID3D11Device> {
        let mut d3d_device_opt: Option<ID3D11Device> = None;
        let feature_levels = [
            D3D_FEATURE_LEVEL_11_0,
            D3D_FEATURE_LEVEL_10_1,
            D3D_FEATURE_LEVEL_10_0,
        ];
        D3D11CreateDevice(
            None,
            driver,
            None,
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_SINGLETHREADED,
            Some(&feature_levels),
            D3D11_SDK_VERSION,
            Some(&mut d3d_device_opt),
            None,
            None,
        )?;
        d3d_device_opt.ok_or_else(|| windows::core::Error::from(DXGI_ERROR_DEVICE_REMOVED))
    }

    unsafe fn create_gpu_pipeline(
        hwnd: HWND,
        width: u32,
        height: u32,
        low_ram_mode: bool,
    ) -> windows::core::Result<GpuPipeline> {
        let (d3d_device, using_warp) = if low_ram_mode {
            logger::log_info("Using WARP CPU Direct2D pipeline (Low-RAM mode)");
            (Self::create_d3d_device(D3D_DRIVER_TYPE_WARP)?, true)
        } else {
            match Self::create_d3d_device(D3D_DRIVER_TYPE_HARDWARE) {
                Ok(dev) => (dev, false),
                Err(e) => {
                    logger::log_warn(&format!(
                        "Hardware D3D11 device failed ({e}); falling back to WARP software adapter"
                    ));
                    (Self::create_d3d_device(D3D_DRIVER_TYPE_WARP)?, true)
                }
            }
        };
        let dxgi_device: IDXGIDevice = d3d_device.cast()?;

        let d2d_factory: ID2D1Factory1 =
            D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let d2d_device = d2d_factory.CreateDevice(&dxgi_device)?;
        d2d_device.SetMaximumTextureMemory(MAX_D2D_TEXTURE_MEMORY_BYTES);
        let d2d_context = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
        // Grayscale AA prevents ClearType color fringing on transparent DirectComposition surfaces
        d2d_context.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

        let dxgi_adapter = dxgi_device.GetAdapter()?;
        let dxgi_factory: IDXGIFactory2 = dxgi_adapter.GetParent()?;

        let safe_w = width.max(64);
        let safe_h = height.max(64);
        let swap_desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: safe_w,
            Height: safe_h,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            Stereo: false.into(),
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            Flags: 0,
        };
        let swap_chain =
            dxgi_factory.CreateSwapChainForComposition(&dxgi_device, &swap_desc, None)?;

        let dcomp_device: IDCompositionDevice = DCompositionCreateDevice(&dxgi_device)?;
        let dcomp_target = dcomp_device.CreateTargetForHwnd(hwnd, true)?;
        let dcomp_visual = dcomp_device.CreateVisual()?;
        dcomp_visual.SetContent(&swap_chain)?;
        dcomp_target.SetRoot(&dcomp_visual)?;
        dcomp_device.Commit()?;

        let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            ..Default::default()
        };
        let round_stroke = ID2D1Factory::CreateStrokeStyle(&d2d_factory, &stroke_props, None)?;
        let brush = d2d_context.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None)?;

        Ok(GpuPipeline {
            brush,
            round_stroke,
            dcomp_visual,
            dcomp_target,
            dcomp_device,
            swap_chain,
            d2d_context,
            d2d_device,
            dxgi_device,
            d3d_device,
            using_warp,
        })
    }

    pub fn new(
        hwnd: HWND,
        width: u32,
        height: u32,
        dpi: f32,
        low_ram_mode: bool,
    ) -> windows::core::Result<Self> {
        unsafe {
            let safe_w = width.max(64);
            let safe_h = height.max(64);
            let gpu = Self::create_gpu_pipeline(hwnd, safe_w, safe_h, low_ram_mode)?;
            let dwrite_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let text_cache = TextLayoutCache::new(dwrite_factory)?;
            let scale_dpi = dpi.max(96.0) / 96.0;

            let mut renderer = Self {
                hwnd,
                low_ram_mode,
                target_bitmap: None,
                orb_brush: None,
                orb_brush_key: None,
                gpu: Some(gpu),
                last_recreate_attempt: None,
                recreate_failures: 0,
                text_cache,
                width: safe_w,
                height: safe_h,
                dpi: dpi.max(96.0),
                kinetic: KineticState::new(
                    (safe_w as f32 / scale_dpi) * 0.5,
                    (safe_h as f32 / scale_dpi) * 0.72,
                ),
                smoothed_prosody: Default::default(),
                scroll: ScrollState::new(),
                karaoke_hit_cache: karaoke::KaraokeHitCache::default(),
                cached_whisper_key: (String::new(), String::new()),
                cached_whisper_text: String::new(),
            };

            renderer.bind_backbuffer()?;
            Ok(renderer)
        }
    }

    pub fn is_using_warp(&self) -> bool {
        self.gpu
            .as_ref()
            .map(|g| g.using_warp)
            .unwrap_or(self.low_ram_mode)
    }

    unsafe fn release_gpu_pipeline(&mut self) {
        if let Some(old) = self.gpu.as_ref() {
            // Unbind target BEFORE dropping `target_bitmap`, then flush & trim the OLD GPU device!
            old.d2d_context.SetTarget(None);
            old.d2d_device.ClearResources(0);
            if let Ok(dxgi3) = old.dxgi_device.cast::<IDXGIDevice3>() {
                dxgi3.Trim();
            }
            if let Ok(imm) = old.d3d_device.GetImmediateContext() {
                imm.ClearState();
                imm.Flush();
            }
        }
        self.target_bitmap = None;
        self.orb_brush = None;
        self.orb_brush_key = None;
        if let Some(old) = self.gpu.take() {
            let _ = old.dcomp_visual.SetContent(None);
            let _ = old.dcomp_target.SetRoot(None);
            let _ = old.dcomp_device.Commit();
            // Explicitly drop all DirectComposition & D3D/DXGI COM interfaces BEFORE
            // recreating so CreateTargetForHwnd(hwnd, true) never fails with
            // DCOMPOSITION_ERROR_WINDOW_ALREADY_COMPOSED.
            drop(old);
        }
    }

    fn recreate_device(&mut self) {
        unsafe {
            self.last_recreate_attempt = Some(Instant::now());
            self.release_gpu_pipeline();

            let recreated =
                Self::create_gpu_pipeline(self.hwnd, self.width, self.height, self.low_ram_mode);

            match recreated {
                Ok(gpu) => {
                    self.gpu = Some(gpu);
                    if let Err(e) = self.bind_backbuffer() {
                        logger::log_warn(&format!("bind_backbuffer failed after recreate: {e}"));
                        self.recreate_failures = self.recreate_failures.saturating_add(1);
                        self.release_gpu_pipeline();
                    } else {
                        self.recreate_failures = 0;
                        logger::log_info("Direct2D/DXGI device successfully recreated");
                    }
                }
                Err(e) => {
                    self.recreate_failures = self.recreate_failures.saturating_add(1);
                    logger::log_warn(&format!("Failed to recreate GPU pipeline: {e}"));
                }
            }
        }
    }

    /// Verifies GPU device health after Sleep/Hibernate/Resume and recreates if lost.
    pub fn recover_after_resume(&mut self) {
        let needs_recreate = match self.gpu.as_ref() {
            None => true,
            Some(gpu) => {
                self.target_bitmap.is_none()
                    || unsafe { gpu.d3d_device.GetDeviceRemovedReason().is_err() }
            }
        };
        if needs_recreate {
            logger::log_info("Recovering Direct2D/DXGI pipeline after system resume");
            self.recreate_device();
        } else if let Some(gpu) = self.gpu.as_ref() {
            unsafe {
                let _ = gpu.dcomp_device.Commit();
            }
        }
    }

    pub fn set_low_ram_mode(&mut self, low_ram_mode: bool) {
        if self.low_ram_mode != low_ram_mode {
            self.low_ram_mode = low_ram_mode;
            // `release_gpu_pipeline` inside `recreate_device` already flushes & trims the OLD GPU device!
            self.recreate_device();
        }
    }

    /// Releases unused Direct2D glyph/texture caches and asks DXGI to trim driver-internal memory.
    pub fn trim_gpu_memory(&self) {
        let Some(gpu) = self.gpu.as_ref() else {
            return;
        };
        unsafe {
            gpu.d2d_device.ClearResources(0);
            if let Ok(dxgi3) = gpu.dxgi_device.cast::<IDXGIDevice3>() {
                dxgi3.Trim();
            }
        }
    }

    fn ensure_orb_brush(&mut self, palette: ThemePalette) {
        let key = [
            (palette.orb_rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8,
            (palette.orb_rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8,
            (palette.orb_rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8,
        ];
        if self.orb_brush_key == Some(key) && self.orb_brush.is_some() {
            return;
        }
        let [or, og, ob] = palette.orb_rgb;
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: rgba(
                    palette.orb_core[0],
                    palette.orb_core[1],
                    palette.orb_core[2],
                    0.85,
                ),
            },
            D2D1_GRADIENT_STOP {
                position: 0.30,
                color: rgba(or, og, ob, 0.56),
            },
            D2D1_GRADIENT_STOP {
                position: 0.68,
                color: rgba(or, og, ob, 0.12),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: rgba(0.0, 0.0, 0.0, 0.0),
            },
        ];
        let Some(gpu) = self.gpu.as_ref() else {
            return;
        };
        unsafe {
            if let Ok(stop_col) = ID2D1RenderTarget::CreateGradientStopCollection(
                &gpu.d2d_context,
                &stops,
                D2D1_GAMMA_2_2,
                D2D1_EXTEND_MODE_CLAMP,
            ) {
                let grad_props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                    center: D2D_POINT_2F { x: 0.0, y: 0.0 },
                    gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
                    radiusX: 1.0,
                    radiusY: 1.0,
                };
                if let Ok(rad_brush) =
                    gpu.d2d_context
                        .CreateRadialGradientBrush(&grad_props, None, &stop_col)
                {
                    self.orb_brush = Some(rad_brush);
                    self.orb_brush_key = Some(key);
                }
            }
        }
    }

    fn bind_backbuffer(&mut self) -> windows::core::Result<()> {
        let Some(gpu) = self.gpu.as_ref() else {
            return Err(windows::core::Error::from(DXGI_ERROR_DEVICE_REMOVED));
        };
        unsafe {
            gpu.d2d_context.SetTarget(None);
            self.target_bitmap = None;
            let surface: IDXGISurface = gpu.swap_chain.GetBuffer(0)?;
            let bmp_props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: self.dpi,
                dpiY: self.dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let bitmap = gpu
                .d2d_context
                .CreateBitmapFromDxgiSurface(&surface, Some(&bmp_props))?;
            gpu.d2d_context.SetTarget(&bitmap);
            gpu.d2d_context.SetDpi(self.dpi, self.dpi);
            self.target_bitmap = Some(bitmap);
            Ok(())
        }
    }

    pub fn resize(&mut self, width: u32, height: u32, dpi: f32) {
        let w = width.max(64);
        let h = height.max(64);
        let next_dpi = dpi.max(96.0);
        if w == self.width && h == self.height && (next_dpi - self.dpi).abs() < 0.5 {
            return;
        }
        let scale_dpi = next_dpi / 96.0;
        self.karaoke_hit_cache.clear();
        self.kinetic
            .clamp_orb_to_bounds(w as f32 / scale_dpi, h as f32 / scale_dpi);
        if self.gpu.is_none() {
            self.width = w;
            self.height = h;
            self.dpi = next_dpi;
            self.recreate_device();
            return;
        }
        unsafe {
            if let Some(gpu) = self.gpu.as_ref() {
                gpu.d2d_context.SetTarget(None);
            }
            self.target_bitmap = None;
            let res = {
                let gpu = self.gpu.as_ref().unwrap();
                gpu.swap_chain.ResizeBuffers(
                    2,
                    w,
                    h,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_SWAP_CHAIN_FLAG(0),
                )
            };
            if let Err(e) = res {
                logger::log_warn(&format!("ResizeBuffers failed ({e}); recreating device"));
                self.width = w;
                self.height = h;
                self.dpi = next_dpi;
                self.recreate_device();
                return;
            }
            self.width = w;
            self.height = h;
            self.dpi = next_dpi;
            if let Err(e) = self.bind_backbuffer() {
                logger::log_warn(&format!("bind_backbuffer failed on resize ({e}); recreating"));
                self.recreate_device();
                return;
            }
            if let Some(gpu) = self.gpu.as_ref() {
                let _ = gpu.dcomp_device.Commit();
            }
        }
    }

    pub fn reset_prosody(&mut self) {
        self.smoothed_prosody = Default::default();
        self.kinetic.reset_prosody();
    }
    pub fn clear_word_cache(&mut self) {
        self.reset_prosody();
        self.text_cache.clear();
        self.kinetic.clear();
        self.scroll.clear();
        self.trim_gpu_memory();
    }

    /// Renders a single Direct2D frame. Returns `true` if animations are still active and another frame is needed.
    pub fn render(&mut self, snap: &RenderSnapshot<'_>) -> bool {
        if self.gpu.is_none() || self.target_bitmap.is_none() {
            let can_retry = self
                .last_recreate_attempt
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(750));
            if can_retry {
                self.recreate_device();
            }
            if self.gpu.is_none() || self.target_bitmap.is_none() {
                // Keep retrying up to 5 times (~3.75s) even when paused so transient TDR resets recover!
                return snap.is_playing || self.recreate_failures < 5;
            }
        }

        self.text_cache.begin_frame();

        let scale_dpi = self.dpi / 96.0;
        let dip_w = (self.width as f32) / scale_dpi;
        let dip_h = (self.height as f32) / scale_dpi;
        let cfg = snap.cfg;
        let palette = cfg.effective_palette();
        let dt = snap.dt.clamp(0.001, 0.05);
        if snap.prosody_active && snap.is_playing {
            self.smoothed_prosody = smooth_prosody_step(self.smoothed_prosody, snap.prosody, dt)
        } else {
            self.reset_prosody()
        }

        let show_edit_chrome = !cfg.locked;
        let top_bar_h = if show_edit_chrome { 28.0 } else { 0.0 };
        let stage_h = (dip_h - top_bar_h).max(48.0);
        let fx_scale = (dip_w / 520.0).min(stage_h / 280.0).clamp(0.55, 1.0);
        let master_alpha = (snap.paused_fade_alpha * snap.hover_dim_alpha).clamp(0.0, 1.0);

        let effective_mode = if snap.is_live_wall_mode || snap.lines.is_empty() {
            DisplayMode::KineticBurst
        } else {
            cfg.display_mode
        };

        let has_whisper = cfg.show_track_header && !snap.track_title.is_empty() && snap.is_playing;
        let active_kinetic_tr: Option<&str> = if effective_mode == DisplayMode::KineticBurst
            && cfg.show_translation
            && !snap.is_live_wall_mode
            && !snap.lines.is_empty()
        {
            find_active_line_idx(snap.lines, snap.effective_time).and_then(|idx| {
                let line = &snap.lines[idx];
                if snap.effective_time >= line.start_time - 0.15
                    && snap.effective_time <= line.end_time + 1.5
                {
                    line.secondary.as_deref()
                } else {
                    None
                }
            })
        } else {
            None
        };
        let kinetic_bottom_reserve =
            if active_kinetic_tr.is_some() { 28.0 } else { 0.0 } + if has_whisper { 18.0 } else { 0.0 };
        let kinetic_stage_h = (stage_h - kinetic_bottom_reserve).max(48.0);

        let mut prepared_kinetic = None;
        let mut scroll_animating = false;
        let has_lyrics_visible;

        if effective_mode == DisplayMode::KineticBurst {
            self.ensure_orb_brush(palette);
            let prep = self.kinetic.prepare(
                snap,
                &mut self.text_cache,
                dip_w,
                top_bar_h,
                kinetic_stage_h,
                fx_scale,
                dt,
            );
            has_lyrics_visible = !prep.visible_positions.is_empty();
            prepared_kinetic = Some(prep);
        } else {
            let line_font_px =
                ((dip_w * 0.052).min(stage_h * 0.14) * cfg.bubble_scale).clamp(14.0, 34.0) as i32;
            self.text_cache.ensure_line_fonts(line_font_px);
            has_lyrics_visible = !snap.lines.is_empty();
            if effective_mode == DisplayMode::SoftScroll {
                scroll_animating = self.scroll.update(snap, dt);
            }
        }

        let lost_device = unsafe {
            let Some(gpu) = self.gpu.as_ref() else {
                return snap.is_playing;
            };
            let ctx = &gpu.d2d_context;
            let brush = &gpu.brush;
            let round_stroke = &gpu.round_stroke;
            ctx.BeginDraw();
            ctx.SetTransform(&identity_matrix());
            ctx.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));

            // 1. Optional backdrop & unambiguous unlocked edit chrome
            let base_bg = cfg.backdrop_opacity * master_alpha;
            let edit_bg = if show_edit_chrome { 0.44 } else { 0.0 };
            let bg_alpha = base_bg.max(edit_bg);

            if bg_alpha > 0.005 {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 1.0,
                        top: 1.0,
                        right: dip_w - 1.0,
                        bottom: dip_h - 1.0,
                    },
                    radiusX: 14.0,
                    radiusY: 14.0,
                };
                brush.SetColor(&rgba(0.024, 0.047, 0.106, bg_alpha));
                ctx.FillRoundedRectangle(&rr, brush);

                if show_edit_chrome {
                    brush.SetColor(&rgba(
                        palette.accent_rgb[0],
                        palette.accent_rgb[1],
                        palette.accent_rgb[2],
                        0.46,
                    ));
                    ctx.DrawRoundedRectangle(&rr, brush, 1.25, None);

                    let bar_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: 1.5,
                            top: 1.5,
                            right: (dip_w - 1.5).max(16.0),
                            bottom: top_bar_h,
                        },
                        radiusX: 12.0,
                        radiusY: 12.0,
                    };
                    brush.SetColor(&rgba(0.02, 0.043, 0.094, 0.80));
                    ctx.FillRoundedRectangle(&bar_rr, brush);

                    let lock_btn_w = 88.0f32.min((dip_w * 0.45).max(54.0));
                    let lock_btn_x = (dip_w - lock_btn_w - 6.0).max(4.0);
                    let header_w = (lock_btn_x - 14.0).max(20.0);

                    let header_text = if snap.track_title.is_empty() {
                        "Float Lyric · Kéo đặt góc / Chuột phải".to_string()
                    } else if snap.source_badge.is_empty() {
                        snap.track_title.to_string()
                    } else {
                        format!("{}  ·  {}", snap.track_title, snap.source_badge)
                    };
                    draw_ui_cached(
                        ctx,
                        brush,
                        &mut self.text_cache,
                        &header_text,
                        10.0,
                        2.0,
                        header_w,
                        top_bar_h - 4.0,
                        rgba(0.92, 0.96, 1.0, 0.94),
                        false,
                    );

                    let lock_pill = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: lock_btn_x,
                            top: 4.0,
                            right: lock_btn_x + lock_btn_w,
                            bottom: top_bar_h - 4.0,
                        },
                        radiusX: 9.0,
                        radiusY: 9.0,
                    };
                    brush.SetColor(&rgba(
                        palette.accent_rgb[0],
                        palette.accent_rgb[1],
                        palette.accent_rgb[2],
                        0.26,
                    ));
                    ctx.FillRoundedRectangle(&lock_pill, brush);
                    brush.SetColor(&rgba(
                        palette.accent_rgb[0],
                        palette.accent_rgb[1],
                        palette.accent_rgb[2],
                        0.72,
                    ));
                    ctx.DrawRoundedRectangle(&lock_pill, brush, 1.0, None);
                    draw_ui_cached(
                        ctx,
                        brush,
                        &mut self.text_cache,
                        "Khóa & Ẩn",
                        lock_btn_x,
                        3.5,
                        lock_btn_w,
                        top_bar_h - 7.0,
                        rgba(0.95, 1.0, 0.99, 0.98),
                        true,
                    );
                }
            }

            // 2. Render active display mode
            if master_alpha > 0.01 {
                match effective_mode {
                    DisplayMode::KineticBurst => {
                        if let Some(ref prep) = prepared_kinetic {
                            self.kinetic.draw(
                                ctx,
                                brush,
                                round_stroke,
                                self.orb_brush.as_ref(),
                                snap,
                                prep,
                                master_alpha,
                                fx_scale,
                            );
                        }
                        // Bilingual translation / romanization ribbon at the bottom of Kinetic stage
                        // (dedicated reserved band + direct font size with zero double-shrink!)
                        if let Some(sec) = active_kinetic_tr {
                            let sub_px = ((dip_w * 0.040).min(stage_h * 0.105) * cfg.bubble_scale)
                                .clamp(12.5, 22.0);
                            self.text_cache.ensure_sub_line_font(sub_px);
                            let sub_h = 26.0f32;
                            let sub_y = if has_whisper {
                                dip_h - 19.0 - sub_h - 2.0
                            } else {
                                dip_h - sub_h - 4.0
                            };
                            ctx.SetTransform(&identity_matrix());
                            ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
                            let [ar, ag, ab] = palette.accent_rgb;
                            draw_sub_line_cached(
                                ctx,
                                brush,
                                &mut self.text_cache,
                                sec,
                                14.0,
                                sub_y.max(top_bar_h + 4.0),
                                (dip_w - 28.0).max(60.0),
                                sub_h,
                                rgba(ar, ag, ab, 0.90 * master_alpha),
                            );
                        }
                    }
                    DisplayMode::SoftScroll => {
                        self.scroll.draw(
                            self.smoothed_prosody,
                            ctx,
                            brush,
                            &mut self.text_cache,
                            snap,
                            dip_w,
                            top_bar_h,
                            stage_h,
                            master_alpha,
                        );
                    }
                    DisplayMode::KaraokeLine => {
                        karaoke::draw_karaoke_stage(
                            self.smoothed_prosody,
                            ctx,
                            brush,
                            &mut self.text_cache,
                            &mut self.karaoke_hit_cache,
                            snap,
                            dip_w,
                            top_bar_h,
                            stage_h,
                            master_alpha,
                        );
                    }
                }

                ctx.SetTransform(&identity_matrix());

                if cfg.show_track_header && !snap.track_title.is_empty() && snap.is_playing {
                    if self.cached_whisper_key.0 != snap.track_title
                        || self.cached_whisper_key.1 != snap.track_artist
                    {
                        self.cached_whisper_key.0.clear();
                        self.cached_whisper_key.0.push_str(snap.track_title);
                        self.cached_whisper_key.1.clear();
                        self.cached_whisper_key.1.push_str(snap.track_artist);
                        self.cached_whisper_text = if snap.track_artist.is_empty() {
                            snap.track_title.to_string()
                        } else {
                            format!("{} · {}", snap.track_title, snap.track_artist)
                        };
                    }
                    draw_ui_cached(
                        ctx,
                        brush,
                        &mut self.text_cache,
                        &self.cached_whisper_text,
                        12.0,
                        dip_h - 19.0,
                        dip_w - 24.0,
                        16.0,
                        rgba(1.0, 1.0, 1.0, 0.52 * master_alpha),
                        true,
                    );
                }
            }

            // 3. Waiting / status hint (visible inside unlocked edit frame; hidden when locked)
            if show_edit_chrome
                && (!has_lyrics_visible || master_alpha <= 0.02)
                && !snap.status_hint.is_empty()
            {
                ctx.SetTransform(&identity_matrix());
                ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
                draw_ui_cached(
                    ctx,
                    brush,
                    &mut self.text_cache,
                    snap.status_hint,
                    16.0,
                    top_bar_h + stage_h * 0.36,
                    dip_w - 32.0,
                    46.0,
                    rgba(0.86, 0.92, 0.98, 0.88),
                    true,
                );
            }

            // 4. Temporary toast pill (auto-sized height for multi-line Vietnamese messages)
            if !snap.toast_text.is_empty() {
                ctx.SetTransform(&identity_matrix());
                ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
                let pill_w = (dip_w - 24.0).clamp(120.0, 310.0);
                let text_w = (pill_w - 16.0).max(60.0);
                let measured_h = self
                    .text_cache
                    .get_or_create(TextStyleKind::UiCenter, snap.toast_text, text_w, 52.0)
                    .map(|c| c.height)
                    .unwrap_or(16.0);
                let pill_h = (measured_h + 10.0).clamp(24.0, 56.0);
                let pill_x = (dip_w - pill_w) * 0.5;
                let pill_y = top_bar_h + 8.0;
                let pill = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: pill_x,
                        top: pill_y,
                        right: pill_x + pill_w,
                        bottom: pill_y + pill_h,
                    },
                    radiusX: 12.0,
                    radiusY: 12.0,
                };
                brush.SetColor(&rgba(0.02, 0.045, 0.10, 0.92));
                ctx.FillRoundedRectangle(&pill, brush);
                brush.SetColor(&rgba(
                    palette.accent_rgb[0],
                    palette.accent_rgb[1],
                    palette.accent_rgb[2],
                    0.55,
                ));
                ctx.DrawRoundedRectangle(&pill, brush, 1.0, None);
                draw_ui_cached(
                    ctx,
                    brush,
                    &mut self.text_cache,
                    snap.toast_text,
                    pill_x + 8.0,
                    pill_y + 2.0,
                    text_w,
                    pill_h - 4.0,
                    rgba(0.88, 0.99, 0.96, 0.96),
                    true,
                );
            }

            let end_res = ctx.EndDraw(None, None);
            let pres_hr = gpu.swap_chain.Present(0, DXGI_PRESENT(0));

            let lost_end = end_res
                .as_ref()
                .err()
                .is_some_and(|e| is_device_lost_hr(e.code()));
            let lost_present = is_device_lost_hr(pres_hr);
            if lost_end || lost_present {
                logger::log_warn(&format!(
                    "GPU device lost (EndDraw={:?}, Present=0x{:08X}); recovering...",
                    end_res.err().map(|e| e.code().0),
                    pres_hr.0
                ));
                true
            } else {
                false
            }
        };

        if lost_device {
            self.recreate_device();
            return true;
        }

        let pause_fading = is_alpha_fading(snap.paused_fade_alpha, snap.paused_fade_target);
        let hover_dim_fading = is_alpha_fading(snap.hover_dim_alpha, snap.hover_dim_target);
        snap.is_playing
            || self.kinetic.has_active_particles()
            || scroll_animating
            || !snap.toast_text.is_empty()
            || pause_fading
            || hover_dim_fading
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fade_and_hover_never_freeze_on_high_refresh_dt() {
        // 240Hz frame-1 drop from 1.0 -> 0.990 when targeting 0.0 MUST stay fading
        assert!(is_alpha_fading(0.992, 0.0));
        assert!(is_alpha_fading(0.010, 0.0));
        assert!(!is_alpha_fading(0.0, 0.0));

        // Hover-dim approaching 0.16 MUST NOT stop prematurely at 0.18
        assert!(is_alpha_fading(0.175, 0.16));
        assert!(!is_alpha_fading(0.16, 0.16));
        assert!(is_alpha_fading(0.992, 1.0));
        assert!(!is_alpha_fading(1.0, 1.0));
    }

    #[test]
    fn test_instrumental_break_empty_lines_no_panic() {
        assert_eq!(instrumental_break_remaining(&[], 5.0), None);
    }
}

#[test]
fn prosody_smoothing_matches_across_refresh_rates() {
    let goal = ProsodySnapshot {
        stress: 1.,
        pitch_rel: -1.,
        speech_energy: 1.,
        onset_pulse: 1.,
    };
    for fps in [60, 120, 240] {
        let mut p = ProsodySnapshot::default();
        for _ in 0..fps / 10 {
            let next = smooth_prosody_step(p, goal, 1. / fps as f32);
            assert!(next.stress > p.stress && next.stress <= 1.);
            p = next
        }
        assert!((p.stress - (1. - (-2.2f32).exp())).abs() < 1e-5);
    }
    assert_eq!(hold_glow(goal, 0., 0.8), 0.);
    assert!(hold_glow(goal, 1.2, 0.6) > 0.8);
}
