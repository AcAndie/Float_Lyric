use super::text_cache::{TextLayoutCache, TextStyleKind};
use super::{
    draw_breathing_dots, draw_sub_line_cached, find_active_line_idx, identity_matrix,
    instrumental_break_remaining, rgba, RenderSnapshot,
};
use crate::lrc::{LyricWordBubble, SyncedLine};
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1SolidColorBrush, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_PRIMITIVE_BLEND_SOURCE_OVER,
};
use windows::Win32::Graphics::DirectWrite::{IDWriteTextLayout, DWRITE_HIT_TEST_METRICS};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KaraokeUtf16Cursor {
    pub active_word_dur: f32,
    /// Fully completed UTF-16 code units from index 0..full_len
    pub full_len: u32,
    /// Currently singing word slice `(start_utf16, len_utf16, frac 0..1)`
    pub partial: Option<(u32, u32, f32)>,
}

/// Caches DirectWrite `HitTestTextRange` rects for the completed `full_len` prefix so steady
/// karaoke frames (while sweeping within a single word) skip redundant HitTestTextRange calls.
#[derive(Default)]
pub struct KaraokeHitCache {
    key: Option<(u64, u32, u32, u32, u32, u32, u32)>,
    text: String,
    rects: Vec<DWRITE_HIT_TEST_METRICS>,
}

impl KaraokeHitCache {
    pub fn clear(&mut self) {
        self.key = None;
        self.text.clear();
        self.rects.clear();
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn get_full_rects(
        &mut self,
        layout: &IDWriteTextLayout,
        line_text: &str,
        full_len: u32,
        max_w: f32,
        main_h: f32,
        scale_q: u32,
        origin_x: f32,
        origin_y: f32,
    ) -> &[DWRITE_HIT_TEST_METRICS] {
        if full_len == 0 {
            return &[];
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(line_text, &mut h);
        let text_hash = std::hash::Hasher::finish(&h);
        let key = (
            text_hash,
            full_len,
            (max_w * 2.0).round().max(0.0) as u32,
            (main_h * 2.0).round().max(0.0) as u32,
            scale_q,
            (origin_x * 4.0).round().max(0.0) as u32,
            (origin_y * 4.0).round().max(0.0) as u32,
        );
        if self.key == Some(key) && self.text == line_text {
            return &self.rects;
        }
        self.rects = hit_test_utf16_range(layout, 0, full_len, origin_x, origin_y);
        self.key = Some(key);
        self.text.clear();
        self.text.push_str(line_text);
        &self.rects
    }
}

/// Maps current playback timestamp `t` onto exact UTF-16 character ranges inside `line.text`,
/// so DirectWrite `HitTestTextRange` highlights wrapped multi-line lyrics line-by-line accurately!
pub fn compute_karaoke_utf16_cursor(
    line: &SyncedLine,
    bubbles: &[LyricWordBubble],
    t: f64,
) -> KaraokeUtf16Cursor {
    let total_u16 = line.text.encode_utf16().count() as u32;
    if total_u16 == 0 || t <= line.start_time {
        return KaraokeUtf16Cursor {
            active_word_dur: 0.,
            full_len: 0,
            partial: None,
        };
    }
    if t >= line.end_time {
        return KaraokeUtf16Cursor {
            active_word_dur: 0.,
            full_len: total_u16,
            partial: None,
        };
    }

    let slice = bubbles
        .get(line.word_start_idx..line.word_end_idx)
        .unwrap_or(&[]);

    if slice.is_empty() {
        let span = (line.end_time - line.start_time).max(0.2);
        let frac = ((t - line.start_time) / span).clamp(0.0, 1.0) as f32;
        return KaraokeUtf16Cursor {
            active_word_dur: 0.,
            full_len: 0,
            partial: Some((0, total_u16, frac)),
        };
    }

    // Align each word bubble sequentially inside `line.text` to obtain exact UTF-16 ranges,
    // preferring word-boundary matches for Latin/alphanumeric words so short words like "a"/"in"
    // never match mid-word inside a previous skipped token.
    let mut byte_cursor = 0usize;
    let mut u16_cursor = 0u32;
    let mut matched_any = false;
    let mut full_len = 0u32;

    for w in slice {
        let found_rel = if byte_cursor < line.text.len() {
            find_word_match(&line.text[byte_cursor..], &w.text)
        } else {
            None
        };

        let Some(rel) = found_rel else {
            continue;
        };
        matched_any = true;
        let prefix = &line.text[byte_cursor..byte_cursor + rel];
        let start_u16 = u16_cursor + prefix.encode_utf16().count() as u32;
        let word_u16 = w.text.encode_utf16().count() as u32;
        let end_u16 = start_u16 + word_u16;

        byte_cursor += rel + w.text.len();
        u16_cursor = end_u16;

        if t >= w.end_time {
            full_len = end_u16;
        } else if t > w.start_time {
            let frac =
                ((t - w.start_time) / (w.end_time - w.start_time).max(0.08)).clamp(0.0, 1.0) as f32;
            return KaraokeUtf16Cursor {
                active_word_dur: (w.end_time - w.start_time) as f32,
                full_len: start_u16,
                partial: Some((start_u16, word_u16, frac)),
            };
        } else {
            return KaraokeUtf16Cursor {
                active_word_dur: 0.,
                full_len,
                partial: None,
            };
        }
    }

    if matched_any {
        return KaraokeUtf16Cursor {
            active_word_dur: 0.,
            full_len,
            partial: None,
        };
    }

    // Fallback when bubbles were heavily normalized/re-chunked compared to display text
    let span = (line.end_time - line.start_time).max(0.2);
    let frac = ((t - line.start_time) / span).clamp(0.0, 1.0) as f32;
    KaraokeUtf16Cursor {
        active_word_dur: 0.,
        full_len: 0,
        partial: Some((0, total_u16, frac)),
    }
}

fn find_word_match(haystack: &str, needle: &str) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    let needs_boundary = needle.chars().all(|c| c.is_ascii_alphanumeric());
    if !needs_boundary {
        return haystack.find(needle);
    }
    let mut pos = 0usize;
    while let Some(rel) = haystack[pos..].find(needle) {
        let start = pos + rel;
        let end = start + needle.len();
        let left_ok = start == 0
            || !haystack[..start]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric());
        let right_ok = end == haystack.len()
            || !haystack[end..]
                .chars()
                .next()
                .is_some_and(|c| c.is_alphanumeric());
        if left_ok && right_ok {
            return Some(start);
        }
        pos = start + 1;
    }
    haystack.find(needle)
}

