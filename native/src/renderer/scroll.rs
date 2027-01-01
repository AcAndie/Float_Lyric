use super::text_cache::{TextLayoutCache, TextStyleKind};
use super::{
    draw_breathing_dots, draw_sub_line_cached, find_active_line_idx, identity_matrix,
    instrumental_break_remaining, rgba, word_transform, RenderSnapshot,
};
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1DeviceContext, ID2D1SolidColorBrush, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_PRIMITIVE_BLEND_SOURCE_OVER,
};

/// Apple-Music-like smooth vertical 3-line scroll driven by critically-damped spring physics.
pub struct ScrollState {
    pos: f32,
    vel: f32,
    /// Continuous 0..1 blend for active-line translation spacing (eliminates discrete 1-frame jumps)
    tr_blend: f32,
    initialized: bool,
}

impl ScrollState {
    pub fn new() -> Self {
        Self {
            pos: 0.0,
            vel: 0.0,
            tr_blend: 0.0,
            initialized: false,
        }
    }

    pub fn clear(&mut self) {
        self.pos = 0.0;
        self.vel = 0.0;
        self.tr_blend = 0.0;
        self.initialized = false;
    }

    /// Updates spring position toward active line index. Returns `true` if still animating.
    pub fn update(&mut self, snap: &RenderSnapshot<'_>, dt: f32) -> bool {
        let Some(target_idx) = find_active_line_idx(snap.lines, snap.effective_time) else {
            return false;
        };
        let target = target_idx as f32;
        let has_tr = snap.cfg.show_translation
            && snap
                .lines
                .get(target_idx)
                .and_then(|l| l.secondary.as_ref())
                .is_some();
        let tr_target = if has_tr { 1.0f32 } else { 0.0f32 };

        if !self.initialized
            || !self.pos.is_finite()
            || !self.vel.is_finite()
            || (target - self.pos).abs() > 4.0
        {
            self.pos = target;
            self.vel = 0.0;
            self.tr_blend = tr_target;
            self.initialized = true;
            return false;
        }

        // Fixed-substep critically damped spring (stiffness=72, damping=17) -> FPS-independent 20..240Hz
        let stiffness = 72.0f32;
        let damping = 17.0f32;
        let mut rem = dt.clamp(0.001, 0.05);
        while rem > 0.0 {
            let step = rem.min(1.0 / 120.0);
            let disp = self.pos - target;
            let accel = -stiffness * disp - damping * self.vel;
            self.vel += accel * step;
            self.pos += self.vel * step;
            rem -= step;
        }

        let blend_alpha = 1.0 - (-dt * 10.0).exp();
        self.tr_blend += (tr_target - self.tr_blend) * blend_alpha;
        if (self.tr_blend - tr_target).abs() < 0.005 {
            self.tr_blend = tr_target;
        }

        let settled_pos = (self.pos - target).abs() < 0.003 && self.vel.abs() < 0.01;
        if settled_pos {
            self.pos = target;
            self.vel = 0.0;
        }
        !settled_pos || (self.tr_blend - tr_target).abs() > 0.005
    }

    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw(
        &self,
        p: super::ProsodySnapshot,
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

        let center_idx = self.pos.round().max(0.0) as usize;
        let tr_b = self.tr_blend.clamp(0.0, 1.0);
        let font_scale_factor = snap.cfg.bubble_scale.clamp(0.85, 1.35);

        let center_y = top_bar_h + usable_h * (0.48 - 0.04 * tr_b);
        let base_step = usable_h * (0.28 + 0.03 * tr_b) * (0.85 + 0.15 * font_scale_factor);
        let row_step = base_step.clamp(32.0, (usable_h * 0.44).max(34.0));
        let max_w = if snap.prosody_active {
            (dip_w - 28.).min((dip_w - 8.) / 1.035).max(1.)
        } else {
            (dip_w - 28.).max(80.)
        };
        let box_h = (row_step * 0.96).max(24.0);
        let [ar, ag, ab] = accent_rgb;
        let text_opts = D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP;

        let lo = center_idx.saturating_sub(2);
        let hi = (center_idx + 2).min(lines.len().saturating_sub(1));

        for (idx, line) in lines.iter().enumerate().take(hi + 1).skip(lo) {
            let offset = idx as f32 - self.pos;
            let dist = offset.abs();
            let (scale_mult, glow, dy) = scroll_style(p, dist);
            if dist > 1.55 {
                continue;
            }
            let alpha = ((1.0 - dist * 0.62).clamp(0.0, 1.0)) * master_alpha;
            if alpha <= 0.02 {
                continue;
            }

            // Smoothly breathe next line downward proportional to `tr_blend` (zero sudden jumps!)
            let tr_extra_gap = if tr_b > 0.005 && offset > 0.0 {
                (offset.min(1.0)) * 14.0 * tr_b
            } else {
                0.0
            };
            let y = center_y + offset * row_step + tr_extra_gap;
            let scale = (1.0 - (dist * 0.14).min(0.22)) * scale_mult;
            let is_center = dist < 0.35;

            let mut actual_text_h = box_h * 0.55;
            if let Some(cached) =
                text_cache.get_or_create(TextStyleKind::Line, &line.text, max_w, box_h)
            {
                actual_text_h = cached.height.min(box_h) * scale;
                let mat = word_transform(max_w * 0.5, box_h * 0.5, scale, 0.0, dip_w * 0.5, y + dy);
                ctx.SetTransform(&mat);

                brush.SetColor(&rgba(0.0, 0.0, 0.0, alpha * 0.84));
                for &(ox, oy) in &[(-1.0, 1.2), (1.1, 1.7)] {
                    ctx.DrawTextLayout(
                        D2D_POINT_2F { x: ox, y: oy },
                        &cached.layout,
                        brush,
                        text_opts,
                    );
                }

                if is_center {
                    brush.SetColor(&rgba(ar, ag, ab, alpha * glow));
                    for &(ox, oy) in &[(-1.2, 0.0), (1.2, 0.0)] {
                        ctx.DrawTextLayout(
                            D2D_POINT_2F { x: ox, y: oy },
                            &cached.layout,
                            brush,
                            text_opts,
                        );
                    }
                    brush.SetColor(&rgba(1.0, 1.0, 1.0, alpha));
                } else {
                    brush.SetColor(&rgba(0.90, 0.95, 1.0, alpha * 0.72));
                }

                ctx.DrawTextLayout(D2D_POINT_2F { x: 0.0, y: 0.0 }, &cached.layout, brush, text_opts);
            }

            if dist < 0.48 && snap.cfg.show_translation {
                if let Some(ref sec) = line.secondary {
                    let tr_alpha = (1.0 - dist / 0.48).clamp(0.0, 1.0) * alpha * 0.90;
                    if tr_alpha > 0.02 {
                        let tr_y = y + dy.max(0.) + (actual_text_h * 0.5) + 4.0;
                        let tr_h = (top_bar_h + usable_h - tr_y).clamp(16.0, 28.0);
                        ctx.SetTransform(&identity_matrix());
                        draw_sub_line_cached(
                            ctx,
                            brush,
                            text_cache,
                            sec,
                            14.0,
                            tr_y,
                            max_w,
                            tr_h,
                            rgba(ar, ag, ab, tr_alpha),
                        );
                    }
                }
            }
        }

        ctx.SetTransform(&identity_matrix());
        ctx.PopAxisAlignedClip();
    }
}

fn scroll_style(p: super::ProsodySnapshot, dist: f32) -> (f32, f32, f32) {
    let focus = (1. - dist / 0.35).clamp(0., 1.);
    (
        (1. + focus * (0.025 * p.stress + 0.01 * p.onset_pulse)).min(1.035),
        (0.36 + focus * (0.2 * p.stress + 0.06 * p.speech_energy)).min(0.62),
        -focus * p.pitch_rel * (0.45 + 0.55 * p.stress) * 1.4,
    )
}
#[test]
fn scroll_tapers() {
    let p = super::ProsodySnapshot {
        speech_energy: 1.,
        stress: 1.,
        pitch_rel: -1.,
        onset_pulse: 1.,
    };
    assert_eq!(scroll_style(p, 0.35), scroll_style(Default::default(), 0.));
    let (s, g, y) = scroll_style(p, 0.);
    assert!((s - 1.035).abs() < 1e-5 && (g - 0.62).abs() < 1e-5 && y == 1.4);
}
