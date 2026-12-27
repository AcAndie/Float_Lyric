use crate::config::{AppConfig, DisplayMode, ThemeId};
use crate::lrc::{LyricWordBubble, SyncedLine};
use crate::logger;
use std::collections::HashMap;
use windows::core::{Interface, HSTRING};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT,
    D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap1, ID2D1Device, ID2D1DeviceContext, ID2D1Factory, ID2D1Factory1,
    ID2D1RadialGradientBrush, ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_CAP_STYLE_ROUND,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_ELLIPSE,
    D2D1_EXTEND_MODE_CLAMP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2,
    D2D1_PRIMITIVE_BLEND_ADD, D2D1_PRIMITIVE_BLEND_SOURCE_OVER,
    D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_11_0,
};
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
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1, DXGI_ERROR_DEVICE_REMOVED,
    DXGI_ERROR_DEVICE_RESET, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
    DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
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
    emphasis: f32,
    word_idx: usize,
    line_index: usize,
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
    /// Smooth 0.15..1.0 dim factor when cursor hovers over a locked click-through overlay
    pub hover_dim_alpha: f32,
    /// Smooth 0.0..1.0 visibility of the unlocked edit border & top drag bar (0.0 when locked!)
    pub chrome_alpha: f32,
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

struct GpuPipeline {
    d3d_device: ID3D11Device,
    d2d_factory: ID2D1Factory1,
    d2d_device: ID2D1Device,
    d2d_context: ID2D1DeviceContext,
    swap_chain: IDXGISwapChain1,
    dcomp_device: IDCompositionDevice,
    dcomp_target: IDCompositionTarget,
    dcomp_visual: IDCompositionVisual,
    round_stroke: ID2D1StrokeStyle,
    brush: ID2D1SolidColorBrush,
}

fn is_device_lost_hr(hr: windows::core::HRESULT) -> bool {
    hr == D2DERR_RECREATE_TARGET
        || hr == DXGI_ERROR_DEVICE_REMOVED
        || hr == DXGI_ERROR_DEVICE_RESET
}

pub struct Direct2DRenderer {
    hwnd: HWND,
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
    orb_brush: Option<ID2D1RadialGradientBrush>,
    orb_brush_theme: Option<ThemeId>,
    word_format_font_px: i32,
    word_format: IDWriteTextFormat,
    line_format_font_px: i32,
    line_format: IDWriteTextFormat,
    sub_line_format: IDWriteTextFormat,
    ui_format: IDWriteTextFormat,
    ui_center_format: IDWriteTextFormat,
    target_bitmap: Option<ID2D1Bitmap1>,
    width: u32,
    height: u32,
    dpi: f32,

    // Cached word layouts (bounded to active/recent window)
    layout_cache: HashMap<u64, CachedWordLayout>,

    // Particle & sliding orb animation state (KineticBurst)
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

    // Smooth vertical scroll state (SoftScroll)
    scroll_line_pos: f32,
    scroll_initialized: bool,
}