/// Computes exact clip rectangle for a partially-sung hit-test box, honoring RTL (`bidiLevel % 2 == 1`)
/// and eliminating horizontal double-glow overlap seams with the preceding `full_len` rect.
pub(crate) fn compute_partial_clip_rect(m: &DWRITE_HIT_TEST_METRICS, fill_w: f32) -> D2D_RECT_F {
    let w = fill_w.clamp(0.0, m.width.max(0.0));
    let is_rtl = (m.bidiLevel & 1) == 1;
    if is_rtl {
        D2D_RECT_F {
            left: m.left + m.width - w,
            top: m.top - 2.2,
            right: m.left + m.width,
            bottom: m.top + m.height + 2.2,
        }
    } else {
        D2D_RECT_F {
            left: m.left,
            top: m.top - 2.2,
            right: m.left + w,
            bottom: m.top + m.height + 2.2,
        }
    }
}

unsafe fn hit_test_utf16_range(
    layout: &IDWriteTextLayout,
    start: u32,
    len: u32,
    origin_x: f32,
    origin_y: f32,
) -> Vec<DWRITE_HIT_TEST_METRICS> {
    if len == 0 {
        return Vec::new();
    }
    let mut actual_count: u32 = 0;
    let _ = layout.HitTestTextRange(start, len, origin_x, origin_y, None, &mut actual_count);
    if actual_count == 0 {
        return Vec::new();
    }
    let mut buf = vec![DWRITE_HIT_TEST_METRICS::default(); actual_count as usize];
    if layout
        .HitTestTextRange(start, len, origin_x, origin_y, Some(&mut buf), &mut actual_count)
        .is_ok()
    {
        buf.truncate(actual_count as usize);
        buf
    } else {
        Vec::new()
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_sung_clipped(
    (alpha, spread): (f32, f32),
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    layout: &IDWriteTextLayout,
    origin: D2D_POINT_2F,
    clip: D2D_RECT_F,
    accent_rgb: [f32; 3],
    master_alpha: f32,
) {
    if clip.right <= clip.left || clip.bottom <= clip.top {
        return;
    }
    let [ar, ag, ab] = accent_rgb;
    ctx.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    brush.SetColor(&rgba(ar, ag, ab, master_alpha * alpha));
    for &(ox, oy) in &[(-spread, 0.0), (spread, 0.0)] {
        ctx.DrawTextLayout(
            D2D_POINT_2F {
                x: origin.x + ox,
                y: origin.y + oy,
            },
            layout,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
        );
    }
    brush.SetColor(&rgba(1.0, 1.0, 1.0, master_alpha));
    ctx.DrawTextLayout(
        origin,
        layout,
        brush,
        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    );
    ctx.PopAxisAlignedClip();
}

/// Mode 3: Compact 2-line horizontal karaoke with true multi-line DirectWrite `HitTestTextRange`
/// highlight sweep & bilingual translation / next-line preview.
#[allow(clippy::too_many_arguments)]
pub unsafe fn draw_karaoke_stage(
    p: super::ProsodySnapshot,
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    text_cache: &mut TextLayoutCache,
    hit_cache: &mut KaraokeHitCache,
    snap: &RenderSnapshot<'_>,
    dip_w: f32,
    top_bar_h: f32,
    stage_h: f32,
    master_alpha: f32,
) {
    ctx.SetTransform(&identity_matrix());
    ctx.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);

    let lines = snap.lines;
    if lines.is_empty() {
        return;
    }

    let accent_rgb = snap.cfg.effective_palette().accent_rgb;
    let whisper_reserve =
        if snap.cfg.show_track_header && !snap.track_title.is_empty() && snap.is_playing {
            20.0
        } else {
            4.0
        };
    let usable_h = (stage_h - whisper_reserve).max(48.0);
    let stage_clip = D2D_RECT_F {
        left: 2.0,
        top: top_bar_h,
        right: (dip_w - 2.0).max(20.0),
        bottom: top_bar_h + usable_h,
    };
    ctx.PushAxisAlignedClip(&stage_clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

    if instrumental_break_remaining(lines, snap.effective_time).is_some() {
        let phase_t = (snap.now_sec % (std::f64::consts::TAU * 100.0)) as f32;
        draw_breathing_dots(
            ctx,
            brush,
            dip_w * 0.5,
            top_bar_h + usable_h * 0.5,
            phase_t,
            accent_rgb,
            master_alpha,
        );
        ctx.PopAxisAlignedClip();
        return;
    }

    let Some(active_idx) = find_active_line_idx(lines, snap.effective_time) else {
        ctx.PopAxisAlignedClip();
        return;
    };
    let line = &lines[active_idx];
    let max_w = (dip_w - 28.0).max(80.0);
    let main_h = (usable_h * 0.50).clamp(32.0, 86.0);
    let main_y = top_bar_h + (usable_h * 0.14).max(4.0);
    let [ar, ag, ab] = accent_rgb;

    let cursor = compute_karaoke_utf16_cursor(line, snap.bubbles, snap.effective_time);

    if let Some(cached) =
        text_cache.get_or_create(TextStyleKind::Line, &line.text, max_w, main_h)
    {
        let origin = D2D_POINT_2F { x: 14.0, y: main_y };
        let hold = super::hold_glow(
            p,
            cursor.active_word_dur,
            cursor.partial.map_or(0., |x| x.2),
        );
        let style = karaoke_style(p, hold);
        let mut mat = identity_matrix();
        mat.M32 = style.dy;
        ctx.SetTransform(&mat);

        // Dark contrast shadow (2-pass fast & crisp)
        brush.SetColor(&rgba(0.0, 0.0, 0.0, master_alpha * 0.86));
        for &(ox, oy) in &[(-1.1, 1.3), (1.1, 1.9)] {
            ctx.DrawTextLayout(
                D2D_POINT_2F {
                    x: origin.x + ox,
                    y: origin.y + oy,
                },
                &cached.layout,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }

        // Base (unsung) layer
        brush.SetColor(&rgba(0.88, 0.94, 1.0, master_alpha * 0.52));
        ctx.DrawTextLayout(
            origin,
            &cached.layout,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
        );

        // 1. Fully sung prefix — cached exact non-overlapping bounding clip rect per line (zero seam bands!)
        if cursor.full_len > 0 {
            let scale_q = (snap.cfg.bubble_scale * 100.0).round().max(0.0) as u32;
            let rects = hit_cache.get_full_rects(
                &cached.layout,
                &line.text,
                cursor.full_len,
                max_w,
                main_h,
                scale_q,
                origin.x,
                origin.y,
            );
            for m in rects {
                let clip = D2D_RECT_F {
                    left: m.left,
                    top: m.top - 2.2,
                    right: m.left + m.width,
                    bottom: m.top + m.height + 2.2,
                };
                draw_sung_clipped(
                    (style.prefix, 1.3),
                    ctx,
                    brush,
                    &cached.layout,
                    origin,
                    clip,
                    accent_rgb,
                    master_alpha,
                );
            }
        }

        // 2. Currently singing word/segment — sweeps sequentially (RTL-aware) across its rect(s) by `frac`
        if let Some((p_start, p_len, frac)) = cursor.partial {
            if p_len > 0 && frac > 0.001 {
                let rects = hit_test_utf16_range(
                    &cached.layout,
                    p_start,
                    p_len,
                    origin.x,
                    origin.y,
                );
                let total_w: f32 = rects.iter().map(|m| m.width.max(0.0)).sum();
                let mut remaining = total_w * frac.clamp(0.0, 1.0);
                for m in rects {
                    if remaining <= 0.01 {
                        break;
                    }
                    let fill_w = remaining.min(m.width.max(0.0));
                    let clip = compute_partial_clip_rect(&m, fill_w);
                    draw_sung_clipped(
                        (style.alpha, style.spread),
                        ctx,
                        brush,
                        &cached.layout,
                        origin,
                        clip,
                        accent_rgb,
                        master_alpha,
                    );
                    remaining -= fill_w;
                }
            }
        }
    }

    ctx.SetTransform(&identity_matrix()); // Second row: bilingual translation if enabled & available, else subtle next-line preview
    let sub_y = main_y + main_h + 2.0;
    let sub_h = (top_bar_h + usable_h - sub_y).clamp(18.0, 44.0);
    if snap.cfg.show_translation {
        if let Some(ref sec) = line.secondary {
            draw_sub_line_cached(
                ctx,
                brush,
                text_cache,
                sec,
                14.0,
                sub_y,
                max_w,
                sub_h,
                rgba(ar, ag, ab, master_alpha * 0.90),
            );
            ctx.PopAxisAlignedClip();
            return;
        }
    }
    if let Some(next_line) = lines.get(active_idx + 1) {
        draw_sub_line_cached(
            ctx,
            brush,
            text_cache,
            &next_line.text,
            14.0,
            sub_y,
            max_w,
            sub_h,
            rgba(0.90, 0.95, 1.0, master_alpha * 0.50),
        );
    }
    ctx.PopAxisAlignedClip();
}

struct KaraokeStyle {
    prefix: f32,
    alpha: f32,
    spread: f32,
    dy: f32,
}
fn karaoke_style(p: super::ProsodySnapshot, hold: f32) -> KaraokeStyle {
    KaraokeStyle {
        prefix: 0.42 + 0.04 * p.speech_energy,
        alpha: (0.42 + 0.28 * p.stress + 0.08 * p.onset_pulse + 0.14 * hold).min(0.78),
        spread: (1.3 + 0.25 * p.stress + 0.10 * p.onset_pulse + 0.15 * hold).min(1.65),
        dy: -(p.stress * 0.85 + p.pitch_rel.max(0.) * 0.55 + hold * 0.35).min(1.4),
    }
}
#[test]
fn glow_limits() {
    let p = super::ProsodySnapshot {
        speech_energy: 1.,
        stress: 1.,
        pitch_rel: 1.,
        onset_pulse: 1.,
    };
    let s = karaoke_style(p, 1.);
    assert_eq!((s.alpha, s.spread, s.dy), (0.78, 1.65, -1.4));
    let s = karaoke_style(Default::default(), 0.);
    assert_eq!((s.prefix, s.alpha, s.spread, s.dy), (0.42, 0.42, 1.3, 0.));
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::lrc::parse_lrc_full;

    #[test]
    fn test_karaoke_utf16_cursor_word_progression() {
        let lrc = "[00:10.00] <00:10.00> Đêm <00:11.00> buông <00:12.00> nhẹ";
        let synced = parse_lrc_full(lrc, 20.0);
        let line = &synced.lines[0];

        let c_start = compute_karaoke_utf16_cursor(line, &synced.bubbles, 9.5);
        assert_eq!(c_start.full_len, 0);
        assert!(c_start.partial.is_none());

        // Halfway through second word "buông" (11.5s) -> first word "Đêm" fully sung, "buông" ~50%
        let c_mid = compute_karaoke_utf16_cursor(line, &synced.bubbles, 11.5);
        assert_eq!(c_mid.full_len, "Đêm ".encode_utf16().count() as u32);
        assert_eq!(c_mid.active_word_dur, 1.);
        assert_eq!(
            compute_karaoke_utf16_cursor(line, &[], 11.5).active_word_dur,
            0.
        );
        let (p_start, p_len, frac) = c_mid.partial.expect("mid-word partial");
        assert_eq!(p_start, "Đêm ".encode_utf16().count() as u32);
        assert_eq!(p_len, "buông".encode_utf16().count() as u32);
        assert!((frac - 0.5).abs() < 0.08);

        let c_end = compute_karaoke_utf16_cursor(line, &synced.bubbles, 16.0);
        assert_eq!(c_end.full_len, line.text.encode_utf16().count() as u32);
    }

    #[test]
    fn test_karaoke_rtl_clip_and_word_boundary_matching() {
        // RTL (`bidiLevel = 1`) sweeps right-to-left from `m.left + m.width`
        let rtl_m = DWRITE_HIT_TEST_METRICS {
            left: 100.0,
            top: 20.0,
            width: 80.0,
            height: 24.0,
            bidiLevel: 1,
            ..Default::default()
        };
        let rtl_clip = compute_partial_clip_rect(&rtl_m, 30.0);
        assert!((rtl_clip.top - 17.8).abs() < 0.001 && (rtl_clip.bottom - 46.2).abs() < 0.001);
        assert!((rtl_clip.right - 180.0).abs() < 0.01);
        assert!((rtl_clip.left - 150.0).abs() < 0.01);

        // LTR (`bidiLevel = 0`) sweeps left-to-right with zero -2px seam overlap
        let ltr_m = DWRITE_HIT_TEST_METRICS {
            bidiLevel: 0,
            ..rtl_m
        };
        let ltr_clip = compute_partial_clip_rect(&ltr_m, 30.0);
        assert!((ltr_clip.left - 100.0).abs() < 0.01);
        assert!((ltr_clip.right - 130.0).abs() < 0.01);

        // Word-boundary matching: short word "a" does NOT falsely match inside "Wait"
        assert_eq!(find_word_match("Wait, a star", "a"), Some(6));
    }
}
