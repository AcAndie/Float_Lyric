use crate::config::AppConfig;
use crate::lrc::LyricWordBubble;
use std::collections::HashMap;
use windows::core::{Interface, HSTRING};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
    D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory, ID2D1Factory1,
    ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_CAP_STYLE_ROUND,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
    D2D1_PRIMITIVE_BLEND_ADD, D2D1_PRIMITIVE_BLEND_SOURCE_OVER,
    D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_SINGLETHREADED, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1, DXGI_PRESENT,
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};

struct TrailPoint {
    x: f32,
    y: f32,
    age: f32,
}

struct BurstSpark {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    life: f32,
    max_life: f32,
    size: f32,
}

struct BurstRipple {
    x: f32,
    y: f32,
    radius: f32,
    max_radius: f32,
    alpha: f32,
}

struct CachedWordLayout {
    layout: IDWriteTextLayout,
    width: f32,
    height: f32,
    font_size_key: i32,
}

struct ActiveWordPos {
    id: u64,
    x: f32,
    y: f32,
    opacity: f32,
    scale: f32,
    rot_deg: f32,
    is_active: bool,
    word_idx: usize,
}

pub struct RenderSnapshot<'a> {
    pub bubbles: &'a [LyricWordBubble],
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
    pub cfg: &'a AppConfig,
}

fn ease_out_expo(t: f32) -> f32 {
    if t >= 1.0 {
        1.0
    } else {
        1.0 - 2f32.powf(-10.0 * t)
    }
}

fn identity_matrix() -> Matrix3x2 {
    Matrix3x2 {
        M11: 1.0,
        M12: 0.0,
        M21: 0.0,
        M22: 1.0,
        M31: 0.0,
        M32: 0.0,
    }
}