impl Direct2DRenderer {
    unsafe fn create_d3d_device(driver: D3D_DRIVER_TYPE) -> windows::core::Result<ID3D11Device> {
        let mut d3d_device_opt: Option<ID3D11Device> = None;
        let feature_levels = [D3D_FEATURE_LEVEL_11_0];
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
    ) -> windows::core::Result<GpuPipeline> {
        let d3d_device = match Self::create_d3d_device(D3D_DRIVER_TYPE_HARDWARE) {
            Ok(dev) => dev,
            Err(e) => {
                logger::log_warn(&format!(
                    "Hardware D3D11 device failed ({e}); falling back to WARP software adapter"
                ));
                Self::create_d3d_device(D3D_DRIVER_TYPE_WARP)?
            }
        };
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
            d3d_device,
            d2d_factory,
            d2d_device,
            d2d_context,
            swap_chain,
            dcomp_device,
            dcomp_target,
            dcomp_visual,
            round_stroke,
            brush,
        })
    }

    pub fn new(hwnd: HWND, width: u32, height: u32, dpi: f32) -> windows::core::Result<Self> {
        unsafe {
            let safe_w = width.max(64);
            let safe_h = height.max(64);
            let gpu = Self::create_gpu_pipeline(hwnd, safe_w, safe_h)?;
            let dwrite_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            let word_format = Self::create_text_format(&dwrite_factory, 24.0, true, false, false)?;
            let line_format = Self::create_text_format(&dwrite_factory, 21.0, true, true, true)?;
            let sub_line_format = Self::create_text_format(&dwrite_factory, 14.5, false, true, true)?;
            let ui_format = Self::create_text_format(&dwrite_factory, 11.5, false, false, false)?;
            let ui_center_format =
                Self::create_text_format(&dwrite_factory, 11.0, false, true, true)?;

            let mut renderer = Self {
                hwnd,
                _d3d_device: gpu.d3d_device,
                _d2d_factory: gpu.d2d_factory,
                _d2d_device: gpu.d2d_device,
                d2d_context: gpu.d2d_context,
                swap_chain: gpu.swap_chain,
                dcomp_device: gpu.dcomp_device,
                _dcomp_target: gpu.dcomp_target,
                _dcomp_visual: gpu.dcomp_visual,
                dwrite_factory,
                round_stroke: gpu.round_stroke,
                brush: gpu.brush,
                orb_brush: None,
                orb_brush_theme: None,
                word_format_font_px: 24,
                word_format,
                line_format_font_px: 21,
                line_format,
                sub_line_format,
                ui_format,
                ui_center_format,
                target_bitmap: None,
                width: safe_w,
                height: safe_h,
                dpi: dpi.max(96.0),
                layout_cache: HashMap::new(),
                orb_x: (safe_w as f32 / (dpi.max(96.0) / 96.0)) * 0.5,
                orb_y: (safe_h as f32 / (dpi.max(96.0) / 96.0)) * 0.72,
                last_active_id: 0,
                slide_from_x: 0.0,
                slide_from_y: 0.0,
                slide_progress: 1.0,
                trail: Vec::with_capacity(28),
                sparks: Vec::with_capacity(24),
                ripples: Vec::with_capacity(10),
                rng_state: 0x9E37_79B9,
                scroll_line_pos: 0.0,
                scroll_initialized: false,
            };

            renderer.bind_backbuffer()?;
            Ok(renderer)
        }
    }

    fn recreate_device(&mut self) {
        unsafe {
            self.d2d_context.SetTarget(None);
            self.target_bitmap = None;
            self.orb_brush = None;
            self.orb_brush_theme = None;

            match Self::create_gpu_pipeline(self.hwnd, self.width, self.height) {
                Ok(gpu) => {
                    self._d3d_device = gpu.d3d_device;
                    self._d2d_factory = gpu.d2d_factory;
                    self._d2d_device = gpu.d2d_device;
                    self.d2d_context = gpu.d2d_context;
                    self.swap_chain = gpu.swap_chain;
                    self.dcomp_device = gpu.dcomp_device;
                    self._dcomp_target = gpu.dcomp_target;
                    self._dcomp_visual = gpu.dcomp_visual;
                    self.round_stroke = gpu.round_stroke;
                    self.brush = gpu.brush;
                    self.layout_cache.clear();
                    if let Err(e) = self.bind_backbuffer() {
                        logger::log_warn(&format!("bind_backbuffer failed after recreate: {e}"));
                    } else {
                        logger::log_info("Direct2D/DXGI device successfully recreated");
                    }
                }
                Err(e) => {
                    logger::log_warn(&format!("Failed to recreate GPU pipeline: {e}"));
                }
            }
        }
    }

    fn ensure_orb_brush(&mut self, theme: ThemeId) {
        if self.orb_brush_theme == Some(theme) && self.orb_brush.is_some() {
            return;
        }
        let palette = theme.palette();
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
        unsafe {
            if let Ok(stop_col) = ID2D1RenderTarget::CreateGradientStopCollection(
                &self.d2d_context,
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
                    self.d2d_context
                        .CreateRadialGradientBrush(&grad_props, None, &stop_col)
                {
                    self.orb_brush = Some(rad_brush);
                    self.orb_brush_theme = Some(theme);
                }
            }
        }
    }

    fn ensure_line_formats(&mut self, font_px: i32) {
        if self.line_format_font_px == font_px {
            return;
        }
        if let Ok(main_fmt) =
            Self::create_text_format(&self.dwrite_factory, font_px as f32, true, true, true)
        {
            self.line_format = main_fmt;
            self.line_format_font_px = font_px;
        }
        let sub_px = (font_px as f32 * 0.68).clamp(11.5, 22.0);
        if let Ok(sub_fmt) =
            Self::create_text_format(&self.dwrite_factory, sub_px, false, true, true)
        {
            self.sub_line_format = sub_fmt;
        }
    }

    fn create_text_format(
        factory: &IDWriteFactory,
        size: f32,
        bold: bool,
        centered: bool,
        wrap: bool,
    ) -> windows::core::Result<IDWriteTextFormat> {
        unsafe {
            let font = HSTRING::from("Segoe UI Variable Display");
            let locale = HSTRING::from("vi-VN");
            let fmt = factory.CreateTextFormat(
                &font,
                None,
                if bold {
                    DWRITE_FONT_WEIGHT_SEMI_BOLD
                } else {
                    DWRITE_FONT_WEIGHT_MEDIUM
                },
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                &locale,
            )?;
            let _ = fmt.SetWordWrapping(if wrap {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            });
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
            let bitmap = self
                .d2d_context
                .CreateBitmapFromDxgiSurface(&surface, Some(&bmp_props))?;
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
            let res = self.swap_chain.ResizeBuffers(
                2,
                w,
                h,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_SWAP_CHAIN_FLAG(0),
            );
            if let Err(e) = res {
                if is_device_lost_hr(e.code()) {
                    logger::log_warn(&format!("ResizeBuffers hit device loss ({e}); recreating"));
                    self.recreate_device();
                    return;
                }
            }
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
        self.scroll_line_pos = 0.0;
        self.scroll_initialized = false;
    }

    fn next_rand(&mut self) -> f32 {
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
            max_radius: (24.0 + intensity * 12.0) * fx_scale,
            alpha: 0.48,
        });

        // Subtle, non-distracting luminous motes
        let count = if fx_scale < 0.7 { 3 } else { 4 };
        for _ in 0..count {
            let r1 = self.next_rand();
            let r2 = self.next_rand();
            let r3 = self.next_rand();
            let r4 = self.next_rand();
            let angle = -std::f32::consts::FRAC_PI_2 + (r1 - 0.5) * std::f32::consts::PI * 0.95;
            let speed = (18.0 + r2 * 42.0) * fx_scale;
            self.sparks.push(BurstSpark {
                x,
                y,
                vx: angle.cos() * speed,
                vy: angle.sin() * speed - 10.0 * fx_scale,
                life: 0.0,
                max_life: 0.34 + r3 * 0.28,
                size: (1.0 + r4 * 1.2) * fx_scale.max(0.65),
            });
        }
    }

    fn get_or_create_word_layout(
        &mut self,
        id: u64,
        text: &str,
        font_px: i32,
    ) -> Option<(IDWriteTextLayout, f32, f32)> {
        if self.word_format_font_px != font_px {
            if let Ok(fmt) =
                Self::create_text_format(&self.dwrite_factory, font_px as f32, true, false, false)
            {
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

        let chrome = snap.chrome_alpha.clamp(0.0, 1.0);
        let top_bar_h = if !cfg.locked && chrome > 0.02 { 28.0 } else { 0.0 };
        let stage_h = (dip_h - top_bar_h).max(60.0);
        let fx_scale = (dip_w / 520.0).min(stage_h / 280.0).clamp(0.55, 1.0);

        // Master lyric alpha: obeys pause/stop auto-hide AND locked hover-fade cleanly!
        let master_alpha = (snap.paused_fade_alpha * snap.hover_dim_alpha).clamp(0.0, 1.0);

        // Choose rendering mode (live wall captions always use KineticBurst)
        let effective_mode = if snap.is_live_wall_mode || snap.lines.is_empty() {
            DisplayMode::KineticBurst
        } else {
            cfg.display_mode
        };

        // Precompute mode-specific state BEFORE BeginDraw
        let mut visible_positions: Vec<ActiveWordPos> = Vec::new();
        let mut word_layouts: Vec<(usize, IDWriteTextLayout, f32, f32)> = Vec::new();
        let mut active_word_idx: Option<usize> = None;
        let mut active_pos: Option<(u64, f32, f32)> = None;
        let has_lyrics_visible;
        let mut scroll_animating = false;

        if effective_mode == DisplayMode::KineticBurst {
            let font_px =
                ((dip_w * 0.062).min(stage_h * 0.145) * cfg.bubble_scale).clamp(15.0, 42.0) as i32;
            let (lead_dur, hold_after, exit_dur) =
                Self::kinetic_zone_timings(stage_h, cfg.float_speed);
            let max_visible_words = ((stage_h / 7.0) as usize).clamp(24, 96);

            let list = snap.bubbles;
            if snap.is_live_wall_mode {
                let start = list.len().saturating_sub(max_visible_words.min(36));
                if !list.is_empty() {
                    active_word_idx = Some(list.len() - 1);
                }
                for (idx, w) in list.iter().enumerate().skip(start) {
                    let age = snap.now_sec - w.spawn_wall_sec.unwrap_or(snap.now_sec);
                    if age < -0.02 || age > 0.45 + hold_after + exit_dur {
                        continue;
                    }
                    if let Some(pos) = Self::compute_three_zone_word_pos(
                        w,
                        idx,
                        age as f32,
                        0.45,
                        active_word_idx == Some(idx),
                        0.28,
                        hold_after as f32,
                        exit_dur as f32,
                        dip_w,
                        top_bar_h,
                        stage_h,
                    ) {
                        visible_positions.push(pos);
                    }
                }
            } else if !list.is_empty() {
                // Look-ahead into future (`+ lead_dur`) so upcoming lyrics shoot up into bottom 1/4!
                let min_time = snap.effective_time - (hold_after + exit_dur + 1.5);
                let max_time = snap.effective_time + lead_dur + 0.12;
                let start_idx = list.partition_point(|b| b.end_time < min_time);
                let end_idx = list.partition_point(|b| b.start_time <= max_time);

                // Active word is strictly the word currently being sung (never jumps early to preview words!)
                for idx in start_idx..end_idx {
                    let w = &list[idx];
                    if snap.effective_time >= w.start_time && snap.effective_time < w.end_time {
                        active_word_idx = Some(idx);
                        break;
                    }
                    if snap.effective_time < w.start_time {
                        if idx > 0 && snap.effective_time - list[idx - 1].end_time < 0.85 {
                            active_word_idx = Some(idx - 1);
                        }
                        break;
                    }
                }
                if active_word_idx.is_none() && end_idx > 0 {
                    for idx in (start_idx..end_idx).rev() {
                        let w = &list[idx];
                        if snap.effective_time >= w.start_time {
                            if snap.effective_time - w.end_time < 0.95 {
                                active_word_idx = Some(idx);
                            }
                            break;
                        }
                    }
                }

                let capped_start = start_idx.max(end_idx.saturating_sub(max_visible_words));
                for (idx, w) in list.iter().enumerate().take(end_idx).skip(capped_start) {
                    let rel_t = snap.effective_time - w.start_time;
                    let word_dur = (w.end_time - w.start_time).max(0.20);
                    if rel_t < -lead_dur || rel_t > word_dur + hold_after + exit_dur {
                        continue;
                    }
                    let is_active = active_word_idx == Some(idx)
                        && snap.effective_time >= w.start_time
                        && snap.effective_time <= w.end_time + 0.10;

                    if let Some(pos) = Self::compute_three_zone_word_pos(
                        w,
                        idx,
                        rel_t as f32,
                        word_dur as f32,
                        is_active,
                        lead_dur as f32,
                        hold_after as f32,
                        exit_dur as f32,
                        dip_w,
                        top_bar_h,
                        stage_h,
                    ) {
                        visible_positions.push(pos);
                    }
                }
            }

            has_lyrics_visible = !visible_positions.is_empty();

            active_pos = active_word_idx
                .and_then(|ai| visible_positions.iter().find(|p| p.word_idx == ai))
                .map(|p| (p.id, p.x, p.y));

            if cfg.fx_enabled {
                if let Some((aid, ax, ay)) = active_pos {
                    if aid != self.last_active_id {
                        self.slide_from_x = self.orb_x;
                        self.slide_from_y = self.orb_y;
                        self.slide_progress = 0.0;
                        self.trigger_launch_fx(ax, ay, cfg.orb_intensity, fx_scale);
                        self.last_active_id = aid;
                    }
                    self.slide_progress = (self.slide_progress + dt * 7.2).min(1.0);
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
                    let idle_x =
                        dip_w * 0.5 + (snap.now_sec as f32 * 0.85).sin() * (22.0 * fx_scale);
                    let idle_y = top_bar_h
                        + stage_h * 0.58
                        + (snap.now_sec as f32 * 1.0).cos() * (6.0 * fx_scale);
                    let k = (dt * 3.0).min(1.0);
                    self.orb_x += (idle_x - self.orb_x) * k;
                    self.orb_y += (idle_y - self.orb_y) * k;
                }

                if snap.is_playing && active_pos.is_some() {
                    self.trail.push(TrailPoint {
                        x: self.orb_x,
                        y: self.orb_y,
                        age: 0.0,
                    });
                }
            } else {
                self.trail.clear();
                self.ripples.clear();
                self.sparks.clear();
            }

            self.trail.retain_mut(|tp| {
                tp.age += dt;
                tp.age <= 0.28
            });
            if self.trail.len() > 16 {
                let excess = self.trail.len() - 16;
                self.trail.drain(0..excess);
            }

            self.ripples.retain_mut(|r| {
                r.radius +=
                    (r.max_radius - r.radius) * (dt * 7.0).min(1.0) + dt * 14.0 * fx_scale;
                r.alpha -= dt * 1.9;
                r.alpha > 0.01
            });

            self.sparks.retain_mut(|sp| {
                sp.life += dt;
                sp.vx *= 0.95;
                sp.vy *= 0.95;
                sp.x += sp.vx * dt;
                sp.y += sp.vy * dt;
                sp.life < sp.max_life
            });

            visible_positions.sort_by(|a, b| {
                let za = if a.is_active { 10.0 } else { a.scale };
                let zb = if b.is_active { 10.0 } else { b.scale };
                za.partial_cmp(&zb).unwrap_or(std::cmp::Ordering::Equal)
            });

            self.ensure_orb_brush(cfg.theme);

            word_layouts.reserve(visible_positions.len());
            for (vi, pos) in visible_positions.iter().enumerate() {
                let w = &list[pos.word_idx];
                if let Some((layout, tw, th)) =
                    self.get_or_create_word_layout(w.id, &w.text, font_px)
                {
                    word_layouts.push((vi, layout, tw, th));
                }
            }
        } else {
            // Line-based modes (SoftScroll / KaraokeLine)
            let line_font_px =
                ((dip_w * 0.052).min(stage_h * 0.14) * cfg.bubble_scale).clamp(14.0, 34.0) as i32;
            self.ensure_line_formats(line_font_px);
            has_lyrics_visible = !snap.lines.is_empty();
            if let Some(target_idx) = Self::find_active_line_idx(snap.lines, snap.effective_time) {
                let target = target_idx as f32;
                if !self.scroll_initialized || (target - self.scroll_line_pos).abs() > 4.0 {
                    self.scroll_line_pos = target;
                    self.scroll_initialized = true;
                } else {
                    let k = (dt * 8.0).min(1.0);
                    self.scroll_line_pos += (target - self.scroll_line_pos) * k;
                    if (target - self.scroll_line_pos).abs() > 0.005 {
                        scroll_animating = true;
                    }
                }
            }
        }

        unsafe {
            let ctx = &self.d2d_context;
            ctx.BeginDraw();
            ctx.SetTransform(&identity_matrix());
            ctx.Clear(Some(&rgba(0.0, 0.0, 0.0, 0.0)));

            // 1. Optional backdrop & hover-to-reveal edit chrome
            // - Locked: 0% edit border/header; backdrop is strictly cfg.backdrop_opacity * master_alpha (0 when Hidden!)
            // - Unlocked: if backdrop_opacity == 0.0 ("Ẩn nền"), edit frame appears ONLY when hovered/dragging!
            let base_bg = cfg.backdrop_opacity * master_alpha;
            let edit_bg = if !cfg.locked { 0.44 * chrome } else { 0.0 };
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
                self.brush.SetColor(&rgba(0.024, 0.047, 0.106, bg_alpha));
                ctx.FillRoundedRectangle(&rr, &self.brush);

                if !cfg.locked && chrome > 0.02 {
                    self.brush.SetColor(&rgba(
                        palette.accent_rgb[0],
                        palette.accent_rgb[1],
                        palette.accent_rgb[2],
                        0.46 * chrome,
                    ));
                    ctx.DrawRoundedRectangle(&rr, &self.brush, 1.25, None);

                    let bar_rect = D2D_RECT_F {
                        left: 1.5,
                        top: 1.5,
                        right: dip_w - 1.5,
                        bottom: top_bar_h,
                    };
                    self.brush.SetColor(&rgba(0.02, 0.043, 0.094, 0.80 * chrome));
                    ctx.FillRectangle(&bar_rect, &self.brush);

                    let lock_btn_w = 88.0f32;
                    let lock_btn_x = (dip_w - lock_btn_w - 6.0).max(80.0);
                    let header_w = (lock_btn_x - 14.0).max(40.0);

                    let header_text = if snap.track_title.is_empty() {
                        "Float Lyric · Kéo đặt góc / Chuột phải".to_string()
                    } else if snap.source_badge.is_empty() {
                        snap.track_title.to_string()
                    } else {
                        format!("{}  ·  {}", snap.track_title, snap.source_badge)
                    };
                    self.draw_ui_text(
                        &header_text,
                        10.0,
                        2.0,
                        header_w,
                        top_bar_h - 4.0,
                        rgba(0.92, 0.96, 1.0, 0.94 * chrome),
                        false,
                    );

                    // 1-click [Khóa & Ẩn] pill button on the top-right of the unlocked edit bar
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
                    self.brush.SetColor(&rgba(
                        palette.accent_rgb[0],
                        palette.accent_rgb[1],
                        palette.accent_rgb[2],
                        0.26 * chrome,
                    ));
                    ctx.FillRoundedRectangle(&lock_pill, &self.brush);
                    self.brush.SetColor(&rgba(
                        palette.accent_rgb[0],
                        palette.accent_rgb[1],
                        palette.accent_rgb[2],
                        0.72 * chrome,
                    ));
                    ctx.DrawRoundedRectangle(&lock_pill, &self.brush, 1.0, None);
                    self.draw_ui_text(
                        "Khóa & Ẩn",
                        lock_btn_x,
                        3.5,
                        lock_btn_w,
                        top_bar_h - 7.0,
                        rgba(0.95, 1.0, 0.99, 0.98 * chrome),
                        true,
                    );
                }
            }

            if master_alpha > 0.01 {
                match effective_mode {
                    DisplayMode::KineticBurst => {
                        self.draw_kinetic_stage(
                            snap,
                            &visible_positions,
                            &word_layouts,
                            active_word_idx,
                            active_pos,
                            master_alpha,
                            fx_scale,
                        );
                    }
                    DisplayMode::SoftScroll => {
                        self.draw_soft_scroll_stage(
                            snap,
                            dip_w,
                            top_bar_h,
                            stage_h,
                            master_alpha,
                        );
                    }
                    DisplayMode::KaraokeLine => {
                        self.draw_karaoke_line_stage(
                            snap,
                            dip_w,
                            top_bar_h,
                            stage_h,
                            master_alpha,
                        );
                    }
                }

                ctx.SetTransform(&identity_matrix());

                // Subtle track whisper at bottom edge
                if cfg.show_track_header && !snap.track_title.is_empty() && snap.is_playing {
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
                        rgba(1.0, 1.0, 1.0, 0.52 * master_alpha),
                        true,
                    );
                }
            }

            // Waiting / status hint (visible inside unlocked edit frame; 100% hidden when locked)
            if !cfg.locked
                && chrome > 0.05
                && (!has_lyrics_visible || master_alpha <= 0.02)
                && !snap.status_hint.is_empty()
            {
                ctx.SetTransform(&identity_matrix());
                ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
                self.draw_ui_text(
                    snap.status_hint,
                    16.0,
                    top_bar_h + stage_h * 0.36,
                    dip_w - 32.0,
                    46.0,
                    rgba(0.86, 0.92, 0.98, 0.88 * chrome),
                    true,
                );
            }

            // Temporary toast pill (shown for ~2.3s on Lock/Unlock or Offset adjustment)
            if !snap.toast_text.is_empty() {
                ctx.SetTransform(&identity_matrix());
                ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
                let pill_w = (dip_w - 24.0).min(290.0);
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
                self.brush.SetColor(&rgba(0.02, 0.045, 0.10, 0.92));
                ctx.FillRoundedRectangle(&pill, &self.brush);
                self.brush.SetColor(&rgba(
                    palette.accent_rgb[0],
                    palette.accent_rgb[1],
                    palette.accent_rgb[2],
                    0.55,
                ));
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

            let end_res = ctx.EndDraw(None, None);
            let pres_hr = self.swap_chain.Present(0, DXGI_PRESENT(0));

            let lost_end = end_res.as_ref().err().is_some_and(|e| is_device_lost_hr(e.code()));
            let lost_present = is_device_lost_hr(pres_hr);
            if lost_end || lost_present {
                logger::log_warn(&format!(
                    "GPU device lost (EndDraw={:?}, Present=0x{:08X}); recovering...",
                    end_res.err().map(|e| e.code().0),
                    pres_hr.0
                ));
                self.recreate_device();
                return true;
            }
        }

        let has_particles =
            !self.trail.is_empty() || !self.ripples.is_empty() || !self.sparks.is_empty();
        let chrome_fading = !cfg.locked && chrome > 0.01 && chrome < 0.99;
        let pause_fading = snap.paused_fade_alpha > 0.01 && snap.paused_fade_alpha < 0.99;
        let hover_dim_fading = snap.hover_dim_alpha > 0.18 && snap.hover_dim_alpha < 0.99;
        snap.is_playing
            || has_particles
            || scroll_animating
            || !snap.toast_text.is_empty()
            || chrome_fading
            || pause_fading
            || hover_dim_fading
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_kinetic_stage(
        &self,
        snap: &RenderSnapshot<'_>,
        visible_positions: &[ActiveWordPos],
        word_layouts: &[(usize, IDWriteTextLayout, f32, f32)],
        active_word_idx: Option<usize>,
        active_pos: Option<(u64, f32, f32)>,
        master_alpha: f32,
        fx_scale: f32,
    ) {
        let ctx = &self.d2d_context;
        let cfg = snap.cfg;
        let palette = cfg.theme.palette();

        // 2. Subtle Luminous Light Effects (when fx_enabled)
        if cfg.fx_enabled {
            ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_ADD);
            let [or, og, ob] = palette.orb_rgb;

            // Delicate connecting filament ONLY between adjacent words on the SAME line
            if let Some(ai) = active_word_idx {
                let chain_start = ai.saturating_sub(2);
                for k in chain_start..ai {
                    let pa = visible_positions.iter().find(|p| p.word_idx == k);
                    let pb = visible_positions.iter().find(|p| p.word_idx == k + 1);
                    if let (Some(a), Some(b)) = (pa, pb) {
                        if a.line_index == b.line_index {
                            let alpha = a.opacity.min(b.opacity)
                                * 0.24
                                * cfg.orb_intensity
                                * master_alpha;
                            if alpha > 0.01 {
                                self.brush.SetColor(&rgba(or, og, ob, alpha));
                                ctx.DrawLine(
                                    D2D_POINT_2F { x: a.x, y: a.y },
                                    D2D_POINT_2F { x: b.x, y: b.y },
                                    &self.brush,
                                    1.1 * fx_scale.max(0.7),
                                    &self.round_stroke,
                                );
                            }
                        }
                    }
                }
            }

            // Soft comet streak behind sliding orb
            if self.trail.len() > 2 {
                for i in 1..self.trail.len() {
                    let p0 = &self.trail[i - 1];
                    let p1 = &self.trail[i];
                    let life_ratio = (1.0 - p1.age / 0.28).max(0.0);
                    let alpha =
                        life_ratio * life_ratio * 0.34 * cfg.orb_intensity * master_alpha;
                    if alpha > 0.01 {
                        self.brush.SetColor(&rgba(or, og, ob, alpha));
                        let lw = (life_ratio * 3.0 * fx_scale * cfg.orb_intensity).max(0.7);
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

            // Soft arrival ripples
            for r in &self.ripples {
                let alpha = r.alpha * 0.36 * master_alpha;
                if alpha > 0.01 {
                    self.brush.SetColor(&rgba(or, og, ob, alpha));
                    ctx.DrawEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: r.x, y: r.y },
                            radiusX: r.radius,
                            radiusY: r.radius,
                        },
                        &self.brush,
                        1.0 * fx_scale.max(0.75),
                        None,
                    );
                }
            }

            // Soft sparks
            for sp in &self.sparks {
                let ratio = 1.0 - (sp.life / sp.max_life);
                let alpha = ratio * 0.65 * cfg.orb_intensity * master_alpha;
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

            // Radiant sliding light orb (cached radial gradient brush)
            if active_pos.is_some() {
                let pulse = 1.0 + ((snap.now_sec as f32) * 4.0).sin() * 0.05;
                let halo_r = 24.0 * fx_scale * cfg.orb_intensity * pulse;
                if let Some(ref rad_brush) = self.orb_brush {
                    rad_brush.SetCenter(D2D_POINT_2F {
                        x: self.orb_x,
                        y: self.orb_y,
                    });
                    rad_brush.SetRadiusX(halo_r);
                    rad_brush.SetRadiusY(halo_r);
                    rad_brush.SetOpacity(master_alpha * 0.82);
                    ctx.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F {
                                x: self.orb_x,
                                y: self.orb_y,
                            },
                            radiusX: halo_r,
                            radiusY: halo_r,
                        },
                        rad_brush,
                    );
                }
            }
        }

        // 3. Draw Readable Kinetic Words with crisp dark shadow halo + active aurora highlight
        ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
        let [ar, ag, ab] = palette.accent_rgb;

        for (vi, layout, tw, th) in word_layouts {
            let pos = &visible_positions[*vi];
            let alpha = (pos.opacity * master_alpha).clamp(0.0, 1.0);
            if alpha <= 0.01 {
                continue;
            }

            let mat = word_transform(tw * 0.5, th * 0.5, pos.scale, pos.rot_deg, pos.x, pos.y);
            ctx.SetTransform(&mat);

            // Crisp dark outline/shadow halo so text stays 100% readable on both light and dark wallpapers
            self.brush.SetColor(&rgba(0.0, 0.0, 0.0, alpha * 0.84));
            for &(ox, oy) in &[(-1.2, 1.2), (1.2, 1.2), (0.0, 2.0), (0.0, -0.9)] {
                ctx.DrawTextLayout(
                    D2D_POINT_2F { x: ox, y: oy },
                    layout,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }

            if pos.is_active {
                let glow_boost = (0.36 + (pos.emphasis - 0.8).max(0.0) * 0.45).min(0.65);
                self.brush
                    .SetColor(&rgba(ar, ag, ab, alpha * glow_boost * cfg.orb_intensity));
                for &(ox, oy) in &[(-1.6, 0.0), (1.6, 0.0), (0.0, -1.6), (0.0, 1.6)] {
                    ctx.DrawTextLayout(
                        D2D_POINT_2F { x: ox, y: oy },
                        layout,
                        &self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                }
                self.brush.SetColor(&rgba(1.0, 1.0, 1.0, alpha));
            } else {
                // Slightly softer tone for quick passing words, extra crisp for emphasized words
                let tone = if pos.emphasis < 0.88 {
                    0.86
                } else if pos.emphasis > 1.15 {
                    0.98
                } else {
                    0.93
                };
                self.brush.SetColor(&rgba(0.95, 0.98, 1.0, alpha * tone));
            }

            ctx.DrawTextLayout(
                D2D_POINT_2F { x: 0.0, y: 0.0 },
                layout,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
    }

    /// Mode 2: Apple-Music-like smooth vertical 3-line scroll (straight, readable, calm rising motion)
    unsafe fn draw_soft_scroll_stage(
        &self,
        snap: &RenderSnapshot<'_>,
        dip_w: f32,
        top_bar_h: f32,
        stage_h: f32,
        master_alpha: f32,
    ) {
        let ctx = &self.d2d_context;
        ctx.SetTransform(&identity_matrix());
        ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);

        let lines = snap.lines;
        if lines.is_empty() {
            return;
        }

        // Check for instrumental break (>7s until next line)
        if let Some(wait_sec) = Self::instrumental_break_remaining(lines, snap.effective_time) {
            self.draw_breathing_dots(
                dip_w * 0.5,
                top_bar_h + stage_h * 0.5,
                snap.now_sec as f32,
                wait_sec,
                snap.cfg.theme,
                master_alpha,
            );
            return;
        }

        let center_y = top_bar_h + stage_h * 0.48;
        let row_step = (stage_h * 0.28).clamp(34.0, 62.0);
        let max_w = (dip_w - 28.0).max(80.0);
        let [ar, ag, ab] = snap.cfg.theme.palette().accent_rgb;

        let center_idx = self.scroll_line_pos.round().max(0.0) as usize;
        let lo = center_idx.saturating_sub(2);
        let hi = (center_idx + 2).min(lines.len().saturating_sub(1));

        for (idx, line) in lines.iter().enumerate().take(hi + 1).skip(lo) {
            let offset = idx as f32 - self.scroll_line_pos;
            let dist = offset.abs();
            if dist > 1.55 {
                continue;
            }
            let alpha = ((1.0 - dist * 0.62).clamp(0.0, 1.0)) * master_alpha;
            if alpha <= 0.02 {
                continue;
            }

            let y = center_y + offset * row_step;
            let scale = 1.0 - (dist * 0.14).min(0.22);
            let is_center = dist < 0.35;

            let wide: Vec<u16> = line.text.encode_utf16().collect();
            if let Ok(layout) =
                self.dwrite_factory
                    .CreateTextLayout(&wide, &self.line_format, max_w, row_step * 1.15)
            {
                let mut metrics = DWRITE_TEXT_METRICS::default();
                let _ = layout.GetMetrics(&mut metrics);
                let box_h = row_step * 1.15;
                let mat = word_transform(max_w * 0.5, box_h * 0.5, scale, 0.0, dip_w * 0.5, y);
                ctx.SetTransform(&mat);

                self.brush.SetColor(&rgba(0.0, 0.0, 0.0, alpha * 0.82));
                for &(ox, oy) in &[(-1.1, 1.1), (1.1, 1.1), (0.0, 1.8)] {
                    ctx.DrawTextLayout(
                        D2D_POINT_2F { x: ox, y: oy },
                        &layout,
                        &self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                }

                if is_center {
                    self.brush.SetColor(&rgba(ar, ag, ab, alpha * 0.34));
                    for &(ox, oy) in &[(-1.2, 0.0), (1.2, 0.0)] {
                        ctx.DrawTextLayout(
                            D2D_POINT_2F { x: ox, y: oy },
                            &layout,
                            &self.brush,
                            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                        );
                    }
                    self.brush.SetColor(&rgba(1.0, 1.0, 1.0, alpha));
                } else {
                    self.brush.SetColor(&rgba(0.90, 0.95, 1.0, alpha * 0.72));
                }

                ctx.DrawTextLayout(
                    D2D_POINT_2F { x: 0.0, y: 0.0 },
                    &layout,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }

            // Bilingual secondary line beneath the centered active line
            if is_center && snap.cfg.show_translation {
                if let Some(ref sec) = line.secondary {
                    ctx.SetTransform(&identity_matrix());
                    self.draw_sub_line_text(
                        sec,
                        14.0,
                        y + row_step * 0.42,
                        max_w,
                        24.0,
                        rgba(ar, ag, ab, alpha * 0.88),
                    );
                }
            }
        }
    }

    /// Mode 3: Fixed 2-line horizontal karaoke with word-level sweep highlight & bilingual subtitle
    unsafe fn draw_karaoke_line_stage(
        &self,
        snap: &RenderSnapshot<'_>,
        dip_w: f32,
        top_bar_h: f32,
        stage_h: f32,
        master_alpha: f32,
    ) {
        let ctx = &self.d2d_context;
        ctx.SetTransform(&identity_matrix());
        ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);

        let lines = snap.lines;
        if lines.is_empty() {
            return;
        }

        if let Some(wait_sec) = Self::instrumental_break_remaining(lines, snap.effective_time) {
            self.draw_breathing_dots(
                dip_w * 0.5,
                top_bar_h + stage_h * 0.5,
                snap.now_sec as f32,
                wait_sec,
                snap.cfg.theme,
                master_alpha,
            );
            return;
        }

        let Some(active_idx) = Self::find_active_line_idx(lines, snap.effective_time) else {
            return;
        };
        let line = &lines[active_idx];
        let max_w = (dip_w - 28.0).max(80.0);
        let main_h = (stage_h * 0.44).clamp(36.0, 82.0);
        let main_y = top_bar_h + stage_h * 0.22;
        let [ar, ag, ab] = snap.cfg.theme.palette().accent_rgb;

        let progress = Self::compute_line_karaoke_progress(line, snap.bubbles, snap.effective_time);

        let wide: Vec<u16> = line.text.encode_utf16().collect();
        if let Ok(layout) =
            self.dwrite_factory
                .CreateTextLayout(&wide, &self.line_format, max_w, main_h)
        {
            let mut metrics = DWRITE_TEXT_METRICS::default();
            let _ = layout.GetMetrics(&mut metrics);
            let origin = D2D_POINT_2F { x: 14.0, y: main_y };

            // Dark outline for high contrast
            self.brush.SetColor(&rgba(0.0, 0.0, 0.0, master_alpha * 0.85));
            for &(ox, oy) in &[(-1.2, 1.2), (1.2, 1.2), (0.0, 2.0), (0.0, -0.8)] {
                ctx.DrawTextLayout(
                    D2D_POINT_2F {
                        x: origin.x + ox,
                        y: origin.y + oy,
                    },
                    &layout,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }

            // Base (unsung) layer
            self.brush.SetColor(&rgba(0.88, 0.94, 1.0, master_alpha * 0.52));
            ctx.DrawTextLayout(
                origin,
                &layout,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );

            // Clipped (sung) radiant karaoke sweep layer
            let text_left = origin.x + metrics.left;
            let sweep_right = text_left + metrics.widthIncludingTrailingWhitespace * progress;
            let clip = D2D_RECT_F {
                left: 0.0,
                top: main_y - 4.0,
                right: sweep_right,
                bottom: main_y + main_h + 4.0,
            };
            ctx.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            self.brush.SetColor(&rgba(ar, ag, ab, master_alpha * 0.42));
            for &(ox, oy) in &[(-1.3, 0.0), (1.3, 0.0)] {
                ctx.DrawTextLayout(
                    D2D_POINT_2F {
                        x: origin.x + ox,
                        y: origin.y + oy,
                    },
                    &layout,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }
            self.brush.SetColor(&rgba(1.0, 1.0, 1.0, master_alpha));
            ctx.DrawTextLayout(
                origin,
                &layout,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
            ctx.PopAxisAlignedClip();
        }

        // Second row: bilingual translation if enabled & available, otherwise subtle next-line preview
        let sub_y = main_y + main_h + 2.0;
        let sub_h = (stage_h * 0.28).clamp(22.0, 44.0);
        if snap.cfg.show_translation {
            if let Some(ref sec) = line.secondary {
                self.draw_sub_line_text(
                    sec,
                    14.0,
                    sub_y,
                    max_w,
                    sub_h,
                    rgba(ar, ag, ab, master_alpha * 0.90),
                );
                return;
            }
        }
        if let Some(next_line) = lines.get(active_idx + 1) {
            self.draw_sub_line_text(
                &next_line.text,
                14.0,
                sub_y,
                max_w,
                sub_h,
                rgba(0.90, 0.95, 1.0, master_alpha * 0.50),
            );
        }
    }

    unsafe fn draw_breathing_dots(
        &self,
        cx: f32,
        cy: f32,
        now_sec: f32,
        _wait_sec: f64,
        theme: ThemeId,
        master_alpha: f32,
    ) {
        let [ar, ag, ab] = theme.palette().accent_rgb;
        for i in 0..3 {
            let phase = (now_sec * 2.6 - i as f32 * 0.55).sin() * 0.5 + 0.5;
            let r = 3.2 + phase * 2.0;
            let x = cx + (i as f32 - 1.0) * 16.0;
            self.brush
                .SetColor(&rgba(ar, ag, ab, (0.35 + phase * 0.60) * master_alpha));
            self.d2d_context.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x, y: cy },
                    radiusX: r,
                    radiusY: r,
                },
                &self.brush,
            );
        }
    }

    fn find_active_line_idx(lines: &[SyncedLine], t: f64) -> Option<usize> {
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
    fn instrumental_break_remaining(lines: &[SyncedLine], t: f64) -> Option<f64> {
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

    fn compute_line_karaoke_progress(
        line: &SyncedLine,
        bubbles: &[LyricWordBubble],
        t: f64,
    ) -> f32 {
        if t <= line.start_time {
            return 0.0;
        }
        if t >= line.end_time {
            return 1.0;
        }
        let slice = bubbles
            .get(line.word_start_idx..line.word_end_idx)
            .unwrap_or(&[]);
        if slice.is_empty() {
            let span = (line.end_time - line.start_time).max(0.2);
            return ((t - line.start_time) / span).clamp(0.0, 1.0) as f32;
        }
        let total_chars: f64 = slice
            .iter()
            .map(|w| w.text.chars().count().max(1) as f64 + 1.0)
            .sum();
        let mut done_chars = 0.0;
        for w in slice {
            let w_len = w.text.chars().count().max(1) as f64 + 1.0;
            if t >= w.end_time {
                done_chars += w_len;
            } else if t > w.start_time {
                let frac = ((t - w.start_time) / (w.end_time - w.start_time).max(0.1)).clamp(0.0, 1.0);
                done_chars += w_len * frac;
                break;
            } else {
                break;
            }
        }
        (done_chars / total_chars.max(1.0)).clamp(0.0, 1.0) as f32
    }

    /// Computes phase durations for the 3-zone one-by-one kinetic choreography:
    /// - `lead_dur`: ALWAYS short (~0.34..0.46s, ~1 beat) so words shoot up ONE BY ONE right on cue
    ///   without ever queuing up in rows at the bottom!
    /// - `hold_after`: post-sing clear linger in middle 1/2 (1.3s..2.8s, scales longer when box is taller!)
    /// - `exit_dur`: accelerating fade-out whisk through top 1/4 (0.85s..2.2s, scales longer when box is taller!)
    pub fn kinetic_zone_timings(stage_h: f32, float_speed: f32) -> (f64, f64, f64) {
        let speed = float_speed.clamp(0.4, 2.5) as f64;
        let h_scale = (stage_h as f64 / 235.0).clamp(0.75, 2.6) / speed;
        // Keep lead_dur crisp (~1 beat) so only the immediately upcoming word rockets up from the bottom!
        let lead_dur = (0.38 / speed).clamp(0.28, 0.48);
        let hold_after = (1.55 * h_scale).clamp(1.20, 2.80);
        let exit_dur = (1.05 * h_scale).clamp(0.75, 2.30);
        (lead_dur, hold_after, exit_dur)
    }

    /// Evaluates the 3-zone vertical progress `p` (0.0 = bottom edge, 1.0 = top edge)
    /// and target opacity for a word at relative time `rel_t = effective_time - start_time`:
    /// - Bottom 1/4 (`p: 0.00..0.25`): FAST single-word launch up from bottom, soft upcoming preview (`0.0..0.44`)
    /// - Middle 1/2 (`p: 0.25..0.75`): SLOWEST calm reading zone, sharpest opacity (`0.88..1.0`) from right before
    ///   singing through `1.2..2.8s` after singing finishes
    /// - Top 1/4 (`p: 0.75..1.00`): ACCELERATES upward as it fades out ("càng mờ càng nhanh")
    pub fn evaluate_three_zone_motion(
        rel_t: f32,
        word_dur: f32,
        is_active: bool,
        lead_dur: f32,
        hold_after: f32,
        exit_dur: f32,
    ) -> Option<(f32, f32, f32)> {
        if rel_t < -lead_dur || rel_t > word_dur + hold_after + exit_dur {
            return None;
        }

        let (p, opacity, scale_factor) = if rel_t < 0.0 {
            // Zone 1 + entry into Zone 2: crisp one-by-one rocket launch from bottom edge!
            let a = ((rel_t + lead_dur) / lead_dur.max(0.1)).clamp(0.0, 1.0);
            let p = 0.36 * (1.0 - (1.0 - a).powf(2.6));
            let op = if p < 0.25 {
                let z = (p / 0.25).clamp(0.0, 1.0);
                z.powf(0.85) * 0.44
            } else {
                let z = ((p - 0.25) / 0.11).clamp(0.0, 1.0);
                0.44 + z * 0.52
            };
            let sc = 0.78 + 0.22 * (p / 0.36).clamp(0.0, 1.0);
            (p, op, sc)
        } else if rel_t <= word_dur + hold_after {
            // Zone 2 (Middle 1/2): active word + 1.2–2.8s post-sing clear linger at SLOWEST calm speed!
            let mid_span = (word_dur + hold_after).max(0.35);
            let b = (rel_t / mid_span).clamp(0.0, 1.0);
            let p = 0.36 + 0.39 * (0.60 * b + 0.40 * b * b);
            let op = if is_active {
                1.0
            } else {
                let after_sing = ((rel_t - word_dur) / hold_after.max(0.2)).clamp(0.0, 1.0);
                0.96 - after_sing * 0.10
            };
            let sc = if is_active { 1.08 } else { 1.0 - b * 0.04 };
            (p, op, sc)
        } else {
            // Zone 3 (Top 1/4): "càng mờ càng nhanh" — accelerates upward while fading out cleanly!
            let c = ((rel_t - (word_dur + hold_after)) / exit_dur.max(0.1)).clamp(0.0, 1.0);
            let p = 0.75 + 0.32 * (0.24 * c + 0.76 * c.powf(2.6));
            let op = 0.86 * (1.0 - c).powf(1.45);
            let sc = 0.96 - c * 0.20;
            (p, op, sc)
        };

        if opacity <= 0.01 {
            return None;
        }
        Some((p, opacity, scale_factor))
    }

    #[allow(clippy::too_many_arguments)]
    fn compute_three_zone_word_pos(
        w: &LyricWordBubble,
        idx: usize,
        rel_t: f32,
        word_dur: f32,
        is_active: bool,
        lead_dur: f32,
        hold_after: f32,
        exit_dur: f32,
        dip_w: f32,
        top_bar_h: f32,
        stage_h: f32,
    ) -> Option<ActiveWordPos> {
        let (p, opacity, motion_scale) = Self::evaluate_three_zone_motion(
            rel_t, word_dur, is_active, lead_dur, hold_after, exit_dur,
        )?;

        // Organic, non-grid horizontal position (golden-ratio spaced, stressed words closer to center!)
        let pad_x = (dip_w * 0.14).max(40.0);
        let base_x = (dip_w * w.flow_x).clamp(pad_x, (dip_w - pad_x).max(pad_x));

        // Map p=0.0 (just below bottom edge) -> p=1.0 (top edge of stage)
        let bottom_y = top_bar_h + stage_h + 14.0;
        let span_y = stage_h + 18.0;
        let y = bottom_y - p * span_y;

        // Subtle horizontal breath only in outer dim quarters; steady & upright in the clear middle 1/2!
        let outer_factor = if p < 0.25 {
            (0.25 - p) / 0.25
        } else if p > 0.75 {
            (p - 0.75) / 0.25
        } else {
            0.0
        };
        let x = (base_x + w.seed.fan_dir * outer_factor * 18.0)
            .clamp(pad_x, (dip_w - pad_x).max(pad_x));
        let rot_deg = w.seed.tilt_deg * outer_factor * 0.70;

        // Combine motion scale with dynamic prosodic/rhythmic word emphasis (stressed=BIG, passing=small)!
        let final_scale = (motion_scale * w.emphasis).clamp(0.56, 1.55);

        Some(ActiveWordPos {
            id: w.id,
            x,
            y,
            opacity,
            scale: final_scale,
            rot_deg,
            is_active,
            emphasis: w.emphasis,
            word_idx: idx,
            line_index: w.line_index,
        })
    }

    unsafe fn draw_sub_line_text(
        &self,
        text: &str,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        color: D2D1_COLOR_F,
    ) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        if let Ok(layout) = self.dwrite_factory.CreateTextLayout(
            &wide,
            &self.sub_line_format,
            w.max(40.0),
            h.max(16.0),
        ) {
            self.brush.SetColor(&rgba(0.0, 0.0, 0.0, color.a * 0.80));
            for &(ox, oy) in &[(-0.9, 1.0), (0.9, 1.0), (0.0, 1.6)] {
                self.d2d_context.DrawTextLayout(
                    D2D_POINT_2F {
                        x: x + ox,
                        y: y + oy,
                    },
                    &layout,
                    &self.brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }
            self.brush.SetColor(&color);
            self.d2d_context.DrawTextLayout(
                D2D_POINT_2F { x, y },
                &layout,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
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
        let fmt = if centered {
            &self.ui_center_format
        } else {
            &self.ui_format
        };
        if let Ok(layout) = self
            .dwrite_factory
            .CreateTextLayout(&wide, fmt, w.max(20.0), h.max(12.0))
        {
            self.brush.SetColor(&rgba(0.0, 0.0, 0.0, color.a * 0.82));
            self.d2d_context.DrawTextLayout(
                D2D_POINT_2F {
                    x: x + 0.8,
                    y: y + 1.0,
                },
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
