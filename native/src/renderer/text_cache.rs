use std::collections::HashMap;
use windows::core::HSTRING;
use windows::Win32::Foundation::BOOL;
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteFontCollection, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_EMERGENCY_BREAK, DWRITE_WORD_WRAPPING_NO_WRAP,
};

const MAX_CACHED_LAYOUTS: usize = 160;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextStyleKind {
    Word,
    Line,
    SubLine,
    UiLeading,
    UiCenter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct TextCacheKey {
    text_hash: u64,
    text_len: usize,
    style: TextStyleKind,
    font_px: i32,
    max_w_px: i32,
    max_h_px: i32,
}

#[derive(Clone)]
pub struct CachedLayout {
    pub layout: IDWriteTextLayout,
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

struct CacheEntry {
    text: String,
    data: CachedLayout,
    last_used: u64,
}

fn hash_text(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Picks `"Segoe UI Variable Display"` on Windows 11 and falls back cleanly to `"Segoe UI"` on Windows 10.
fn resolve_preferred_font_family(factory: &IDWriteFactory) -> String {
    unsafe {
        let mut coll: Option<IDWriteFontCollection> = None;
        if factory.GetSystemFontCollection(&mut coll, false).is_ok() {
            if let Some(c) = coll {
                let mut idx: u32 = 0;
                let mut exists = BOOL(0);
                let pref = HSTRING::from("Segoe UI Variable Display");
                if c.FindFamilyName(&pref, &mut idx, &mut exists).is_ok() && exists.as_bool() {
                    return "Segoe UI Variable Display".to_string();
                }
            }
        }
    }
    "Segoe UI".to_string()
}

pub struct TextLayoutCache {
    dwrite_factory: IDWriteFactory,
    font_family: String,
    word_font_px: i32,
    word_format: IDWriteTextFormat,
    line_font_px: i32,
    line_format: IDWriteTextFormat,
    sub_line_font_px: i32,
    sub_line_format: IDWriteTextFormat,
    ui_format: IDWriteTextFormat,
    ui_center_format: IDWriteTextFormat,
    entries: HashMap<TextCacheKey, CacheEntry>,
    frame_tick: u64,
}

impl TextLayoutCache {
    pub fn new(dwrite_factory: IDWriteFactory) -> windows::core::Result<Self> {
        let font_family = resolve_preferred_font_family(&dwrite_factory);
        let word_format = Self::create_text_format(
            &dwrite_factory,
            &font_family,
            24.0,
            true,
            false,
            false,
            false,
        )?;
        let line_format = Self::create_text_format(
            &dwrite_factory,
            &font_family,
            21.0,
            true,
            true,
            true,
            true,
        )?;
        let sub_line_format = Self::create_text_format(
            &dwrite_factory,
            &font_family,
            14.5,
            false,
            true,
            true,
            true,
        )?;
        let ui_format = Self::create_text_format(
            &dwrite_factory,
            &font_family,
            11.5,
            false,
            false,
            false,
            true,
        )?;
        let ui_center_format = Self::create_text_format(
            &dwrite_factory,
            &font_family,
            11.0,
            false,
            true,
            true,
            true,
        )?;

        Ok(Self {
            dwrite_factory,
            font_family,
            word_font_px: 24,
            word_format,
            line_font_px: 21,
            line_format,
            sub_line_font_px: 15,
            sub_line_format,
            ui_format,
            ui_center_format,
            entries: HashMap::with_capacity(64),
            frame_tick: 0,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn create_text_format(
        factory: &IDWriteFactory,
        font_family: &str,
        size: f32,
        bold: bool,
        centered: bool,
        wrap: bool,
        v_center: bool,
    ) -> windows::core::Result<IDWriteTextFormat> {
        unsafe {
            let font = HSTRING::from(font_family);
            // Neutral locale lets DirectWrite choose proper Han-unified glyphs for JA/ZH/KO/VI/EN
            let locale = HSTRING::from("");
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
                DWRITE_WORD_WRAPPING_EMERGENCY_BREAK
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            });
            let _ = fmt.SetTextAlignment(if centered {
                DWRITE_TEXT_ALIGNMENT_CENTER
            } else {
                DWRITE_TEXT_ALIGNMENT_LEADING
            });
            let _ = fmt.SetParagraphAlignment(if v_center {
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER
            } else {
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR
            });
            // Enable character ellipsis trimming on non-wrapping UI labels (headers) so text never overflows buttons
            if !wrap {
                let trim = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                if let Ok(ellipsis) = factory.CreateEllipsisTrimmingSign(&fmt) {
                    let _ = fmt.SetTrimming(&trim, &ellipsis);
                }
            }
            Ok(fmt)
        }
    }

    pub fn begin_frame(&mut self) {
        self.frame_tick = self.frame_tick.wrapping_add(1);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn ensure_word_font(&mut self, font_px: i32) {
        if self.word_font_px != font_px {
            if let Ok(fmt) = Self::create_text_format(
                &self.dwrite_factory,
                &self.font_family,
                font_px as f32,
                true,
                false,
                false,
                false,
            ) {
                self.word_format = fmt;
                self.word_font_px = font_px;
                self.entries.retain(|k, _| k.style != TextStyleKind::Word);
            }
        }
    }

    /// Sets the subtitle/translation font directly (no double 0.68x shrink!) for Kinetic bilingual strip.
    pub fn ensure_sub_line_font(&mut self, sub_px: f32) {
        let clamped = sub_px.clamp(11.5, 24.0);
        let key_px = clamped.round() as i32;
        if self.sub_line_font_px == key_px {
            return;
        }
        if let Ok(sub_fmt) = Self::create_text_format(
            &self.dwrite_factory,
            &self.font_family,
            clamped,
            false,
            true,
            true,
            true,
        ) {
            self.sub_line_format = sub_fmt;
            self.sub_line_font_px = key_px;
            self.entries.retain(|k, _| k.style != TextStyleKind::SubLine);
        }
    }

    pub fn ensure_line_fonts(&mut self, font_px: i32) {
        if self.line_font_px != font_px {
            if let Ok(main_fmt) = Self::create_text_format(
                &self.dwrite_factory,
                &self.font_family,
                font_px as f32,
                true,
                true,
                true,
                true,
            ) {
                self.line_format = main_fmt;
                self.line_font_px = font_px;
                self.entries.retain(|k, _| k.style != TextStyleKind::Line);
            }
        }
        let sub_px = (font_px as f32 * 0.68).clamp(11.5, 22.0);
        self.ensure_sub_line_font(sub_px);
    }

    fn evict_lru_if_needed(&mut self) {
        if self.entries.len() < MAX_CACHED_LAYOUTS {
            return;
        }
        let mut by_age: Vec<(TextCacheKey, u64)> = self
            .entries
            .iter()
            .map(|(k, v)| (*k, v.last_used))
            .collect();
        by_age.sort_by_key(|(_, age)| *age);
        let drop_count = by_age.len() / 2;
        for (k, _) in by_age.into_iter().take(drop_count) {
            self.entries.remove(&k);
        }
    }

    pub fn get_or_create(
        &mut self,
        style: TextStyleKind,
        text: &str,
        max_w: f32,
        max_h: f32,
    ) -> Option<CachedLayout> {
        let font_px = match style {
            TextStyleKind::Word => self.word_font_px,
            TextStyleKind::Line => self.line_font_px,
            TextStyleKind::SubLine => self.sub_line_font_px,
            TextStyleKind::UiLeading | TextStyleKind::UiCenter => 11,
        };
        let key = TextCacheKey {
            text_hash: hash_text(text),
            text_len: text.len(),
            style,
            font_px,
            max_w_px: (max_w.max(20.0) * 0.5).round() as i32 * 2,
            max_h_px: (max_h.max(12.0) * 0.5).round() as i32 * 2,
        };

        if let Some(entry) = self.entries.get_mut(&key) {
            if entry.text == text {
                entry.last_used = self.frame_tick;
                return Some(entry.data.clone());
            }
        }

        self.evict_lru_if_needed();

        let fmt = match style {
            TextStyleKind::Word => &self.word_format,
            TextStyleKind::Line => &self.line_format,
            TextStyleKind::SubLine => &self.sub_line_format,
            TextStyleKind::UiLeading => &self.ui_format,
            TextStyleKind::UiCenter => &self.ui_center_format,
        };

        unsafe {
            let wide: Vec<u16> = text.encode_utf16().collect();
            let layout = self
                .dwrite_factory
                .CreateTextLayout(&wide, fmt, max_w.max(20.0), max_h.max(12.0))
                .ok()?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            let _ = layout.GetMetrics(&mut metrics);
            let data = CachedLayout {
                layout,
                left: metrics.left,
                top: metrics.top,
                width: metrics.widthIncludingTrailingWhitespace.max(8.0),
                height: metrics.height.max(12.0),
            };
            self.entries.insert(
                key,
                CacheEntry {
                    text: text.to_string(),
                    data: data.clone(),
                    last_used: self.frame_tick,
                },
            );
            Some(data)
        }
    }
}