/// Builds a combined Direct2D transform: center(-cx, -cy) -> scale(s) -> rotate(deg) -> translate(tx, ty)
fn word_transform(cx: f32, cy: f32, scale: f32, deg: f32, tx: f32, ty: f32) -> Matrix3x2 {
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

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

pub struct Direct2DRenderer {
    _d3d_device: ID3D11Device,
    _d2d_factory: ID2D1Factory1,
    _d2d_device: ID2D1Device,
    d2d_context: ID2D1DeviceContext,
    swap_chain: IDXGISwapChain1,
    dcomp_device: IDCompositionDevice,
    _dcomp_target: IDCompositionTarget,
    _dcomp_visual: IDCompositionVisual,
    dwrite_factory: IDWriteFactory,
    round_stroke: ID2D1StrokeStyle,
    brush: ID2D1SolidColorBrush,
    word_format_font_px: i32,
    word_format: IDWriteTextFormat,
    ui_format: IDWriteTextFormat,
    ui_center_format: IDWriteTextFormat,
    target_bitmap: Option<ID2D1Bitmap1>,
    width: u32,
    height: u32,
    dpi: f32,

    // Cached word layouts (bounded to active/recent window)
    layout_cache: HashMap<u64, CachedWordLayout>,

    // Particle & sliding orb animation state
    orb_x: f32,
    orb_y: f32,
    last_active_id: u64,
    slide_from_x: f32,
    slide_from_y: f32,
    slide_progress: f32,
    trail: Vec<TrailPoint>,
    sparks: Vec<BurstSpark>,
    ripples: Vec<BurstRipple>,
    rng_state: u32,
}

impl Direct2DRenderer {
    pub fn new(hwnd: HWND, width: u32, height: u32, dpi: f32) -> windows::core::Result<Self> {
        unsafe {
            let mut d3d_device_opt: Option<ID3D11Device> = None;
            let feature_levels = [D3D_FEATURE_LEVEL_11_0];
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_SINGLETHREADED,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&mut d3d_device_opt),
                None,
                None,
            )?;
            let d3d_device = d3d_device_opt.expect("D3D11 device missing");
            let dxgi_device: IDXGIDevice = d3d_device.cast()?;

            let d2d_factory: ID2D1Factory1 =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d2d_device = d2d_factory.CreateDevice(&dxgi_device)?;
            let d2d_context = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            // Critical for transparent windows: Grayscale AA avoids ClearType color artifacts!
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
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: 0,
            };
            let swap_chain = dxgi_factory.CreateSwapChainForComposition(&dxgi_device, &swap_desc, None)?;

            let dcomp_device: IDCompositionDevice = DCompositionCreateDevice(&dxgi_device)?;
            let dcomp_target = dcomp_device.CreateTargetForHwnd(hwnd, true)?;
            let dcomp_visual = dcomp_device.CreateVisual()?;
            dcomp_visual.SetContent(&swap_chain)?;
            dcomp_target.SetRoot(&dcomp_visual)?;
            dcomp_device.Commit()?;

            let dwrite_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                ..Default::default()
            };
            let round_stroke = ID2D1Factory::CreateStrokeStyle(&d2d_factory, &stroke_props, None)?;
            let brush = d2d_context.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 1.0), None)?;

            let word_format = Self::create_text_format(&dwrite_factory, 24.0, true, false)?;
            let ui_format = Self::create_text_format(&dwrite_factory, 11.5, false, false)?;
            let ui_center_format = Self::create_text_format(&dwrite_factory, 11.0, false, true)?;

            let mut renderer = Self {
                _d3d_device: d3d_device,
                _d2d_factory: d2d_factory,
                _d2d_device: d2d_device,
                d2d_context,
                swap_chain,
                dcomp_device,
                _dcomp_target: dcomp_target,
                _dcomp_visual: dcomp_visual,
                dwrite_factory,
                round_stroke,
                brush,
                word_format_font_px: 24,
                word_format,
                ui_format,
                ui_center_format,
                target_bitmap: None,
                width: safe_w,
                height: safe_h,
                dpi: dpi.max(96.0),
                layout_cache: HashMap::new(),
                orb_x: (safe_w as f32 / (dpi.max(96.0) / 96.0)) * 0.5,
                orb_y: (safe_h as f32 / (dpi.max(96.0) / 96.0)) * 0.74,
                last_active_id: 0,
                slide_from_x: 0.0,
                slide_from_y: 0.0,
                slide_progress: 1.0,
                trail: Vec::with_capacity(28),
                sparks: Vec::with_capacity(32),
                ripples: Vec::with_capacity(12),
                rng_state: 0x9E37_79B9,
            };

            renderer.bind_backbuffer()?;
            Ok(renderer)
        }
    }

    fn create_text_format(
        factory: &IDWriteFactory,
        size: f32,
        bold: bool,
        centered: bool,
    ) -> windows::core::Result<IDWriteTextFormat> {
        unsafe {
            let font = HSTRING::from("Segoe UI Variable Display");
            let locale = HSTRING::from("vi-VN");
            let fmt = factory.CreateTextFormat(
                &font,
                None,
                if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_MEDIUM },
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                &locale,
            )?;
            let _ = fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = fmt.SetTextAlignment(if centered {
                DWRITE_TEXT_ALIGNMENT_CENTER
            } else {
                DWRITE_TEXT_ALIGNMENT_LEADING
            });
            let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            Ok(fmt)
        }
    }

    fn bind_backbuffer(&mut self) -> windows::core::Result<()> {
        unsafe {
            self.d2d_context.SetTarget(None);
            self.target_bitmap = None;
            let surface: IDXGISurface = self.swap_chain.GetBuffer(0)?;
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
            let bitmap = self.d2d_context.CreateBitmapFromDxgiSurface(&surface, Some(&bmp_props))?;
            self.d2d_context.SetTarget(&bitmap);
            self.d2d_context.SetDpi(self.dpi, self.dpi);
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
        self.width = w;
        self.height = h;
        self.dpi = next_dpi;
        unsafe {
            self.d2d_context.SetTarget(None);
            self.target_bitmap = None;
            let _ = self
                .swap_chain
                .ResizeBuffers(2, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SWAP_CHAIN_FLAG(0));
            let _ = self.bind_backbuffer();
            let _ = self.dcomp_device.Commit();
        }
    }

    pub fn clear_word_cache(&mut self) {
        self.layout_cache.clear();
        self.last_active_id = 0;
        self.trail.clear();
        self.sparks.clear();
        self.ripples.clear();
    }

    fn next_rand(&mut self) -> f32 {
        // Fast xorshift32
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng_state = x;
        (x as f32) / (u32::MAX as f32)
    }

    fn trigger_launch_fx(&mut self, x: f32, y: f32, intensity: f32, fx_scale: f32) {
        self.ripples.push(BurstRipple {
            x,
            y,
            radius: 4.0 * fx_scale,
            max_radius: (34.0 + intensity * 18.0) * fx_scale,
            alpha: 0.72,
        });

        let count = if fx_scale < 0.7 { 6 } else { 9 };
        for _ in 0..count {
            let r1 = self.next_rand();
            let r2 = self.next_rand();
            let r3 = self.next_rand();
            let r4 = self.next_rand();
            let angle = -std::f32::consts::FRAC_PI_2 + (r1 - 0.5) * std::f32::consts::PI * 1.35;
            let speed = (30.0 + r2 * 76.0) * fx_scale;
            self.sparks.push(BurstSpark {
                x,
                y,
                vx: angle.cos() * speed,
                vy: angle.sin() * speed - 16.0 * fx_scale,
                life: 0.0,
                max_life: 0.42 + r3 * 0.38,
                size: (1.2 + r4 * 1.8) * fx_scale.max(0.65),
            });
        }
    }

    fn get_or_create_word_layout(&mut self, id: u64, text: &str, font_px: i32) -> Option<(IDWriteTextLayout, f32, f32)> {
        if self.word_format_font_px != font_px {
            if let Ok(fmt) = Self::create_text_format(&self.dwrite_factory, font_px as f32, true, false) {
                self.word_format = fmt;
                self.word_format_font_px = font_px;
                self.layout_cache.clear();
            }
        }

        if let Some(cached) = self.layout_cache.get(&id) {
            if cached.font_size_key == font_px {
                return Some((cached.layout.clone(), cached.width, cached.height));
            }
        }

        // Keep cache tiny (~40 entries max -> negligible memory)
        if self.layout_cache.len() > 48 {
            self.layout_cache.clear();
        }

        unsafe {
            let wide: Vec<u16> = text.encode_utf16().collect();
            let layout = self
                .dwrite_factory
                .CreateTextLayout(&wide, &self.word_format, 600.0, 120.0)
                .ok()?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            let _ = layout.GetMetrics(&mut metrics);
            let w = metrics.widthIncludingTrailingWhitespace.max(8.0);
            let h = metrics.height.max(12.0);
            self.layout_cache.insert(
                id,
                CachedWordLayout {
                    layout: layout.clone(),
                    width: w,
                    height: h,
                    font_size_key: font_px,
                },
            );
            Some((layout, w, h))
        }
    }

    /// Renders a single Direct2D frame. Returns `true` if animations are still active and another frame is needed.
    pub fn render(&mut self, snap: &RenderSnapshot<'_>) -> bool {
        let scale_dpi = self.dpi / 96.0;
        let dip_w = (self.width as f32) / scale_dpi;
        let dip_h = (self.height as f32) / scale_dpi;
        let cfg = snap.cfg;
        let palette = cfg.theme.palette();
        let dt = snap.dt.clamp(0.001, 0.05);

        let top_bar_h = if cfg.locked { 0.0 } else { 28.0 };
        let stage_h = (dip_h - top_bar_h).max(70.0);
        let fx_scale = (dip_w / 540.0).min(stage_h / 320.0).clamp(0.52, 1.0);
        let font_px = ((dip_w * 0.068).min(stage_h * 0.135) * cfg.bubble_scale).clamp(15.0, 44.0) as i32;

        let center_x = dip_w * 0.5;
        let spread_x = (dip_w * 0.28).min(310.0);
        let launch_start_y = dip_h + (stage_h * 0.12).max(18.0);
        let base_focal_y = top_bar_h + stage_h * 0.74;
        let focal_lift_max = (stage_h * 0.13).min(86.0);
        let rise_per_unit = (stage_h * 0.23).min(150.0);
        let fan_per_unit = (dip_w * 0.055).min(54.0);
        let recede_duration = (4.8 / cfg.float_speed as f64).max(1.8);

        // Locate active word + nearby visible slice in O(log N)
        let list = snap.bubbles;
        let mut active_word_idx: Option<usize> = None;
        let mut visible_positions: Vec<ActiveWordPos> = Vec::with_capacity(28);

        if snap.is_live_wall_mode {
            let start = list.len().saturating_sub(28);
            if !list.is_empty() {
                active_word_idx = Some(list.len() - 1);
            }
            for idx in start..list.len() {
                let w = &list[idx];
                let age = snap.now_sec - w.spawn_wall_sec.unwrap_or(snap.now_sec);
                if age < -0.02 || age > 0.48 + recede_duration {
                    continue;
                }
                if let Some(pos) = Self::compute_word_pos(
                    w,
                    idx,
                    age.max(0.0) as f32,
                    0.48,
                    active_word_idx == Some(idx),
                    snap.now_sec as f32,
                    recede_duration as f32,
                    cfg,
                    dip_w,
                    top_bar_h,
                    stage_h,
                    center_x,
                    spread_x,
                    launch_start_y,
                    base_focal_y,
                    focal_lift_max,
                    rise_per_unit,
                    fan_per_unit,
                    fx_scale,
                ) {
                    visible_positions.push(pos);
                }
            }
        } else if !list.is_empty() {
            let min_time = snap.effective_time - recede_duration - 0.5;
            let max_time = snap.effective_time + 0.15;
            let start_idx = list.partition_point(|b| b.end_time < min_time);
            let end_idx = list.partition_point(|b| b.start_time <= max_time);

            for idx in start_idx..end_idx {
                let w = &list[idx];
                if snap.effective_time >= w.start_time && snap.effective_time < w.end_time {
                    active_word_idx = Some(idx);
                    break;
                }
                if snap.effective_time < w.start_time {
                    if idx > 0 && snap.effective_time - list[idx - 1].end_time < 1.35 {
                        active_word_idx = Some(idx - 1);
                    }
                    break;
                }
            }
            if active_word_idx.is_none() && end_idx > 0 {
                let last = end_idx - 1;
                if snap.effective_time >= list[last].start_time
                    && snap.effective_time - list[last].end_time < 1.6
                {
                    active_word_idx = Some(last);
                }
            }

            for idx in start_idx..end_idx {
                let w = &list[idx];
                let age = snap.effective_time - w.start_time;
                let word_dur = (w.end_time - w.start_time).max(0.18);
                if age < -0.02 || age > word_dur + recede_duration {
                    continue;
                }
                let is_active = active_word_idx == Some(idx)
                    && snap.effective_time >= w.start_time
                    && snap.effective_time <= w.end_time + 0.1;

                if let Some(pos) = Self::compute_word_pos(
                    w,
                    idx,
                    age.max(0.0) as f32,
                    word_dur as f32,
                    is_active,
                    snap.now_sec as f32,
                    recede_duration as f32,
                    cfg,
                    dip_w,
                    top_bar_h,
                    stage_h,
                    center_x,
                    spread_x,
                    launch_start_y,
                    base_focal_y,
                    focal_lift_max,
                    rise_per_unit,
                    fan_per_unit,
                    fx_scale,
                ) {
                    visible_positions.push(pos);
                }
            }
        }

        // Update sliding orb, comet trail, launch ripples, and burst sparks
        let active_pos = active_word_idx
            .and_then(|ai| visible_positions.iter().find(|p| p.word_idx == ai))
            .map(|p| (p.id, p.x, p.y));

        if let Some((aid, ax, ay)) = active_pos {
            if aid != self.last_active_id {
                self.slide_from_x = self.orb_x;
                self.slide_from_y = self.orb_y;
                self.slide_progress = 0.0;
                self.trigger_launch_fx(ax, ay, cfg.orb_intensity, fx_scale);
                self.last_active_id = aid;
            }
            self.slide_progress = (self.slide_progress + dt * 6.2).min(1.0);
            let eased = ease_out_expo(self.slide_progress);
            if self.slide_progress < 0.99 {
                self.orb_x = self.slide_from_x + (ax - self.slide_from_x) * eased;
                self.orb_y = self.slide_from_y + (ay - self.slide_from_y) * eased;
            } else {
                let k = (dt * 18.0).min(1.0);
                self.orb_x += (ax - self.orb_x) * k;
                self.orb_y += (ay - self.orb_y) * k;
            }
        } else if snap.is_playing {
            let idle_x = center_x + (snap.now_sec as f32 * 0.9).sin() * (28.0 * fx_scale);
            let idle_y = base_focal_y + (snap.now_sec as f32 * 1.1).cos() * (9.0 * fx_scale);
            let k = (dt * 3.0).min(1.0);
            self.orb_x += (idle_x - self.orb_x) * k;
            self.orb_y += (idle_y - self.orb_y) * k;
        }

        if snap.is_playing || active_pos.is_some() {
            self.trail.push(TrailPoint {
                x: self.orb_x,
                y: self.orb_y,
                age: 0.0,
            });
        }
        self.trail.retain_mut(|tp| {
            tp.age += dt;
            tp.age <= 0.36
        });
        if self.trail.len() > 22 {
            let excess = self.trail.len() - 22;
            self.trail.drain(0..excess);
        }

        self.ripples.retain_mut(|r| {
            r.radius += (r.max_radius - r.radius) * (dt * 6.5).min(1.0) + dt * 16.0 * fx_scale;
            r.alpha -= dt * 1.5;
            r.alpha > 0.01
        });

        self.sparks.retain_mut(|sp| {
            sp.life += dt;
            sp.vx *= 0.96;
            sp.vy *= 0.96;
            sp.x += sp.vx * dt;
            sp.y += sp.vy * dt;
            sp.life < sp.max_life
        });

        // Sort visible words back-to-front by scale so foreground words sit crisp in front
        visible_positions.sort_by(|a, b| {
            let za = if a.is_active { 10.0 } else { a.scale };
            let zb = if b.is_active { 10.0 } else { b.scale };
            za.partial_cmp(&zb).unwrap_or(std::cmp::Ordering::Equal)
        });

        // Prepare cached text layouts BEFORE BeginDraw
        let mut word_layouts: Vec<(usize, IDWriteTextLayout, f32, f32)> = Vec::with_capacity(visible_positions.len());
        for (vi, pos) in visible_positions.iter().enumerate() {
            let w = &list[pos.word_idx];
            if let Some((layout, tw, th)) = self.get_or_create_word_layout(w.id, &w.text, font_px) {
                word_layouts.push((vi, layout, tw, th));
            }
        }

        let master_alpha = if cfg.locked {
            snap.paused_fade_alpha
        } else {
            1.0
        };

        unsafe {
            let ctx = &self.d2d_context;
            ctx.BeginDraw();
            ctx.SetTransform(&identity_matrix());
            ctx.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));

            // 1. Optional corner card backdrop (when unlocked or user configured backdrop_opacity > 0)
            let bg_alpha = if !cfg.locked {
                cfg.backdrop_opacity.max(0.42)
            } else {
                cfg.backdrop_opacity * master_alpha
            };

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
                self.brush.SetColor(&rgba(0.024, 0.047, 0.106, bg_alpha));
                ctx.FillRoundedRectangle(&rr, &self.brush);

                if !cfg.locked {
                    self.brush.SetColor(&rgba(
                        palette.accent_rgb[0],
                        palette.accent_rgb[1],
                        palette.accent_rgb[2],
                        0.42,
                    ));
                    ctx.DrawRoundedRectangle(&rr, &self.brush, 1.25, None);

                    // Top drag bar background
                    let bar_rect = D2D_RECT_F {
                        left: 1.5,
                        top: 1.5,
                        right: dip_w - 1.5,
                        bottom: top_bar_h,
                    };
                    self.brush.SetColor(&rgba(0.02, 0.043, 0.094, 0.78));
                    ctx.FillRectangle(&bar_rect, &self.brush);

                    // Top bar title + source badge
                    let header_text = if snap.track_title.is_empty() {
                        "Float Lyric · Kéo khung / Chuột phải để chỉnh".to_string()
                    } else if snap.source_badge.is_empty() {
                        format!("{}  (Ctrl+Alt+L khóa)", snap.track_title)
                    } else {
                        format!("{}  ·  {}", snap.track_title, snap.source_badge)
                    };
                    self.draw_ui_text(&header_text, 10.0, 2.0, dip_w - 20.0, top_bar_h - 4.0, rgba(0.92, 0.96, 1.0, 0.92), false);
                }
            }

            if master_alpha > 0.01 {
                // 2. Luminous Light Effects (Additive blending for crisp glowing aurora light!)
                ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_ADD);
                let [or, og, ob] = palette.orb_rgb;

                // 2a. Straight luminous thread linking last 3 launched words
                if let Some(ai) = active_word_idx {
                    let chain_start = ai.saturating_sub(3);
                    for k in chain_start..ai {
                        let pa = visible_positions.iter().find(|p| p.word_idx == k);
                        let pb = visible_positions.iter().find(|p| p.word_idx == k + 1);
                        if let (Some(a), Some(b)) = (pa, pb) {
                            let recency = ((k + 1 - chain_start) as f32) / ((ai - chain_start).max(1) as f32);
                            let alpha = a.opacity.min(b.opacity) * recency * 0.42 * cfg.orb_intensity * master_alpha;
                            if alpha > 0.01 {
                                self.brush.SetColor(&rgba(or, og, ob, alpha));
                                let lw = if k + 1 == ai { 1.7 } else { 1.0 } * fx_scale.max(0.7);
                                ctx.DrawLine(
                                    D2D_POINT_2F { x: a.x, y: a.y },
                                    D2D_POINT_2F { x: b.x, y: b.y },
                                    &self.brush,
                                    lw,
                                    &self.round_stroke,
                                );
                            }
                        }
                    }
                }

                // 2b. Straight comet streak behind the sliding orb
                if self.trail.len() > 2 {
                    for i in 1..self.trail.len() {
                        let p0 = &self.trail[i - 1];
                        let p1 = &self.trail[i];
                        let life_ratio = (1.0 - p1.age / 0.36).max(0.0);
                        let alpha = life_ratio * life_ratio * 0.58 * cfg.orb_intensity * master_alpha;
                        if alpha > 0.01 {
                            self.brush.SetColor(&rgba(or, og, ob, alpha));
                            let lw = (life_ratio * 4.2 * fx_scale * cfg.orb_intensity).max(0.9);
                            ctx.DrawLine(
                                D2D_POINT_2F { x: p0.x, y: p0.y },
                                D2D_POINT_2F { x: p1.x, y: p1.y },
                                &self.brush,
                                lw,
                                &self.round_stroke,
                            );
                        }
                    }
                }

                // 2c. Arrival ripples
                for r in &self.ripples {
                    let alpha = r.alpha * 0.48 * master_alpha;
                    if alpha > 0.01 {
                        self.brush.SetColor(&rgba(or, og, ob, alpha));
                        ctx.DrawEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F { x: r.x, y: r.y },
                                radiusX: r.radius,
                                radiusY: r.radius,
                            },
                            &self.brush,
                            1.2 * fx_scale.max(0.75),
                            None,
                        );
                    }
                }

                // 2d. Launch sparks
                for sp in &self.sparks {
                    let ratio = 1.0 - (sp.life / sp.max_life);
                    let alpha = ratio * 0.85 * cfg.orb_intensity * master_alpha;
                    if alpha > 0.01 {
                        self.brush.SetColor(&rgba(0.94, 0.99, 0.98, alpha));
                        let rad = sp.size * (0.5 + 0.5 * ratio);
                        ctx.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F { x: sp.x, y: sp.y },
                                radiusX: rad,
                                radiusY: rad,
                            },
                            &self.brush,
                        );
                    }
                }

                // 2e. Radiant sliding light orb (Radial gradient halo + bright white core)
                if active_pos.is_some() || snap.is_playing {
                    let pulse = 1.0 + ((snap.now_sec as f32) * 4.5).sin() * 0.06;
                    let halo_r = 30.0 * fx_scale * cfg.orb_intensity * pulse;
                    let stops = [
                        D2D1_GRADIENT_STOP {
                            position: 0.0,
                            color: rgba(palette.orb_core[0], palette.orb_core[1], palette.orb_core[2], 0.95 * master_alpha),
                        },
                        D2D1_GRADIENT_STOP {
                            position: 0.28,
                            color: rgba(or, og, ob, 0.72 * master_alpha),
                        },
                        D2D1_GRADIENT_STOP {
                            position: 0.65,
                            color: rgba(or, og, ob, 0.16 * master_alpha),
                        },
                        D2D1_GRADIENT_STOP {
                            position: 1.0,
                            color: rgba(0.0, 0.0, 0.0, 0.0),
                        },
                    ];
                    if let Ok(stop_col) = ID2D1RenderTarget::CreateGradientStopCollection(ctx, &stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) {
                        let grad_props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                            center: D2D_POINT_2F { x: self.orb_x, y: self.orb_y },
                            gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
                            radiusX: halo_r,
                            radiusY: halo_r,
                        };
                        if let Ok(rad_brush) = ctx.CreateRadialGradientBrush(&grad_props, None, &stop_col) {
                            ctx.FillEllipse(
                                &D2D1_ELLIPSE {
                                    point: D2D_POINT_2F { x: self.orb_x, y: self.orb_y },
                                    radiusX: halo_r,
                                    radiusY: halo_r,
                                },
                                &rad_brush,
                            );
                        }
                    }

                    self.brush.SetColor(&rgba(1.0, 1.0, 1.0, 0.96 * master_alpha));
                    let core_r = 3.4 * fx_scale * pulse;
                    ctx.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: self.orb_x, y: self.orb_y },
                            radiusX: core_r,
                            radiusY: core_r,
                        },
                        &self.brush,
                    );
                }

                // 3. Draw Kinetic Shooting Words with crisp dark shadow halo + active aurora glow
                ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
                let [ar, ag, ab] = palette.accent_rgb;

                for (vi, layout, tw, th) in &word_layouts {
                    let pos = &visible_positions[*vi];
                    let alpha = (pos.opacity * master_alpha).clamp(0.0, 1.0);
                    if alpha <= 0.01 {
                        continue;
                    }

                    let mat = word_transform(tw * 0.5, th * 0.5, pos.scale, pos.rot_deg, pos.x, pos.y);
                    ctx.SetTransform(&mat);

                    // Crisp dark outline/shadow halo so text is readable over ANY light/dark wallpaper
                    self.brush.SetColor(&rgba(0.0, 0.0, 0.0, alpha * 0.78));
                    for &(ox, oy) in &[(-1.2, 1.2), (1.2, 1.2), (0.0, 2.2), (0.0, -0.9)] {
                        ctx.DrawTextLayout(
                            D2D_POINT_2F { x: ox, y: oy },
                            layout,
                            &self.brush,
                            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                        );
                    }

                    // Active word aurora outer halo
                    if pos.is_active {
                        self.brush.SetColor(&rgba(ar, ag, ab, alpha * 0.45 * cfg.orb_intensity));
                        for &(ox, oy) in &[(-1.8, 0.0), (1.8, 0.0), (0.0, -1.8), (0.0, 1.8)] {
                            ctx.DrawTextLayout(
                                D2D_POINT_2F { x: ox, y: oy },
                                layout,
                                &self.brush,
                                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                            );
                        }
                        self.brush.SetColor(&rgba(1.0, 1.0, 1.0, alpha));
                    } else {
                        self.brush.SetColor(&rgba(0.95, 0.98, 1.0, alpha * 0.92));
                    }

                    ctx.DrawTextLayout(
                        D2D_POINT_2F { x: 0.0, y: 0.0 },
                        layout,
                        &self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                }

                ctx.SetTransform(&identity_matrix());

                // 4. Empty / waiting hint when unlocked and no lyrics yet
                if !cfg.locked && visible_positions.is_empty() && !snap.status_hint.is_empty() {
                    self.draw_ui_text(
                        snap.status_hint,
                        16.0,
                        top_bar_h + stage_h * 0.38,
                        dip_w - 32.0,
                        42.0,
                        rgba(0.86, 0.92, 0.98, 0.88),
                        true,
                    );
                }

                // 5. Subtle track whisper at bottom edge
                if cfg.show_track_header && !snap.track_title.is_empty() && (snap.is_playing || !cfg.locked) {
                    let whisper = if snap.track_artist.is_empty() {
                        snap.track_title.to_string()
                    } else {
                        format!("{} · {}", snap.track_title, snap.track_artist)
                    };
                    self.draw_ui_text(
                        &whisper,
                        12.0,
                        dip_h - 19.0,
                        dip_w - 24.0,
                        16.0,
                        rgba(1.0, 1.0, 1.0, 0.56 * master_alpha),
                        true,
                    );
                }
            }

            // 6. Temporary toast pill (shown for 2s on hotkey Lock/Unlock or Offset adjustment)
            if !snap.toast_text.is_empty() {
                ctx.SetTransform(&identity_matrix());
                ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
                let pill_w = (dip_w - 28.0).min(270.0);
                let pill_x = (dip_w - pill_w) * 0.5;
                let pill_y = top_bar_h + 8.0;
                let pill = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: pill_x,
                        top: pill_y,
                        right: pill_x + pill_w,
                        bottom: pill_y + 24.0,
                    },
                    radiusX: 12.0,
                    radiusY: 12.0,
                };
                self.brush.SetColor(&rgba(0.02, 0.045, 0.10, 0.90));
                ctx.FillRoundedRectangle(&pill, &self.brush);
                self.brush.SetColor(&rgba(palette.accent_rgb[0], palette.accent_rgb[1], palette.accent_rgb[2], 0.55));
                ctx.DrawRoundedRectangle(&pill, &self.brush, 1.0, None);
                self.draw_ui_text(
                    snap.toast_text,
                    pill_x + 8.0,
                    pill_y + 1.0,
                    pill_w - 16.0,
                    22.0,
                    rgba(0.88, 0.99, 0.96, 0.96),
                    true,
                );
            }

            let _ = ctx.EndDraw(None, None);
            let _ = self.swap_chain.Present(0, DXGI_PRESENT(0));
        }

        let has_particles = !self.trail.is_empty() || !self.ripples.is_empty() || !self.sparks.is_empty();
        snap.is_playing || has_particles || !snap.toast_text.is_empty() || (cfg.locked && snap.paused_fade_alpha > 0.01 && snap.paused_fade_alpha < 0.99)
    }

    #[allow(clippy::too_many_arguments)]
    fn compute_word_pos(
        w: &LyricWordBubble,
        idx: usize,
        safe_age: f32,
        word_dur: f32,
        is_active: bool,
        now_sec: f32,
        recede_duration: f32,
        cfg: &AppConfig,
        dip_w: f32,
        top_bar_h: f32,
        stage_h: f32,
        center_x: f32,
        spread_x: f32,
        launch_start_y: f32,
        base_focal_y: f32,
        focal_lift_max: f32,
        rise_per_unit: f32,
        fan_per_unit: f32,
        fx_scale: f32,
    ) -> Option<ActiveWordPos> {
        let seed = &w.seed;
        let launch_x = center_x + seed.lane_x * spread_x;
        let focal_y = base_focal_y - seed.focal_lift * focal_lift_max;

        let launch_span = (word_dur * 0.78).clamp(0.16, 0.32);
        let launch_t = ease_out_expo((safe_age / launch_span).min(1.0));
        let shot_y = launch_start_y + (focal_y - launch_start_y) * launch_t;

        let drift_age = (safe_age - launch_span * 0.65).max(0.0);
        let drift_norm = (drift_age / recede_duration).min(1.0);

        let depth_z = drift_age * (0.95 * seed.drift_speed * cfg.float_speed);
        let perspective_scale = 1.0 / (1.0 + depth_z * 0.58);
        let rise_dist = drift_age.powf(0.78) * (rise_per_unit * seed.drift_speed * cfg.float_speed);

        let fan_offset = drift_age.powf(0.85) * (fan_per_unit * seed.fan_dir * seed.drift_speed);
        let sway = (now_sec * (0.9 + seed.drift_speed * 0.45) + idx as f32 * 1.4).sin()
            * (6.0 * fx_scale)
            * drift_norm;

        let pad_x = (dip_w * 0.14).max(34.0);
        let x = (launch_x + fan_offset + sway).clamp(pad_x, (dip_w - pad_x).max(pad_x));
        let y = shot_y - rise_dist;

        let launch_pop = ((safe_age / 0.22).min(1.0) * std::f32::consts::PI).sin() * 0.13;
        let active_boost = if is_active { 0.11 } else { 0.0 };
        let scale = ((0.86 + launch_t * 0.20 + launch_pop + active_boost) * perspective_scale)
            .max(0.30)
            * seed.size_weight;

        let fade_in = (safe_age / 0.11).min(1.0);
        let distance_fade = (1.0 - drift_norm).powf(1.45);
        let top_fade_band = (stage_h * 0.24).max(34.0);
        let top_edge_fade = ((y - top_bar_h + 8.0) / top_fade_band).clamp(0.0, 1.0);
        let opacity = if is_active {
            fade_in.max(0.94)
        } else {
            fade_in * distance_fade * top_edge_fade * 0.86
        };

        if opacity <= 0.008 {
            return None;
        }

        let rot_deg = seed.tilt_deg * (1.0 - launch_t * 0.7 + drift_norm * 0.45);
        Some(ActiveWordPos {
            id: w.id,
            x,
            y,
            opacity,
            scale,
            rot_deg,
            is_active,
            word_idx: idx,
        })
    }

    unsafe fn draw_ui_text(
        &self,
        text: &str,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: D2D1_COLOR_F,
        centered: bool,
    ) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        let fmt = if centered { &self.ui_center_format } else { &self.ui_format };
        if let Ok(layout) = self.dwrite_factory.CreateTextLayout(&wide, fmt, w.max(20.0), h.max(12.0)) {
            self.brush.SetColor(&rgba(0.0, 0.0, 0.0, color.a * 0.82));
            self.d2d_context.DrawTextLayout(
                D2D_POINT_2F { x: x + 0.8, y: y + 1.0 },
                &layout,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
            self.brush.SetColor(&color);
            self.d2d_context.DrawTextLayout(
                D2D_POINT_2F { x, y },
                &layout,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
    }
}
