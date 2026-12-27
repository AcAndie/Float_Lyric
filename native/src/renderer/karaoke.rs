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
    /// Fully completed UTF-16 code units from index 0..full_len
    pub full_len: u32,
    /// Currently singing word slice `(start_utf16, len_utf16, frac 0..1)`
    pub partial: Option<(u32, u32, f32)>,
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
            full_len: 0,
            partial: None,
        };
    }
    if t >= line.end_time {
        return KaraokeUtf16Cursor {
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
            full_len: 0,
            partial: Some((0, total_u16, frac)),
        };
    }

    // Align each word bubble sequentially inside `line.text` to obtain exact UTF-16 ranges
    let mut byte_cursor = 0usize;
    let mut u16_cursor = 0u32;
    let mut matched_any = false;
    let mut full_len = 0u32;

    for w in slice {
        let found_rel = if byte_cursor < line.text.len() {
            line.text[byte_cursor..].find(&w.text)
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
                full_len: start_u16,
                partial: Some((start_u16, word_u16, frac)),
            };
        } else {
            return KaraokeUtf16Cursor {
                full_len,
                partial: None,
            };
        }
    }

    if matched_any {
        return KaraokeUtf16Cursor {
            full_len,
            partial: None,
        };
    }

    // Fallback when bubbles were heavily normalized/re-chunked compared to display text
    let span = (line.end_time - line.start_time).max(0.2);
    let frac = ((t - line.start_time) / span).clamp(0.0, 1.0) as f32;
    KaraokeUtf16Cursor {
        full_len: 0,
        partial: Some((0, total_u16, frac)),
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
    brush.SetColor(&rgba(ar, ag, ab, master_alpha * 0.42));
    for &(ox, oy) in &[(-1.3, 0.0), (1.3, 0.0)] {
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
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    text_cache: &mut TextLayoutCache,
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

    if let Some(wait_sec) = instrumental_break_remaining(lines, snap.effective_time) {
        draw_breathing_dots(
            ctx,
            brush,
            dip_w * 0.5,
            top_bar_h + stage_h * 0.5,
            snap.now_sec as f32,
            wait_sec,
            accent_rgb,
            master_alpha,
        );
        return;
    }

    let Some(active_idx) = find_active_line_idx(lines, snap.effective_time) else {
        return;
    };
    let line = &lines[active_idx];
    let max_w = (dip_w - 28.0).max(80.0);
    let main_h = (stage_h * 0.44).clamp(36.0, 82.0);
    let main_y = top_bar_h + stage_h * 0.22;
    let [ar, ag, ab] = accent_rgb;

    let cursor = compute_karaoke_utf16_cursor(line, snap.bubbles, snap.effective_time);

    if let Some(cached) =
        text_cache.get_or_create(TextStyleKind::Line, &line.text, max_w, main_h)
    {
        let origin = D2D_POINT_2F { x: 14.0, y: main_y };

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

        // 1. Fully sung prefix — each wrapped line receives its own exact bounding clip rect!
        if cursor.full_len > 0 {
            let rects = hit_test_utf16_range(
                &cached.layout,
                0,
                cursor.full_len,
                origin.x,
                origin.y,
            );
            for m in rects {
                let clip = D2D_RECT_F {
                    left: m.left - 2.0,
                    top: m.top - 2.0,
                    right: m.left + m.width + 2.0,
                    bottom: m.top + m.height + 2.0,
                };
                draw_sung_clipped(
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

        // 2. Currently singing word/segment — sweeps sequentially across its rect(s) by `frac`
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
                    let clip = D2D_RECT_F {
                        left: m.left - 2.0,
                        top: m.top - 2.0,
                        right: m.left + fill_w + 1.0,
                        bottom: m.top + m.height + 2.0,
                    };
                    draw_sung_clipped(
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

    // Second row: bilingual translation if enabled & available, else subtle next-line preview
    let sub_y = main_y + main_h + 2.0;
    let sub_h = (stage_h * 0.28).clamp(22.0, 44.0);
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
        let (p_start, p_len, frac) = c_mid.partial.expect("mid-word partial");
        assert_eq!(p_start, "Đêm ".encode_utf16().count() as u32);
        assert_eq!(p_len, "buông".encode_utf16().count() as u32);
        assert!((frac - 0.5).abs() < 0.08);

        let c_end = compute_karaoke_utf16_cursor(line, &synced.bubbles, 16.0);
        assert_eq!(c_end.full_len, line.text.encode_utf16().count() as u32);
    }
}
