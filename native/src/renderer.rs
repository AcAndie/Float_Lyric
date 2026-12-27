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

fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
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
                ((dip_w * 0.064).min(stage_h * 0.145) * cfg.bubble_scale).clamp(15.0, 42.0) as i32;
            let recede_duration = (2.35 / cfg.float_speed as f64).max(1.15);
            let base_focal_y = top_bar_h + stage_h * 0.68;
            let launch_offset_y = (stage_h * 0.17).clamp(24.0, 44.0);
            let rise_total = (stage_h * 0.56).clamp(72.0, 175.0);

            let list = snap.bubbles;
            if snap.is_live_wall_mode {
                let start = list.len().saturating_sub(14);
                if !list.is_empty() {
                    active_word_idx = Some(list.len() - 1);
                }
                for (idx, w) in list.iter().enumerate().skip(start) {
                    let age = snap.now_sec - w.spawn_wall_sec.unwrap_or(snap.now_sec);
                    if age < -0.02 || age > 0.65 + recede_duration {
                        continue;
                    }
                    if let Some(pos) = Self::compute_readable_word_pos(
                        w,
                        idx,
                        age.max(0.0) as f32,
                        0.65,
                        active_word_idx == Some(idx),
                        recede_duration as f32,
                        cfg,
                        dip_w,
                        top_bar_h,
                        stage_h,
                        base_focal_y,
                        launch_offset_y,
                        rise_total,
                    ) {
                        visible_positions.push(pos);
                    }
                }
            } else if !list.is_empty() {
                let min_time = snap.effective_time - recede_duration - 1.0;
                let max_time = snap.effective_time + 0.10;
                let start_idx = list.partition_point(|b| b.end_time < min_time);
                let end_idx = list.partition_point(|b| b.start_time <= max_time);

                for idx in start_idx..end_idx {
                    let w = &list[idx];
                    if snap.effective_time >= w.start_time && snap.effective_time < w.end_time {
                        active_word_idx = Some(idx);
                        break;
                    }
                    if snap.effective_time < w.start_time {
                        if idx > 0 && snap.effective_time - list[idx - 1].end_time < 1.2 {
                            active_word_idx = Some(idx - 1);
                        }
                        break;
                    }
                }
                if active_word_idx.is_none() && end_idx > 0 {
                    let last = end_idx - 1;
                    if snap.effective_time >= list[last].start_time
                        && snap.effective_time - list[last].end_time < 1.4
                    {
                        active_word_idx = Some(last);
                    }
                }

                // Cap simultaneously displayed words to keep the stage calm & readable
                let capped_start = start_idx.max(end_idx.saturating_sub(14));
                for (idx, w) in list.iter().enumerate().take(end_idx).skip(capped_start) {
                    let age = snap.effective_time - w.start_time;
                    let word_dur = (w.end_time - w.start_time).max(0.22);
                    let hold_dur = word_dur.clamp(0.45, 1.35);
                    if age < -0.02 || age > hold_dur + recede_duration {
                        continue;
                    }
                    let is_active = active_word_idx == Some(idx)
                        && snap.effective_time >= w.start_time
                        && snap.effective_time <= w.end_time + 0.12;

                    if let Some(pos) = Self::compute_readable_word_pos(
                        w,
                        idx,
                        age.max(0.0) as f32,
                        hold_dur as f32,
                        is_active,
                        recede_duration as f32,
                        cfg,
                        dip_w,
                        top_bar_h,
                        stage_h,
                        base_focal_y,
                        launch_offset_y,
                        rise_total,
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
                    let idle_y =
                        base_focal_y + (snap.now_sec as f32 * 1.0).cos() * (6.0 * fx_scale);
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

                    let header_text = if snap.track_title.is_empty() {
                        "Float Lyric · Kéo đặt góc · Ctrl+Alt+L khóa & ẩn khung".to_string()
                    } else if snap.source_badge.is_empty() {
                        format!("{}  ·  Ctrl+Alt+L khóa", snap.track_title)
                    } else {
                        format!("{}  ·  {}", snap.track_title, snap.source_badge)
                    };
                    self.draw_ui_text(
                        &header_text,
                        10.0,
                        2.0,
                        dip_w - 20.0,
                        top_bar_h - 4.0,
                        rgba(0.92, 0.96, 1.0, 0.94 * chrome),
                        false,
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
                self.brush
                    .SetColor(&rgba(ar, ag, ab, alpha * 0.42 * cfg.orb_intensity));
                for &(ox, oy) in &[(-1.5, 0.0), (1.5, 0.0), (0.0, -1.5), (0.0, 1.5)] {
                    ctx.DrawTextLayout(
                        D2D_POINT_2F { x: ox, y: oy },
                        layout,
                        &self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                }
                self.brush.SetColor(&rgba(1.0, 1.0, 1.0, alpha));
            } else {
                self.brush.SetColor(&rgba(0.95, 0.98, 1.0, alpha * 0.94));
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

    /// Upgraded Readable Kinetic Burst physics:
    /// - Flows cleanly left -> right in calm rows of up to 4 words per phrase (no erratic random X teleporting!)
    /// - Launches smoothly from just below the focal line, holds completely upright & steady during reading
    /// - Rises upward together in coherent formation and fades cleanly in ~2.35s so words never pile up!
    #[allow(clippy::too_many_arguments)]
    fn compute_readable_word_pos(
        w: &LyricWordBubble,
        idx: usize,
        safe_age: f32,
        hold_dur: f32,
        is_active: bool,
        recede_duration: f32,
        cfg: &AppConfig,
        dip_w: f32,
        top_bar_h: f32,
        stage_h: f32,
        base_focal_y: f32,
        launch_offset_y: f32,
        rise_total: f32,
    ) -> Option<ActiveWordPos> {
        const WORDS_PER_ROW: usize = 4;

        let total_in_line = w.words_in_line.max(1);
        let pos_in_line = w.word_in_line.min(total_in_line - 1);
        let row_idx = pos_in_line / WORDS_PER_ROW;
        let col_in_row = pos_in_line % WORDS_PER_ROW;
        let row_len = (total_in_line - row_idx * WORDS_PER_ROW).clamp(1, WORDS_PER_ROW);

        // Clean left-to-right horizontal layout across 18%..82% of stage width
        let col_norm = if row_len == 1 {
            0.5
        } else {
            let frac = (col_in_row as f32) / ((row_len - 1) as f32);
            let span = match row_len {
                2 => 0.36,
                3 => 0.54,
                _ => 0.66,
            };
            (0.5 - span * 0.5) + frac * span
        };

        let pad_x = (dip_w * 0.14).max(36.0);
        let base_x = (dip_w * col_norm).clamp(pad_x, (dip_w - pad_x).max(pad_x));

        // Gentle subtle visual arc across the phrase (max ±5px, zero jarring leaps)
        let arc_y = -((col_norm - 0.5).abs() * 8.0);
        let focal_y = base_focal_y + arc_y;

        // Phase 1: Crisp, calm elastic rise into reading position (0 .. 0.22s)
        let launch_span = 0.22f32;
        let launch_t = ease_out_cubic((safe_age / launch_span).min(1.0));
        let launch_y = focal_y + launch_offset_y * (1.0 - launch_t);

        // Phase 2: Steady reading hold -> smooth coherent upward drift
        let drift_age = (safe_age - hold_dur * 0.75).max(0.0);
        let drift_norm = (drift_age / recede_duration).min(1.0);

        // Tiny slow upward glide during hold, then smooth uniform float up
        let hold_glide = (safe_age.min(hold_dur) * 10.0) * cfg.float_speed;
        let rise_dist = drift_norm.powf(0.92) * rise_total + hold_glide;
        let y = launch_y - rise_dist;

        // Subtle horizontal calm drift only near tail of fade
        let micro_x = w.seed.fan_dir * drift_norm * 10.0;
        let x = (base_x + micro_x).clamp(pad_x, (dip_w - pad_x).max(pad_x));

        // Completely upright while being read; barely-perceptible tilt only while fading out
        let rot_deg = w.seed.tilt_deg * drift_norm * 0.6;

        let active_boost = if is_active { 0.08 } else { 0.0 };
        let scale = ((0.92 + launch_t * 0.08 + active_boost) * (1.0 - drift_norm * 0.18))
            .max(0.68);

        let fade_in = (safe_age / 0.10).min(1.0);
        let distance_fade = (1.0 - drift_norm).powf(1.35);
        let top_fade_band = (stage_h * 0.22).max(28.0);
        let top_edge_fade = ((y - top_bar_h + 6.0) / top_fade_band).clamp(0.0, 1.0);
        let opacity = if is_active {
            fade_in.max(0.96)
        } else {
            fade_in * distance_fade * top_edge_fade * 0.92
        };

        if opacity <= 0.01 {
            return None;
        }

        Some(ActiveWordPos {
            id: w.id,
            x,
            y,
            opacity,
            scale,
            rot_deg,
            is_active,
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
