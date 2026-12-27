use super::text_cache::{TextLayoutCache, TextStyleKind};
use super::{
    draw_breathing_dots, draw_sub_line_cached, find_active_line_idx, identity_matrix,
    instrumental_break_remaining, rgba, word_transform, RenderSnapshot,
};
use windows::Win32::Graphics::Direct2D::Common::D2D_POINT_2F;
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1SolidColorBrush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_PRIMITIVE_BLEND_SOURCE_OVER,
};

/// Apple-Music-like smooth vertical 3-line scroll driven by critically-damped spring physics.
pub struct ScrollState {
    pos: f32,
    vel: f32,
    initialized: bool,
}

impl ScrollState {
    pub fn new() -> Self {
        Self {
            pos: 0.0,
            vel: 0.0,
            initialized: false,
        }
    }

    pub fn clear(&mut self) {
        self.pos = 0.0;
        self.vel = 0.0;
        self.initialized = false;
    }

    /// Updates spring position toward active line index. Returns `true` if still animating.
    pub fn update(&mut self, snap: &RenderSnapshot<'_>, dt: f32) -> bool {
        let Some(target_idx) = find_active_line_idx(snap.lines, snap.effective_time) else {
            return false;
        };
        let target = target_idx as f32;
        if !self.initialized || (target - self.pos).abs() > 4.0 {
            self.pos = target;
            self.vel = 0.0;
            self.initialized = true;
            return false;
        }

        // Critically damped spring (stiffness=72, damping=17) -> silky, zero overshoot
        let stiffness = 72.0f32;
        let damping = 17.0f32;
        let disp = self.pos - target;
        let accel = -stiffness * disp - damping * self.vel;
        self.vel += accel * dt;
        self.pos += self.vel * dt;

        if disp.abs() < 0.003 && self.vel.abs() < 0.01 {
            self.pos = target;
            self.vel = 0.0;
            false
        } else {
            true
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw(
        &self,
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

        let center_y = top_bar_h + stage_h * 0.48;
        let row_step = (stage_h * 0.28).clamp(34.0, 62.0);
        let max_w = (dip_w - 28.0).max(80.0);
        let box_h = row_step * 1.15;
        let [ar, ag, ab] = accent_rgb;

        let center_idx = self.pos.round().max(0.0) as usize;
        let lo = center_idx.saturating_sub(2);
        let hi = (center_idx + 2).min(lines.len().saturating_sub(1));

        for (idx, line) in lines.iter().enumerate().take(hi + 1).skip(lo) {
            let offset = idx as f32 - self.pos;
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

            if let Some(cached) =
                text_cache.get_or_create(TextStyleKind::Line, &line.text, max_w, box_h)
            {
                let mat = word_transform(max_w * 0.5, box_h * 0.5, scale, 0.0, dip_w * 0.5, y);
                ctx.SetTransform(&mat);

                brush.SetColor(&rgba(0.0, 0.0, 0.0, alpha * 0.84));
                for &(ox, oy) in &[(-1.0, 1.2), (1.1, 1.7)] {
                    ctx.DrawTextLayout(
                        D2D_POINT_2F { x: ox, y: oy },
                        &cached.layout,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                }

                if is_center {
                    brush.SetColor(&rgba(ar, ag, ab, alpha * 0.36));
                    for &(ox, oy) in &[(-1.2, 0.0), (1.2, 0.0)] {
                        ctx.DrawTextLayout(
                            D2D_POINT_2F { x: ox, y: oy },
                            &cached.layout,
                            brush,
                            D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                        );
                    }
                    brush.SetColor(&rgba(1.0, 1.0, 1.0, alpha));
                } else {
                    brush.SetColor(&rgba(0.90, 0.95, 1.0, alpha * 0.72));
                }

                ctx.DrawTextLayout(
                    D2D_POINT_2F { x: 0.0, y: 0.0 },
                    &cached.layout,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                );
            }

            if is_center && snap.cfg.show_translation {
                if let Some(ref sec) = line.secondary {
                    ctx.SetTransform(&identity_matrix());
                    draw_sub_line_cached(
                        ctx,
                        brush,
                        text_cache,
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
}
